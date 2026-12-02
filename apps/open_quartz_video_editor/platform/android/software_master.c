#include <stdbool.h>
#include <stdint.h>
#include <stdio.h>
#include <stdlib.h>

#include "libavcodec/avcodec.h"
#include "libavformat/avformat.h"
#include "libavutil/channel_layout.h"
#include "libavutil/opt.h"
#include "libswscale/swscale.h"

#define EXPORTED __attribute__((visibility("default")))

typedef struct {
    AVFormatContext *movie;
    AVCodecContext *codec;
    AVStream *video;
    AVStream *audio;
    AVFrame *frame;
    AVPacket *packet;
    struct SwsContext *color;
} Master;

static bool failure(int status, const char *action, char *error, size_t capacity) {
    char reason[AV_ERROR_MAX_STRING_SIZE];
    av_strerror(status, reason, sizeof(reason));
    snprintf(error, capacity, "%s: %s", action, reason);
    return false;
}

EXPORTED void oq_master_close(void *handle) {
    Master *master = handle;
    if (!master) return;
    sws_freeContext(master->color);
    av_packet_free(&master->packet);
    av_frame_free(&master->frame);
    avcodec_free_context(&master->codec);
    if (master->movie) {
        avio_closep(&master->movie->pb);
        avformat_free_context(master->movie);
    }
    free(master);
}

EXPORTED void *oq_master_open(const char *path, uint32_t width, uint32_t height, uint32_t numerator,
    uint32_t denominator, bool audio, char *error, size_t capacity) {
    int status = AVERROR(ENOMEM);
    Master *master = calloc(1, sizeof(*master));
    if (!master) goto failed;
    status = avformat_alloc_output_context2(&master->movie, NULL, "mov", path);
    if (status < 0) goto failed;
    const AVCodec *encoder = avcodec_find_encoder_by_name("prores_ks");
    if (!encoder) {
        status = AVERROR_ENCODER_NOT_FOUND;
        goto failed;
    }
    status = AVERROR(ENOMEM);
    master->codec = avcodec_alloc_context3(encoder);
    master->frame = av_frame_alloc();
    master->packet = av_packet_alloc();
    master->video = avformat_new_stream(master->movie, NULL);
    if (!master->codec || !master->frame || !master->packet || !master->video) goto failed;
    AVCodecContext *codec = master->codec;
    const AVRational time_base = { denominator, numerator };
    codec->width = width;
    codec->height = height;
    codec->time_base = time_base;
    codec->framerate = av_inv_q(time_base);
    codec->pix_fmt = AV_PIX_FMT_YUV422P10LE;
    codec->color_primaries = AVCOL_PRI_BT709;
    codec->color_trc = AVCOL_TRC_IEC61966_2_1;
    codec->colorspace = AVCOL_SPC_BT709;
    codec->color_range = AVCOL_RANGE_MPEG;
    codec->thread_count = 2;
    codec->flags |= AV_CODEC_FLAG_GLOBAL_HEADER;
    status = av_opt_set(codec->priv_data, "profile", "hq", 0);
    if (status < 0) goto failed;
    status = avcodec_open2(codec, encoder, NULL);
    if (status < 0) goto failed;
    master->video->time_base = time_base;
    master->video->avg_frame_rate = codec->framerate;
    status = avcodec_parameters_from_context(master->video->codecpar, codec);
    if (status < 0) goto failed;
    if (audio) {
        master->audio = avformat_new_stream(master->movie, NULL);
        status = AVERROR(ENOMEM);
        if (!master->audio) goto failed;
        master->audio->time_base = (AVRational){1, 48000};
        AVCodecParameters *pcm = master->audio->codecpar;
        pcm->codec_type = AVMEDIA_TYPE_AUDIO;
        pcm->codec_id = AV_CODEC_ID_PCM_S24LE;
        pcm->ch_layout = (AVChannelLayout)AV_CHANNEL_LAYOUT_STEREO;
        pcm->sample_rate = 48000;
        pcm->bits_per_coded_sample = 24;
        pcm->bits_per_raw_sample = 24;
        pcm->block_align = 6;
        pcm->bit_rate = 48000 * 2 * 24;
    }
    master->frame->format = codec->pix_fmt;
    master->frame->width = width;
    master->frame->height = height;
    master->frame->color_primaries = codec->color_primaries;
    master->frame->color_trc = codec->color_trc;
    master->frame->colorspace = codec->colorspace;
    master->frame->color_range = codec->color_range;
    status = av_frame_get_buffer(master->frame, 32);
    if (status < 0) goto failed;
    master->color = sws_getContext(width, height, AV_PIX_FMT_RGBA, width, height,
        codec->pix_fmt, SWS_BICUBIC, NULL, NULL, NULL);
    status = AVERROR(ENOMEM);
    if (!master->color) goto failed;
    const int *rec709 = sws_getCoefficients(SWS_CS_ITU709);
    status = sws_setColorspaceDetails(master->color, rec709, 1, rec709, 0, 0, 1 << 16, 1 << 16);
    if (status < 0) goto failed;
    status = avio_open(&master->movie->pb, path, AVIO_FLAG_WRITE);
    if (status < 0) goto failed;
    status = avformat_write_header(master->movie, NULL);
    if (status >= 0) return master;
failed:
    failure(status, "Cannot start ProRes 422 HQ writer", error, capacity);
    oq_master_close(master);
    return NULL;
}

static int drain(Master *master) {
    int status;
    while ((status = avcodec_receive_packet(master->codec, master->packet)) >= 0) {
        master->packet->stream_index = master->video->index;
        if (!master->packet->duration) master->packet->duration = 1;
        av_packet_rescale_ts(master->packet, master->codec->time_base, master->video->time_base);
        status = av_interleaved_write_frame(master->movie, master->packet);
        av_packet_unref(master->packet);
        if (status < 0) return status;
    }
    return status == AVERROR(EAGAIN) || status == AVERROR_EOF ? 0 : status;
}

EXPORTED bool oq_master_video(void *handle, const uint8_t *pixels, int64_t frame, char *error, size_t capacity) {
    Master *master = handle;
    const uint8_t *rgba[] = {pixels};
    const int rows[] = {master->codec->width * 4};
    int status = av_frame_make_writable(master->frame);
    if (status >= 0) status = sws_scale(master->color, rgba, rows, 0, master->codec->height,
        master->frame->data, master->frame->linesize);
    if (status > 0) {
        master->frame->pts = frame;
        status = avcodec_send_frame(master->codec, master->frame);
    } else if (status == 0) {
        status = AVERROR_INVALIDDATA;
    }
    if (status >= 0) status = drain(master);
    return status >= 0 || failure(status, "Cannot encode ProRes frame", error, capacity);
}

EXPORTED bool oq_master_audio(void *handle, const int32_t *stereo, int64_t position, uint32_t count,
    char *error, size_t capacity) {
    Master *master = handle;
    if (!master->audio || count > 1024) return failure(AVERROR(EINVAL), "Invalid ProRes PCM block", error, capacity);
    int status = av_new_packet(master->packet, count * 6);
    if (status >= 0) {
        uint8_t *output = master->packet->data;
        for (uint32_t channel = 0; channel < count * 2; ++channel) {
            uint32_t sample = (uint32_t)stereo[channel];
            *output++ = sample;
            *output++ = sample >> 8;
            *output++ = sample >> 16;
        }
        master->packet->stream_index = master->audio->index;
        master->packet->pts = master->packet->dts = position;
        master->packet->duration = count;
        master->packet->flags = AV_PKT_FLAG_KEY;
        av_packet_rescale_ts(master->packet, (AVRational){1, 48000}, master->audio->time_base);
        status = av_interleaved_write_frame(master->movie, master->packet);
        av_packet_unref(master->packet);
    }
    return status >= 0 || failure(status, "Cannot write ProRes PCM audio", error, capacity);
}

EXPORTED bool oq_master_finish(void *handle, int64_t frames, char *error, size_t capacity) {
    (void)frames;
    Master *master = handle;
    int status = avcodec_send_frame(master->codec, NULL);
    if (status >= 0) status = drain(master);
    if (status >= 0) status = av_write_trailer(master->movie);
    if (status >= 0) status = avio_closep(&master->movie->pb);
    return status >= 0 || failure(status, "Cannot finalize ProRes MOV", error, capacity);
}
