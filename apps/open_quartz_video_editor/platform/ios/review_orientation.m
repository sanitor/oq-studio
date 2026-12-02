#import <UIKit/UIKit.h>

bool oq_ios_supports_review_orientation(void *view_handle, bool landscape) {
    UIView *view = (__bridge UIView *)view_handle;
    UIInterfaceOrientationMask allowed = [UIApplication.sharedApplication supportedInterfaceOrientationsForWindow:view.window];
    UIInterfaceOrientationMask desired = landscape ? UIInterfaceOrientationMaskLandscape : UIInterfaceOrientationMaskPortrait;
    return (allowed & desired) != 0;
}

void oq_ios_request_review_orientation(void *view_handle, bool landscape) {
    UIView *view = (__bridge UIView *)view_handle;
    UIWindow *window = view.window;
    UIWindowScene *scene = window.windowScene;
    if (!scene) return;
    [window.rootViewController setNeedsUpdateOfSupportedInterfaceOrientations];
    UIInterfaceOrientationMask mask = landscape ? UIInterfaceOrientationMaskLandscape : UIInterfaceOrientationMaskPortrait;
    UIWindowSceneGeometryPreferencesIOS *geometry =
        [[UIWindowSceneGeometryPreferencesIOS alloc] initWithInterfaceOrientations:mask];
    [scene requestGeometryUpdateWithPreferences:geometry errorHandler:nil];
}
