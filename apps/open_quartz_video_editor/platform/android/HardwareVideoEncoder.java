package org.openquartz.studio;

import android.media.Image;
import android.graphics.ImageFormat;
import android.media.MediaCodec;
import android.media.MediaCodecInfo;
import android.media.MediaCodecList;
import android.media.MediaFormat;
import android.media.MediaMuxer;
import android.os.Build;
import java.io.IOException;
import java.nio.ByteBuffer;
import java.nio.ByteOrder;

public final class HardwareVideoEncoder {
    private static final String MIME = MediaFormat.MIMETYPE_VIDEO_AVC;
    private static final int PLANAR = MediaCodecInfo.CodecCapabilities.COLOR_FormatYUV420Planar;
    private static final int SEMIPLANAR = MediaCodecInfo.CodecCapabilities.COLOR_FormatYUV420SemiPlanar;
    private static final int FLEXIBLE = MediaCodecInfo.CodecCapabilities.COLOR_FormatYUV420Flexible;
    private static final int P010 = MediaCodecInfo.CodecCapabilities.COLOR_FormatYUVP010;
    private final int width;
    private final int height;
    private final int pixels;
    private final boolean hdr;
    private final byte[] yuv;
    private final MediaCodec.BufferInfo info = new MediaCodec.BufferInfo();
    private MediaCodec codec;
    private MediaMuxer muxer;
    private StudioHevcEncoder softwareHevc;
    private int color;
    private int track = -1;

    public HardwareVideoEncoder(String path, int width, int height, int fps, int bitrate, int profile) throws IOException {
        this.width = width;
        this.height = height;
        pixels = Math.multiplyExact(width, height);
        hdr = profile != 0;
        yuv = new byte[Math.multiplyExact(pixels, hdr ? 3 : 1) + (hdr ? 0 : pixels / 2)];
        String mime = hdr ? MediaFormat.MIMETYPE_VIDEO_HEVC : MIME;
        Exception lastFailure = null;
        for (MediaCodecInfo candidate : new MediaCodecList(MediaCodecList.REGULAR_CODECS).getCodecInfos()) {
            if (hdr && Build.VERSION.SDK_INT < 33) break;
            if (!candidate.isEncoder() || (!StudioBuildOptions.EMULATOR_CODECS && !candidate.isHardwareAccelerated())) continue;
            MediaCodecInfo.CodecCapabilities caps;
            try { caps = candidate.getCapabilitiesForType(mime); }
            catch (IllegalArgumentException unsupported) { continue; }
            if (!caps.getVideoCapabilities().isSizeSupported(width, height)) continue;
            for (int format : hdr ? new int[]{P010} : new int[]{SEMIPLANAR, PLANAR, FLEXIBLE}) {
                if (!supports(caps.colorFormats, format)) continue;
                try {
                    codec = MediaCodec.createByCodecName(candidate.getName());
                    MediaFormat config = MediaFormat.createVideoFormat(mime, width, height);
                    config.setInteger(MediaFormat.KEY_COLOR_FORMAT, format);
                    config.setInteger(MediaFormat.KEY_BIT_RATE, bitrate);
                    config.setInteger(MediaFormat.KEY_FRAME_RATE, fps);
                    config.setInteger(MediaFormat.KEY_I_FRAME_INTERVAL, 1);
                    config.setInteger(MediaFormat.KEY_MAX_B_FRAMES, 0);
                    config.setInteger(MediaFormat.KEY_COLOR_STANDARD,
                        hdr ? MediaFormat.COLOR_STANDARD_BT2020 : MediaFormat.COLOR_STANDARD_BT709);
                    config.setInteger(MediaFormat.KEY_COLOR_RANGE, MediaFormat.COLOR_RANGE_LIMITED);
                    config.setInteger(MediaFormat.KEY_COLOR_TRANSFER, profile == 1 ? MediaFormat.COLOR_TRANSFER_ST2084
                        : profile == 2 ? MediaFormat.COLOR_TRANSFER_HLG : MediaFormat.COLOR_TRANSFER_SDR_VIDEO);
                    if (hdr) {
                        config.setInteger(MediaFormat.KEY_PROFILE, MediaCodecInfo.CodecProfileLevel.HEVCProfileMain10);
                        if (profile == 1) config.setByteBuffer(MediaFormat.KEY_HDR_STATIC_INFO, masteringDisplay());
                    }
                    codec.configure(config, null, null, MediaCodec.CONFIGURE_FLAG_ENCODE);
                    codec.start();
                    color = format;
                    break;
                } catch (Exception failure) {
                    lastFailure = failure;
                    if (codec != null) codec.release();
                    codec = null;
                }
            }
            if (codec != null) break;
        }
        if (codec == null && hdr) {
            try {
                softwareHevc = new StudioHevcEncoder(path, width, height, fps, bitrate, profile);
                return;
            } catch (LinkageError unavailable) {
                throw new IOException("The Main10 encoder runtime is unavailable", unavailable);
            }
        }
        if (codec == null) throw new IOException("No hardware AVC encoder accepted this sequence", lastFailure);
        try {
            muxer = new MediaMuxer(path, MediaMuxer.OutputFormat.MUXER_OUTPUT_MPEG_4);
        } catch (Exception failure) {
            close();
            throw failure;
        }
    }

    static ByteBuffer masteringDisplay() {
        ByteBuffer metadata = ByteBuffer.allocate(25).order(ByteOrder.LITTLE_ENDIAN);
        metadata.put((byte) 0);
        for (int value : new int[]{35400, 14600, 8500, 39850, 6550, 2300, 15635, 16450, 1000, 50, 0, 0}) {
            metadata.putShort((short) value);
        }
        metadata.flip();
        return metadata;
    }

    private static boolean supports(int[] formats, int value) {
        for (int format : formats) if (format == value) return true;
        return false;
    }

    private boolean drain(long timeoutUs) {
        while (true) {
            int index = codec.dequeueOutputBuffer(info, timeoutUs);
            if (index == MediaCodec.INFO_TRY_AGAIN_LATER) return false;
            if (index == MediaCodec.INFO_OUTPUT_FORMAT_CHANGED) {
                track = muxer.addTrack(codec.getOutputFormat());
                muxer.start();
                continue;
            }
            if (index < 0) continue;
            try {
                if (info.size > 0 && (info.flags & MediaCodec.BUFFER_FLAG_CODEC_CONFIG) == 0) {
                    ByteBuffer buffer = codec.getOutputBuffer(index);
                    buffer.position(info.offset);
                    buffer.limit(info.offset + info.size);
                    muxer.writeSampleData(track, buffer, info);
                }
                if ((info.flags & MediaCodec.BUFFER_FLAG_END_OF_STREAM) != 0) return true;
            } finally {
                codec.releaseOutputBuffer(index, false);
            }
            timeoutUs = 0;
        }
    }

    private int acquireInput() throws IOException {
        for (int attempt = 0; attempt < 250; attempt++) {
            drain(0);
            int index = codec.dequeueInputBuffer(20_000);
            if (index >= 0) return index;
        }
        throw new IOException("Timed out waiting for a hardware AVC input buffer");
    }

    public void frame(ByteBuffer rgba, long ptsUs) throws IOException {
        if (softwareHevc != null) {
            softwareHevc.frame(rgba, ptsUs);
            return;
        }
        int index = acquireInput();
        if (hdr) {
            convertP010(rgba);
            try (Image image = codec.getInputImage(index)) {
                if (image != null) {
                    if (image.getFormat() != ImageFormat.YCBCR_P010) {
                        throw new IOException("HEVC Main10 encoder did not provide a 10-bit input image");
                    }
                    Image.Plane[] planes = image.getPlanes();
                    writePlane10(planes[0], 0, width, height, 2);
                    writePlane10(planes[1], pixels * 2, width / 2, height / 2, 4);
                    writePlane10(planes[2], pixels * 2 + 2, width / 2, height / 2, 4);
                } else {
                    ByteBuffer input = codec.getInputBuffer(index);
                    input.clear();
                    input.put(yuv);
                }
            }
        } else if (color == FLEXIBLE) {
            convert(rgba);
            try (Image image = codec.getInputImage(index)) {
                if (image == null) throw new IOException("AVC encoder did not supply a flexible YUV image");
                Image.Plane[] planes = image.getPlanes();
                writePlane(planes[0], 0, width, height);
                writePlane(planes[1], pixels, width / 2, height / 2);
                writePlane(planes[2], pixels + pixels / 4, width / 2, height / 2);
            }
        } else {
            convert(rgba);
            ByteBuffer input = codec.getInputBuffer(index);
            input.clear();
            input.put(yuv);
        }
        codec.queueInputBuffer(index, 0, yuv.length, ptsUs, 0);
        drain(0);
    }

    private void writePlane10(Image.Plane plane, int start, int columns, int rows, int step) {
        ByteBuffer out = plane.getBuffer().order(ByteOrder.LITTLE_ENDIAN);
        int offset = out.position();
        int rowStride = plane.getRowStride();
        int pixelStride = plane.getPixelStride();
        for (int row = 0; row < rows; row++) {
            for (int col = 0; col < columns; col++) {
                int source = start + row * columns * step + col * step;
                int value = (yuv[source] & 255) | ((yuv[source + 1] & 255) << 8);
                out.putShort(offset + row * rowStride + col * pixelStride, (short) value);
            }
        }
    }

    private void convertP010(ByteBuffer rgba) {
        rgba.order(ByteOrder.LITTLE_ENDIAN);
        ByteBuffer output = ByteBuffer.wrap(yuv).order(ByteOrder.LITTLE_ENDIAN);
        for (int y = 0; y < height; y += 2) {
            for (int x = 0; x < width; x += 2) {
                int cb = 0, cr = 0;
                for (int row = 0; row < 2; row++) {
                    for (int col = 0; col < 2; col++) {
                        int pixel = (y + row) * width + x + col;
                        int word = rgba.getInt(pixel * 4);
                        output.putShort(pixel * 2, (short) ((word & 1023) << 6));
                        cb += (word >>> 10) & 1023;
                        cr += (word >>> 20) & 1023;
                    }
                }
                int chroma = pixels * 2 + (y / 2 * width + x) * 2;
                output.putShort(chroma, (short) (((cb + 2) / 4) << 6));
                output.putShort(chroma + 2, (short) (((cr + 2) / 4) << 6));
            }
        }
    }

    private void writePlane(Image.Plane plane, int start, int columns, int rows) {
        ByteBuffer out = plane.getBuffer();
        int offset = out.position();
        int rowStride = plane.getRowStride();
        int pixelStride = plane.getPixelStride();
        for (int row = 0; row < rows; row++) {
            for (int col = 0; col < columns; col++) {
                out.put(offset + row * rowStride + col * pixelStride, yuv[start + row * columns + col]);
            }
        }
    }

    private void convert(ByteBuffer rgba) {
        for (int y = 0; y < height; y += 2) {
            for (int x = 0; x < width; x += 2) {
                int red = 0, green = 0, blue = 0;
                for (int row = 0; row < 2; row++) {
                    for (int col = 0; col < 2; col++) {
                        int pixel = (y + row) * width + x + col;
                        int r = rgba.get(pixel * 4) & 255;
                        int g = rgba.get(pixel * 4 + 1) & 255;
                        int b = rgba.get(pixel * 4 + 2) & 255;
                        yuv[pixel] = (byte) (16 + ((47 * r + 157 * g + 16 * b + 128) >> 8));
                        red += r; green += g; blue += b;
                    }
                }
                byte u = (byte) (128 + ((-26 * red - 87 * green + 112 * blue + 512) >> 10));
                byte v = (byte) (128 + ((112 * red - 102 * green - 10 * blue + 512) >> 10));
                int chroma = y / 2 * (width / 2) + x / 2;
                if (color == SEMIPLANAR) {
                    yuv[pixels + chroma * 2] = u;
                    yuv[pixels + chroma * 2 + 1] = v;
                } else {
                    yuv[pixels + chroma] = u;
                    yuv[pixels + pixels / 4 + chroma] = v;
                }
            }
        }
    }

    public void finish(long endUs) throws IOException {
        if (softwareHevc != null) {
            softwareHevc.finish(endUs);
            return;
        }
        codec.queueInputBuffer(acquireInput(), 0, 0, endUs, MediaCodec.BUFFER_FLAG_END_OF_STREAM);
        for (int attempt = 0; attempt < 250; attempt++) {
            if (drain(20_000)) {
                info.set(0, 0, endUs, MediaCodec.BUFFER_FLAG_END_OF_STREAM);
                muxer.writeSampleData(track, ByteBuffer.allocate(0), info);
                muxer.stop();
                return;
            }
        }
        throw new IOException("Timed out finalizing hardware MP4");
    }

    public void close() {
        if (softwareHevc != null) {
            softwareHevc.close();
            return;
        }
        try {
            if (codec != null) codec.release();
        } finally {
            if (muxer != null) muxer.release();
        }
    }
}
