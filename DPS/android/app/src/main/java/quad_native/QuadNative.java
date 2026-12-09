package quad_native;

import android.view.Surface;

// JNI 回调集中放在这个包里：Java 侧只需要 main 活动与这几个 native 声明，
// 真正的实现在 Rust 的 cdylib（libdps_ui.so）里。
public class QuadNative {
    // 由 miniquad 的 android 后端实现
    public native static void initializeContext(Object activity);
    public native static void releaseContext();

    public native static void activityOnCreate(Object activity);
    public native static void activityOnResume();
    public native static void activityOnPause();
    public native static void activityOnDestroy();

    public native static void surfaceOnSurfaceCreated(Surface surface);
    public native static void surfaceOnSurfaceDestroyed(Surface surface);
    public native static void surfaceOnSurfaceChanged(Surface surface, int width, int height);
    public native static void surfaceOnTouch(int id, int phase, float x, float y, long time);
    public native static void surfaceOnKeyDown(int keycode);
    public native static void surfaceOnKeyUp(int keycode);
    public native static void surfaceOnCharacter(int character);

    // 由 dps-ui 实现
    public native static void libActivityOnPause();
    public native static void libActivityOnResume();
    public native static void libActivityOnWindowFocusChanged(boolean hasFocus);
    public native static void libActivityOnDestroy();

    public native static void setDataPath(String path);
    public native static void setTempDir(String path);
    public native static void setDpi(int dpi);
    public native static void setChosenFile(String file);
    public native static void markImport();
    public native static void markImportRespack();
    public native static void setInputText(String text);
}
