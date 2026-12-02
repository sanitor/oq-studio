#import <AVFoundation/AVFoundation.h>
#import <CoreVideo/CoreVideo.h>
#import <VideoToolbox/VideoToolbox.h>

@interface OQVideoWriter : NSObject
@property(nonatomic, strong) AVAssetWriter *writer;
@property(nonatomic, strong) AVAssetWriterInput *input;
@property(nonatomic, strong) AVAssetWriterInputPixelBufferAdaptor *adaptor;
@property(nonatomic, strong) AVAssetWriterInput *audio;
@property(nonatomic) int32_t profile;
@property(nonatomic) int32_t fpsNumerator;
@property(nonatomic) int32_t fpsDenominator;
@end

@implementation OQVideoWriter
@end

static void WriterError(char *buffer, size_t capacity, NSString *message) {
    if (capacity) snprintf(buffer, capacity, "%s", message.UTF8String ?: "AVAssetWriter failed");
}

static OSStatus CreateMasterAudioFormat(CMAudioFormatDescriptionRef *format) {
    const AudioStreamBasicDescription pcm = {
        .mSampleRate = 48000, .mFormatID = kAudioFormatLinearPCM,
        .mFormatFlags = kAudioFormatFlagIsSignedInteger | kAudioFormatFlagIsPacked,
        .mBytesPerPacket = 6, .mFramesPerPacket = 1, .mBytesPerFrame = 6,
        .mChannelsPerFrame = 2, .mBitsPerChannel = 24,
    };
    return CMAudioFormatDescriptionCreate(kCFAllocatorDefault, &pcm, 0, NULL, 0, NULL, NULL, format);
}

static void *OpenWriter(const char *path, uint32_t width, uint32_t height,
                        int32_t fps_numerator, int32_t fps_denominator, uint32_t bitrate,
                        int32_t profile, BOOL withAudio, char *error, size_t error_size) {
    @autoreleasepool {
        NSError *failure = nil;
        NSURL *url = [NSURL fileURLWithFileSystemRepresentation:path isDirectory:NO relativeToURL:nil];
        BOOL master = profile == 3;
        BOOL hdr = profile == 1 || profile == 2;
        AVAssetWriter *writer = [[AVAssetWriter alloc] initWithURL:url
            fileType:master ? AVFileTypeQuickTimeMovie : AVFileTypeMPEG4 error:&failure];
        NSMutableDictionary *compression = [@{
            AVVideoAverageBitRateKey: @(bitrate),
            AVVideoAllowFrameReorderingKey: @NO,
            AVVideoExpectedSourceFrameRateKey: @((double)fps_numerator / fps_denominator),
        } mutableCopy];
        if (hdr) compression[AVVideoProfileLevelKey] = (__bridge NSString *)kVTProfileLevel_HEVC_Main10_AutoLevel;
        NSMutableDictionary *settings = [@{
            AVVideoCodecKey: master ? AVVideoCodecTypeAppleProRes422HQ : hdr ? AVVideoCodecTypeHEVC : AVVideoCodecTypeH264,
            AVVideoWidthKey: @(width), AVVideoHeightKey: @(height),
            AVVideoColorPropertiesKey: @{
                AVVideoColorPrimariesKey: hdr ? AVVideoColorPrimaries_ITU_R_2020 : AVVideoColorPrimaries_ITU_R_709_2,
                AVVideoTransferFunctionKey: profile == 1 ? AVVideoTransferFunction_SMPTE_ST_2084_PQ
                    : profile == 2 ? AVVideoTransferFunction_ITU_R_2100_HLG : AVVideoTransferFunction_ITU_R_709_2,
                AVVideoYCbCrMatrixKey: hdr ? AVVideoYCbCrMatrix_ITU_R_2020 : AVVideoYCbCrMatrix_ITU_R_709_2,
            },
        } mutableCopy];
        if (!master) settings[AVVideoCompressionPropertiesKey] = compression;
        if (!writer || ![writer canApplyOutputSettings:settings forMediaType:AVMediaTypeVideo]) {
            WriterError(error, error_size, failure.localizedDescription ?: @"AVAssetWriter does not support the requested video settings");
            return NULL;
        }
        AVAssetWriterInput *input = [AVAssetWriterInput assetWriterInputWithMediaType:AVMediaTypeVideo outputSettings:settings];
        input.mediaTimeScale = 1000000;
        if (![writer canAddInput:input]) {
            WriterError(error, error_size, @"Cannot add the native video writer input");
            return NULL;
        }
        [writer addInput:input];
        AVAssetWriterInput *audio = nil;
        if (withAudio) {
            CMAudioFormatDescriptionRef format = NULL;
            if (CreateMasterAudioFormat(&format) != noErr) {
                WriterError(error, error_size, @"Cannot declare the native PCM format");
                return NULL;
            }
            audio = [AVAssetWriterInput assetWriterInputWithMediaType:AVMediaTypeAudio outputSettings:nil
                sourceFormatHint:format];
            CFRelease(format);
            if (![writer canAddInput:audio]) {
                WriterError(error, error_size, @"Cannot add the native PCM audio input");
                return NULL;
            }
            [writer addInput:audio];
        }
        AVAssetWriterInputPixelBufferAdaptor *adaptor =
            [AVAssetWriterInputPixelBufferAdaptor assetWriterInputPixelBufferAdaptorWithAssetWriterInput:input
                sourcePixelBufferAttributes:@{(NSString *)kCVPixelBufferPixelFormatTypeKey:
                    @(hdr ? kCVPixelFormatType_420YpCbCr10BiPlanarVideoRange : kCVPixelFormatType_32BGRA),
                    (NSString *)kCVPixelBufferWidthKey: @(width), (NSString *)kCVPixelBufferHeightKey: @(height)}];
        if (![writer startWriting]) {
            WriterError(error, error_size, writer.error.localizedDescription);
            return NULL;
        }
        [writer startSessionAtSourceTime:kCMTimeZero];
        OQVideoWriter *session = [[OQVideoWriter alloc] init];
        session.writer = writer;
        session.input = input;
        session.adaptor = adaptor;
        session.audio = audio;
        session.profile = profile;
        session.fpsNumerator = fps_numerator;
        session.fpsDenominator = fps_denominator;
        return (__bridge_retained void *)session;
    }
}

void *oq_ios_writer_open(const char *path, uint32_t width, uint32_t height,
                        int32_t fps_numerator, int32_t fps_denominator, uint32_t bitrate,
                        int32_t profile, char *error, size_t error_size) {
    return OpenWriter(path, width, height, fps_numerator, fps_denominator, bitrate, profile, NO, error, error_size);
}

static void CopyP010(CVPixelBufferRef buffer, const uint8_t *rgba) {
    size_t width = CVPixelBufferGetWidth(buffer), height = CVPixelBufferGetHeight(buffer);
    uint8_t *luma = CVPixelBufferGetBaseAddressOfPlane(buffer, 0);
    uint8_t *chroma = CVPixelBufferGetBaseAddressOfPlane(buffer, 1);
    size_t yStride = CVPixelBufferGetBytesPerRowOfPlane(buffer, 0);
    size_t uvStride = CVPixelBufferGetBytesPerRowOfPlane(buffer, 1);
    for (size_t y = 0; y < height; y += 2) {
        uint16_t *uv = (uint16_t *)(chroma + (y / 2) * uvStride);
        for (size_t x = 0; x < width; x += 2) {
            uint32_t cb = 0, cr = 0;
            for (size_t row = 0; row < 2; row++) {
                uint16_t *ys = (uint16_t *)(luma + (y + row) * yStride);
                for (size_t col = 0; col < 2; col++) {
                    const uint8_t *pixel = rgba + ((y + row) * width + x + col) * 4;
                    uint32_t packed = (uint32_t)pixel[0] | (uint32_t)pixel[1] << 8 |
                        (uint32_t)pixel[2] << 16 | (uint32_t)pixel[3] << 24;
                    ys[x + col] = (packed & 1023) << 6;
                    cb += (packed >> 10) & 1023;
                    cr += (packed >> 20) & 1023;
                }
            }
            uv[x] = ((cb + 2) / 4) << 6;
            uv[x + 1] = ((cr + 2) / 4) << 6;
        }
    }
}

static void AttachHdrColor(CVPixelBufferRef buffer, int profile) {
    CVBufferSetAttachment(buffer, kCVImageBufferColorPrimariesKey, kCVImageBufferColorPrimaries_ITU_R_2020, kCVAttachmentMode_ShouldPropagate);
    CVBufferSetAttachment(buffer, kCVImageBufferYCbCrMatrixKey, kCVImageBufferYCbCrMatrix_ITU_R_2020, kCVAttachmentMode_ShouldPropagate);
    CVBufferSetAttachment(buffer, kCVImageBufferTransferFunctionKey, profile == 1
        ? kCVImageBufferTransferFunction_SMPTE_ST_2084_PQ : kCVImageBufferTransferFunction_ITU_R_2100_HLG,
        kCVAttachmentMode_ShouldPropagate);
    if (profile == 1) {
        const uint16_t primaries[8] = {8500, 39850, 6550, 2300, 35400, 14600, 15635, 16450};
        uint8_t bytes[24];
        for (size_t i = 0; i < 8; i++) {
            bytes[2 * i] = primaries[i] >> 8;
            bytes[2 * i + 1] = primaries[i] & 255;
        }
        uint32_t white = CFSwapInt32HostToBig(10000000), black = CFSwapInt32HostToBig(50);
        memcpy(bytes + 16, &white, sizeof(white));
        memcpy(bytes + 20, &black, sizeof(black));
        NSData *mastering = [NSData dataWithBytes:bytes length:sizeof(bytes)];
        CVBufferSetAttachment(buffer, kCVImageBufferMasteringDisplayColorVolumeKey,
            (__bridge CFDataRef)mastering, kCVAttachmentMode_ShouldPropagate);
    }
}

static bool WriteFrame(void *handle, const uint8_t *rgba, CMTime position, char *error, size_t error_size) {
    @autoreleasepool {
        OQVideoWriter *session = (__bridge OQVideoWriter *)handle;
        for (int elapsed = 0; elapsed < 5000 && !session.input.readyForMoreMediaData; elapsed += 2) {
            if (session.writer.status != AVAssetWriterStatusWriting) break;
            [NSThread sleepForTimeInterval:0.002];
        }
        if (!session.input.readyForMoreMediaData) {
            WriterError(error, error_size, session.writer.error.localizedDescription ?: @"Timed out waiting for an AVC input buffer");
            return false;
        }
        CVPixelBufferRef buffer = NULL;
        if (CVPixelBufferPoolCreatePixelBuffer(kCFAllocatorDefault, session.adaptor.pixelBufferPool, &buffer) != kCVReturnSuccess) {
            WriterError(error, error_size, @"Cannot allocate an AVC pixel buffer");
            return false;
        }
        if (CVPixelBufferLockBaseAddress(buffer, 0) != kCVReturnSuccess) {
            CVPixelBufferRelease(buffer);
            WriterError(error, error_size, @"Cannot lock the AVC pixel buffer");
            return false;
        }
        if (session.profile == 1 || session.profile == 2) {
            CopyP010(buffer, rgba);
            AttachHdrColor(buffer, session.profile);
        } else {
            uint8_t *base = CVPixelBufferGetBaseAddress(buffer);
            size_t width = CVPixelBufferGetWidth(buffer), height = CVPixelBufferGetHeight(buffer);
            for (size_t y = 0; y < height; y++) {
                uint8_t *row = base + y * CVPixelBufferGetBytesPerRow(buffer);
                for (size_t x = 0; x < width; x++, row += 4, rgba += 4) {
                    row[0] = rgba[2]; row[1] = rgba[1]; row[2] = rgba[0]; row[3] = 255;
                }
            }
        }
        CVPixelBufferUnlockBaseAddress(buffer, 0);
        BOOL ok = [session.adaptor appendPixelBuffer:buffer withPresentationTime:position];
        CVPixelBufferRelease(buffer);
        if (!ok) WriterError(error, error_size, session.writer.error.localizedDescription);
        return ok;
    }
}

bool oq_ios_writer_frame(void *handle, const uint8_t *rgba, int64_t pts_ns, char *error, size_t error_size) {
    return WriteFrame(handle, rgba, CMTimeMake(pts_ns, 1000000000), error, error_size);
}

static bool FinishWriter(void *handle, CMTime duration, char *error, size_t error_size) {
    @autoreleasepool {
        OQVideoWriter *session = (__bridge OQVideoWriter *)handle;
        [session.writer endSessionAtSourceTime:duration];
        [session.input markAsFinished];
        [session.audio markAsFinished];
        dispatch_semaphore_t done = dispatch_semaphore_create(0);
        [session.writer finishWritingWithCompletionHandler:^{ dispatch_semaphore_signal(done); }];
        if (dispatch_semaphore_wait(done, dispatch_time(DISPATCH_TIME_NOW, 15 * NSEC_PER_SEC))) {
            [session.writer cancelWriting];
            WriterError(error, error_size, @"Timed out finalizing the native movie");
            return false;
        }
        if (session.writer.status == AVAssetWriterStatusCompleted) return true;
        WriterError(error, error_size, session.writer.error.localizedDescription);
        return false;
    }
}

bool oq_ios_writer_finish(void *handle, int64_t duration_ns, char *error, size_t error_size) {
    return FinishWriter(handle, CMTimeMake(duration_ns, 1000000000), error, error_size);
}

void oq_ios_writer_close(void *handle) {
    @autoreleasepool {
        OQVideoWriter *session = (__bridge_transfer OQVideoWriter *)handle;
        if (session.writer.status == AVAssetWriterStatusWriting) [session.writer cancelWriting];
    }
}

void *oq_master_open(const char *path, uint32_t width, uint32_t height, uint32_t numerator,
                     uint32_t denominator, bool audio, char *error, size_t capacity) {
    @try {
        return OpenWriter(path, width, height, numerator, denominator, 0, 3, audio, error, capacity);
    } @catch (NSException *exception) {
        WriterError(error, capacity, exception.reason);
        return NULL;
    }
}

bool oq_master_video(void *handle, const uint8_t *pixels, int64_t frame, char *error, size_t capacity) {
    OQVideoWriter *session = (__bridge OQVideoWriter *)handle;
    CMTime position = CMTimeMake(frame * session.fpsDenominator, session.fpsNumerator);
    @try {
        return WriteFrame(handle, pixels, position, error, capacity);
    } @catch (NSException *exception) {
        WriterError(error, capacity, exception.reason);
        return false;
    }
}

bool oq_master_audio(void *handle, const int32_t *stereo, int64_t position, uint32_t count,
                     char *error, size_t capacity) {
    @try { @autoreleasepool {
        OQVideoWriter *session = (__bridge OQVideoWriter *)handle;
        for (int elapsed = 0; elapsed < 5000 && !session.audio.readyForMoreMediaData; elapsed += 2) {
            if (session.writer.status != AVAssetWriterStatusWriting) break;
            [NSThread sleepForTimeInterval:0.002];
        }
        if (!session.audio.readyForMoreMediaData || count > 1024 || count == 0) {
            WriterError(error, capacity, session.writer.error.localizedDescription ?: @"Cannot accept native PCM samples");
            return false;
        }
        CMAudioFormatDescriptionRef format = NULL;
        CMBlockBufferRef block = NULL;
        CMSampleBufferRef samples = NULL;
        OSStatus status = CreateMasterAudioFormat(&format);
        if (status == noErr) status = CMBlockBufferCreateWithMemoryBlock(kCFAllocatorDefault, NULL,
            count * 6, kCFAllocatorDefault, NULL, 0, count * 6, kCMBlockBufferAssureMemoryNowFlag, &block);
        uint8_t encoded[1024 * 6];
        for (uint32_t i = 0; i < count * 2; i++) {
            uint32_t sample = (uint32_t)stereo[i];
            encoded[3 * i] = sample;
            encoded[3 * i + 1] = sample >> 8;
            encoded[3 * i + 2] = sample >> 16;
        }
        if (status == noErr) status = CMBlockBufferReplaceDataBytes(encoded, block, 0, count * 6);
        if (status == noErr) status = CMAudioSampleBufferCreateReadyWithPacketDescriptions(
            kCFAllocatorDefault, block, format, count, CMTimeMake(position, 48000), NULL, &samples);
        BOOL ok = status == noErr && [session.audio appendSampleBuffer:samples];
        if (samples) CFRelease(samples);
        if (block) CFRelease(block);
        if (format) CFRelease(format);
        if (!ok) WriterError(error, capacity, session.writer.error.localizedDescription ?: @"Cannot append native PCM");
        return ok;
    } } @catch (NSException *exception) {
        WriterError(error, capacity, exception.reason);
        return false;
    }
}

bool oq_master_finish(void *handle, int64_t frames, char *error, size_t capacity) {
    OQVideoWriter *session = (__bridge OQVideoWriter *)handle;
    CMTime duration = CMTimeMake(frames * session.fpsDenominator, session.fpsNumerator);
    @try {
        return FinishWriter(handle, duration, error, capacity);
    } @catch (NSException *exception) {
        WriterError(error, capacity, exception.reason);
        return false;
    }
}

void oq_master_close(void *handle) {
    oq_ios_writer_close(handle);
}
