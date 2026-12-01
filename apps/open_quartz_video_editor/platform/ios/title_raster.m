#import <UIKit/UIKit.h>

bool oq_ios_draw_title(const char *text, size_t length, uint32_t width, uint32_t height,
                       float font_size, bool subtitle, uint8_t *pixels, float *bounds) {
    @autoreleasepool {
        NSString *value = [[NSString alloc] initWithBytes:text length:length encoding:NSUTF8StringEncoding];
        if (!value || !width || !height) return false;

        NSMutableParagraphStyle *paragraph = [[NSMutableParagraphStyle alloc] init];
        paragraph.alignment = NSTextAlignmentCenter;
        paragraph.lineBreakMode = NSLineBreakByWordWrapping;
        NSAttributedString *title = [[NSAttributedString alloc] initWithString:value attributes:@{
            NSFontAttributeName: [UIFont systemFontOfSize:font_size],
            NSForegroundColorAttributeName: UIColor.whiteColor,
            NSParagraphStyleAttributeName: paragraph,
        }];
        const NSStringDrawingOptions options = NSStringDrawingUsesLineFragmentOrigin | NSStringDrawingUsesFontLeading;
        const CGFloat horizontal_margin = width * 0.05;
        const CGFloat layout_width = width - horizontal_margin * 2;
        const CGFloat layout_height = height * 0.9;
        CGRect measured = [title boundingRectWithSize:CGSizeMake(layout_width, layout_height)
                                              options:options context:nil];
        const CGFloat block_height = MIN(ceil(measured.size.height), layout_height);
        const CGFloat top = subtitle ? MAX(0, height * 0.92 - block_height) : (height - block_height) / 2;

        CGColorSpaceRef color_space = CGColorSpaceCreateDeviceRGB();
        CGContextRef context = CGBitmapContextCreate(pixels, width, height, 8, (size_t)width * 4, color_space,
            kCGImageAlphaPremultipliedLast | kCGBitmapByteOrder32Big);
        CGColorSpaceRelease(color_space);
        if (!context) return false;
        CGContextTranslateCTM(context, 0, height);
        CGContextScaleCTM(context, 1, -1);
        UIGraphicsPushContext(context);
        [title drawWithRect:CGRectMake(horizontal_margin, top, layout_width, block_height)
                    options:options context:nil];
        UIGraphicsPopContext();
        CGContextRelease(context);

        bounds[0] = MIN(ceil(measured.size.width), layout_width);
        bounds[1] = block_height;
        bounds[2] = top;
        return true;
    }
}
