#import "media_asset.h"
#import <TargetConditionals.h>
#import <VideoToolbox/VideoToolbox.h>
#include <stdint.h>
#include <stdlib.h>
#include <string.h>

bool oq_ios_simulator_video_decode_enabled(void) {
#if TARGET_OS_SIMULATOR && defined(OQ_UI_AUTOMATION)
    const char *value = getenv("OPEN_QUARTZ_SIMULATOR_VIDEO_DECODE");
    return value && strcmp(value, "1") == 0;
#else
    return false;
#endif
}

#if TARGET_OS_IOS
#import <UIKit/UIKit.h>

void oq_ios_ui_automation_keep_awake(bool keep_awake) {
    UIApplication.sharedApplication.idleTimerDisabled = keep_awake;
}
#endif

typedef struct {
    uint32_t width, height;
    int64_t duration_ns;
    int32_t hdr_transfer;
} VideoInfo;

static int32_t HdrTransfer(CMFormatDescriptionRef format) {
    CFTypeRef transfer = CMFormatDescriptionGetExtension(format, kCMFormatDescriptionExtension_TransferFunction);
    if (transfer && CFEqual(transfer, kCVImageBufferTransferFunction_SMPTE_ST_2084_PQ)) return 1;
    if (transfer && CFEqual(transfer, kCVImageBufferTransferFunction_ITU_R_2100_HLG)) return 2;
    return 0;
}

typedef struct {
    int32_t matrix, transfer, primaries;
} VideoColor;

static bool UsesHighBitDepth(CMFormatDescriptionRef format) {
    NSDictionary *extensions = (__bridge NSDictionary *)CMFormatDescriptionGetExtensions(format);
    NSNumber *depth = extensions[(__bridge NSString *)kCMFormatDescriptionExtension_BitsPerComponent];
    NSDictionary *atoms = extensions[(__bridge NSString *)kCMFormatDescriptionExtension_SampleDescriptionExtensionAtoms];
    NSData *hevc = atoms[@"hvcC"];
    // HEVCDecoderConfigurationRecord carries luma depth even on SDR Main 10.
    return depth.intValue > 8 || HdrTransfer(format) != 0 ||
        (hevc.length >= 18 && (((const uint8_t *)hevc.bytes)[17] & 7) != 0);
}

static CFStringRef BufferColor(CVPixelBufferRef pixel, CFStringRef key,
                               CMFormatDescriptionRef format, CFStringRef extension) {
    CFTypeRef value = CMFormatDescriptionGetExtension(format, extension);
    if (!value) value = CVBufferGetAttachment(pixel, key, NULL);
    return value && CFGetTypeID(value) == CFStringGetTypeID() ? (CFStringRef)value : NULL;
}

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
    AVSampleCursor *decodedThrough;
    int64_t cachedPTS;
    NSMutableDictionary<NSNumber *, id> *upcoming;
    AVSampleCursor *iterator;
    CMTime origin;
    VTDecompressionSessionRef session;
    CMFormatDescriptionRef activeFormat;
    CVPixelBufferRef cached;
    VideoInfo info;
    bool nativeSurface;
#ifdef OQ_UI_AUTOMATION
    uint64_t decodedSamples;
#endif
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
    decodedThrough = nil;
    [upcoming removeAllObjects];
}
- (void)dealloc { [self reset]; }
- (BOOL)configure:(CMFormatDescriptionRef)format error:(char *)buffer size:(size_t)length {
    if (session && CFEqual(activeFormat, format)) return YES;
    [self reset];
    OSType codec = CMFormatDescriptionGetMediaSubType(format);
    BOOL requireHardware = !oq_ios_simulator_video_decode_enabled();
    if ((codec != kCMVideoCodecType_H264 && codec != kCMVideoCodecType_HEVC) ||
        (requireHardware && !VTIsHardwareDecodeSupported(codec))) {
        Error(buffer, length, @"No hardware VideoToolbox decoder supports this video");
        return NO;
    }
    int32_t hdr = HdrTransfer(format);
    if (info.width && hdr != info.hdr_transfer) {
        Error(buffer, length, @"Video transfer function changed during decoding");
        return NO;
    }
    CFTypeRef fullRange = CMFormatDescriptionGetExtension(format, kCMFormatDescriptionExtension_FullRangeVideo);
    OSType target = !hdr ? kCVPixelFormatType_32BGRA :
        fullRange && CFEqual(fullRange, kCFBooleanTrue)
            ? kCVPixelFormatType_420YpCbCr10BiPlanarFullRange
            : kCVPixelFormatType_420YpCbCr10BiPlanarVideoRange;
    NSDictionary *specification = requireHardware
        ? @{(__bridge NSString *)kVTVideoDecoderSpecification_RequireHardwareAcceleratedVideoDecoder: @YES}
        : nil;
    const bool full = fullRange && CFEqual(fullRange, kCFBooleanTrue);
    NSDictionary *attributes;
    if (nativeSurface) {
        target = UsesHighBitDepth(format)
            ? (full ? kCVPixelFormatType_420YpCbCr10BiPlanarFullRange : kCVPixelFormatType_420YpCbCr10BiPlanarVideoRange)
            : (full ? kCVPixelFormatType_420YpCbCr8BiPlanarFullRange : kCVPixelFormatType_420YpCbCr8BiPlanarVideoRange);
        attributes = @{
            (__bridge NSString *)kCVPixelBufferPixelFormatTypeKey: @(target),
            (__bridge NSString *)kCVPixelBufferMetalCompatibilityKey: @YES,
            (__bridge NSString *)kCVPixelBufferIOSurfacePropertiesKey: @{}
        };
    } else {
        attributes = @{(__bridge NSString *)kCVPixelBufferPixelFormatTypeKey: @(target)};
    }
    VTDecompressionOutputCallbackRecord callback = { .decompressionOutputCallback = Decoded };
    OSStatus status = VTDecompressionSessionCreate(kCFAllocatorDefault, format,
        (__bridge CFDictionaryRef)specification, (__bridge CFDictionaryRef)attributes, &callback, &session);
    if (status != noErr || !session) {
        Error(buffer, length, [NSString stringWithFormat:@"Cannot start %@VideoToolbox (%d)",
            requireHardware ? @"hardware " : @"simulator ", (int)status]);
        return NO;
    }
    if (requireHardware) {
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
    }
    activeFormat = CFRetain(format);
    return YES;
}
@end

void *oq_ios_video_open(const char *path, uint32_t track_id, bool nativeSurface, VideoInfo *info, char *buffer, size_t length) {
    @autoreleasepool {
        if (@available(iOS 17.0, *)) {
            AVURLAsset *asset = OQMediaAsset(path);
            OQHardwareVideo *video = [OQHardwareVideo new];
            video->nativeSurface = nativeSurface;
            if (nativeSurface) video->upcoming = [NSMutableDictionary new];
            NSArray<AVAssetTrack *> *tracks = [asset tracksWithMediaType:AVMediaTypeVideo];
            if (track_id == 0) {
                video->track = tracks.firstObject;
            } else {
                for (AVAssetTrack *track in tracks) {
                    if ((uint32_t)track.trackID == track_id) {
                        video->track = track;
                        break;
                    }
                }
            }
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
            video->info = (VideoInfo){ dimensions.width, dimensions.height, TimeToNanoseconds(range.duration), HdrTransfer(format) };
            BOOL configured = [video configure:format error:buffer size:length];
            CFRelease(format);
            if (!configured) return NULL;
            video->origin = earliest.presentationTimeStamp;
            video->generator = [[AVSampleBufferGenerator alloc] initWithAsset:asset timebase:NULL];
            *info = video->info;
            return (__bridge_retained void *)video;
        }
        Error(buffer, length, @"Verified hardware decoding requires iOS 17");
        return NULL;
    }
}

static bool copy10Bit(CVPixelBufferRef image, uint8_t *rgba, size_t width, size_t height) {
    OSType format = CVPixelBufferGetPixelFormatType(image);
    bool full = format == kCVPixelFormatType_420YpCbCr10BiPlanarFullRange;
    if (!full && format != kCVPixelFormatType_420YpCbCr10BiPlanarVideoRange) return false;
    if (CVPixelBufferGetPlaneCount(image) != 2) return false;
    const uint8_t *luma = CVPixelBufferGetBaseAddressOfPlane(image, 0);
    const uint8_t *chroma = CVPixelBufferGetBaseAddressOfPlane(image, 1);
    size_t yStride = CVPixelBufferGetBytesPerRowOfPlane(image, 0);
    size_t uvStride = CVPixelBufferGetBytesPerRowOfPlane(image, 1);
    if (!luma || !chroma || yStride < width * 2 || uvStride < ((width + 1) / 2) * 4) return false;
    for (size_t y = 0; y < height; y++) {
        const uint16_t *ys = (const uint16_t *)(luma + y * yStride);
        const uint16_t *uv = (const uint16_t *)(chroma + (y / 2) * uvStride);
        for (size_t x = 0; x < width; x++, rgba += 4) {
            size_t pair = (x / 2) * 2;
            uint32_t packed = (ys[x] >> 6) | ((uint32_t)(uv[pair] >> 6) << 10) |
                ((uint32_t)(uv[pair + 1] >> 6) << 20) | (full ? 1u << 30 : 0);
            rgba[0] = packed; rgba[1] = packed >> 8; rgba[2] = packed >> 16; rgba[3] = packed >> 24;
        }
    }
    return true;
}

static bool VideoFrameAt(void *handle, int64_t target_ns, uint8_t *rgba, size_t capacity,
                         CVPixelBufferRef *surface, VideoColor *color, int64_t *pts_ns, char *buffer, size_t length) {
    @autoreleasepool {
        if (@available(iOS 17.0, *)) {
            OQHardwareVideo *video = (__bridge OQHardwareVideo *)handle;
            CMTime targetTime = CMTimeAdd(video->origin, CMTimeMake(target_ns, 1000000000));
            AVSampleCursor *target = [video->track makeSampleCursorWithPresentationTimeStamp:targetTime];
            if (!target) { Error(buffer, length, @"Video frame is not seekable"); return false; }
            // The editor floors rational times to nanoseconds. Studio's proxy
            // writer can round the corresponding sample up by half a microsecond.
            const int64_t quantization = video->track.naturalTimeScale == 1000000 ? 500 : 0;
            AVSampleCursor *following = [target copy];
            if ([following stepInPresentationOrderByCount:1] != 0 &&
                TimeToNanoseconds(CMTimeSubtract(following.presentationTimeStamp, video->origin)) - target_ns <= quantization) {
                target = following;
            }
            const int64_t wantedPTS = TimeToNanoseconds(CMTimeSubtract(target.presentationTimeStamp, video->origin));
            if (!video->cached || wantedPTS != video->cachedPTS) {
                // A future reference picture can be decoded before the B pictures
                // that are presented ahead of it. Keep those decoder surfaces until
                // their own presentation time and track decode order independently.
                id retained = video->upcoming[@(wantedPTS)];
                for (NSNumber *key in video->upcoming.allKeys) {
                    if (key.longLongValue <= wantedPTS) [video->upcoming removeObjectForKey:key];
                }
                if (retained) {
                    if (video->cached) CVPixelBufferRelease(video->cached);
                    video->cached = CVPixelBufferRetain((__bridge CVPixelBufferRef)retained);
                    video->cachedPTS = wantedPTS;
                } else {
                    AVSampleCursor *cursor;
                    if (video->decodedThrough && video->cached && wantedPTS > video->cachedPTS &&
                        wantedPTS - video->cachedPTS < 1000000000 &&
                        [target comparePositionInDecodeOrderWithPositionOfCursor:video->decodedThrough] == NSOrderedDescending) {
                        cursor = [video->decodedThrough copy];
                        [cursor stepInDecodeOrderByCount:1];
                    } else {
                        if (video->decodedThrough) [video reset];
                        cursor = [target copy];
                        // An open-GOP sync picture can be decoded before
                        // leading pictures whose references precede that sync.
                        // Start from an earlier GOP when seeking to those PTS.
                        while ((!cursor.currentSampleSyncInfo.sampleIsFullSync ||
                                CMTimeCompare(cursor.presentationTimeStamp, target.presentationTimeStamp) > 0) &&
                               [cursor stepInDecodeOrderByCount:-1] != 0) {}
                        if (!cursor.currentSampleSyncInfo.sampleIsFullSync ||
                            CMTimeCompare(cursor.presentationTimeStamp, target.presentationTimeStamp) > 0) {
                            Error(buffer, length, @"Could not locate a video sync sample");
                            return false;
                        }
                    }
                    for (;;) {
                        const BOOL wanted = [cursor comparePositionInDecodeOrderWithPositionOfCursor:target] == NSOrderedSame;
                        const int64_t cursorPTS = TimeToNanoseconds(CMTimeSubtract(cursor.presentationTimeStamp, video->origin));
                        const BOOL capture = wanted || (video->nativeSurface && cursorPTS > wantedPTS);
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
                            capture ? 0 : kVTDecodeFrame_DoNotOutputFrame, capture ? &result : NULL, NULL);
                        CFRelease(sample);
#ifdef OQ_UI_AUTOMATION
                        video->decodedSamples++;
#endif
                        if (capture) {
                            OSStatus waitStatus = VTDecompressionSessionWaitForAsynchronousFrames(video->session);
                            if (status == noErr) status = waitStatus;
                        }
                        if (status != noErr || (capture && (result.status != noErr || !result.pixel))) {
                            if (result.pixel) CVPixelBufferRelease(result.pixel);
                            [video reset];
                            Error(buffer, length, [NSString stringWithFormat:@"%@ VideoToolbox frame failed (%d, %d)",
                                oq_ios_simulator_video_decode_enabled() ? @"Simulator" : @"Hardware",
                                (int)status, (int)result.status]);
                            return false;
                        }
                        if (wanted) {
                            if (video->cached) CVPixelBufferRelease(video->cached);
                            video->cached = result.pixel;
                            video->cachedPTS = wantedPTS;
                            video->decodedThrough = cursor;
                            break;
                        }
                        if (result.pixel) {
                            video->upcoming[@(cursorPTS)] = CFBridgingRelease(result.pixel);
                            // Keep the nearest four lookahead surfaces. A deeper
                            // reorder still works through the regular seek path.
                            if (video->upcoming.count > 4) {
                                NSNumber *furthest = [video->upcoming.allKeys valueForKeyPath:@"@max.self"];
                                [video->upcoming removeObjectForKey:furthest];
                            }
                        }
                        if ([cursor stepInDecodeOrderByCount:1] == 0) {
                            [video reset];
                            Error(buffer, length, @"Reached end of stream while seeking video");
                            return false;
                        }
                    }
                }
            }
            CVPixelBufferRef pixel = video->cached;
            size_t width = CVPixelBufferGetWidth(pixel), height = CVPixelBufferGetHeight(pixel);
            if (!rgba && width == video->info.width && height == video->info.height) {
                if (surface) {
                    if (!CVPixelBufferGetIOSurface(pixel)) {
                        Error(buffer, length, @"VideoToolbox returned a surface that Metal cannot import");
                        return false;
                    }
                    CMFormatDescriptionRef format = video->activeFormat;
                    *color = (VideoColor) {
                        CVYCbCrMatrixGetIntegerCodePointForString(BufferColor(pixel,
                            kCVImageBufferYCbCrMatrixKey, format, kCMFormatDescriptionExtension_YCbCrMatrix)),
                        CVTransferFunctionGetIntegerCodePointForString(BufferColor(pixel,
                            kCVImageBufferTransferFunctionKey, format, kCMFormatDescriptionExtension_TransferFunction)),
                        CVColorPrimariesGetIntegerCodePointForString(BufferColor(pixel,
                            kCVImageBufferColorPrimariesKey, format, kCMFormatDescriptionExtension_ColorPrimaries))
                    };
                    *surface = CVPixelBufferRetain(pixel);
                }
                *pts_ns = wantedPTS;
                return true;
            }
            if (width != video->info.width || height != video->info.height ||
                capacity < width * height * 4 || CVPixelBufferLockBaseAddress(pixel, kCVPixelBufferLock_ReadOnly) != kCVReturnSuccess) {
                Error(buffer, length, @"Unexpected hardware video output format");
                return false;
            }
            if (video->info.hdr_transfer) {
                bool copied = copy10Bit(pixel, rgba, width, height);
                CVPixelBufferUnlockBaseAddress(pixel, kCVPixelBufferLock_ReadOnly);
                if (!copied) {
                    Error(buffer, length, @"VideoToolbox did not return 10-bit YCbCr");
                    return false;
                }
                *pts_ns = wantedPTS;
                return true;
            }
            const uint8_t *base = CVPixelBufferGetBaseAddress(pixel);
            size_t stride = CVPixelBufferGetBytesPerRow(pixel);
            if (CVPixelBufferGetPixelFormatType(pixel) != kCVPixelFormatType_32BGRA || !base || stride < width * 4) {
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
            *pts_ns = wantedPTS;
            return true;
        }
        Error(buffer, length, @"Verified hardware decoding requires iOS 17");
        return false;
    }
}

bool oq_ios_video_frame(void *handle, int64_t target_ns, uint8_t *rgba, size_t capacity,
                        int64_t *pts_ns, char *error, size_t size) {
    return VideoFrameAt(handle, target_ns, rgba, capacity, NULL, NULL, pts_ns, error, size);
}

#ifdef OQ_UI_AUTOMATION
uint64_t oq_ios_video_decoded_samples(void *handle) {
    OQHardwareVideo *video = (__bridge OQHardwareVideo *)handle;
    return video->decodedSamples;
}
#endif

bool oq_ios_video_surface(void *handle, int64_t target_ns, CVPixelBufferRef *surface,
                          VideoColor *color, int64_t *pts_ns, char *error, size_t size) {
    return VideoFrameAt(handle, target_ns, NULL, 0, surface, color, pts_ns, error, size);
}

int32_t oq_ios_video_next_frame(void *handle, uint8_t *rgba, size_t capacity,
                               int64_t *pts_ns, char *error, size_t size) {
    @autoreleasepool {
        OQHardwareVideo *video = (__bridge OQHardwareVideo *)handle;
        if (@available(iOS 17.0, *)) {
            if (!video->iterator) {
                video->iterator = [video->track makeSampleCursorWithPresentationTimeStamp:video->origin];
                if (!video->iterator) {
                    Error(error, size, @"Video frame is not seekable");
                    return -1;
                }
            } else if ([video->iterator stepInPresentationOrderByCount:1] == 0) {
                return 0;
            }
            int64_t target = TimeToNanoseconds(CMTimeSubtract(video->iterator.presentationTimeStamp, video->origin));
            return oq_ios_video_frame(handle, target, rgba, capacity, pts_ns, error, size) ? 1 : -1;
        }
        Error(error, size, @"Verified hardware decoding requires iOS 17");
        return -1;
    }
}

void oq_ios_video_close(void *handle) {
    @autoreleasepool { CFBridgingRelease(handle); }
}
