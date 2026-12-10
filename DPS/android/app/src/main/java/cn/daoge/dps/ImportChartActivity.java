package cn.daoge.dps;

/** 「打开方式」里的「导入为谱面」：把 .pez / .zip 当谱面包导入。 */
public class ImportChartActivity extends ImportTarget {
    @Override
    String importMode() {
        return MODE_CHART;
    }
}
