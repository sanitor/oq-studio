package org.openquartz.studio;

import android.app.Activity;
import android.app.Dialog;
import android.content.pm.ActivityInfo;
import android.graphics.PixelFormat;
import android.view.Gravity;
import android.view.Surface;
import android.view.SurfaceHolder;
import android.view.SurfaceView;
import android.view.Window;
import android.view.WindowManager;

public final class StudioHdrWindow {
    private static Dialog dialog;
    private static volatile Surface surface;
    private static volatile boolean displayHdr;
    private static volatile float headroom = 1.0f;

    private StudioHdrWindow() {}

    public static void setVisible(Activity activity, boolean visible) {
        activity.runOnUiThread(() -> {
            if (!visible) {
                if (dialog != null) dialog.dismiss();
                dialog = null;
                surface = null;
                return;
            }
            if (dialog != null || activity.isFinishing()) return;
            Dialog monitor = new Dialog(activity);
            monitor.requestWindowFeature(Window.FEATURE_NO_TITLE);
            monitor.setCancelable(false);
            SurfaceView view = new SurfaceView(activity);
            view.setContentDescription("OpenQuartz Studio program monitor");
            view.getHolder().addCallback(new SurfaceHolder.Callback() {
                @Override public void surfaceCreated(SurfaceHolder holder) { surface = holder.getSurface(); }
                @Override public void surfaceChanged(SurfaceHolder holder, int format, int width, int height) {
                    surface = holder.getSurface();
                }
                @Override public void surfaceDestroyed(SurfaceHolder holder) { surface = null; }
            });
            monitor.setContentView(view);
            Window window = monitor.getWindow();
            if (window == null) return;
            android.view.Display.HdrCapabilities hdr = activity.getWindowManager().getDefaultDisplay().getHdrCapabilities();
            displayHdr = hdr.getSupportedHdrTypes().length > 0;
            float maximum = hdr.getDesiredMaxLuminance();
            headroom = displayHdr && maximum > 203.0f ? Math.min(12.0f, maximum / 203.0f) : 1.0f;
            window.setColorMode(displayHdr ? ActivityInfo.COLOR_MODE_HDR : ActivityInfo.COLOR_MODE_DEFAULT);
            view.getHolder().setFormat(displayHdr ? PixelFormat.RGBA_F16 : PixelFormat.OPAQUE);
            window.clearFlags(WindowManager.LayoutParams.FLAG_DIM_BEHIND);
            window.addFlags(WindowManager.LayoutParams.FLAG_NOT_FOCUSABLE | WindowManager.LayoutParams.FLAG_NOT_TOUCHABLE);
            window.setGravity(Gravity.TOP | Gravity.RIGHT);
            monitor.show();
            android.util.DisplayMetrics metrics = activity.getResources().getDisplayMetrics();
            int width = Math.max(180, metrics.widthPixels * 32 / 100);
            window.setLayout(width, Math.max(100, width * 9 / 16));
            dialog = monitor;
        });
    }

    public static Surface surface() {
        Surface current = surface;
        return current != null && current.isValid() ? current : null;
    }

    public static float headroom() { return displayHdr ? headroom : 1.0f; }
}
