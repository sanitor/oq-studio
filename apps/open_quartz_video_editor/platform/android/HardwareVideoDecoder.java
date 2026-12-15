package org.openquartz.studio;

import android.graphics.ImageFormat;
import android.graphics.Rect;
import android.hardware.HardwareBuffer;
import android.media.Image;
import android.media.ImageReader;
import android.media.MediaCodec;
import android.media.MediaCodecInfo;
import android.media.MediaCodecList;
import android.media.MediaExtractor;
import android.media.MediaFormat;
import android.os.Build;
import android.util.Log;
import android.view.Surface;

import java.io.IOException;
import java.nio.ByteBuffer;

/** A video-only, presentation-timestamped decoder owned by one Rust worker. */
public final class HardwareVideoDecoder implements AutoCloseable {
    private static final long TIMEOUT_NS = 5_000_000_000L;
    private static final int EXYNOS_SPLIT_10BIT = 0x125;

    public final int width;
    public final int height;
    public final long originUs;
    public final long durationUs;
    public final String codecName;
    public final int hdrTransfer;
    private final boolean emulatorAvcHdr;
    private final MediaExtractor extractor;
    private final MediaCodec codec;
    private final MediaFormat format;
    private final ImageReader surfaceReader;
    private final boolean gpuOutput;
    private final MediaCodec.BufferInfo output = new MediaCodec.BufferInfo();
    private boolean inputEnded;
    private boolean outputEnded;
    private long surfaceSequence;
    private Frame previous;
    private OutputBuffer next;
    private long lastTargetUs = Long.MIN_VALUE;

    public HardwareVideoDecoder(String path, int videoOrdinal) throws IOException {
        this(path, videoOrdinal, null);
    }

    private static MediaFormat findTrack(MediaExtractor extractor, int videoOrdinal) throws IOException {
        int ordinal = 0;
        for (int i = 0; i < extractor.getTrackCount(); i++) {
            MediaFormat track = extractor.getTrackFormat(i);
            String mime = track.getString(MediaFormat.KEY_MIME);
            if (videoOrdinal >= 0 && (mime == null || !mime.startsWith("video/") || ordinal++ != videoOrdinal)) continue;
            if ("video/avc".equals(mime) || "video/hevc".equals(mime)) {
                extractor.selectTrack(i);
                return track;
            }
            if (videoOrdinal >= 0) break;
        }
        throw new IOException("No H.264 or HEVC video track");
    }

    public static int[] videoSize(String path, int videoOrdinal) throws IOException {
        MediaExtractor extractor = new MediaExtractor();
        try {
            extractor.setDataSource(path);
            MediaFormat format = findTrack(extractor, videoOrdinal);
            return new int[] {format.getInteger(MediaFormat.KEY_WIDTH), format.getInteger(MediaFormat.KEY_HEIGHT)};
        } finally {
            extractor.release();
        }
    }

    public HardwareVideoDecoder(String path, int videoOrdinal, Surface gpuSurface) throws IOException {
        if (Build.VERSION.SDK_INT < 29) {
            throw new IOException("Verified hardware decoding requires Android 10 (API 29)");
        }
        this.gpuOutput = gpuSurface != null;
        extractor = new MediaExtractor();
        MediaCodec candidate = null;
        ImageReader reader = null;
        try {
            extractor.setDataSource(path);
            format = findTrack(extractor, videoOrdinal);
            width = format.getInteger(MediaFormat.KEY_WIDTH);
            height = format.getInteger(MediaFormat.KEY_HEIGHT);
            long reportedDurationUs = format.getLong(MediaFormat.KEY_DURATION);
            originUs = extractor.getSampleTime();
            if (width <= 0 || height <= 0 || width > 8192 || height > 8192 || originUs < 0 || reportedDurationUs <= 0) {
                throw new IOException("The video must have a supported extent and known timestamps");
            }
            durationUs = sourceDuration(reportedDurationUs);
            int transfer = format.getInteger(MediaFormat.KEY_COLOR_TRANSFER, MediaFormat.COLOR_TRANSFER_SDR_VIDEO);
            hdrTransfer = transfer == MediaFormat.COLOR_TRANSFER_ST2084 ? 1
                : transfer == MediaFormat.COLOR_TRANSFER_HLG ? 2 : 0;
            String mime = format.getString(MediaFormat.KEY_MIME);
            emulatorAvcHdr = StudioBuildOptions.EMULATOR_CODECS && hdrTransfer != 0
                && "video/avc".equals(mime);
            if (hdrTransfer != 0 && Build.VERSION.SDK_INT < 33) {
                throw new IOException("10-bit hardware preview requires Android 13");
            }
            if (!gpuOutput) {
                if (hdrTransfer == 0 || emulatorAvcHdr) {
                    format.setInteger(MediaFormat.KEY_COLOR_FORMAT, MediaCodecInfo.CodecCapabilities.COLOR_FormatYUV420Flexible);
                } else {
                    // A hardware component may expose P010 only through its image surface.
                    reader = ImageReader.newInstance(width, height, ImageFormat.YCBCR_P010, 2,
                        HardwareBuffer.USAGE_CPU_READ_OFTEN);
                }
            }
            String selectedName = null;
            for (MediaCodecInfo info : new MediaCodecList(MediaCodecList.REGULAR_CODECS).getCodecInfos()) {
                if (info.isEncoder()) continue;
                if (!StudioBuildOptions.EMULATOR_CODECS && (!info.isHardwareAccelerated() || info.isSoftwareOnly())) continue;
                try {
                    MediaCodecInfo.CodecCapabilities capabilities = info.getCapabilitiesForType(mime);
                    MediaFormat configuration = new MediaFormat(format);
                    if (!capabilities.isFormatSupported(configuration)) {
                        // Some camera proxies advertise an AVC level above what
                        // their picture size, rate and profile require. Keep those
                        // limits in the query and let the hardware validate the SPS.
                        if (!"video/avc".equals(mime) || !configuration.containsKey(MediaFormat.KEY_LEVEL)) continue;
                        configuration.removeKey(MediaFormat.KEY_LEVEL);
                        if (!capabilities.isFormatSupported(configuration)) continue;
                    }
                    if (reader != null && !gpuOutput) configuration.setInteger(MediaFormat.KEY_COLOR_FORMAT,
                        MediaCodecInfo.CodecCapabilities.COLOR_FormatYUVP010);
                    candidate = MediaCodec.createByCodecName(info.getName());
                    Surface output = gpuOutput ? gpuSurface : reader == null ? null : reader.getSurface();
                    candidate.configure(configuration, output, null, 0);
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
            surfaceReader = reader;
            Log.i("OpenQuartzVideo", "Decoder: " + codecName);
        } catch (RuntimeException | IOException failure) {
            try {
                if (candidate != null) candidate.release();
            } finally {
                extractor.release();
                if (reader != null) reader.close();
            }
            throw failure;
        }
    }

    private long sourceDuration(long reported) {
        if (originUs == 0) return reported;
        // MP4 edit lists can include a leading empty interval in the reported
        // track duration. Other extractors report the span from the first frame.
        extractor.seekTo(Math.addExact(reported, originUs), MediaExtractor.SEEK_TO_PREVIOUS_SYNC);
        long last = originUs;
        for (long pts = extractor.getSampleTime(); pts >= 0; pts = extractor.getSampleTime()) {
            last = Math.max(last, pts);
            if (!extractor.advance()) break;
        }
        extractor.seekTo(originUs, MediaExtractor.SEEK_TO_PREVIOUS_SYNC);
        return reported > last ? reported - originUs : reported;
    }

    public Frame frameAt(long relativeUs) throws IOException {
        relativeUs = Math.max(0, relativeUs);
        long target = Math.addExact(originUs, relativeUs);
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
        OutputBuffer selected = null;
        try {
            if (next == null) next = dequeuePicture();
            while (next != null && next.ptsUs - originUs <= relativeUs) {
                // Decode intervening reference pictures without copying their
                // pixels. Only the final frame selected by PTS reaches the importer.
                OutputBuffer superseded = selected;
                selected = next;
                next = null;
                if (superseded != null) codec.releaseOutputBuffer(superseded.index, false);
                next = dequeuePicture();
            }
            if (selected == null && previous == null) {
                selected = next;
                next = null;
            }
            if (selected != null) {
                OutputBuffer picture = selected;
                selected = null;
                previous = readPicture(picture, true);
            }
        } finally {
            if (selected != null) codec.releaseOutputBuffer(selected.index, false);
        }
        if (previous == null) throw new IOException("Hardware codec produced no presentation frame");
        return previous;
    }

    public Frame nextFrame(boolean pixels) throws IOException {
        if (next != null) {
            codec.releaseOutputBuffer(next.index, false);
            next = null;
        }
        OutputBuffer picture = dequeuePicture();
        return picture == null ? null : readPicture(picture, pixels);
    }

    private OutputBuffer dequeuePicture() throws IOException {
        long deadline = System.nanoTime() + TIMEOUT_NS;
        while (!outputEnded) {
            if (System.nanoTime() >= deadline) throw new IOException("Hardware decoder timed out");
            feed();
            int index = codec.dequeueOutputBuffer(output, 5_000);
            if (index < 0) continue;
            outputEnded = (output.flags & MediaCodec.BUFFER_FLAG_END_OF_STREAM) != 0;
            if (output.size > 0 && (output.flags & MediaCodec.BUFFER_FLAG_CODEC_CONFIG) == 0) {
                return new OutputBuffer(index, output.presentationTimeUs);
            }
            codec.releaseOutputBuffer(index, false);
        }
        return null;
    }

    private Frame readPicture(OutputBuffer picture, boolean pixels) throws IOException {
        boolean released = false;
        try {
            if (!pixels) return new Frame(picture.ptsUs - originUs, null);
            MediaFormat outputFormat = codec.getOutputFormat(picture.index);
            if (gpuOutput || surfaceReader != null) {
                codec.releaseOutputBuffer(picture.index, true);
                released = true;
            }
            if (gpuOutput) {
                int standard = outputFormat.getInteger(MediaFormat.KEY_COLOR_STANDARD,
                    format.getInteger(MediaFormat.KEY_COLOR_STANDARD, height >= 720
                        ? MediaFormat.COLOR_STANDARD_BT709 : MediaFormat.COLOR_STANDARD_BT601_PAL));
                boolean full = outputFormat.getInteger(MediaFormat.KEY_COLOR_RANGE,
                    format.getInteger(MediaFormat.KEY_COLOR_RANGE, MediaFormat.COLOR_RANGE_LIMITED))
                    == MediaFormat.COLOR_RANGE_FULL;
                return new Frame(picture.ptsUs - originUs, null, ++surfaceSequence, standard, full);
            }
            try (Image image = surfaceReader == null ? codec.getOutputImage(picture.index)
                    : surfaceImage(System.nanoTime() + TIMEOUT_NS)) {
                if (image == null) throw new IOException("Hardware codec provided no video image");
                return convert(image, picture.ptsUs, outputFormat);
            }
        } finally {
            if (!released) codec.releaseOutputBuffer(picture.index, false);
        }
    }

    private Image surfaceImage(long deadline) throws IOException {
        while (System.nanoTime() < deadline) {
            Image image = surfaceReader.acquireNextImage();
            if (image != null) return image;
            try {
                Thread.sleep(2);
            } catch (InterruptedException interrupted) {
                Thread.currentThread().interrupt();
                throw new IOException("Interrupted waiting for the 10-bit video surface", interrupted);
            }
        }
        throw new IOException("Hardware decoder did not provide a 10-bit surface image");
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
        int expected = hdrTransfer == 0 || emulatorAvcHdr ? ImageFormat.YUV_420_888 : ImageFormat.YCBCR_P010;
        if (image.getFormat() != expected) {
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
        boolean split10 = hdrTransfer != 0 && y.stride < 2 * crop.right
            && outputFormat.getInteger(MediaFormat.KEY_COLOR_FORMAT, 0) == EXYNOS_SPLIT_10BIT;
        if (hdrTransfer != 0 && !emulatorAvcHdr && y.stride < 2 * crop.right && !split10) {
            throw new IOException("Hardware decoder exposed an invalid 10-bit row stride");
        }
        byte[] rgba = new byte[Math.multiplyExact(Math.multiplyExact(w, h), 4)];
        for (int row = 0, offset = 0; row < h; row++) {
            int py = crop.top + row;
            for (int col = 0; col < w; col++) {
                int px = crop.left + col;
                if (hdrTransfer != 0) {
                    // Some Exynos gralloc versions expose only the high bytes
                    // of their split 10-bit NV12 buffer through the public Image
                    // planes. Decode the visible bytes at their actual stride.
                    int y10 = emulatorAvcHdr || split10 ? y.atByte(px, py) << 2 : y.at10(px, py);
                    int cb10 = emulatorAvcHdr ? u.atByte(px / 2, py / 2) << 2 :
                        split10 ? u.atByte(px & ~1, py / 2) << 2 : u.at10(px / 2, py / 2);
                    int cr10 = emulatorAvcHdr ? v.atByte(px / 2, py / 2) << 2 :
                        split10 ? u.atByte((px & ~1) + 1, py / 2) << 2 : v.at10(px / 2, py / 2);
                    int packed = y10 | (cb10 << 10) | (cr10 << 20) | (full ? (1 << 30) : 0);
                    rgba[offset++] = (byte) packed;
                    rgba[offset++] = (byte) (packed >>> 8);
                    rgba[offset++] = (byte) (packed >>> 16);
                    rgba[offset++] = (byte) (packed >>> 24);
                    continue;
                }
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

    private static final class OutputBuffer {
        final int index;
        final long ptsUs;

        OutputBuffer(int index, long ptsUs) {
            this.index = index;
            this.ptsUs = ptsUs;
        }
    }

    @Override
    public void close() {
        try {
            codec.release();
        } finally {
            extractor.release();
            if (surfaceReader != null) surfaceReader.close();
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
        int atByte(int x, int y) {
            return bytes.get(start + y * stride + x) & 255;
        }
        int at10(int x, int y) {
            int offset = start + y * stride + x * step;
            return ((bytes.get(offset) & 255) | ((bytes.get(offset + 1) & 255) << 8)) >>> 6;
        }
    }

    public static final class Frame {
        public final long ptsUs;
        public final byte[] rgba;
        public final long surfaceSequence;
        public final int standard;
        public final boolean full;
        Frame(long ptsUs, byte[] rgba) {
            this(ptsUs, rgba, 0, 0, false);
        }
        Frame(long ptsUs, byte[] rgba, long surfaceSequence, int standard, boolean full) {
            this.ptsUs = ptsUs;
            this.rgba = rgba;
            this.surfaceSequence = surfaceSequence;
            this.standard = standard;
            this.full = full;
        }
    }
}
