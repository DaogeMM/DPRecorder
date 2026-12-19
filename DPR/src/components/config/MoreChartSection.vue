<script setup lang="ts">
import { computed, nextTick, ref, toRefs, watch } from 'vue';
import { useI18n } from 'vue-i18n';

import { RULES } from '../../common';
import { useConfigUi } from '../../config/uiContext';
import { DEFAULT_RENDER_CONFIG } from '../../model';

import CfgField from '../CfgField.vue';
import CfgSwitch from '../CfgSwitch.vue';
import PhiSection from '../PhiSection.vue';
import PhiSubMenu from '../PhiSubMenu.vue';

// 「速度」下拉框的候选项由父组件从渲染配置里带进来（与「谱面信息」分区共用同一份）。
defineProps<{ speedList: string[] }>();

const { t } = useI18n();

// 分区组件：界面状态由 ConfigView 用 `provideConfigUi(ui)` 提供，这里取的是同一份 reactive 对象，
// 不复制、不重建；正弦轨迹的换算与「颠倒界面」的总开关也随这一分区一起搬过来。
const ui = useConfigUi();
if (!ui) throw new Error('MoreChartSection 需要 ConfigView 提供的配置界面状态');
const {
  particle, hitFxRandomFlip, hitFxRandomFlipChance, hitFxFollowRotation, noteBounce, noteBounceAmplitude, noteBounceOmega, noteBouncePhase, noteBounceAbsolute, speed, renderLine, renderNote, noteOutline, noiseNote, noiseNoteTint, noiseLine, noiseLineTint, renderPendingNote, pendingNoteColor, flipChart, flipUi, mirrorAngle, renderBlockArea, simplifiedBlockArea, blockAreaLava, waterScreen, waterOpacity, waterFlowSpeed, waterCellScale, waterHp, waterDrownDelay, waterDamage, waterDamageInterval, waterDeathTime, waterDeathParticles, waterSfxVolume, waterSfxMax, lavaFall, lavaOpacity, lavaFlowSpeed, lavaBlobSize, lavaLength, lavaHp, lavaBurnDelay, lavaDamage, lavaDamageInterval, lavaDeathTime, lavaDeathParticles, lavaSfxVolume, lavaSfxMax, blockAreaForcePosition, blockAreaForceHeight, blockAreaForceWidth, blockAreaForceShow, blockAreaForceTime, blockAreaForceDelay, blockAreaForceInvert, blockAreaForceKeepNoise, renderJudgeRange, judgeRangeWidth, judgeRangeWidthFlick, judgeRangeNoiseOcclusion, judgeRangeLength, judgeRangeTime, judgeRangeAlpha, judgeRangeColor, preserveFramebuffer, ghostEffect, transparentBg, alphaTint, judgeRangeTransition, judgeMode, roman, chinese, renderUiMilthm, milthmHitFxScale, milthmHitFxRange, milthmScatterSize, milthmHoldFxInterval, noteScale,
} = toRefs(ui);

/** 「正弦轨迹」齿轮弹窗标题右侧的公式：数值直接取当前配置，所以调 A / ω / φ
 *  或勾「整体绝对值」时它跟着变。数字最多留三位小数、去掉多余的 0，负号写成减号。 */
const noteBounceFormula = computed(() => {
  const num = (value: unknown) => {
    const n = Number(value);
    return Number.isFinite(n) ? n : 0;
  };
  const f = (n: number) => String(Number(n.toFixed(3)));
  const a = num(noteBounceAmplitude?.value);
  const w = num(noteBounceOmega?.value);
  const p = num(noteBouncePhase?.value);
  const omega = w < 0 ? `− ${f(-w)}t` : `${f(w)}t`;
  const phase = p < 0 ? ` − ${f(-p)}` : ` + ${f(p)}`;
  const sin = noteBounceAbsolute?.value ? `|sin(${omega}${phase})|` : `sin(${omega}${phase})`;
  return `y = ${f(a)}${sin}`;
});

/** 「正弦轨迹」的周期 T（秒）与频率 n（Hz）：都是角频率 ω 的另一种写法
 *  （`T = 2π / ω`、`n = ω / 2π`），配置里只存 ω。
 *  三个输入框互为换算：动 ω 就把 T 与 n 重算过来，动 T 或 n 就把 ω 写回配置。
 *  `noteBounceEditing` 记住「当前正在敲哪个框」，watcher 里就跳过那一个 —— 否则
 *  「1.」这种还没敲完的中间态会被立刻改回「1」。 */
const noteBouncePeriod = ref('');
const noteBounceFrequency = ref('');
const noteBounceEditing = ref<'period' | 'frequency' | null>(null);
watch(
  () => noteBounceOmega?.value,
  (value) => {
    const omega = Number(value);
    if (noteBounceEditing.value !== 'period') {
      noteBouncePeriod.value = omega > 0 ? String(Number((2 * Math.PI / omega).toFixed(3))) : '0';
    }
    if (noteBounceEditing.value !== 'frequency') {
      noteBounceFrequency.value = omega > 0 ? String(Number((omega / (2 * Math.PI)).toFixed(3))) : '0';
    }
  },
  { immediate: true },
);
function commitNoteBouncePeriod(text: string) {
  noteBouncePeriod.value = text;
  const period = Number(text);
  if (!Number.isFinite(period) || period <= 0 || !noteBounceOmega) return;
  noteBounceEditing.value = 'period';
  noteBounceOmega.value = String(Number((2 * Math.PI / period).toFixed(3)));
  nextTick(() => {
    noteBounceEditing.value = null;
  });
}
function commitNoteBounceFrequency(text: string) {
  noteBounceFrequency.value = text;
  const frequency = Number(text);
  if (!Number.isFinite(frequency) || frequency <= 0 || !noteBounceOmega) return;
  noteBounceEditing.value = 'frequency';
  noteBounceOmega.value = String(Number((2 * Math.PI * frequency).toFixed(3)));
  nextTick(() => {
    noteBounceEditing.value = null;
  });
}


/**
 * 「颠倒界面」的总开关（一行三级菜单的 ✅/❌）：谱面颠倒 / 界面颠倒**任一个**开着就显示为开，
 * 拨动它时两个一起开关；具体要哪一个去齿轮弹窗里单独勾。
 * 拆成两个配置项（`flipChart` / `flipUi`）是因为两者互不相干：可以只镜像谱面、也可以只把界面转过来。
 */
const flipScreen = computed({
  get: () => Boolean(flipChart?.value) || Boolean(flipUi?.value),
  set: (value: boolean) => {
    if (flipChart) flipChart.value = value;
    if (flipUi) flipUi.value = value;
  },
});

/**
 * 「镜像角度」直接一个输入框，0（或 360 的整数倍）就是不镜像，没有额外的开关。
 */

</script>

<template>
    <!-- ===== 更多（谱面组的尾巴）=====
       本二级分区收着：
       - 「谱面进水」三级菜单行：✅/❌ 就是 `waterScreen`（配置值，与预设一起存），
         11 个参数排在齿轮弹窗的那个 `.cfg-grid` 里。这一行只占**一格**（一行三个里的第一个）；
       - 「谱面进岩浆」三级菜单行：✅/❌ 就是 `lavaFall`，参数同样收进弹窗；
       - 判定范围三级菜单行 / 判定模式；
       - 从「噪域」搬来的两项：岩浆噪域（`blockAreaLava`）与
         强制定位（`blockAreaForcePosition` 三级菜单行），排在「判定模式」之前；颠倒界面三级菜单行（`flipChart` / `flipUi`）紧跟岩浆噪域。
       - 罗马音 / 中文（`roman` / `chinese`，从渲染组的「更多」搬来）排在「强制定位」后面；
       - 「按键描边」（`noteOutline`）紧跟罗马音 / 中文，是个普通勾选框；
       - 「Milthm 界面」（`renderUiMilthm`）紧跟按键描边，是个普通勾选框；
       本分区按全项目惯例排：勾选框与三级菜单行在前，文本框（判定模式 / 
       速度 / 镜像角度）在后；镜像角度紧跟速度（判定偏移与上隐 / 下隐窗口已移到谱面组的「界面」分区）。 -->

  <PhiSection id="sec-more-chart" :title="t('more')">
    <div class="cfg-grid">
      <!-- 透明度染色：普通条目（不是三级菜单行），与下面的「谱面进水」同处一个网格。 -->
      <CfgSwitch field="alphaTint" v-model="alphaTint" />
      <!-- 拖影效果 = 「保留帧缓冲」：每帧先把上一帧整屏铺回来再叠本帧，残影一直留着。
           画在单采样的累积缓冲上，所以开着时抗锯齿会被强制关掉，见 `config/couplings.ts`。 -->
      <CfgSwitch field="preserveFramebuffer" v-model="preserveFramebuffer" />
      <!-- 鬼影效果：每帧不清外层目标，旧帧画面一直累积；不画背景。
            与拖影效果、透明背景互斥，打开时由 `config/useRenderConfig.ts` 关掉另外两个。
            开着时背景项灰掉，生效值由 `config/couplings.ts` 压成关，界面上的选择不动。 -->
      <CfgSwitch field="ghostEffect" v-model="ghostEffect" />
      <!-- 透明背景：不画背景图与底色，只保留当前帧；帧序列 / 单帧 PNG 才保留透明通道。
            与鬼影效果、拖影效果互斥，打开时由 `config/useRenderConfig.ts` 关掉另外两个。
            开着时背景项灰掉，生效值由 `config/couplings.ts` 压成关，界面上的选择不动。 -->
      <CfgSwitch field="transparentBg" v-model="transparentBg" />
      <!-- 打击特效随机反转：按概率把打击特效贴图做中心对称翻转（同时左右 + 上下 = 转 180°），
           概率收在这一行的齿轮弹窗里；「打击特效」关掉时没有东西可翻，整行跟着禁用。 -->
      <PhiSubMenu field="hitFxRandomFlip" :default-value="DEFAULT_RENDER_CONFIG.hitFxRandomFlip" id="sec3-hit-fx-flip" :label="t('hit-fx-random-flip')" :tip="t('hit-fx-random-flip-tip')" :disabled="!particle" v-model="hitFxRandomFlip">
        <div class="cfg-grid">
          <CfgField field="hitFxRandomFlipChance" :label="t('hit-fx-random-flip-chance')" :tip="t('hit-fx-random-flip-chance-tip')"><v-text-field density="compact" hide-details="auto" v-model="hitFxRandomFlipChance" type="number" :rules="[RULES.notEmpty, RULES.alpha01]"></v-text-field></CfgField>
        </div>
      </PhiSubMenu>
      <!-- 打击特效跟随按键旋转：总开关，开着时贴图跟着按键的判定线旋转角一起转；
           关掉时仍沿用资源包 `info.yml` 里的 `hitFxRotate`。 -->
      <CfgSwitch field="hitFxFollowRotation" v-model="hitFxFollowRotation" />
      <PhiSubMenu field="waterScreen" :default-value="DEFAULT_RENDER_CONFIG.waterScreen" id="sec3-chart-water" :label="t('title.chart-water')" :tip="t('water-screen-tip')" v-model="waterScreen">
        <div class="cfg-grid">
          <!-- 总开关就是本行的 ✅/❌（`v-model="waterScreen"`），关掉时整栏收起；
               `:disabled` 保留，齿轮弹窗在关掉时打开也照样是灰的。 -->
          <CfgField field="waterOpacity" :label="t('water-opacity')"><v-text-field density="compact" hide-details="auto" :disabled="!waterScreen" v-model="waterOpacity" type="number" :rules="[RULES.notEmpty, RULES.positive]"></v-text-field></CfgField>
          <CfgField field="waterFlowSpeed" :label="t('water-flow-speed')"><v-text-field density="compact" hide-details="auto" :disabled="!waterScreen" v-model="waterFlowSpeed" type="number" :rules="[RULES.notEmpty, RULES.positiveOrZero]"></v-text-field></CfgField>
          <CfgField field="waterCellScale" :label="t('water-cell-scale')"><v-text-field density="compact" hide-details="auto" :disabled="!waterScreen" v-model="waterCellScale" type="number" :rules="[RULES.notEmpty, RULES.positive]"></v-text-field></CfgField>
          <CfgField field="waterHp" :label="t('water-hp')"><v-text-field density="compact" hide-details="auto" :disabled="!waterScreen" v-model="waterHp" type="number" :rules="[RULES.notEmpty, RULES.positive]"></v-text-field></CfgField>
          <CfgField field="waterDrownDelay" :label="t('water-drown-delay')"><v-text-field density="compact" hide-details="auto" :disabled="!waterScreen" v-model="waterDrownDelay" type="number" :rules="[RULES.notEmpty, RULES.positiveOrZero]"></v-text-field></CfgField>
          <CfgField field="waterDamage" :label="t('water-damage')"><v-text-field density="compact" hide-details="auto" :disabled="!waterScreen" v-model="waterDamage" type="number" :rules="[RULES.notEmpty, RULES.positiveOrZero]"></v-text-field></CfgField>
          <CfgField field="waterDamageInterval" :label="t('water-damage-interval')"><v-text-field density="compact" hide-details="auto" :disabled="!waterScreen" v-model="waterDamageInterval" type="number" :rules="[RULES.notEmpty, RULES.positive]"></v-text-field></CfgField>
          <CfgField field="waterDeathTime" :label="t('water-death-time')"><v-text-field density="compact" hide-details="auto" :disabled="!waterScreen" v-model="waterDeathTime" type="number" :rules="[RULES.notEmpty, RULES.positiveOrZero]"></v-text-field></CfgField>
          <CfgField field="waterDeathParticles" :label="t('water-death-particles')"><v-text-field density="compact" hide-details="auto" :disabled="!waterScreen" v-model="waterDeathParticles" type="number" :rules="[RULES.notEmpty, RULES.positiveOrZero]"></v-text-field></CfgField>
          <CfgField field="waterSfxVolume" :label="t('water-sfx-volume')"><v-text-field density="compact" hide-details="auto" :disabled="!waterScreen" v-model="waterSfxVolume" type="number" :rules="[RULES.notEmpty, RULES.positiveOrZero]"></v-text-field></CfgField>
          <CfgField field="waterSfxMax" :label="t('water-sfx-max')"><v-text-field density="compact" hide-details="auto" :disabled="!waterScreen" v-model="waterSfxMax" type="number" :rules="[RULES.notEmpty, RULES.positive]"></v-text-field></CfgField>
        </div>
      </PhiSubMenu>
      <!-- 「谱面进岩浆」：与「谱面进水」并排的材质玩法，✅/❌ 就是 `lavaFall`。
           每个被打击的按键会在屏幕上缘垂下一块岩浆，往下蔓延到出界为止；碰到岩浆的按键
           开始灼烧、按间隔扣血，烧完播死亡动画并判 MISS。
           入口暂时隐藏（功能尚未启用）：`v-if="false"` 把整套界面与配置留在代码里，
           但不显示给用户；要重新启用时删掉这一句即可。 -->
      <PhiSubMenu field="lavaFall" :default-value="DEFAULT_RENDER_CONFIG.lavaFall" v-if="false" id="sec3-chart-lava" :label="t('title.chart-lava')" :tip="t('lava-fall-tip')" v-model="lavaFall">
        <div class="cfg-grid">
          <!-- 总开关就是本行的 ✅/❌（`v-model="lavaFall"`），关掉时整栏收起；
               `:disabled` 保留，齿轮弹窗在关掉时打开也照样是灰的。 -->
          <CfgField field="lavaOpacity" :label="t('lava-opacity')"><v-text-field density="compact" hide-details="auto" :disabled="!lavaFall" v-model="lavaOpacity" type="number" :rules="[RULES.notEmpty, RULES.alpha01]"></v-text-field></CfgField>
          <CfgField field="lavaFlowSpeed" :label="t('lava-flow-speed')"><v-text-field density="compact" hide-details="auto" :disabled="!lavaFall" v-model="lavaFlowSpeed" type="number" :rules="[RULES.notEmpty, RULES.positiveOrZero]"></v-text-field></CfgField>
          <CfgField field="lavaBlobSize" :label="t('lava-blob-size')"><v-text-field density="compact" hide-details="auto" :disabled="!lavaFall" v-model="lavaBlobSize" type="number" :rules="[RULES.notEmpty, RULES.positive]"></v-text-field></CfgField>
          <CfgField field="lavaLength" :label="t('lava-length')"><v-text-field density="compact" hide-details="auto" :disabled="!lavaFall" v-model="lavaLength" type="number" :rules="[RULES.notEmpty, RULES.positive]"></v-text-field></CfgField>
          <CfgField field="lavaHp" :label="t('lava-hp')"><v-text-field density="compact" hide-details="auto" :disabled="!lavaFall" v-model="lavaHp" type="number" :rules="[RULES.notEmpty, RULES.positive]"></v-text-field></CfgField>
          <CfgField field="lavaBurnDelay" :label="t('lava-burn-delay')"><v-text-field density="compact" hide-details="auto" :disabled="!lavaFall" v-model="lavaBurnDelay" type="number" :rules="[RULES.notEmpty, RULES.positiveOrZero]"></v-text-field></CfgField>
          <CfgField field="lavaDamage" :label="t('lava-damage')"><v-text-field density="compact" hide-details="auto" :disabled="!lavaFall" v-model="lavaDamage" type="number" :rules="[RULES.notEmpty, RULES.positiveOrZero]"></v-text-field></CfgField>
          <CfgField field="lavaDamageInterval" :label="t('lava-damage-interval')"><v-text-field density="compact" hide-details="auto" :disabled="!lavaFall" v-model="lavaDamageInterval" type="number" :rules="[RULES.notEmpty, RULES.positive]"></v-text-field></CfgField>
          <CfgField field="lavaDeathTime" :label="t('lava-death-time')"><v-text-field density="compact" hide-details="auto" :disabled="!lavaFall" v-model="lavaDeathTime" type="number" :rules="[RULES.notEmpty, RULES.positiveOrZero]"></v-text-field></CfgField>
          <CfgField field="lavaDeathParticles" :label="t('lava-death-particles')"><v-text-field density="compact" hide-details="auto" :disabled="!lavaFall" v-model="lavaDeathParticles" type="number" :rules="[RULES.notEmpty, RULES.positiveOrZero]"></v-text-field></CfgField>
          <CfgField field="lavaSfxVolume" :label="t('lava-sfx-volume')"><v-text-field density="compact" hide-details="auto" :disabled="!lavaFall" v-model="lavaSfxVolume" type="number" :rules="[RULES.notEmpty, RULES.alpha01]"></v-text-field></CfgField>
          <CfgField field="lavaSfxMax" :label="t('lava-sfx-max')"><v-text-field density="compact" hide-details="auto" :disabled="!lavaFall" v-model="lavaSfxMax" type="number" :rules="[RULES.notEmpty, RULES.positive]"></v-text-field></CfgField>
        </div>
      </PhiSubMenu>
      <!-- 下面这一整块（判定范围三级菜单 + 判定模式 + 判定偏移）都在本分区，
           `:disabled` / 依赖关系见各条自己的说明。 -->
      <!-- 判定范围画在按键上（判定线与长条都算按键），按键关掉时没有作用，跟着灰掉。 -->
      <PhiSubMenu field="renderJudgeRange" :default-value="DEFAULT_RENDER_CONFIG.renderJudgeRange" id="sec3-judge-range" :label="t('render-judge-range')" :tip="t('render-judge-range-tips')" :disabled="!renderNote" v-model="renderJudgeRange">
        <div class="cfg-grid">
          <!-- 噪域遮蔽：只在噪域本身开着的时候才有意义（判定范围要在噪域那块矩形处淡出），
               所以跟着「噪域」分区总开关一起禁用。按一行两个的排布排在最前。 -->
          <CfgSwitch field="judgeRangeNoiseOcclusion" v-model="judgeRangeNoiseOcclusion" :disabled="!renderBlockArea && !simplifiedBlockArea" />
          <CfgField field="judgeRangeTime" :label="t('judge-range-time')"><v-text-field density="compact" hide-details="auto" :model-value="String(judgeRangeTime)" @update:model-value="(v: string) => { const n = parseFloat(v); if (Number.isFinite(n)) judgeRangeTime = n; }" type="number" :rules="[RULES.notEmpty, RULES.positive]"></v-text-field></CfgField>
          <CfgField field="judgeRangeAlpha"><v-text-field density="compact" hide-details="auto" v-model="judgeRangeAlpha" type="number" :rules="[RULES.notEmpty, RULES.alpha01]"></v-text-field></CfgField>
          <!-- 「过渡时间」不是 RenderConfig 的键，是 judgeRangeFadeTime 的界面投影
               （见 fields.ts 里那条 uiKey），所以 :default 要自己算：总时长 - 淡出时长。 -->
          <CfgField field="judgeRangeTransition" :label="t('judge-range-transition')" :default="DEFAULT_RENDER_CONFIG.judgeRangeTime - DEFAULT_RENDER_CONFIG.judgeRangeFadeTime"><v-text-field density="compact" hide-details="auto" v-model="judgeRangeTransition" type="number" :rules="[RULES.notEmpty, RULES.positiveOrZero]"></v-text-field></CfgField>
          <CfgField field="judgeRangeWidth" :label="t('judge-range-width')"><v-text-field density="compact" hide-details="auto" :model-value="String(judgeRangeWidth)" @update:model-value="(v: string) => { const n = parseFloat(v); if (Number.isFinite(n)) judgeRangeWidth = n; }" type="number" :rules="[RULES.notEmpty, RULES.positive]"></v-text-field></CfgField>
          <CfgField field="judgeRangeWidthFlick" :label="t('judge-range-width-flick')"><v-text-field density="compact" hide-details="auto" :model-value="String(judgeRangeWidthFlick)" @update:model-value="(v: string) => { const n = parseFloat(v); if (Number.isFinite(n)) judgeRangeWidthFlick = n; }" type="number" :rules="[RULES.notEmpty, RULES.positive]"></v-text-field></CfgField>
          <CfgField field="judgeRangeLength" :label="t('judge-range-length')"><v-text-field density="compact" hide-details="auto" :model-value="String(judgeRangeLength)" @update:model-value="(v: string) => { const n = parseFloat(v); if (Number.isFinite(n)) judgeRangeLength = n; }" type="number" :rules="[RULES.notEmpty, RULES.positive]"></v-text-field></CfgField>
          <CfgField field="judgeRangeColor"><v-textarea density="compact" hide-details="auto" rows="1" auto-grow v-model="judgeRangeColor" :rules="[RULES.hexColorOptional]"></v-textarea></CfgField>
        </div>
      </PhiSubMenu>
      <!-- 待判按键：把最近一个将要判定的按键染色再画一遍。它画在噪域那一趟之后，
           所以压得住噪域（不受「判定范围是否让位给噪域」影响）；没有音符可画时自然不显示。
           染色颜色收进这一行的**齿轮弹窗**里（齿轮的三级菜单形态见 `PhiSubMenu.vue`）。 -->
      <PhiSubMenu field="renderPendingNote" :default-value="DEFAULT_RENDER_CONFIG.renderPendingNote" id="sec3-pending-note" :label="t('render-pending-note')" :tip="t('render-pending-note-tip')" :disabled="!renderNote" v-model="renderPendingNote">
        <div class="cfg-grid">
          <CfgField field="pendingNoteColor" :label="t('pending-note-color')"><v-textarea density="compact" hide-details="auto" rows="1" auto-grow v-model="pendingNoteColor" :rules="[RULES.hexColorOptional]"></v-textarea></CfgField>
        </div>
      </PhiSubMenu>
      <!-- 正弦轨迹：轨迹是正弦 A · sin(ω t + φ)（t = 谱面时间），勾「整体绝对值」就取 |sin|。
           纯视觉（只动模型矩阵），判定用的时刻与高度一个字节都不动；判定时刻起偏移严格归零
           （`Note::bounce_offset`），于是「打中的那一刻」按键还画在原判定坐标上。 -->
      <PhiSubMenu field="noteBounce" :default-value="DEFAULT_RENDER_CONFIG.noteBounce" id="sec3-note-bounce" :label="t('note-bounce')" :tip="t('note-bounce-tip')" :suffix="noteBounceFormula" :disabled="!renderNote" v-model="noteBounce">
        <div class="cfg-grid">
          <CfgField field="noteBounceAmplitude"><v-text-field density="compact" hide-details="auto" v-model="noteBounceAmplitude" type="number" :rules="[RULES.notEmpty, RULES.alpha01]"></v-text-field></CfgField>
          <CfgField field="noteBouncePhase"><v-text-field density="compact" hide-details="auto" v-model="noteBouncePhase" type="number" :rules="[RULES.notEmpty, RULES.number]"></v-text-field></CfgField>
          <CfgField :label="t('note-bounce-frequency')" :tip="t('note-bounce-frequency-tip')" :default="2"><v-text-field density="compact" hide-details="auto" :model-value="noteBounceFrequency" @update:model-value="commitNoteBounceFrequency" type="number" :rules="[RULES.notEmpty, RULES.positiveOrZero]"></v-text-field></CfgField>
          <CfgField :label="t('note-bounce-period')" :tip="t('note-bounce-period-tip')" :default="0.5"><v-text-field density="compact" hide-details="auto" :model-value="noteBouncePeriod" @update:model-value="commitNoteBouncePeriod" type="number" :rules="[RULES.notEmpty, RULES.positiveOrZero]"></v-text-field></CfgField>
          <CfgField field="noteBounceOmega"><v-text-field density="compact" hide-details="auto" v-model="noteBounceOmega" type="number" :rules="[RULES.notEmpty, RULES.number]"></v-text-field></CfgField>
          <CfgSwitch field="noteBounceAbsolute" v-model="noteBounceAbsolute" />
        </div>
      </PhiSubMenu>
      <!-- 岩浆噪域 / 强制定位：紧跟「判定范围」、排在「判定模式」之前
            （本分区惯例是勾选框 / 三级菜单行在前，文本框在后）。
            互斥关系（岩浆噪域 ⇔ 简化噪域）与 :disabled 如下：
            受「噪域」分区总开关 renderBlockArea 管。
            「岩浆噪域开启 ⇒ 界面禁用并清零上面那三项」那套联动不存在
            （`:disabled` 里没有 `|| blockAreaLava`，useRenderConfig.ts 也没有对应 watch），
            改由引擎在代码层面直接忽略这三项。 -->
      <CfgSwitch field="blockAreaLava" v-model="blockAreaLava" />
      <!-- 噪域按键：按键本体不再画皮肤贴图，改用噪域材质画（把每个按键的矩形交给噪域那一趟）。
            排在「颠倒界面」之前；不受「噪域」总开关管，勾上就一定出画面。
            「按键染色」收进这一行的齿轮弹窗：勾上就把按键那块噪域方块染成「按键」分区里
            「按键染色」那个颜色（留空则保持噪域原本的红色）。 -->
      <PhiSubMenu field="noiseNote" :default-value="DEFAULT_RENDER_CONFIG.noiseNote" id="sec3-noise-note" :label="t('noise-note')" :tip="t('noise-note-tip')" :disabled="!renderNote" v-model="noiseNote">
        <div class="cfg-grid">
          <CfgSwitch field="noiseNoteTint" v-model="noiseNoteTint" />
        </div>
      </PhiSubMenu>
      <!-- 噪域判定线：紧跟「噪域按键」，判定线本体不再画直线，改用噪域材质画；
            只对线段判定线生效（贴图 / gif / 文字 / 画笔判定线不是一块矩形，仍按原样画）。
            「判定线染色」同样收进齿轮：颜色取自「判定线」分区里的「判定线染色」。 -->
      <PhiSubMenu field="noiseLine" :default-value="DEFAULT_RENDER_CONFIG.noiseLine" id="sec3-noise-line" :label="t('noise-line')" :tip="t('noise-line-tip')" :disabled="!renderLine" v-model="noiseLine">
        <div class="cfg-grid">
          <CfgSwitch field="noiseLineTint" v-model="noiseLineTint" />
        </div>
      </PhiSubMenu>
      <!-- 颠倒界面：✅/❌ 是总开关（两个一起开关），齿轮弹窗里分别控制谱面与界面；
           谱面颠倒 = 沿屏幕水平中线镜像，界面颠倒 = 文字与贴图原地转 180°（位置不变）。 -->
      <PhiSubMenu id="sec3-flip-screen" :label="t('flip-screen')" :tip="t('flip-screen-tip')" :default-value="false" v-model="flipScreen">
        <div class="cfg-grid">
          <CfgSwitch field="flipChart" v-model="flipChart" />
          <CfgSwitch field="flipUi" v-model="flipUi" />
        </div>
      </PhiSubMenu>
      <PhiSubMenu field="blockAreaForcePosition" :default-value="DEFAULT_RENDER_CONFIG.blockAreaForcePosition" id="sec3-force-position" :label="t('block-area-force-position')" :tip="t('block-area-force-position-tip')" :disabled="!renderBlockArea" v-model="blockAreaForcePosition">
        <div class="cfg-grid">
          <CfgSwitch field="blockAreaForceShow" v-model="blockAreaForceShow" />
          <CfgSwitch field="blockAreaForceInvert" v-model="blockAreaForceInvert" />
          <CfgSwitch field="blockAreaForceKeepNoise" v-model="blockAreaForceKeepNoise" />
          <CfgField field="blockAreaForceHeight"><v-text-field density="compact" hide-details="auto" :disabled="!renderBlockArea" v-model="blockAreaForceHeight" type="number" :rules="[RULES.notEmpty, RULES.positive]"></v-text-field></CfgField>
          <CfgField field="blockAreaForceWidth"><v-text-field density="compact" hide-details="auto" :disabled="!renderBlockArea" v-model="blockAreaForceWidth" type="number" :rules="[RULES.notEmpty, RULES.positive]"></v-text-field></CfgField>
          <CfgField field="blockAreaForceTime"><v-text-field density="compact" hide-details="auto" :disabled="!renderBlockArea" v-model="blockAreaForceTime" type="number" :rules="[RULES.notEmpty, RULES.positive]"></v-text-field></CfgField>
          <CfgField field="blockAreaForceDelay"><v-text-field density="compact" hide-details="auto" :disabled="!renderBlockArea" v-model="blockAreaForceDelay" type="number" :rules="[RULES.notEmpty, RULES.positiveOrZero]"></v-text-field></CfgField>
        </div>
      </PhiSubMenu>
      <!-- 罗马音 / 中文：从渲染组「更多」搬来，排在「强制定位」后面。
           两条独立开关（后端是 `roman` / `chinese` 两个布尔键）；两个都开时罗马音优先
           （`applyCouplings` 把中文压成关），所以中文在罗马音开着时不可点。
           `CfgRadio.vue` 因此暂时没有人引用（留在仓库里备用，样式在 `design/config.css` 的 `.cfg-radio*`）。 -->
      <CfgSwitch field="roman" v-model="roman" />
      <CfgSwitch field="chinese" v-model="chinese" :disabled="roman" />
      <!-- 按键描边：默认皮肤优先用带黑色描边的按键包；关掉退回官方皮肤 / 内置皮肤。 -->
      <CfgSwitch field="noteOutline" v-model="noteOutline" />
      <!-- Milthm 界面：游玩界面换成 Milthm 的外观（HUD / 圆形按键 / 判定线柔光 / 背景压暗 /
            噪声命中圈与散射粒子），字体与贴图取自 `appendant.milthm.zip`，缺包退回默认界面。
            打击特效的几个倍率放在齿轮里，跟「强制定位」一样是「开关 + 齿轮」的三级菜单。 -->
      <PhiSubMenu field="renderUiMilthm" :default-value="DEFAULT_RENDER_CONFIG.renderUiMilthm" id="sec3-milthm" :label="t('render-ui-milthm')" :tip="t('render-ui-milthm-tip')" v-model="renderUiMilthm">
        <div class="cfg-grid">
          <CfgField field="noteScale"><v-text-field density="compact" hide-details="auto" type="number" :disabled="!renderNote" :rules="[RULES.notEmpty, RULES.positiveOrZero]" :model-value="String(noteScale)" @update:model-value="(v: string) => { const n = parseFloat(v); if (Number.isFinite(n)) noteScale = n; }"></v-text-field></CfgField>
          <CfgField field="milthmHitFxScale"><v-text-field density="compact" hide-details="auto" :disabled="!particle" v-model="milthmHitFxScale" type="number" :rules="[RULES.notEmpty, RULES.positive]"></v-text-field></CfgField>
          <CfgField field="milthmHitFxRange"><v-text-field density="compact" hide-details="auto" :disabled="!particle" v-model="milthmHitFxRange" type="number" :rules="[RULES.notEmpty, RULES.positiveOrZero]"></v-text-field></CfgField>
          <CfgField field="milthmScatterSize"><v-text-field density="compact" hide-details="auto" :disabled="!particle" v-model="milthmScatterSize" type="number" :rules="[RULES.notEmpty, RULES.positive]"></v-text-field></CfgField>
          <CfgField field="milthmHoldFxInterval"><v-text-field density="compact" hide-details="auto" :disabled="!particle" v-model="milthmHoldFxInterval" type="number" :rules="[RULES.notEmpty, RULES.positive]"></v-text-field></CfgField>
        </div>
      </PhiSubMenu>
      <CfgField :label="t('judge-mode')" :tip="t('judge-mode-tip')" :default="t('judge-modes').split(',')[0]"><v-autocomplete density="compact" hide-details="auto" :rules="[RULES.notEmpty]" :items="t('judge-modes').split(',')" v-model="judgeMode"></v-autocomplete></CfgField>
      <!-- 速度在本分区（谱面组的「更多」）：判定偏移与上隐 / 下隐窗口在谱面组的「界面」分区。 -->
      <CfgField field="speed"><v-combobox density="compact" hide-details="auto" v-model="speed" type="number" :items="speedList" :rules="[RULES.notEmpty, RULES.positive, RULES.less100, RULES.greater0_01]"></v-combobox></CfgField>
      <!-- 镜像角度：直接填角度，0（或 360 的整数倍）就是不镜像；镜线与屏幕水平线的夹角、
           顺时针为正，自动对 360 取余，叠加在颠倒界面之后。 -->
      <CfgField field="mirrorAngle" :label="t('mirror-angle')" :tip="t('mirror-angle-tip')">
        <v-text-field density="compact" hide-details="auto" type="number" :rules="[RULES.notEmpty, RULES.number]" :model-value="String(mirrorAngle)" @update:model-value="(v: string) => { const n = parseFloat(v); if (Number.isFinite(n)) mirrorAngle = n; }"></v-text-field>
      </CfgField>
    </div>
  </PhiSection>
</template>
