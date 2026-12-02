#import <AVFoundation/AVFoundation.h>
#import <AudioToolbox/AudioToolbox.h>

static void ExportAudioError(char *error, size_t capacity, NSString *message) {
    if (capacity) snprintf(error, capacity, "%s", message.UTF8String ?: "AAC export failed");
}

static NSURL *AudioURL(const char *path) {
    return [NSURL fileURLWithFileSystemRepresentation:path isDirectory:NO relativeToURL:nil];
}

ExtAudioFileRef oq_ios_encode_audio_open(const char *path, char *error, size_t capacity) {
    @autoreleasepool {
        AudioStreamBasicDescription output = {
            .mSampleRate = 48000, .mFormatID = kAudioFormatMPEG4AAC, .mChannelsPerFrame = 2,
        };
        UInt32 size = sizeof(output);
        OSStatus status = AudioFormatGetProperty(kAudioFormatProperty_FormatInfo, 0, NULL, &size, &output);
        ExtAudioFileRef file = NULL;
        if (status == noErr) {
            status = ExtAudioFileCreateWithURL((__bridge CFURLRef)AudioURL(path), kAudioFileM4AType, &output,
                NULL, 0, &file);
        }
        if (status == noErr) {
            const AudioStreamBasicDescription input = {
                .mSampleRate = 48000, .mFormatID = kAudioFormatLinearPCM,
                .mFormatFlags = kAudioFormatFlagIsSignedInteger | kAudioFormatFlagIsPacked,
                .mBytesPerPacket = 4, .mFramesPerPacket = 1, .mBytesPerFrame = 4,
                .mChannelsPerFrame = 2, .mBitsPerChannel = 16,
            };
            status = ExtAudioFileSetProperty(file, kExtAudioFileProperty_ClientDataFormat, sizeof(input), &input);
        }
        if (status == noErr) return file;
        if (file) ExtAudioFileDispose(file);
        ExportAudioError(error, capacity, [NSString stringWithFormat:@"Cannot create AAC encoder (%d)", (int)status]);
        return NULL;
    }
}

int32_t oq_ios_encode_audio_write(ExtAudioFileRef file, const int16_t *pcm, uint32_t frames) {
    AudioBufferList buffers = {
        .mNumberBuffers = 1,
        .mBuffers = {{.mNumberChannels = 2, .mDataByteSize = frames * 4, .mData = (void *)pcm}},
    };
    return ExtAudioFileWrite(file, frames, &buffers);
}

int32_t oq_ios_encode_audio_close(ExtAudioFileRef file) {
    return ExtAudioFileDispose(file);
}

static bool AddTrack(AVMutableComposition *composition, NSURL *url, AVMediaType type,
                     CMTime end, NSError **error) {
    AVURLAsset *asset = [AVURLAsset URLAssetWithURL:url options:@{AVURLAssetPreferPreciseDurationAndTimingKey: @YES}];
    AVAssetTrack *source = [asset tracksWithMediaType:type].firstObject;
    if (!source) return false;
    AVMutableCompositionTrack *track = [composition addMutableTrackWithMediaType:type
        preferredTrackID:kCMPersistentTrackID_Invalid];
    return [track insertTimeRange:CMTimeRangeMake(source.timeRange.start, CMTimeMinimum(source.timeRange.duration, end))
        ofTrack:source atTime:kCMTimeZero error:error];
}

bool oq_ios_mux_audio(const char *video, const char *audio, const char *destination, int64_t end_us,
                      int32_t *priming, char *error, size_t capacity) {
    @autoreleasepool {
        NSURL *audioURL = AudioURL(audio);
        AudioFileID encoded = NULL;
        AudioFilePacketTableInfo packets = {0};
        UInt32 size = sizeof(packets);
        OSStatus status = AudioFileOpenURL((__bridge CFURLRef)audioURL, kAudioFileReadPermission, 0, &encoded);
        if (status == noErr) {
            status = AudioFileGetProperty(encoded, kAudioFilePropertyPacketTableInfo, &size, &packets);
            AudioFileClose(encoded);
        }
        if (status != noErr || packets.mPrimingFrames < 0) {
            ExportAudioError(error, capacity, @"Cannot read AAC encoder priming information");
            return false;
        }
        *priming = packets.mPrimingFrames;
        AVMutableComposition *composition = [AVMutableComposition composition];
        CMTime end = CMTimeMake(end_us, 1000000);
        NSError *failure = nil;
        if (!AddTrack(composition, AudioURL(video), AVMediaTypeVideo, end, &failure) ||
            !AddTrack(composition, audioURL, AVMediaTypeAudio, end, &failure)) {
            ExportAudioError(error, capacity, failure.localizedDescription ?: @"Encoded media track is unavailable");
            return false;
        }
        AVAssetExportSession *session = [AVAssetExportSession exportSessionWithAsset:composition
            presetName:AVAssetExportPresetPassthrough];
        if (!session || ![session.supportedFileTypes containsObject:AVFileTypeMPEG4]) {
            ExportAudioError(error, capacity, @"Cannot combine AAC and H.264 tracks as MP4");
            return false;
        }
        session.outputFileType = AVFileTypeMPEG4;
        session.outputURL = AudioURL(destination);
        dispatch_semaphore_t done = dispatch_semaphore_create(0);
        [session exportAsynchronouslyWithCompletionHandler:^{ dispatch_semaphore_signal(done); }];
        if (dispatch_semaphore_wait(done, dispatch_time(DISPATCH_TIME_NOW, 30 * NSEC_PER_SEC))) {
            [session cancelExport];
            ExportAudioError(error, capacity, @"Timed out combining AAC and H.264 tracks");
            return false;
        }
        if (session.status == AVAssetExportSessionStatusCompleted) return true;
        ExportAudioError(error, capacity, session.error.localizedDescription);
        return false;
    }
}
