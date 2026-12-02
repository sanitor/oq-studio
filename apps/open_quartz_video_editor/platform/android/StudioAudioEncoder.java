package org.openquartz.studio;

import android.media.AudioFormat;
import android.media.MediaCodec;
import android.media.MediaCodecInfo;
import android.media.MediaExtractor;
import android.media.MediaFormat;
import android.media.MediaMuxer;
import java.io.IOException;
import java.nio.ByteBuffer;

public final class StudioAudioEncoder {
    private static final int RATE = 48000;
    private static final int FRAME_BYTES = 4;
    private static final int AAC_FRAME = 1024;
    private final MediaCodec.BufferInfo output = new MediaCodec.BufferInfo();
    private MediaCodec codec;
    private MediaMuxer muxer;
    private int track = -1;
    private long submitted;
    private long encoded;
    private int primingPackets;

    public StudioAudioEncoder(String path) throws IOException {
        try {
            codec = MediaCodec.createEncoderByType(MediaFormat.MIMETYPE_AUDIO_AAC);
            MediaFormat format = MediaFormat.createAudioFormat(MediaFormat.MIMETYPE_AUDIO_AAC, RATE, 2);
            format.setInteger(MediaFormat.KEY_AAC_PROFILE, MediaCodecInfo.CodecProfileLevel.AACObjectLC);
            format.setInteger(MediaFormat.KEY_BIT_RATE, 192_000);
            format.setInteger(MediaFormat.KEY_PCM_ENCODING, AudioFormat.ENCODING_PCM_16BIT);
            codec.configure(format, null, null, MediaCodec.CONFIGURE_FLAG_ENCODE);
            codec.start();
            muxer = new MediaMuxer(path, MediaMuxer.OutputFormat.MUXER_OUTPUT_MPEG_4);
        } catch (Exception failure) {
            close();
            throw failure;
        }
    }

    private long timeUs(long frame) { return frame * 1_000_000 / RATE; }

    private boolean drain(long timeoutUs) {
        while (true) {
            int index = codec.dequeueOutputBuffer(output, timeoutUs);
            if (index == MediaCodec.INFO_TRY_AGAIN_LATER) return false;
            if (index == MediaCodec.INFO_OUTPUT_FORMAT_CHANGED) {
                MediaFormat format = codec.getOutputFormat();
                int delay = format.getInteger(MediaFormat.KEY_ENCODER_DELAY, 2 * AAC_FRAME);
                primingPackets = (delay + AAC_FRAME / 2) / AAC_FRAME;
                format.removeKey(MediaFormat.KEY_ENCODER_DELAY);
                format.removeKey(MediaFormat.KEY_ENCODER_PADDING);
                track = muxer.addTrack(format);
                muxer.start();
                continue;
            }
            if (index < 0) continue;
            try {
                if (output.size > 0 && (output.flags & MediaCodec.BUFFER_FLAG_CODEC_CONFIG) == 0) {
                    if (primingPackets > 0) {
                        primingPackets--;
                    } else {
                        ByteBuffer data = codec.getOutputBuffer(index);
                        data.position(output.offset);
                        data.limit(output.offset + output.size);
                        output.presentationTimeUs = timeUs(encoded);
                        muxer.writeSampleData(track, data, output);
                        encoded += AAC_FRAME;
                    }
                }
                if ((output.flags & MediaCodec.BUFFER_FLAG_END_OF_STREAM) != 0) return true;
            } finally {
                codec.releaseOutputBuffer(index, false);
            }
            timeoutUs = 0;
        }
    }

    private int input() throws IOException {
        for (int attempt = 0; attempt < 250; attempt++) {
            drain(0);
            int index = codec.dequeueInputBuffer(20_000);
            if (index >= 0) return index;
        }
        throw new IOException("Timed out waiting for AAC encoder input");
    }

    public void write(ByteBuffer pcm) throws IOException {
        int total = pcm.limit();
        if (total % FRAME_BYTES != 0) throw new IOException("Incomplete stereo PCM block");
        while (pcm.hasRemaining()) {
            int index = input();
            ByteBuffer data = codec.getInputBuffer(index);
            data.clear();
            int length = Math.min(data.remaining(), pcm.remaining());
            length -= length % FRAME_BYTES;
            if (length == 0) throw new IOException("AAC encoder input is too small");
            pcm.limit(pcm.position() + length);
            data.put(pcm);
            pcm.limit(total);
            codec.queueInputBuffer(index, 0, length, timeUs(submitted), 0);
            submitted += length / FRAME_BYTES;
        }
    }

    public void finish() throws IOException {
        // Let codec priming shift out of the beginning without truncating the last
        // full AAC packet. The final picture mux applies the exact cut duration.
        write(ByteBuffer.allocate(2 * AAC_FRAME * FRAME_BYTES));
        codec.queueInputBuffer(input(), 0, 0, timeUs(submitted), MediaCodec.BUFFER_FLAG_END_OF_STREAM);
        for (int attempt = 0; attempt < 250; attempt++) {
            if (drain(20_000)) {
                muxer.stop();
                return;
            }
        }
        throw new IOException("Timed out finalizing AAC audio");
    }

    public void close() {
        try {
            if (codec != null) codec.release();
        } finally {
            if (muxer != null) muxer.release();
        }
    }

    private static MediaFormat select(MediaExtractor extractor, String prefix) throws IOException {
        for (int i = 0; i < extractor.getTrackCount(); i++) {
            MediaFormat format = extractor.getTrackFormat(i);
            String mime = format.getString(MediaFormat.KEY_MIME);
            if (mime != null && mime.startsWith(prefix)) {
                extractor.selectTrack(i);
                return format;
            }
        }
        throw new IOException("MP4 source track is missing: " + prefix);
    }

    public static void mux(String videoPath, String audioPath, String destination, long endUs) throws IOException {
        MediaExtractor video = new MediaExtractor(), audio = new MediaExtractor();
        MediaMuxer output = null;
        try {
            video.setDataSource(videoPath);
            audio.setDataSource(audioPath);
            MediaFormat picture = select(video, "video/");
            MediaFormat sound = select(audio, "audio/");
            output = new MediaMuxer(destination, MediaMuxer.OutputFormat.MUXER_OUTPUT_MPEG_4);
            int pictureTrack = output.addTrack(picture), soundTrack = output.addTrack(sound);
            output.start();
            MediaCodec.BufferInfo info = new MediaCodec.BufferInfo();
            ByteBuffer packet = ByteBuffer.allocateDirect(64 * 1024);
            while (true) {
                long pictureTime = video.getSampleTime(), soundTime = audio.getSampleTime();
                boolean hasPicture = pictureTime >= 0 && pictureTime < endUs;
                boolean hasSound = soundTime >= 0 && soundTime < endUs;
                if (!hasPicture && !hasSound) break;
                boolean writePicture = hasPicture && (!hasSound || pictureTime <= soundTime);
                MediaExtractor source = writePicture ? video : audio;
                int required = Math.toIntExact(source.getSampleSize());
                if (required > packet.capacity()) {
                    packet = ByteBuffer.allocateDirect(required);
                }
                packet.clear();
                int actual = source.readSampleData(packet, 0);
                if (actual != required) throw new IOException("Incomplete compressed MP4 sample");
                info.set(0, actual, source.getSampleTime(),
                    (source.getSampleFlags() & MediaExtractor.SAMPLE_FLAG_SYNC) != 0
                        ? MediaCodec.BUFFER_FLAG_KEY_FRAME : 0);
                output.writeSampleData(writePicture ? pictureTrack : soundTrack, packet, info);
                source.advance();
            }
            info.set(0, 0, endUs, MediaCodec.BUFFER_FLAG_END_OF_STREAM);
            output.writeSampleData(pictureTrack, ByteBuffer.allocate(0), info);
            output.writeSampleData(soundTrack, ByteBuffer.allocate(0), info);
            output.stop();
        } finally {
            try {
                if (output != null) output.release();
            } finally {
                video.release();
                audio.release();
            }
        }
    }
}
