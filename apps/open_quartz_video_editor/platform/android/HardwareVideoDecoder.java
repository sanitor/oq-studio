package org.openquartz.studio;

import android.graphics.ImageFormat;
import android.graphics.Rect;
import android.media.Image;
import android.media.MediaCodec;
import android.media.MediaCodecInfo;
import android.media.MediaCodecList;
import android.media.MediaExtractor;
import android.media.MediaFormat;
import android.os.Build;
import android.util.Log;

import java.io.IOException;
import java.nio.ByteBuffer;

/** A video-only, presentation-timestamped decoder owned by one Rust worker. */
public final class HardwareVideoDecoder implements AutoCloseable {
    private static final long TIMEOUT_NS = 5_000_000_000L;

    public final int width;
    public final int height;
    public final long originUs;
    public final long durationUs;
    public final String codecName;
    private final MediaExtractor extractor;
    private final MediaCodec codec;
    private final MediaFormat format;
    private final MediaCodec.BufferInfo output = new MediaCodec.BufferInfo();
    private boolean inputEnded;
    private boolean outputEnded;
    private Frame previous;
    private Frame next;
    private long lastTargetUs = Long.MIN_VALUE;

    public HardwareVideoDecoder(String path) throws IOException {
        if (Build.VERSION.SDK_INT < 29) {
            throw new IOException("Verified hardware decoding requires Android 10 (API 29)");
        }
        extractor = new MediaExtractor();
        MediaCodec candidate = null;
        try {
            extractor.setDataSource(path);
            MediaFormat selected = null;
            for (int i = 0; i < extractor.getTrackCount(); i++) {
                MediaFormat track = extractor.getTrackFormat(i);
                String mime = track.getString(MediaFormat.KEY_MIME);
                if ("video/avc".equals(mime) || "video/hevc".equals(mime)) {
                    extractor.selectTrack(i);
                    selected = track;
                    break;
                }
            }
            if (selected == null) throw new IOException("No H.264 or HEVC video track");
            format = selected;
            width = format.getInteger(MediaFormat.KEY_WIDTH);
            height = format.getInteger(MediaFormat.KEY_HEIGHT);
            durationUs = format.getLong(MediaFormat.KEY_DURATION);
            originUs = extractor.getSampleTime();
            if (width <= 0 || height <= 0 || width > 8192 || height > 8192 || originUs < 0 || durationUs <= 0) {
                throw new IOException("The video must have a supported extent and known timestamps");
            }
            int transfer = format.getInteger(MediaFormat.KEY_COLOR_TRANSFER, MediaFormat.COLOR_TRANSFER_SDR_VIDEO);
            if (transfer == MediaFormat.COLOR_TRANSFER_ST2084 || transfer == MediaFormat.COLOR_TRANSFER_HLG) {
                throw new IOException("The Android hardware preview currently accepts SDR video");
            }
            format.setInteger(MediaFormat.KEY_COLOR_FORMAT, MediaCodecInfo.CodecCapabilities.COLOR_FormatYUV420Flexible);
            String mime = format.getString(MediaFormat.KEY_MIME);
            String selectedName = null;
            for (MediaCodecInfo info : new MediaCodecList(MediaCodecList.REGULAR_CODECS).getCodecInfos()) {
                if (info.isEncoder() || !info.isHardwareAccelerated() || info.isSoftwareOnly()) continue;
                try {
                    if (!info.getCapabilitiesForType(mime).isFormatSupported(format)) continue;
                    candidate = MediaCodec.createByCodecName(info.getName());
                    candidate.configure(format, null, null, 0);
                    candidate.start();
                    selectedName = info.getName();
                    break;
                } catch (IllegalArgumentException | IllegalStateException | IOException unavailable) {
                    if (candidate != null) candidate.release();
                    candidate = null;
                }
            }
            if (candidate == null) throw new IOException("No hardware MediaCodec accepted this video");
            codec = candidate;
            codecName = selectedName;
            Log.i("OpenQuartzVideo", "Hardware decoder: " + codecName);
        } catch (RuntimeException | IOException failure) {
            try {
                if (candidate != null) candidate.release();
            } finally {
                extractor.release();
            }
            throw failure;
        }
    }

    public Frame frameAt(long relativeUs) throws IOException {
        long target = Math.addExact(originUs, Math.max(0, relativeUs));
        if (lastTargetUs != Long.MIN_VALUE && (target < lastTargetUs || target - lastTargetUs > 1_000_000)) {
            extractor.seekTo(target, MediaExtractor.SEEK_TO_PREVIOUS_SYNC);
            codec.flush();
            inputEnded = false;
            outputEnded = false;
            previous = null;
            next = null;
        } else if (lastTargetUs == Long.MIN_VALUE && target > originUs) {
            extractor.seekTo(target, MediaExtractor.SEEK_TO_PREVIOUS_SYNC);
        }
        lastTargetUs = target;
        long deadline = System.nanoTime() + TIMEOUT_NS;
        while (next == null || next.ptsUs <= target) {
            if (next != null) {
                previous = next;
                next = null;
            }
            if (outputEnded) break;
            if (System.nanoTime() >= deadline) throw new IOException("Hardware decoder timed out");
            feed();
            int index = codec.dequeueOutputBuffer(output, 5_000);
            if (index < 0) continue;
            try {
                outputEnded = (output.flags & MediaCodec.BUFFER_FLAG_END_OF_STREAM) != 0;
                if (output.size > 0 && (output.flags & MediaCodec.BUFFER_FLAG_CODEC_CONFIG) == 0) {
                    try (Image image = codec.getOutputImage(index)) {
                        if (image == null) throw new IOException("Hardware codec provided no video image");
                        next = convert(image, output.presentationTimeUs, codec.getOutputFormat(index));
                    }
                }
            } finally {
                codec.releaseOutputBuffer(index, false);
            }
        }
        Frame frame = previous != null ? previous : next;
        if (frame == null) throw new IOException("Hardware codec produced no presentation frame");
        return frame;
    }

    private void feed() throws IOException {
        if (inputEnded) return;
        int index = codec.dequeueInputBuffer(0);
        if (index < 0) return;
        ByteBuffer data = codec.getInputBuffer(index);
        if (data == null) throw new IOException("Hardware codec provided no input buffer");
        int size = extractor.readSampleData(data, 0);
        if (size < 0) {
            codec.queueInputBuffer(index, 0, 0, 0, MediaCodec.BUFFER_FLAG_END_OF_STREAM);
            inputEnded = true;
        } else {
            codec.queueInputBuffer(index, 0, size, extractor.getSampleTime(), 0);
            extractor.advance();
        }
    }

    private Frame convert(Image image, long ptsUs, MediaFormat outputFormat) throws IOException {
        if (image.getFormat() != ImageFormat.YUV_420_888) {
            throw new IOException("Unsupported hardware codec image format " + image.getFormat());
        }
        Rect crop = image.getCropRect();
        int w = crop.width(), h = crop.height();
        if (w != width || h != height) throw new IOException("Hardware decoder output extent changed");
        int standard = outputFormat.getInteger(MediaFormat.KEY_COLOR_STANDARD,
                format.getInteger(MediaFormat.KEY_COLOR_STANDARD, h >= 720 ? MediaFormat.COLOR_STANDARD_BT709 : MediaFormat.COLOR_STANDARD_BT601_PAL));
        boolean full = outputFormat.getInteger(MediaFormat.KEY_COLOR_RANGE,
                format.getInteger(MediaFormat.KEY_COLOR_RANGE, MediaFormat.COLOR_RANGE_LIMITED)) == MediaFormat.COLOR_RANGE_FULL;
        int rv, gu, gv, bu;
        switch (standard) {
            case MediaFormat.COLOR_STANDARD_BT709: rv = 403; gu = 48; gv = 120; bu = 475; break;
            case MediaFormat.COLOR_STANDARD_BT2020: rv = 377; gu = 42; gv = 146; bu = 482; break;
            default: rv = 359; gu = 88; gv = 183; bu = 454; break;
        }
        Image.Plane[] planes = image.getPlanes();
        Plane y = new Plane(planes[0]), u = new Plane(planes[1]), v = new Plane(planes[2]);
        byte[] rgba = new byte[Math.multiplyExact(Math.multiplyExact(w, h), 4)];
        for (int row = 0, offset = 0; row < h; row++) {
            int py = crop.top + row;
            for (int col = 0; col < w; col++) {
                int px = crop.left + col;
                int luma = y.at(px, py);
                int cb = u.at(px / 2, py / 2) - 128;
                int cr = v.at(px / 2, py / 2) - 128;
                if (!full) {
                    luma = (luma - 16) * 255 / 219;
                    cb = cb * 255 / 224;
                    cr = cr * 255 / 224;
                }
                rgba[offset++] = clamp(luma + ((rv * cr + 128) >> 8));
                rgba[offset++] = clamp(luma - ((gu * cb + gv * cr + 128) >> 8));
                rgba[offset++] = clamp(luma + ((bu * cb + 128) >> 8));
                rgba[offset++] = (byte) 255;
            }
        }
        return new Frame(ptsUs - originUs, rgba);
    }

    private static byte clamp(int component) {
        return (byte) Math.max(0, Math.min(255, component));
    }

    @Override
    public void close() {
        try {
            codec.release();
        } finally {
            extractor.release();
        }
    }

    private static final class Plane {
        final ByteBuffer bytes;
        final int start, stride, step;
        Plane(Image.Plane plane) {
            bytes = plane.getBuffer();
            start = bytes.position();
            stride = plane.getRowStride();
            step = plane.getPixelStride();
        }
        int at(int x, int y) {
            return bytes.get(start + y * stride + x * step) & 255;
        }
    }

    public static final class Frame {
        public final long ptsUs;
        public final byte[] rgba;
        Frame(long ptsUs, byte[] rgba) {
            this.ptsUs = ptsUs;
            this.rgba = rgba;
        }
    }
}
