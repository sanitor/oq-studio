#import "media_asset.h"
#import <AudioToolbox/AudioToolbox.h>

typedef struct {
    bool video;
    int32_t stream;
    uint32_t rate;
    uint32_t channels;
    int64_t start_us;
    int64_t duration_us;
} OQAudioInfo;

@interface OQAudioDecoder : NSObject
@property(nonatomic, strong) AVAssetReader *reader;
@property(nonatomic, strong) AVAssetReaderTrackOutput *output;
@end

@implementation OQAudioDecoder
@end

static void AudioError(char *error, size_t size, NSString *message) {
    if (size) snprintf(error, size, "%s", message.UTF8String ?: "Cannot decode AAC audio");
}

static AVURLAsset *AudioAsset(const char *path) {
    return OQMediaAsset(path);
}

static bool SupportedAAC(AudioFormatID format) {
    return format == kAudioFormatMPEG4AAC || format == kAudioFormatMPEG4AAC_HE ||
        format == kAudioFormatMPEG4AAC_HE_V2 || format == kAudioFormatMPEG4AAC_LD ||
        format == kAudioFormatMPEG4AAC_ELD;
}

static int64_t AudioMicroseconds(CMTime time) {
    return CMTIME_IS_NUMERIC(time) ? CMTimeConvertScale(time, 1000000, kCMTimeRoundingMethod_RoundHalfAwayFromZero).value : -1;
}

void oq_ios_audio_probe(const char *path, OQAudioInfo *info) {
    @autoreleasepool {
        AVURLAsset *asset = AudioAsset(path);
        info->stream = -1;
        info->video = [asset tracksWithMediaType:AVMediaTypeVideo].count > 0;
        for (AVAssetTrack *track in [asset tracksWithMediaType:AVMediaTypeAudio]) {
            for (id description in track.formatDescriptions) {
                const AudioStreamBasicDescription *format =
                    CMAudioFormatDescriptionGetStreamBasicDescription((__bridge CMAudioFormatDescriptionRef)description);
                if (!format || !SupportedAAC(format->mFormatID) ||
                    format->mSampleRate < 8000 || format->mSampleRate > 192000 ||
                    (format->mChannelsPerFrame != 1 && format->mChannelsPerFrame != 2)) continue;
                info->stream = track.trackID;
                info->rate = (uint32_t)format->mSampleRate;
                info->channels = format->mChannelsPerFrame;
                info->start_us = MAX(0, AudioMicroseconds(track.timeRange.start));
                info->duration_us = AudioMicroseconds(track.timeRange.duration);
                return;
            }
        }
    }
}

void *oq_ios_audio_open(const char *path, int32_t stream, int64_t start_us, char *error, size_t size) {
    @autoreleasepool {
        AVURLAsset *asset = AudioAsset(path);
        AVAssetTrack *track = [asset trackWithTrackID:stream];
        if (![track.mediaType isEqualToString:AVMediaTypeAudio]) {
            AudioError(error, size, @"The selected AAC audio stream is unavailable");
            return NULL;
        }
        NSError *failure = nil;
        AVAssetReader *reader = [[AVAssetReader alloc] initWithAsset:asset error:&failure];
        AVAssetReaderTrackOutput *output = [AVAssetReaderTrackOutput assetReaderTrackOutputWithTrack:track
            outputSettings:@{AVFormatIDKey: @(kAudioFormatLinearPCM), AVLinearPCMBitDepthKey: @16,
                AVLinearPCMIsFloatKey: @NO, AVLinearPCMIsBigEndianKey: @NO, AVLinearPCMIsNonInterleaved: @NO}];
        output.alwaysCopiesSampleData = NO;
        if (!reader || ![reader canAddOutput:output]) {
            AudioError(error, size, failure.localizedDescription ?: @"Cannot open the AAC decoder");
            return NULL;
        }
        [reader addOutput:output];
        if (start_us >= 0) {
            CMTime start = CMTimeMaximum(track.timeRange.start, CMTimeMake(start_us, 1000000));
            CMTime end = CMTimeRangeGetEnd(track.timeRange);
            if (CMTimeCompare(start, end) < 0) {
                reader.timeRange = CMTimeRangeFromTimeToTime(start, end);
            }
        }
        if (![reader startReading]) {
            AudioError(error, size, reader.error.localizedDescription);
            return NULL;
        }
        OQAudioDecoder *decoder = [[OQAudioDecoder alloc] init];
        decoder.reader = reader;
        decoder.output = output;
        return (__bridge_retained void *)decoder;
    }
}

intptr_t oq_ios_audio_read(void *handle, uint8_t *bytes, size_t capacity, int64_t *pts_us,
                          char *error, size_t size) {
    @autoreleasepool {
        OQAudioDecoder *decoder = (__bridge OQAudioDecoder *)handle;
        CMSampleBufferRef sample = [decoder.output copyNextSampleBuffer];
        if (!sample) {
            if (decoder.reader.status == AVAssetReaderStatusCompleted) return 0;
            AudioError(error, size, decoder.reader.error.localizedDescription);
            return -1;
        }
        CMBlockBufferRef data = CMSampleBufferGetDataBuffer(sample);
        size_t length = data ? CMBlockBufferGetDataLength(data) : 0;
        *pts_us = AudioMicroseconds(CMSampleBufferGetPresentationTimeStamp(sample));
        OSStatus status = length > capacity || length == 0
            ? -1 : CMBlockBufferCopyDataBytes(data, 0, length, bytes);
        CFRelease(sample);
        if (status != noErr) {
            AudioError(error, size, @"Invalid AAC PCM output block");
            return -1;
        }
        return (intptr_t)length;
    }
}

void oq_ios_audio_close(void *handle) {
    @autoreleasepool {
        OQAudioDecoder *decoder = (__bridge_transfer OQAudioDecoder *)handle;
        if (decoder.reader.status == AVAssetReaderStatusReading) [decoder.reader cancelReading];
    }
}
