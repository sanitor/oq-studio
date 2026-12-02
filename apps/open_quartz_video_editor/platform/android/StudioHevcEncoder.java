package org.openquartz.studio;

import android.media.MediaCodec;
import android.media.MediaFormat;
import android.media.MediaMuxer;
import java.io.IOException;
import java.nio.ByteBuffer;

final class StudioHevcEncoder implements AutoCloseable {
    static {
        System.loadLibrary("oq_mobile_hevc");
    }

    private static native long open(int width, int height, int fps, int bitrate, int profile) throws IOException;
    private static native byte[] headers(long handle) throws IOException;
    private static native byte[] encode(long handle, ByteBuffer frame, long pts, int[] key) throws IOException;
    private static native void release(long handle);

    private long handle;
    private MediaMuxer muxer;
    private int track;
    private final MediaCodec.BufferInfo info = new MediaCodec.BufferInfo();
    private final int[] key = new int[1];

    StudioHevcEncoder(String path, int width, int height, int fps, int bitrate, int profile) throws IOException {
        try {
            handle = open(width, height, fps, bitrate, profile);
            MediaFormat format = MediaFormat.createVideoFormat(MediaFormat.MIMETYPE_VIDEO_HEVC, width, height);
            format.setByteBuffer("csd-0", ByteBuffer.wrap(headers(handle)));
            format.setInteger(MediaFormat.KEY_COLOR_STANDARD, MediaFormat.COLOR_STANDARD_BT2020);
            format.setInteger(MediaFormat.KEY_COLOR_RANGE, MediaFormat.COLOR_RANGE_LIMITED);
            format.setInteger(MediaFormat.KEY_COLOR_TRANSFER,
                profile == 1 ? MediaFormat.COLOR_TRANSFER_ST2084 : MediaFormat.COLOR_TRANSFER_HLG);
            if (profile == 1) format.setByteBuffer(MediaFormat.KEY_HDR_STATIC_INFO, HardwareVideoEncoder.masteringDisplay());
            muxer = new MediaMuxer(path, MediaMuxer.OutputFormat.MUXER_OUTPUT_MPEG_4);
            track = muxer.addTrack(format);
            muxer.start();
        } catch (Exception failure) {
            close();
            throw failure;
        }
    }

    void frame(ByteBuffer packed, long ptsUs) throws IOException {
        byte[] sample = encode(handle, packed, ptsUs, key);
        info.set(0, sample.length, ptsUs, key[0] != 0 ? MediaCodec.BUFFER_FLAG_KEY_FRAME : 0);
        muxer.writeSampleData(track, ByteBuffer.wrap(sample), info);
    }

    void finish(long endUs) {
        info.set(0, 0, endUs, MediaCodec.BUFFER_FLAG_END_OF_STREAM);
        muxer.writeSampleData(track, ByteBuffer.allocate(0), info);
        muxer.stop();
    }

    @Override
    public void close() {
        try {
            if (handle != 0) release(handle);
            handle = 0;
        } finally {
            if (muxer != null) {
                muxer.release();
                muxer = null;
            }
        }
    }
}
