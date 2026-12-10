package cn.daoge.dps;

/** 「打开方式」里的「导入为资源包」：把 .zip 当皮肤/资源包导入。 */
public class ImportRespackActivity extends ImportTarget {
    @Override
    String importMode() {
        return MODE_RESPAK;
    }
}
