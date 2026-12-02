package org.openquartz.studio;

import android.media.AudioFormat;
import android.media.MediaCodec;
import android.media.MediaExtractor;
import android.media.MediaFormat;
import java.io.IOException;
import java.nio.ByteBuffer;

public final class StudioAudioDecoder {
    private static final String AAC = MediaFormat.MIMETYPE_AUDIO_AAC;

    public static final class Info {
        public boolean video;
        public int stream = -1;
        public int rate;
        public int channels;
        public long startUs;
        public long durationUs;
    }

    public static Info probe(String path) throws IOException {
        MediaExtractor input = new MediaExtractor();
        try {
            input.setDataSource(path);
            Info info = new Info();
            for (int index = 0; index < input.getTrackCount(); index++) {
                MediaFormat format = input.getTrackFormat(index);
                String mime = format.getString(MediaFormat.KEY_MIME);
                if (mime != null && mime.startsWith("video/")) info.video = true;
                if (info.stream < 0 && AAC.equals(mime)) {
                    int rate = format.getInteger(MediaFormat.KEY_SAMPLE_RATE);
                    int channels = format.getInteger(MediaFormat.KEY_CHANNEL_COUNT);
                    if (rate < 8000 || rate > 192000 || (channels != 1 && channels != 2)) continue;
                    info.stream = index;
                    info.rate = rate;
                    info.channels = channels;
                    info.durationUs = format.containsKey(MediaFormat.KEY_DURATION)
                        ? format.getLong(MediaFormat.KEY_DURATION) : -1;
                }
            }
            if (info.stream >= 0) {
                input.selectTrack(info.stream);
                long first = input.getSampleTime();
                info.startUs = first < 0 ? 0 : first;
            }
            return info;
        } finally {
            input.release();
        }
    }

    private final MediaExtractor source = new MediaExtractor();
    private final MediaCodec.BufferInfo buffer = new MediaCodec.BufferInfo();
    private MediaCodec decoder;
    private int rate;
    private int channels;
    private boolean inputEnded;
    private boolean outputEnded;
    public long ptsUs;

    public StudioAudioDecoder(String path, int stream) throws IOException {
        try {
            source.setDataSource(path);
            MediaFormat format = source.getTrackFormat(stream);
            if (!AAC.equals(format.getString(MediaFormat.KEY_MIME))) {
                throw new IOException("The selected audio stream is not AAC");
            }
            rate = format.getInteger(MediaFormat.KEY_SAMPLE_RATE);
            channels = format.getInteger(MediaFormat.KEY_CHANNEL_COUNT);
            source.selectTrack(stream);
            decoder = MediaCodec.createDecoderByType(AAC);
            format.setInteger(MediaFormat.KEY_PCM_ENCODING, AudioFormat.ENCODING_PCM_16BIT);
            decoder.configure(format, null, null, 0);
            decoder.start();
        } catch (Exception failure) {
            close();
            throw failure;
        }
    }

    public int read(ByteBuffer pcm) throws IOException {
        for (int attempt = 0; attempt < 250 && !outputEnded; attempt++) {
            if (!inputEnded) {
                int index = decoder.dequeueInputBuffer(0);
                if (index >= 0) {
                    ByteBuffer next = decoder.getInputBuffer(index);
                    next.clear();
                    int length = source.readSampleData(next, 0);
                    if (length < 0) {
                        decoder.queueInputBuffer(index, 0, 0, 0, MediaCodec.BUFFER_FLAG_END_OF_STREAM);
                        inputEnded = true;
                    } else {
                        decoder.queueInputBuffer(index, 0, length, source.getSampleTime(), 0);
                        source.advance();
                    }
                }
            }
            int index = decoder.dequeueOutputBuffer(buffer, 20_000);
            if (index == MediaCodec.INFO_OUTPUT_FORMAT_CHANGED) {
                MediaFormat format = decoder.getOutputFormat();
                int encoding = format.containsKey(MediaFormat.KEY_PCM_ENCODING)
                    ? format.getInteger(MediaFormat.KEY_PCM_ENCODING) : AudioFormat.ENCODING_PCM_16BIT;
                if (encoding != AudioFormat.ENCODING_PCM_16BIT ||
                    rate != format.getInteger(MediaFormat.KEY_SAMPLE_RATE) ||
                    channels != format.getInteger(MediaFormat.KEY_CHANNEL_COUNT)) {
                    throw new IOException("AAC decoder changed the declared PCM format");
                }
            } else if (index >= 0) {
                try {
                    outputEnded = (buffer.flags & MediaCodec.BUFFER_FLAG_END_OF_STREAM) != 0;
                    if (buffer.size == 0) continue;
                    if (buffer.size > pcm.remaining()) throw new IOException("AAC output block is too large");
                    ByteBuffer samples = decoder.getOutputBuffer(index);
                    samples.position(buffer.offset);
                    samples.limit(buffer.offset + buffer.size);
                    pcm.put(samples);
                    ptsUs = buffer.presentationTimeUs;
                    return buffer.size;
                } finally {
                    decoder.releaseOutputBuffer(index, false);
                }
            }
        }
        if (outputEnded) return 0;
        throw new IOException("Timed out decoding AAC audio");
    }

    public void close() {
        try {
            if (decoder != null) decoder.release();
        } finally {
            source.release();
        }
    }
}
