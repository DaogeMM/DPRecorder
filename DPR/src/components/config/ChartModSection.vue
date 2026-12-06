<script setup lang="ts">
import { toRefs } from 'vue';
import { useI18n } from 'vue-i18n';

import { RULES } from '../../common';
import { useConfigUi } from '../../config/uiContext';
import { DEFAULT_RENDER_CONFIG } from '../../model';

import CfgField from '../CfgField.vue';
import CfgSwitch from '../CfgSwitch.vue';
import PhiSection from '../PhiSection.vue';
import PhiSubMenu from '../PhiSubMenu.vue';

const { t } = useI18n();

// 分区组件：界面状态由 ConfigView 用 `provideConfigUi(ui)` 提供，这里取的是同一份 reactive 对象，
// 不复制、不重建 —— 抽出来只是让单个文件小一点，字段名与搬走之前完全一致。
const ui = useConfigUi();
if (!ui) throw new Error('ChartModSection 需要 ConfigView 提供的配置界面状态');
const {
  pureConfigChart, pureConfigChartSideLines, pureConfigChartNoise, pureConfigChartLineY,
  pureConfigChartSpeed, pureConfigChartSideX, pureConfigChartAngle, pureConfigChartNoiseHeight,
  pureConfigChartNoiseWidth, pureConfigChartNoiseTime, pureConfigChartNoiseDelay,
  chartModHide, rotaryChart, rotaryChartSpeed, rotaryChartRadius, rotaryChartOverlap,
  rotaryChartArc, rotaryChartOffset, sweepChart, sweepChartSpeed, sweepChartSafe,
  sweepChartFade, sweepChartWindow, sweepChartEarlyAlpha, sweepChartHintDirection,
  chartModArrange, chartModArrangeGap, chartModArrangeLineY, chartModArrangeSpeed,
  chartModReplace, chartModReplaceTap, chartModReplaceDrag, chartModReplaceHold, chartModReplaceFlick,
  chartModRandom, chartModRandomSpeed, chartModRandomSpeedMin, chartModRandomSpeedMax,
  chartModRandomPos, chartModRandomPosRange, chartModSpreadHold, chartModSpreadHoldNoteType,
  chartModSpreadHoldInterval, chartModExtendHold, chartModExtendHoldBlank,
  chartModCopy, chartModCopyTimes, chartModCopyOffset,
} = toRefs(ui);

// 落地次序（齿轮左边的数字）由父组件统一维护，这里只负责显示。
defineProps<{ chartModIndex: (key: string) => number | undefined }>();
</script>

<template>
  <PhiSection id="sec-chart-mod" :title="t('title.chart-mod')">
    <div class="cfg-grid">
      <!-- 「纯配置谱面」：把判定线的移动 / 旋转 / 消失 / 速度拍平成常量，只保留每个按键在屏幕上的
           横向位置；判定时刻接近竖直的按键另分到左右两条竖判定线上；判定时刻落在噪域里的按键
           在它周围长出一块噪域矩形。开关与它的参数（判定线高度 / 按键流速 / 竖判定线的两个参数 /
           按键噪域与它的四个参数：矩形高度 / 矩形宽度 / 时间窗 / 延后视窗）同处这一个齿轮弹窗里。 -->
      <PhiSubMenu field="pureConfigChart" :default-value="DEFAULT_RENDER_CONFIG.pureConfigChart" id="sec3-pure-config" :label="t('pure-config-chart')" :tip="t('pure-config-chart-tip')" v-model="pureConfigChart">
        <div class="cfg-grid">
          <CfgSwitch field="pureConfigChartSideLines" v-model="pureConfigChartSideLines" />
          <CfgSwitch field="pureConfigChartNoise" v-model="pureConfigChartNoise" />
          <CfgField field="pureConfigChartLineY"><v-text-field density="compact" hide-details="auto" v-model="pureConfigChartLineY" type="number" :rules="[RULES.notEmpty, RULES.alpha01]"></v-text-field></CfgField>
          <CfgField field="pureConfigChartSpeed"><v-text-field density="compact" hide-details="auto" v-model="pureConfigChartSpeed" type="number" :rules="[RULES.notEmpty, RULES.positive]"></v-text-field></CfgField>
          <CfgField field="pureConfigChartSideX"><v-text-field density="compact" hide-details="auto" :disabled="!pureConfigChartSideLines" v-model="pureConfigChartSideX" type="number" :rules="[RULES.notEmpty, RULES.alpha01]"></v-text-field></CfgField>
          <CfgField field="pureConfigChartAngle"><v-text-field density="compact" hide-details="auto" :disabled="!pureConfigChartSideLines" v-model="pureConfigChartAngle" type="number" :rules="[RULES.notEmpty, RULES.positiveOrZero, RULES.less100]"></v-text-field></CfgField>
          <CfgField field="pureConfigChartNoiseHeight"><v-text-field density="compact" hide-details="auto" :disabled="!pureConfigChartNoise" v-model="pureConfigChartNoiseHeight" type="number" :rules="[RULES.notEmpty, RULES.positiveOrZero]"></v-text-field></CfgField>
          <CfgField field="pureConfigChartNoiseWidth"><v-text-field density="compact" hide-details="auto" :disabled="!pureConfigChartNoise" v-model="pureConfigChartNoiseWidth" type="number" :rules="[RULES.notEmpty, RULES.positiveOrZero]"></v-text-field></CfgField>
          <CfgField field="pureConfigChartNoiseTime"><v-text-field density="compact" hide-details="auto" :disabled="!pureConfigChartNoise" v-model="pureConfigChartNoiseTime" type="number" :rules="[RULES.notEmpty, RULES.positiveOrZero]"></v-text-field></CfgField>
          <CfgField field="pureConfigChartNoiseDelay"><v-text-field density="compact" hide-details="auto" :disabled="!pureConfigChartNoise" v-model="pureConfigChartNoiseDelay" type="number" :rules="[RULES.notEmpty, RULES.positiveOrZero]"></v-text-field></CfgField>
        </div>
      </PhiSubMenu>
      <!-- 「隐藏按键」：按键整颗不画出来，判定照常按时间那条链路走（不搬 modify 的隐藏机制，
           而是在渲染前给按键打一个「不画」的标记）。没有齿轮、也没有序号 —— 它是单独一类，
           与纯配置谱面 / 定轨谱面 / 旋转式谱面 / 陈列按键 / 按键那一类互斥。 -->
      <CfgSwitch field="chartModHide" v-model="chartModHide" />
      <!-- 「旋转式谱面」：把整张谱面盘成一个圆 —— 每个按键按自己的判定时刻钉在圆周上，一条穿过圆心的
            长判定线以固定角速度扫过它们（见 dps 的 `core::rotary`）。它也是单独一类，与纯配置谱面 /
            定轨谱面 / 隐藏按键 / 陈列按键 / 固定流速 / 按键那一类互斥（规则见 `config/chartModOrder`）。
            参数：角速度（度/秒，负数反向）/ 圆半径 / 允许重叠 / 同一时刻的多押按键沿半径的层间距。 -->
      <PhiSubMenu field="rotaryChart" :default-value="DEFAULT_RENDER_CONFIG.rotaryChart" id="sec3-rotary-chart" :label="t('rotary-chart')" :tip="t('rotary-chart-tip')" v-model="rotaryChart">
        <div class="cfg-grid">
          <CfgField field="rotaryChartSpeed"><v-text-field density="compact" hide-details="auto" v-model="rotaryChartSpeed" type="number" :rules="[RULES.notEmpty, RULES.number]"></v-text-field></CfgField>
          <CfgField field="rotaryChartRadius"><v-text-field density="compact" hide-details="auto" v-model="rotaryChartRadius" type="number" :rules="[RULES.notEmpty, RULES.positive]"></v-text-field></CfgField>
                          <CfgSwitch field="rotaryChartOverlap" v-model="rotaryChartOverlap" />
            <CfgSwitch field="rotaryChartArc" v-model="rotaryChartArc" />
          <CfgField field="rotaryChartOffset"><v-text-field density="compact" hide-details="auto" :disabled="rotaryChartOverlap" v-model="rotaryChartOffset" type="number" :rules="[RULES.notEmpty, RULES.positiveOrZero]"></v-text-field></CfgField>
        </div>
      </PhiSubMenu>
      <!-- 「扫线式谱面」：按键留在原来的横坐标上，一条横贯屏幕的判定线沿纵向来回扫过它们 —— 扫到某颗
            按键的纵坐标时正好是它的判定时刻（见 dps 的 `core::sweep`）。同样是单独一类，与上面
            那几类互斥。参数：扫动速度（屏幕高度/秒）/ 安全区（占屏高的比例，两条半透明判定线标出
            折返位置）/ 浮现开始（判定前几轮开始淡入）/ 浮现结束（判定前几轮完全显现，也是可见范围）/
            双押提示方向（开着时按键皮肤跟着扫向走：往下扫的那一趟用多押版，关掉后与普通谱面一样
            只看多押提示）；提前露出、属于另一扫向的按键先半透明，掉头后恢复。 -->
      <PhiSubMenu field="sweepChart" :default-value="DEFAULT_RENDER_CONFIG.sweepChart" id="sec3-sweep-chart" :label="t('sweep-chart')" :tip="t('sweep-chart-tip')" v-model="sweepChart">
        <div class="cfg-grid">
          <CfgField field="sweepChartSpeed"><v-text-field density="compact" hide-details="auto" v-model="sweepChartSpeed" type="number" :rules="[RULES.notEmpty, RULES.positive]"></v-text-field></CfgField>
          <CfgField field="sweepChartSafe"><v-text-field density="compact" hide-details="auto" v-model="sweepChartSafe" type="number" :rules="[RULES.notEmpty, RULES.alpha01]"></v-text-field></CfgField>
          <CfgField field="sweepChartFade"><v-text-field density="compact" hide-details="auto" v-model="sweepChartFade" type="number" :rules="[RULES.notEmpty, RULES.alpha01]"></v-text-field></CfgField>
          <CfgField field="sweepChartWindow"><v-text-field density="compact" hide-details="auto" v-model="sweepChartWindow" type="number" :rules="[RULES.notEmpty, RULES.alpha01]"></v-text-field></CfgField>
          <CfgField field="sweepChartEarlyAlpha"><v-text-field density="compact" hide-details="auto" v-model="sweepChartEarlyAlpha" type="number" :rules="[RULES.notEmpty, RULES.alpha01]"></v-text-field></CfgField>
          <CfgSwitch field="sweepChartHintDirection" v-model="sweepChartHintDirection" />
        </div>
      </PhiSubMenu>
      <!-- 「陈列按键」会把整张谱面收到一条基准线上，等于重排一遍，所以它和纯配置谱面 / 定轨
           谱面 / 隐藏按键 / 旋转式谱面 / 扫线式谱面 / 固定流速一样是单独一类：没有序号，与上面那几类互斥
           （见本分区开头的注释）。 -->
      <!-- 再往后是按键那六个功能（见 dps 的 `core::chart_mod`），各占一个齿轮弹窗、开关就是齿轮
           左边那个 ✅/❌。它们可以同时开，齿轮左边那个数字是这一次转换里的落地次序（1 = 最先落地），
           顺序就是勾选的先后，见本分区开头的注释。 -->
      <PhiSubMenu field="chartModArrange" :default-value="DEFAULT_RENDER_CONFIG.chartModArrange" id="sec3-chart-mod-arrange" :label="t('chart-mod-arrange')" :tip="t('chart-mod-arrange-tip')" v-model="chartModArrange">
        <div class="cfg-grid">
          <CfgField field="chartModArrangeGap"><v-text-field density="compact" hide-details="auto" v-model="chartModArrangeGap" type="number" :rules="[RULES.notEmpty, RULES.positiveOrZero]"></v-text-field></CfgField>
          <CfgField field="chartModArrangeLineY"><v-text-field density="compact" hide-details="auto" v-model="chartModArrangeLineY" type="number" :rules="[RULES.notEmpty, RULES.alpha01]"></v-text-field></CfgField>
          <CfgField field="chartModArrangeSpeed" :label="t('chart-mod-arrange-speed')" :tip="t('chart-mod-arrange-speed-tip')"><v-text-field density="compact" hide-details="auto" v-model="chartModArrangeSpeed" type="number" :rules="[RULES.notEmpty, RULES.positive]"></v-text-field></CfgField>
        </div>
      </PhiSubMenu>
      <!-- 「按键替换」是四组映射：每种源键型各一个下拉框，选成它自己就等于不动。 -->
      <PhiSubMenu field="chartModReplace" :default-value="DEFAULT_RENDER_CONFIG.chartModReplace" id="sec3-chart-mod-replace" :label="t('chart-mod-replace')" :tip="t('chart-mod-replace-tip')" :badge="chartModIndex('replace')" v-model="chartModReplace">
        <div class="cfg-grid">
          <CfgField :label="t('note-types').split(',')[0]" field="chartModReplaceTap" :tip="t('chart-mod-replace-row-tip')"><v-autocomplete density="compact" hide-details="auto" :items="t('note-types').split(',')" :rules="[RULES.notEmpty]" v-model="chartModReplaceTap"></v-autocomplete></CfgField>
          <CfgField :label="t('note-types').split(',')[1]" field="chartModReplaceDrag" :tip="t('chart-mod-replace-row-tip')"><v-autocomplete density="compact" hide-details="auto" :items="t('note-types').split(',')" :rules="[RULES.notEmpty]" v-model="chartModReplaceDrag"></v-autocomplete></CfgField>
          <CfgField :label="t('note-types').split(',')[2]" field="chartModReplaceHold" :tip="t('chart-mod-replace-row-tip')"><v-autocomplete density="compact" hide-details="auto" :items="t('note-types').split(',')" :rules="[RULES.notEmpty]" v-model="chartModReplaceHold"></v-autocomplete></CfgField>
          <CfgField :label="t('note-types').split(',')[3]" field="chartModReplaceFlick" :tip="t('chart-mod-replace-row-tip')"><v-autocomplete density="compact" hide-details="auto" :items="t('note-types').split(',')" :rules="[RULES.notEmpty]" v-model="chartModReplaceFlick"></v-autocomplete></CfgField>
        </div>
      </PhiSubMenu>
      <PhiSubMenu field="chartModRandom" :default-value="DEFAULT_RENDER_CONFIG.chartModRandom" id="sec3-chart-mod-random" :label="t('chart-mod-random')" :tip="t('chart-mod-random-tip')" :badge="chartModIndex('random')" v-model="chartModRandom"></PhiSubMenu>
      <PhiSubMenu field="chartModRandomSpeed" :default-value="DEFAULT_RENDER_CONFIG.chartModRandomSpeed" id="sec3-chart-mod-random-speed" :label="t('chart-mod-random-speed')" :tip="t('chart-mod-random-speed-tip')" :badge="chartModIndex('random_speed')" v-model="chartModRandomSpeed">
        <div class="cfg-grid">
          <CfgField field="chartModRandomSpeedMin"><v-text-field density="compact" hide-details="auto" v-model="chartModRandomSpeedMin" type="number" :rules="[RULES.notEmpty, RULES.positive]"></v-text-field></CfgField>
          <CfgField field="chartModRandomSpeedMax"><v-text-field density="compact" hide-details="auto" v-model="chartModRandomSpeedMax" type="number" :rules="[RULES.notEmpty, RULES.positive]"></v-text-field></CfgField>
        </div>
      </PhiSubMenu>
      <PhiSubMenu field="chartModRandomPos" :default-value="DEFAULT_RENDER_CONFIG.chartModRandomPos" id="sec3-chart-mod-random-pos" :label="t('chart-mod-random-pos')" :tip="t('chart-mod-random-pos-tip')" :badge="chartModIndex('random_pos')" v-model="chartModRandomPos">
        <div class="cfg-grid">
          <CfgField field="chartModRandomPosRange"><v-text-field density="compact" hide-details="auto" v-model="chartModRandomPosRange" type="number" :rules="[RULES.notEmpty, RULES.alpha01]"></v-text-field></CfgField>
        </div>
      </PhiSubMenu>
      <PhiSubMenu field="chartModSpreadHold" :default-value="DEFAULT_RENDER_CONFIG.chartModSpreadHold" id="sec3-chart-mod-spread-hold" :label="t('chart-mod-spread-hold')" :tip="t('chart-mod-spread-hold-tip')" :badge="chartModIndex('spread')" v-model="chartModSpreadHold">
        <div class="cfg-grid">
          <CfgField field="chartModSpreadHoldNoteType"><v-autocomplete density="compact" hide-details="auto" :items="t('note-types').split(',')" :rules="[RULES.notEmpty]" v-model="chartModSpreadHoldNoteType"></v-autocomplete></CfgField>
          <CfgField field="chartModSpreadHoldInterval"><v-text-field density="compact" hide-details="auto" v-model="chartModSpreadHoldInterval" type="number" :rules="[RULES.notEmpty, RULES.positive]"></v-text-field></CfgField>
        </div>
      </PhiSubMenu>
      <PhiSubMenu field="chartModExtendHold" :default-value="DEFAULT_RENDER_CONFIG.chartModExtendHold" id="sec3-chart-mod-extend-hold" :label="t('chart-mod-extend-hold')" :tip="t('chart-mod-extend-hold-tip')" :badge="chartModIndex('extend')" v-model="chartModExtendHold">
        <div class="cfg-grid">
          <CfgField field="chartModExtendHoldBlank"><v-text-field density="compact" hide-details="auto" v-model="chartModExtendHoldBlank" type="number" :rules="[RULES.notEmpty, RULES.positiveOrZero]"></v-text-field></CfgField>
        </div>
      </PhiSubMenu>
      <PhiSubMenu field="chartModCopy" :default-value="DEFAULT_RENDER_CONFIG.chartModCopy" id="sec3-chart-mod-copy" :label="t('chart-mod-copy')" :tip="t('chart-mod-copy-tip')" :badge="chartModIndex('copy')" v-model="chartModCopy">
        <div class="cfg-grid">
          <CfgField field="chartModCopyTimes"><v-text-field density="compact" hide-details="auto" v-model="chartModCopyTimes" type="number" :rules="[RULES.notEmpty, RULES.int, RULES.positive]"></v-text-field></CfgField>
          <CfgField field="chartModCopyOffset"><v-text-field density="compact" hide-details="auto" :disabled="!chartModCopy" v-model="chartModCopyOffset" type="number" :rules="[RULES.notEmpty, RULES.positiveOrZero]"></v-text-field></CfgField>
        </div>
      </PhiSubMenu>
    </div>
  </PhiSection>
</template>
