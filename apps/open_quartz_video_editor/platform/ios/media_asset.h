#pragma once
#import <AVFoundation/AVFoundation.h>

static inline AVURLAsset *OQMediaAsset(const char *path) {
    NSURL *url = [NSURL fileURLWithFileSystemRepresentation:path
        isDirectory:NO relativeToURL:nil];
    NSString *extension = url.pathExtension.lowercaseString;
    if (@available(iOS 17.0, *)) {
        if ([@[@"osv", @"lrf", @"insv", @"lrv"] containsObject:extension]) {
            return [AVURLAsset URLAssetWithURL:url options:@{
                AVURLAssetPreferPreciseDurationAndTimingKey: @YES,
                AVURLAssetOverrideMIMETypeKey: @"video/mp4"
            }];
        }
    }
    return [AVURLAsset URLAssetWithURL:url options:@{AVURLAssetPreferPreciseDurationAndTimingKey: @YES}];
}
