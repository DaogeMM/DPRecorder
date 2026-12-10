package cn.daoge.dps;

import javax.microedition.khronos.opengles.GL10;

import java.io.File;
import java.io.FileOutputStream;
import java.io.InputStream;

import android.app.Activity;
import android.app.AlertDialog;
import android.content.ClipData;
import android.content.ClipboardManager;
import android.content.Context;
import android.content.DialogInterface;
import android.content.Intent;
import android.database.Cursor;
import android.media.AudioManager;
import android.net.Uri;
import android.os.Build;
import android.os.Bundle;
import android.provider.OpenableColumns;
import android.text.InputType;
import android.util.Log;
import android.view.KeyEvent;
import android.view.MotionEvent;
import android.view.Surface;
import android.view.SurfaceHolder;
import android.view.SurfaceView;
import android.view.View;
import android.view.Window;
import android.view.WindowManager.LayoutParams;
import android.view.inputmethod.InputMethodManager;
import android.widget.EditText;

import quad_native.QuadNative;

class QuadSurface
    extends SurfaceView
    implements View.OnTouchListener, View.OnKeyListener, SurfaceHolder.Callback {

    public QuadSurface(Context context) {
        super(context);
        getHolder().addCallback(this);
        setFocusable(true);
        setFocusableInTouchMode(true);
        requestFocus();
        setOnTouchListener(this);
        setOnKeyListener(this);
    }

    @Override
    public void surfaceCreated(SurfaceHolder holder) {
        QuadNative.surfaceOnSurfaceCreated(holder.getSurface());
    }

    @Override
    public void surfaceDestroyed(SurfaceHolder holder) {
        QuadNative.surfaceOnSurfaceDestroyed(holder.getSurface());
    }

    @Override
    public void surfaceChanged(SurfaceHolder holder, int format, int width, int height) {
        QuadNative.surfaceOnSurfaceChanged(holder.getSurface(), width, height);
    }

    @Override
    public boolean onTouch(View v, MotionEvent event) {
        int pointerCount = event.getPointerCount();
        int action = event.getActionMasked();

        switch (action) {
            case MotionEvent.ACTION_MOVE: {
                for (int i = 0; i < pointerCount; i++) {
                    QuadNative.surfaceOnTouch(event.getPointerId(i), 0, event.getX(i), event.getY(i), event.getEventTime());
                }
                break;
            }
            case MotionEvent.ACTION_UP: {
                QuadNative.surfaceOnTouch(event.getPointerId(0), 1, event.getX(0), event.getY(0), event.getEventTime());
                break;
            }
            case MotionEvent.ACTION_DOWN: {
                QuadNative.surfaceOnTouch(event.getPointerId(0), 2, event.getX(0), event.getY(0), event.getEventTime());
                break;
            }
            case MotionEvent.ACTION_POINTER_UP: {
                int index = event.getActionIndex();
                QuadNative.surfaceOnTouch(event.getPointerId(index), 1, event.getX(index), event.getY(index), event.getEventTime());
                break;
            }
            case MotionEvent.ACTION_POINTER_DOWN: {
                int index = event.getActionIndex();
                QuadNative.surfaceOnTouch(event.getPointerId(index), 2, event.getX(index), event.getY(index), event.getEventTime());
                break;
            }
            case MotionEvent.ACTION_CANCEL: {
                for (int i = 0; i < pointerCount; i++) {
                    QuadNative.surfaceOnTouch(event.getPointerId(i), 3, event.getX(i), event.getY(i), event.getEventTime());
                }
                break;
            }
            default:
                break;
        }

        return true;
    }

    /**
     * 音量键：游戏音频走 oboe，输出在 STREAM_MUSIC 上，所以这里按音乐流调音量并带上系统音量条。
     * 调完把事件吞掉 —— 交给下面那套 surfaceOnKeyDown 会变成普通按键，系统音量条也就永远不出来。
     *
     * @return 是音量键并已处理时返回 true
     */
    private boolean handleVolumeKey(int keyCode, KeyEvent event) {
        if (keyCode != KeyEvent.KEYCODE_VOLUME_UP
                && keyCode != KeyEvent.KEYCODE_VOLUME_DOWN
                && keyCode != KeyEvent.KEYCODE_VOLUME_MUTE) {
            return false;
        }
        // 长按时系统会连续派发 ACTION_DOWN（repeatCount 递增），逐次调整就能像系统那样一直加减。
        if (event.getAction() == KeyEvent.ACTION_DOWN) {
            Integer direction = null;
            if (keyCode == KeyEvent.KEYCODE_VOLUME_UP) {
                direction = AudioManager.ADJUST_RAISE;
            } else if (keyCode == KeyEvent.KEYCODE_VOLUME_DOWN) {
                direction = AudioManager.ADJUST_LOWER;
            } else if (keyCode == KeyEvent.KEYCODE_VOLUME_MUTE) {
                direction = AudioManager.ADJUST_TOGGLE_MUTE;
            }
            AudioManager audio = (AudioManager) getContext().getSystemService(Context.AUDIO_SERVICE);
            if (audio != null && direction != null) {
                audio.adjustStreamVolume(AudioManager.STREAM_MUSIC, direction, AudioManager.FLAG_SHOW_UI);
            }
        }
        return true;
    }

    @SuppressWarnings("deprecation")
    @Override
    public boolean onKey(View v, int keyCode, KeyEvent event) {
        if (handleVolumeKey(keyCode, event)) {
            return true;
        }

        if (event.getAction() == KeyEvent.ACTION_DOWN && keyCode != 0) {
            QuadNative.surfaceOnKeyDown(keyCode);
        }

        if (event.getAction() == KeyEvent.ACTION_UP && keyCode != 0) {
            QuadNative.surfaceOnKeyUp(keyCode);
        }

        if (event.getAction() == KeyEvent.ACTION_UP || event.getAction() == KeyEvent.ACTION_MULTIPLE) {
            int character = event.getUnicodeChar();
            if (character == 0) {
                String characters = event.getCharacters();
                if (characters != null && characters.length() > 0) {
                    character = characters.charAt(0);
                }
            }
            if (character != 0) {
                QuadNative.surfaceOnCharacter(character);
            }
        }

        return true;
    }
}

public class MainActivity extends Activity {
    static {
        System.loadLibrary("dps_ui");
    }

    private QuadSurface view;

    /** 打开系统文件选择器的请求码（`chooseFile()` 用）。 */
    private static final int REQ_CHOOSE_FILE = 0x0F11;

    @Override
    public void onCreate(Bundle savedInstanceState) {
        super.onCreate(savedInstanceState);

        requestWindowFeature(Window.FEATURE_NO_TITLE);
        getWindow().addFlags(LayoutParams.FLAG_KEEP_SCREEN_ON);

        view = new QuadSurface(this);
        setContentView(view);
        // 系统音量条与耳机按键都按音乐流调，和 oboe 的输出流保持一致。
        setVolumeControlStream(AudioManager.STREAM_MUSIC);

        QuadNative.initializeContext(this);
        QuadNative.setDataPath(getFilesDir().getAbsolutePath());
        QuadNative.setTempDir(getCacheDir().getAbsolutePath());
        QuadNative.setDpi(getResources().getDisplayMetrics().densityDpi);

        QuadNative.activityOnCreate(this);

        // 冷启动就是这么进来的：用户从文件管理器点了 .pez / .zip（经 ImportChart/Respack 转交），
        // 直接把那份文件喂给导入流程。
        handleImportIntent(getIntent());
    }

    /**
     * Rust 侧 `dps::scene::request_input*` 的落点：弹一个带输入框的对话框，确定后回传 `setInputText`。
     * 取消就什么都不回传 —— 挂着的请求会在下一次输入时被覆盖。
     */
    public void inputText(final String text, final boolean isPassword, final String title, final String hint) {
        runOnUiThread(new Runnable() {
            @Override
            public void run() {
                final EditText edit = new EditText(MainActivity.this);
                edit.setText(text);
                edit.setSingleLine(true);
                if (hint != null && !hint.isEmpty()) {
                    edit.setHint(hint);
                }
                if (isPassword) {
                    edit.setInputType(InputType.TYPE_CLASS_TEXT | InputType.TYPE_TEXT_VARIATION_PASSWORD);
                } else {
                    edit.setInputType(InputType.TYPE_CLASS_TEXT);
                }
                edit.setSelection(edit.getText().length());
                new AlertDialog.Builder(MainActivity.this)
                        .setTitle(title)
                        .setView(edit)
                        .setPositiveButton(android.R.string.ok, new DialogInterface.OnClickListener() {
                            @Override
                            public void onClick(DialogInterface dialog, int which) {
                                QuadNative.setInputText(edit.getText().toString());
                            }
                        })
                        .setNegativeButton(android.R.string.cancel, null)
                        .show();
            }
        });
    }

    /** Rust 侧 `open_url` 的落点：交给系统浏览器/对应应用打开。 */
    public void openUrl(final String url) {
        runOnUiThread(new Runnable() {
            @Override
            public void run() {
                try {
                    startActivity(new Intent(Intent.ACTION_VIEW, Uri.parse(url)));
                } catch (Exception e) {
                    Log.w("SAPP", "openUrl: " + e);
                }
            }
        });
    }

    /** 防沉迷（Rust 侧只有 feature=aa 才会调）。这里留个空实现，免得反射拿到空 MethodID。 */
    public void antiAddiction(String action, String arg) {
    }

    /**
     * Rust 侧 `dps::scene::request_file` 通过 JNI 反射调用这个方法（导入谱面、导入皮肤包、换头像）。
     * 这里只负责把系统选择器的结果落成一个真实路径再回传，选什么由 Rust 侧自己判断。
     */
    public void chooseFile() {
        runOnUiThread(new Runnable() {
            @Override
            public void run() {
                Intent intent = new Intent(Intent.ACTION_OPEN_DOCUMENT);
                intent.addCategory(Intent.CATEGORY_OPENABLE);
                // 不按类型过滤：很多文件管理器给 .pez 报的是 application/octet-stream，
                // 甚至干脆报 */*，限死 MIME 反而会把要导入的包挡在外面。
                intent.setType("*/*");
                startActivityForResult(intent, REQ_CHOOSE_FILE);
            }
        });
    }

    @Override
    protected void onActivityResult(int requestCode, int resultCode, Intent data) {
        super.onActivityResult(requestCode, resultCode, data);
        if (requestCode != REQ_CHOOSE_FILE) {
            return;
        }
        if (resultCode != RESULT_OK || data == null || data.getData() == null) {
            // 取消/失败都不回传：Rust 侧的 CHOSEN_FILE 只等「有文件」的那一次，
            // 这里什么都不做就等于让请求继续挂着，下次点导入再覆盖。
            return;
        }
        copyAndImport(data.getData(), false, false);
    }

    @Override
    protected void onNewIntent(Intent intent) {
        super.onNewIntent(intent);
        setIntent(intent);
        handleImportIntent(intent);
    }

    /**
     * 处理带文件的 intent：两个「打开方式」入口（导入为谱面 / 导入为资源包）会在 extra 里写明
     * 模式，这里按模式把文件复制进缓存再通知 Rust；没有模式的（旧入口 / 直接 VIEW）按导入谱面。
     */
    private void handleImportIntent(Intent intent) {
        if (intent == null) {
            return;
        }
        boolean respack = ImportTarget.MODE_RESPAK.equals(intent.getStringExtra(ImportTarget.EXTRA_IMPORT_MODE));
        Uri uri = null;
        String action = intent.getAction();
        if (Intent.ACTION_VIEW.equals(action)) {
            uri = intent.getData();
        } else if (Intent.ACTION_SEND.equals(action)) {
            uri = intent.getParcelableExtra(Intent.EXTRA_STREAM);
        }
        if (uri == null) {
            return;
        }
        copyAndImport(uri, true, respack);
    }

    /**
     * 复制 Uri 到缓存再通知 Rust 侧，复制放在后台线程：谱面包动辄几十 MB，卡在 UI 线程会 ANR。
     * 先 mark 再 setChosenFile：Rust 侧看到路径时就已经有「按哪种方式导入」的意图。
     */
    private void copyAndImport(final Uri uri, final boolean markImport, final boolean respack) {
        new Thread(new Runnable() {
            @Override
            public void run() {
                final String path = copyToCache(uri);
                if (path == null) {
                    Log.w("SAPP", "copyAndImport: 无法把 " + uri + " 复制到缓存");
                    return;
                }
                runOnUiThread(new Runnable() {
                    @Override
                    public void run() {
                        if (markImport) {
                            if (respack) {
                                QuadNative.markImportRespack();
                            } else {
                                QuadNative.markImport();
                            }
                        }
                        QuadNative.setChosenFile(path);
                    }
                });
            }
        }).start();
    }

    /**
     * 把 content:// 之类的 Uri 复制进 cache/chosen/<时间戳>/<原名>，返回真实路径。
     * Rust 侧按普通文件路径读，`import_chart` 再用 zip 解压，扩展名无所谓。
     */
    private String copyToCache(Uri uri) {
        InputStream in = null;
        FileOutputStream out = null;
        try {
            String name = displayName(uri);
            File dir = new File(getCacheDir(), "chosen/" + System.currentTimeMillis());
            if (!dir.exists() && !dir.mkdirs()) {
                return null;
            }
            File dst = new File(dir, name);
            in = getContentResolver().openInputStream(uri);
            if (in == null) {
                return null;
            }
            out = new FileOutputStream(dst);
            byte[] buf = new byte[8192];
            int n;
            while ((n = in.read(buf)) > 0) {
                out.write(buf, 0, n);
            }
            out.flush();
            return dst.getAbsolutePath();
        } catch (Exception e) {
            Log.w("SAPP", "copyToCache: " + e);
            return null;
        } finally {
            if (in != null) {
                try { in.close(); } catch (Exception ignored) { }
            }
            if (out != null) {
                try { out.close(); } catch (Exception ignored) { }
            }
        }
    }

    /** 取文件显示名；拿不到就用 Uri 的最后一段，兜底防止空名/带斜杠。 */
    private String displayName(Uri uri) {
        String name = null;
        Cursor cursor = null;
        try {
            cursor = getContentResolver().query(uri, new String[]{OpenableColumns.DISPLAY_NAME}, null, null, null);
            if (cursor != null && cursor.moveToFirst()) {
                int index = cursor.getColumnIndex(OpenableColumns.DISPLAY_NAME);
                if (index >= 0) {
                    name = cursor.getString(index);
                }
            }
        } catch (Exception ignored) {
        } finally {
            if (cursor != null) {
                cursor.close();
            }
        }
        if (name == null || name.isEmpty()) {
            name = uri.getLastPathSegment();
        }
        if (name == null || name.isEmpty()) {
            name = "imported.pez";
        }
        // 名字里带路径分隔符会让 File 拼到队列目录之外，直接替换掉。
        return name.replace('/', '_').replace('\\', '_');
    }

    @Override
    protected void onResume() {
        super.onResume();
        QuadNative.activityOnResume();
        QuadNative.libActivityOnResume();
    }

    @Override
    protected void onPause() {
        super.onPause();
        QuadNative.libActivityOnPause();
        QuadNative.activityOnPause();
    }

    @Override
    protected void onDestroy() {
        super.onDestroy();
        QuadNative.libActivityOnDestroy();
        QuadNative.activityOnDestroy();
    }

    @Override
    public void onWindowFocusChanged(boolean hasFocus) {
        super.onWindowFocusChanged(hasFocus);
        QuadNative.libActivityOnWindowFocusChanged(hasFocus);
    }

    @Override
    public void onBackPressed() {
        Log.w("SAPP", "onBackPressed");
        super.onBackPressed();
    }

    // Window.setDecorFitsSystemWindows 是 API 30 才有的方法，直接调用会在 Android 8~10 上
    // 抛 NoSuchMethodError 把程序带崩；旧系统退回 SYSTEM_UI_FLAG 的全屏写法。
    public void setFullScreen(final boolean fullscreen) {
        runOnUiThread(new Runnable() {
            @Override
            public void run() {
                View decorView = getWindow().getDecorView();
                if (fullscreen) {
                    getWindow().setFlags(LayoutParams.FLAG_LAYOUT_NO_LIMITS, LayoutParams.FLAG_LAYOUT_NO_LIMITS);
                    if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.P) {
                        getWindow().getAttributes().layoutInDisplayCutoutMode = LayoutParams.LAYOUT_IN_DISPLAY_CUTOUT_MODE_SHORT_EDGES;
                    }
                    if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.R) {
                        getWindow().setDecorFitsSystemWindows(false);
                    } else {
                        decorView.setSystemUiVisibility(View.SYSTEM_UI_FLAG_IMMERSIVE_STICKY
                                | View.SYSTEM_UI_FLAG_LAYOUT_STABLE
                                | View.SYSTEM_UI_FLAG_LAYOUT_HIDE_NAVIGATION
                                | View.SYSTEM_UI_FLAG_LAYOUT_FULLSCREEN
                                | View.SYSTEM_UI_FLAG_HIDE_NAVIGATION
                                | View.SYSTEM_UI_FLAG_FULLSCREEN);
                    }
                } else {
                    if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.R) {
                        getWindow().setDecorFitsSystemWindows(true);
                    } else {
                        decorView.setSystemUiVisibility(View.SYSTEM_UI_FLAG_LAYOUT_STABLE);
                    }
                }
            }
        });
    }

    public void showKeyboard(final boolean show) {
        runOnUiThread(new Runnable() {
            @Override
            public void run() {
                InputMethodManager imm = (InputMethodManager) getSystemService(Context.INPUT_METHOD_SERVICE);
                if (show) {
                    imm.showSoftInput(view, 0);
                } else {
                    imm.hideSoftInputFromWindow(view.getWindowToken(), 0);
                }
            }
        });
    }

    public void copy(String text) {
        ClipboardManager cm = (ClipboardManager) getSystemService(Context.CLIPBOARD_SERVICE);
        cm.setPrimaryClip(ClipData.newPlainText("text", text));
    }
}
