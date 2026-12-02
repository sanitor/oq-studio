#import <UIKit/UIKit.h>
#import <CoreText/CoreText.h>

bool oq_ios_draw_title(const char *text, size_t length, uint32_t width, uint32_t height,
                       float font_size, bool subtitle, uint8_t *pixels, float *bounds) {
    @autoreleasepool {
        NSString *value = [[NSString alloc] initWithBytes:text length:length encoding:NSUTF8StringEncoding];
        if (!value || !width || !height) return false;

        CTTextAlignment alignment = kCTTextAlignmentCenter;
        CTLineBreakMode wrapping = kCTLineBreakByWordWrapping;
        const CTParagraphStyleSetting settings[] = {
            {kCTParagraphStyleSpecifierAlignment, sizeof(alignment), &alignment},
            {kCTParagraphStyleSpecifierLineBreakMode, sizeof(wrapping), &wrapping},
        };
        CTParagraphStyleRef paragraph = CTParagraphStyleCreate(settings, sizeof(settings) / sizeof(settings[0]));
        CTFontRef font = CTFontCreateUIFontForLanguage(kCTFontUIFontSystem, font_size, NULL);
        if (!font) {
            CFRelease(paragraph);
            return false;
        }
        NSAttributedString *title = [[NSAttributedString alloc] initWithString:value attributes:@{
            (__bridge NSString *)kCTFontAttributeName: (__bridge id)font,
            (__bridge NSString *)kCTForegroundColorAttributeName: (__bridge id)UIColor.whiteColor.CGColor,
            (__bridge NSString *)kCTParagraphStyleAttributeName: (__bridge id)paragraph,
        }];
        CFRelease(font);
        CFRelease(paragraph);
        const CGFloat horizontal_margin = width * 0.05;
        const CGFloat layout_width = width - horizontal_margin * 2;
        const CGFloat layout_height = height * 0.9;
        CTFramesetterRef layout = CTFramesetterCreateWithAttributedString((__bridge CFAttributedStringRef)title);
        const CFRange range = CFRangeMake(0, (CFIndex)title.length);
        CGSize measured = CTFramesetterSuggestFrameSizeWithConstraints(
            layout, range, NULL, CGSizeMake(layout_width, layout_height), NULL);
        const CGFloat block_height = MIN(ceil(measured.height) + 1.0, layout_height);
        const CGFloat top = subtitle ? MAX(0, height * 0.92 - block_height) : (height - block_height) / 2;

        CGColorSpaceRef color_space = CGColorSpaceCreateDeviceRGB();
        CGContextRef context = CGBitmapContextCreate(pixels, width, height, 8, (size_t)width * 4, color_space,
            kCGImageAlphaPremultipliedLast | kCGBitmapByteOrder32Big);
        CGColorSpaceRelease(color_space);
        if (!context) {
            CFRelease(layout);
            return false;
        }
        // Core Text draws directly into the worker's bitmap context in its
        // bottom-origin coordinates, independent of UIKit's view drawing.
        CGPathRef path = CGPathCreateWithRect(
            CGRectMake(horizontal_margin, height - top - block_height, layout_width, block_height), NULL);
        CTFrameRef frame = CTFramesetterCreateFrame(layout, range, path, NULL);
        CTFrameDraw(frame, context);
        CFRelease(frame);
        CGPathRelease(path);
        CFRelease(layout);
        CGContextRelease(context);

        bounds[0] = MIN(ceil(measured.width), layout_width);
        bounds[1] = block_height;
        bounds[2] = top;
        return true;
    }
}
