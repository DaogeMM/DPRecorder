package cn.daoge.dps;

import android.app.Activity;
import android.content.Intent;
import android.os.Bundle;

/**
 * 系统「用 DPSimulator 打开」/「分享到 DPSimulator」的转交入口。
 *
 * <p>每个子类在清单里注册自己的 intent-filter 与标题，「打开方式」列表里就多出一个带名字的选项；
 * 收到文件后不在这里处理，原样转交 {@link MainActivity}——复制、解压、写数据都在那边做，
 * 这里只负责把「按哪种方式导入」传过去，然后立刻结束，不在后台留一个空活动。
 */
public abstract class ImportTarget extends Activity {
    /** 转交 MainActivity 的额外参数：按哪种方式导入。 */
    static final String EXTRA_IMPORT_MODE = "cn.daoge.dps.IMPORT_MODE";
    static final String MODE_CHART = "chart";
    static final String MODE_RESPAK = "respack";

    /** 子类声明这个入口代表哪种导入方式。 */
    abstract String importMode();

    @Override
    protected void onCreate(Bundle savedInstanceState) {
        super.onCreate(savedInstanceState);

        Intent src = getIntent();
        Intent fwd = new Intent(src);
        fwd.setClass(this, MainActivity.class);
        fwd.putExtra(EXTRA_IMPORT_MODE, importMode());
        // 文件 Uri 的读取授权发给的是整个应用，转发时把 ClipData 与读取标志一起带上，
        // 免得个别 ROM 在换了入口 Activity 之后把授权当成失效。
        fwd.setClipData(src.getClipData());
        fwd.addFlags(Intent.FLAG_GRANT_READ_URI_PERMISSION);
        startActivity(fwd);
        finish();
    }
}
