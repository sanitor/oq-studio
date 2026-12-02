package org.openquartz.studio;

import android.media.AudioAttributes;
import android.media.AudioFormat;
import android.media.AudioTrack;
import java.io.IOException;
import java.nio.ByteBuffer;

public final class StudioAudioOutput {
    private final AudioTrack track;

    public StudioAudioOutput() throws IOException {
        int rate = 48000;
        int channels = AudioFormat.CHANNEL_OUT_STEREO;
        int encoding = AudioFormat.ENCODING_PCM_16BIT;
        int minimum = AudioTrack.getMinBufferSize(rate, channels, encoding);
        if (minimum <= 0) throw new IOException("No Android stereo output at 48 kHz");
        track = new AudioTrack.Builder()
            .setAudioAttributes(new AudioAttributes.Builder()
                .setUsage(AudioAttributes.USAGE_MEDIA).setContentType(AudioAttributes.CONTENT_TYPE_MOVIE).build())
            .setAudioFormat(new AudioFormat.Builder().setSampleRate(rate)
                .setChannelMask(channels).setEncoding(encoding).build())
            .setBufferSizeInBytes(Math.max(minimum, 16384))
            .setTransferMode(AudioTrack.MODE_STREAM)
            .build();
        if (track.getState() != AudioTrack.STATE_INITIALIZED) {
            track.release();
            throw new IOException("Cannot initialize Android audio output");
        }
    }

    public void start() { track.play(); }

    public int write(ByteBuffer pcm, int bytes) throws IOException {
        int written = track.write(pcm, bytes, AudioTrack.WRITE_NON_BLOCKING);
        if (written < 0) throw new IOException("Android audio write failed: " + written);
        return written / 4;
    }

    public long played() { return Integer.toUnsignedLong(track.getPlaybackHeadPosition()); }

    public void close() {
        try {
            track.pause();
            track.flush();
        } finally {
            track.release();
        }
    }
}
