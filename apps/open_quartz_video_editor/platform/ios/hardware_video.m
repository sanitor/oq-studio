#import <AVFoundation/AVFoundation.h>
#import <TargetConditionals.h>
#import <VideoToolbox/VideoToolbox.h>
#include <stdint.h>

#if TARGET_OS_IOS
#import <UIKit/UIKit.h>

void oq_ios_ui_automation_keep_awake(bool keep_awake) {
    UIApplication.sharedApplication.idleTimerDisabled = keep_awake;
}
#endif

typedef struct {
    uint32_t width, height;
    int64_t duration_ns;
} VideoInfo;

static int64_t TimeToNanoseconds(CMTime time) {
    return CMTimeConvertScale(time, 1000000000, kCMTimeRoundingMethod_RoundTowardZero).value;
}

static void Error(char *buffer, size_t length, NSString *message) {
    if (length) snprintf(buffer, length, "%s", message.UTF8String ?: "VideoToolbox failed");
}

typedef struct {
    CVPixelBufferRef pixel;
    OSStatus status;
} DecodeOutput;

static void Decoded(void *context, void *frameContext, OSStatus status, VTDecodeInfoFlags flags,
                    CVImageBufferRef image, CMTime pts, CMTime duration) {
    (void)context; (void)flags; (void)pts; (void)duration;
    if (!frameContext) return;
    DecodeOutput *output = frameContext;
    output->status = status;
    if (status == noErr && image) output->pixel = CVPixelBufferRetain(image);
}

@interface OQHardwareVideo : NSObject {
@public
    AVAssetTrack *track;
    AVSampleBufferGenerator *generator;
    AVSampleCursor *last;
    CMTime origin;
    VTDecompressionSessionRef session;
    CMFormatDescriptionRef activeFormat;
    CVPixelBufferRef cached;
    VideoInfo info;
}
- (void)reset;
- (BOOL)configure:(CMFormatDescriptionRef)format error:(char *)buffer size:(size_t)length;
@end

@implementation OQHardwareVideo
- (void)reset {
    if (session) {
        VTDecompressionSessionInvalidate(session);
        CFRelease(session);
        session = NULL;
    }
    if (activeFormat) { CFRelease(activeFormat); activeFormat = NULL; }
    if (cached) { CVPixelBufferRelease(cached); cached = NULL; }
    last = nil;
}
- (void)dealloc { [self reset]; }
- (BOOL)configure:(CMFormatDescriptionRef)format error:(char *)buffer size:(size_t)length {
    if (session && CFEqual(activeFormat, format)) return YES;
    [self reset];
    OSType codec = CMFormatDescriptionGetMediaSubType(format);
    if ((codec != kCMVideoCodecType_H264 && codec != kCMVideoCodecType_HEVC) ||
        !VTIsHardwareDecodeSupported(codec)) {
        Error(buffer, length, @"No hardware VideoToolbox decoder supports this video");
        return NO;
    }
    CFTypeRef transfer = CMFormatDescriptionGetExtension(format, kCMFormatDescriptionExtension_TransferFunction);
    if (transfer && (CFEqual(transfer, kCVImageBufferTransferFunction_SMPTE_ST_2084_PQ) ||
                     CFEqual(transfer, kCVImageBufferTransferFunction_ITU_R_2100_HLG))) {
        Error(buffer, length, @"The iOS hardware preview currently accepts SDR video");
        return NO;
    }
    NSDictionary *specification = @{(__bridge NSString *)kVTVideoDecoderSpecification_RequireHardwareAcceleratedVideoDecoder: @YES};
    NSDictionary *attributes = @{(__bridge NSString *)kCVPixelBufferPixelFormatTypeKey: @(kCVPixelFormatType_32BGRA)};
    VTDecompressionOutputCallbackRecord callback = { .decompressionOutputCallback = Decoded };
    OSStatus status = VTDecompressionSessionCreate(kCFAllocatorDefault, format,
        (__bridge CFDictionaryRef)specification, (__bridge CFDictionaryRef)attributes, &callback, &session);
    if (status != noErr || !session) {
        Error(buffer, length, [NSString stringWithFormat:@"Cannot start hardware VideoToolbox (%d)", (int)status]);
        return NO;
    }
    CFTypeRef usingHardware = NULL;
    status = VTSessionCopyProperty(session, kVTDecompressionPropertyKey_UsingHardwareAcceleratedVideoDecoder,
        kCFAllocatorDefault, &usingHardware);
    BOOL verified = status == noErr && usingHardware && CFEqual(usingHardware, kCFBooleanTrue);
    if (usingHardware) CFRelease(usingHardware);
    if (!verified) {
        [self reset];
        Error(buffer, length, @"VideoToolbox did not confirm hardware decoding");
        return NO;
    }
    activeFormat = CFRetain(format);
    return YES;
}
@end

void *oq_ios_video_open(const char *path, VideoInfo *info, char *buffer, size_t length) {
    @autoreleasepool {
        if (@available(iOS 17.0, *)) {
            AVURLAsset *asset = [AVURLAsset URLAssetWithURL:[NSURL fileURLWithFileSystemRepresentation:path
                isDirectory:NO relativeToURL:nil] options:@{AVURLAssetPreferPreciseDurationAndTimingKey: @YES}];
            OQHardwareVideo *video = [OQHardwareVideo new];
            video->track = [asset tracksWithMediaType:AVMediaTypeVideo].firstObject;
            AVSampleCursor *first = [video->track makeSampleCursorAtFirstSampleInDecodeOrder];
            if (!first) {
                Error(buffer, length, @"No seekable video track");
                return NULL;
            }
            CMFormatDescriptionRef format = [first copyCurrentSampleFormatDescription];
            if (!format) {
                Error(buffer, length, @"No video format description");
                return NULL;
            }
            CMVideoDimensions dimensions = CMVideoFormatDescriptionGetDimensions(format);
            CMTimeRange range = video->track.timeRange;
            AVSampleCursor *earliest = [video->track makeSampleCursorWithPresentationTimeStamp:range.start];
            if (dimensions.width <= 0 || dimensions.height <= 0 || dimensions.width > 8192 ||
                dimensions.height > 8192 || !earliest || !CMTIME_IS_NUMERIC(earliest.presentationTimeStamp) ||
                !CMTIME_IS_NUMERIC(range.duration) || TimeToNanoseconds(range.duration) <= 0) {
                CFRelease(format);
                Error(buffer, length, @"The video must have a supported extent and known timestamps");
                return NULL;
            }
            BOOL configured = [video configure:format error:buffer size:length];
            CFRelease(format);
            if (!configured) return NULL;
            video->origin = earliest.presentationTimeStamp;
            video->generator = [[AVSampleBufferGenerator alloc] initWithAsset:asset timebase:NULL];
            video->info = (VideoInfo){ dimensions.width, dimensions.height, TimeToNanoseconds(range.duration) };
            *info = video->info;
            return (__bridge_retained void *)video;
        }
        Error(buffer, length, @"Verified hardware decoding requires iOS 17");
        return NULL;
    }
}

bool oq_ios_video_frame(void *handle, int64_t target_ns, uint8_t *rgba, size_t capacity,
                        int64_t *pts_ns, char *buffer, size_t length) {
    @autoreleasepool {
        if (@available(iOS 17.0, *)) {
            OQHardwareVideo *video = (__bridge OQHardwareVideo *)handle;
            CMTime targetTime = CMTimeAdd(video->origin, CMTimeMake(target_ns, 1000000000));
            AVSampleCursor *target = [video->track makeSampleCursorWithPresentationTimeStamp:targetTime];
            if (!target) { Error(buffer, length, @"Video frame is not seekable"); return false; }
            // The editor rounds rational times down to nanoseconds. A sample in
            // that same nanosecond is the requested frame, even if the container
            // represents it with a fractional nanosecond.
            AVSampleCursor *following = [target copy];
            if ([following stepInPresentationOrderByCount:1] != 0 &&
                TimeToNanoseconds(CMTimeSubtract(following.presentationTimeStamp, video->origin)) <= target_ns) {
                target = following;
            }
            if (!video->last || !video->cached ||
                [target comparePositionInDecodeOrderWithPositionOfCursor:video->last] != NSOrderedSame) {
                AVSampleCursor *cursor;
                if (video->last && [target comparePositionInDecodeOrderWithPositionOfCursor:video->last] == NSOrderedDescending &&
                    target_ns - TimeToNanoseconds(CMTimeSubtract(video->last.presentationTimeStamp, video->origin)) < 1000000000) {
                    cursor = [video->last copy];
                    [cursor stepInDecodeOrderByCount:1];
                } else {
                    [video reset];
                    cursor = [target copy];
                    while (!cursor.currentSampleSyncInfo.sampleIsFullSync &&
                           [cursor stepInDecodeOrderByCount:-1] != 0) {}
                    if (!cursor.currentSampleSyncInfo.sampleIsFullSync) {
                        Error(buffer, length, @"Could not locate a video sync sample");
                        return false;
                    }
                }
                for (;;) {
                    BOOL wanted = [cursor comparePositionInDecodeOrderWithPositionOfCursor:target] == NSOrderedSame;
                    CMFormatDescriptionRef format = [cursor copyCurrentSampleFormatDescription];
                    if (!format) {
                        [video reset];
                        Error(buffer, length, @"Missing video sample format");
                        return false;
                    }
                    BOOL configured = [video configure:format error:buffer size:length];
                    CFRelease(format);
                    if (!configured) return false;
                    AVSampleBufferRequest *request = [[AVSampleBufferRequest alloc] initWithStartCursor:cursor];
                    request.maxSampleCount = 1;
                    NSError *error = nil;
                    CMSampleBufferRef sample = [video->generator createSampleBufferForRequest:request error:&error];
                    if (!sample) {
                        [video reset];
                        Error(buffer, length, error.localizedDescription);
                        return false;
                    }
                    DecodeOutput result = {0};
                    OSStatus status = VTDecompressionSessionDecodeFrame(video->session, sample,
                        wanted ? 0 : kVTDecodeFrame_DoNotOutputFrame, wanted ? &result : NULL, NULL);
                    CFRelease(sample);
                    if (wanted) {
                        OSStatus waitStatus = VTDecompressionSessionWaitForAsynchronousFrames(video->session);
                        if (status == noErr) status = waitStatus;
                    }
                    if (status != noErr || (wanted && (result.status != noErr || !result.pixel))) {
                        if (result.pixel) CVPixelBufferRelease(result.pixel);
                        [video reset];
                        Error(buffer, length, [NSString stringWithFormat:@"Hardware VideoToolbox frame failed (%d, %d)", (int)status, (int)result.status]);
                        return false;
                    }
                    if (wanted) {
                        if (video->cached) CVPixelBufferRelease(video->cached);
                        video->cached = result.pixel;
                        video->last = target;
                        break;
                    }
                    if ([cursor stepInDecodeOrderByCount:1] == 0) {
                        [video reset];
                        Error(buffer, length, @"Reached end of stream while seeking video");
                        return false;
                    }
                }
            }
            CVPixelBufferRef pixel = video->cached;
            size_t width = CVPixelBufferGetWidth(pixel), height = CVPixelBufferGetHeight(pixel);
            if (width != video->info.width || height != video->info.height ||
                CVPixelBufferGetPixelFormatType(pixel) != kCVPixelFormatType_32BGRA ||
                capacity < width * height * 4 || CVPixelBufferLockBaseAddress(pixel, kCVPixelBufferLock_ReadOnly) != kCVReturnSuccess) {
                Error(buffer, length, @"Unexpected hardware video output format");
                return false;
            }
            const uint8_t *base = CVPixelBufferGetBaseAddress(pixel);
            size_t stride = CVPixelBufferGetBytesPerRow(pixel);
            if (!base || stride < width * 4) {
                CVPixelBufferUnlockBaseAddress(pixel, kCVPixelBufferLock_ReadOnly);
                Error(buffer, length, @"Invalid hardware video buffer");
                return false;
            }
            for (size_t y = 0; y < height; y++) {
                const uint8_t *row = base + y * stride;
                for (size_t x = 0; x < width; x++, rgba += 4, row += 4) {
                    rgba[0] = row[2]; rgba[1] = row[1]; rgba[2] = row[0]; rgba[3] = 255;
                }
            }
            CVPixelBufferUnlockBaseAddress(pixel, kCVPixelBufferLock_ReadOnly);
            *pts_ns = TimeToNanoseconds(CMTimeSubtract(target.presentationTimeStamp, video->origin));
            return true;
        }
        Error(buffer, length, @"Verified hardware decoding requires iOS 17");
        return false;
    }
}

void oq_ios_video_close(void *handle) {
    @autoreleasepool { CFBridgingRelease(handle); }
}
