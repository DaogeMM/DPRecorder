<script setup lang="ts">
import { computed, nextTick, onBeforeUnmount, ref, toRefs, watch } from 'vue';
import { useStorage } from '@vueuse/core';

import { useI18n } from 'vue-i18n';
const { t } = useI18n();

// 谱面是否已导入(由 RenderView 传入): 导入后在本页最下面显示"谱面信息"插槽内容
// showDropHint 只有"渲染参数"页会传(它是唯一支持拖动导入谱面的页面), 批量页不传, 因此批量页不会出现拖入提示
defineProps<{ hasChart?: boolean; showDropHint?: boolean }>();

/** 界面里任何一处配置改动都会（防抖后）从这里发出去：
 *  - `change` 只在这一批确实把界面改脏了时发：批量页拿它更新那份临时配置；
 *  - `state` **每批都发**，把「界面上的值 + 下拉框里那个名字 + 星号」一起给出去，
 *    渲染页拿它存工作配置（程序化写入也得存，否则切页回来只有标了星的名字、值还是旧的）。 */
const emit = defineEmits<{
  change: [config: RenderConfig];
  state: [state: WorkingState];
  /** 「总分 / 偏移」被程序化改写（套用预设、读回工作配置、调整偏移算回新值）：
   *  控件长在谱面信息表单里（RenderView 的插槽），那边要靠这个事件把显示同步过去。 */
  chartInfo: [values: { scoreTotal: number; offset: number }];
}>();

import { invoke } from '@tauri-apps/api/core';
import * as dialog from '@tauri-apps/plugin-dialog';

import { VForm } from 'vuetify/components';

import { RULES, toast, anyFilter, toastError } from '../common';
import { secondsFromText } from '../timecode';
import { isOptionalAppendant } from '../appendant';
import { DEFAULT_RENDER_CONFIG, type Preset, type RenderConfig } from '../model';
import { useRenderConfig } from '../config/useRenderConfig';
import { provideConfigUi } from '../config/uiContext';
import { useChartModOrder } from '../config/chartModOrder';
import { jumpToFirstError } from '../formError';
import type { WorkingState } from '../config/types';

import CfgField from './CfgField.vue';
import CfgSwitch from './CfgSwitch.vue';
import DebugFieldSettings from './DebugFieldSettings.vue';
import PhiSection from './PhiSection.vue';
import PhiGroup from './PhiGroup.vue';
import PhiSubMenu from './PhiSubMenu.vue';

/**
 * 以秒为单位的时间输入框：既认秒数（`113.12`），也认从播放器抄来的时间码（`1:53.12`）。
 * 填完（回车或点到别处）换成秒数 —— 配置里存的就是秒，落盘也一样。
 * 认不出来原样留着，让表单校验去提示。
 */
function normalizeSecondsText(text: string): string {
  const seconds = secondsFromText(text);
  return seconds == null ? text : String(seconds);
}

/** 回车即提交：这些框的换算挂在 `change` 上，先让输入框失焦。 */
function blurOnEnter(event: Event) {
  const el = event.target as HTMLInputElement | null;
  el?.blur();
}

/** 「判定线调试」文本可显示的项与顺序（对应 dps 侧 `core::line` 里拼文本的那段）。 */
const LINE_DEBUG_FIELDS = ['id', 'parent', 'height', 'ulp', 'z', 'aui', 'anchor', 'kind', 'rot'] as const;
/** 「按键调试」文本可显示的项与顺序（对应 dps 侧 `core::note::debug_note_text`）。 */
const NOTE_DEBUG_FIELDS = ['line', 'time', 'height', 'base', 'angle', 'speed', 'above', 'fake'] as const;

// ===== 「渲染参数」页 =====
// 本文件只负责**排版**：分组、控件摆放、插槽、预设的增删改查。
// 每个参数的知识（默认值、界面 ↔ 配置的换算、联动、校验）都在 ../config/fields.ts 的规格表里，
// 界面状态与 buildConfig() / applyConfig() 由 ../config/useRenderConfig.ts 从那份表生成。
//
// 页面结构：一页到底，没有「普通 / 高级」页签，也没有「基础 / 进阶 / 专家」界面等级 ——
// 所有窗口与选项一直可见（窗口本身仍可折叠）。
//
// ---------- 新增 / 修改一个渲染参数时要动的地方 ----------
// 1. ../model 的 RenderConfig（必须和 src-tauri/src/render.rs 的 RenderConfig 一致）。默认值不用写：
//    编译期由 render.rs 的 Default 生成 ../config/defaults.json，一条 Rust 测试保证两边不漂。
//    **只加接口字段会被编译拦住**：../config/fields.ts 末尾有一条「规格表必须覆盖 RenderConfig
//    的每一个键」的编译期断言，会直接点名缺哪个键。
// 2. ../config/fields.ts 里按分区加一条 FieldSpec（widget / label / tip / rules / enabled /
//    toConfig / toUi ...）。换算不常规的才要写 toConfig / toUi，其余按 widget 自动推。
//    标题与提示也在这里：默认按字段名转 kebab 取 `render-note` / `render-note-tip`，
//    键名对不上（`particle` → `render-particle`）才写 label / tip 覆盖。
// 3. 模板：在对应分区的 `<div class="cfg-grid">` 里加控件 —— 一行三格，每个控件一格：
//    输入类用 `<CfgField field="xxx">`，开关类用 `<CfgSwitch field="xxx" v-model="xxx" />`
//    （长文本才加 full）—— 标题 / 提示 / 可用性都由控件按 field 从规格表取。
//    三栏 / 栏间竖线 / 方形外框 / 白字全部由 ../design/config.css 的 .cfg-* 提供，模板里不要再写内联样式。
//    （三级菜单的齿轮弹窗里是**两栏**，那段覆盖写在 PhiSubMenu.vue 的 scoped 样式里。）
//    开关的可用性写在规格表的 `enabled: (ui) => …`（例 `ui.renderBg && ui.renderBgDim` ——
//    上级被禁用后它自己的值仍然留着），并登记到下面那段「功能之间的先后关系」注释里；
//    输入类控件的 `:disabled` 仍写在内层控件上（CfgField 只给标题和提示）。
// 4. i18n：界面只有简体中文，标签键加在 src/locales/zh-CN/config.json。
// 5. 改完跑 `node node_modules/vue-tsc/bin/vue-tsc.js --noEmit -p tsconfig.app.json --composite false`
//    （本仓库没有测试套件；模板也会一起被检查，所以改完 .vue 必须跑这个）。

const form = ref<VForm>();
/**
 * 「谱面 · 调试」整块显不显示：设置页里那条「显示隐藏选项」（`phi.debug.enabled`，纯界面偏好）。
 * 它的入口本身是藏起来的，见 `App.vue` 的 `onSettingsClick`（Ctrl+Shift+点击左栏「设置」）。
 */
const debugEnabled = useStorage<boolean>('phi.debug.enabled', false);
/**
 * 「谱面 · 调试」里那一行「雪降SP」三级菜单的开关。
 * 纯界面状态、不进配置：它只是齿轮弹窗的入口（演出本身由输入谱面的文件名强制开启）。
 */
const xuejiangSpDebug = ref(true);
/** 「谱面 · 调试」里那一行「报应SP」三级菜单的开关（同上，纯界面状态、不进配置）。 */
const baoyingSpDebug = ref(true);
/** 「谱面 · 调试」里那一行「痉挛SP」三级菜单的开关（同上）。 */
const jingluanSpDebug = ref(true);
/** 「谱面 · 调试」里那一行「もぺもぺSP」三级菜单的开关（同上）。 */
const mopemopeSpDebug = ref(true);
/** 「谱面 · 调试」里那一行「Rr」三级菜单的开关（同上）。 */
const rrDebug = ref(true);
/** 「谱面 · 调试」里那一行「QZKAGO」三级菜单的开关（同上）。 */
const qzkagoSpDebug = ref(true);
/** 「谱面 · 调试」里那一行「Clock Paradox」三级菜单的开关（同上）。 */
const clockParadoxSpDebug = ref(true);
/** 「报应SP」那两个开关（数字倒着写 / 打击特效旋转）收进的齿轮弹窗。 */
const baoyingSpSwitchDialog = ref(false);
/** 齿轮弹窗的宽度：与上面几个弹窗同一套算法（内容区的 60%，打开时量一次）。 */
const baoyingSpSwitchDialogWidth = ref(880);
function openBaoyingSpSwitchDialog() {
  const content = document.querySelector<HTMLElement>('.phi-center');
  const base = content?.clientWidth || window.innerWidth;
  baoyingSpSwitchDialogWidth.value = Math.max(480, Math.round(base * 0.6));
  baoyingSpSwitchDialog.value = true;
}
const fileNameFormatDialog = ref(false);
/**
 * 「文件名格式」说明弹窗的宽度 —— 与齿轮弹窗（`PhiSubMenu.vue` 的 `dialogWidth`）同一算法：
 * **内容区 `<main class="phi-center">` 的 60%**。弹窗被 teleport 到 body，写百分比会按视口算
 * （把左侧导航也算进去），所以打开时量一次；下限 480px 免得窄窗口挤成一条。
 * 该弹窗与齿轮配置页共用一套样式。
 */
const fileNameFormatDialogWidth = ref(880);
function openFileNameFormatDialog() {
  const content = document.querySelector<HTMLElement>('.phi-center');
  const base = content?.clientWidth || window.innerWidth;
  fileNameFormatDialogWidth.value = Math.max(480, Math.round(base * 0.6));
  fileNameFormatDialog.value = true;
}

const debugLineDialog = ref(false);
/** 「判定线调试」齿轮弹窗的宽度：同一套算法（内容区的 60%，打开时量一次）。 */
const debugLineDialogWidth = ref(880);
function openDebugLineDialog() {
  const content = document.querySelector<HTMLElement>('.phi-center');
  const base = content?.clientWidth || window.innerWidth;
  debugLineDialogWidth.value = Math.max(480, Math.round(base * 0.6));
  debugLineDialog.value = true;
}

const debugNoteDialog = ref(false);
/** 「按键调试」齿轮弹窗的宽度：同一套算法（内容区的 60%，打开时量一次）。 */
const debugNoteDialogWidth = ref(880);
function openDebugNoteDialog() {
  const content = document.querySelector<HTMLElement>('.phi-center');
  const base = content?.clientWidth || window.innerWidth;
  debugNoteDialogWidth.value = Math.max(480, Math.round(base * 0.6));
  debugNoteDialog.value = true;
}

/**
 * 「新建预设」弹窗的宽度 —— 同一套算法（打开时量一次内容区 `.phi-center` 的宽度，
 * 弹窗被 teleport 到 body，写百分比会按视口算、把左侧导航也算进去），
 * 只是比例换成 **40%**；下限 360px 免得窄窗口挤成一条。
 */
const createDialogWidth = ref(480);
function openCreateDialog() {
  const content = document.querySelector<HTMLElement>('.phi-center');
  const base = content?.clientWidth || window.innerWidth;
  createDialogWidth.value = Math.max(360, Math.round(base * 0.4));
  createDialog.value = true;
}

const {
  ui,
  respacks,
  updateRespacks,
  buildConfig: buildConfigFromFields,
  applyConfig: applyConfigToUi,
  chartInfoBindings,
  bindChartInfoSlot,
  applyAspectRatio,
  applyResolution,
  updateMaxParticles,
  updateBitrate,
  encoderList,
  resolutionList,
  fpsList,
  speedList,
  bitrateList,
  bitrateCrfList,
  antiAliasingList,
  maxParticlesTextList,
  resolutionRule,
  isCrf,
  isBitrate,
} = useRenderConfig();

// 控件（CfgSwitch / CfgField）的标题、提示与可用性都从 fields.ts 的规格表取，
// 那里要拿到整棵界面状态才能写 `enabled: (ui) => !ui.renderBg || …`，所以这里把 ui 发给下游。
provideConfigUi(ui);

// 界面状态摊回裸名字，模板的写法与搬走之前完全一致。
// 名单 = 模板用到的那些键 + 几个界面独占的槽位（hwAccel / maxParticlesText /
// judgeRangeTransition / respack / encoder / judgeMode —— 它们不是 RenderConfig 的键）。
const {
  resolution, endingLength, renderLoading, hires, chartDebugLine, chartDebugLineFields, chartDebugNote, chartDebugNoteFields, chartDebugUi, chartDebugUiAnchorX, chartDebugUiAnchorY, chartDebugUiSize, chartDebugUiAlpha, chartDebugUiNoteCount, chartDebugUiTap, chartDebugUiHold, chartDebugUiFlick, chartDebugUiDrag, chartDebugUiBpm, chartDebugUiBpmColor, chartDebugUiBpmTextOffset, chartDebugUiBpmTextSize, chartRatio, effectChartInput,
  fps, dynamicBitrateControl, bitrate, aggressiveChart, aggressiveNote,
  aggressiveParticle, challengeColor, challengeRank, noteScale, noteAlpha, tapAlpha, holdAlpha, flickAlpha, dragAlpha, holdBodyAlpha, holdWidthScale, noteSplitStretch, particle, particleSquare,
  hitFxRandomFlip, hitFxRandomFlipChance, hitFxFollowRotation, hitFxScale, hitFxAlpha, hitFxAlphaTap, hitFxAlphaHold, hitFxAlphaFlick, hitFxAlphaDrag, hitFxColorTap, hitFxColorDrag, hitFxColorHold, hitFxColorFlick,
  noteBounce, noteBounceAmplitude, noteBounceOmega, noteBouncePhase, noteBounceAbsolute, reverse,
  stutterSpeed, stutterSpeedInterval, stutterSpeedFreeze,
  playerAvatar, playerName, playerRks, sampleCount, speed, volumeMusic, volumeSfx, musicLeftGain, musicRightGain, sfxLeftGain, sfxRightGain, separateTracks, stereoHit, watermark,
  notecolor, rrHitFxColor, rrHitFxScale, rrHitFxSpeed, hitcolor, linecolor, roman, chinese, combo, difficulty, judgeOffset, forceLimit,
  limitThreshold,
  loudnessEqualization, audioMixOptimization, fileNameFormat, renderLine, renderLineExtra, hideNotesOnNegativeLineAlpha,
  renderNote, noiseNote, noiseNoteTint, noiseLine, noiseLineTint, renderDoubleHint, renderPendingNote, pendingNoteColor, renderUiPause, renderUiName, renderUiLevel, renderUiDifficulty,
  renderUiScore, renderUiCombo, renderUiBar, renderUiMilthm, flipChart, flipUi, mirrorAngle, renderBg, renderBgDim, solidBg, backgroundDim,
  // 谱面侧渲染参数：它们与谱面信息（ChartInfo）同名，`RenderView.buildParams()` 会并进 info，
  // **配置值优先** ⇒ 导入谱面不再覆盖这些设置（详见下面对「宽 : 高」与「偏移」的说明）
  forceAspectRatio, foldAnimation, pureConfigChart, pureConfigChartLineY, pureConfigChartSpeed,
  pureConfigChartSideLines, pureConfigChartSideX, pureConfigChartAngle, pureConfigChartNoise,
  pureConfigChartNoiseHeight, pureConfigChartNoiseWidth, pureConfigChartNoiseTime, pureConfigChartNoiseDelay,
  fixedLaneChart, fixedLaneGap, fixedLaneSpeed, fixedLaneLineY, fixedLaneInterval,
  fixedLaneHoldLength, fixedLaneThird, playSplitView,
  // 谱面修改（按键替换 / 随机按键 / 随机流速 / 固定流速 / 长条填充 / 长条延长 / 复制音符 / 随机位置 / 旋转式谱面 / 陈列按键 / 隐藏按键）
  chartModReplace, chartModReplaceTap, chartModReplaceDrag, chartModReplaceHold, chartModReplaceFlick,
  chartModRandom, chartModRandomSpeed,
  chartModRandomSpeedMin, chartModRandomSpeedMax, chartModFixedSpeed, chartModFixedSpeedValue,
  chartModSpreadHold, chartModSpreadHoldNoteType,
  chartModSpreadHoldInterval, chartModExtendHold, chartModExtendHoldBlank, chartModCopy,
  chartModCopyTimes, chartModCopyOffset, chartModRandomPos, chartModRandomPosRange, chartModArrange, chartModArrangeGap,
  chartModArrangeLineY, chartModArrangeSpeed, chartModHide,
  rotaryChart, rotaryChartSpeed, rotaryChartRadius, rotaryChartOverlap, rotaryChartOffset, rotaryChartArc,
  sweepChart, sweepChartSpeed, sweepChartSafe, sweepChartWindow, sweepChartFade, sweepChartEarlyAlpha,
  sweepChartHintDirection,
  aspectRatio, noteUniformScale, holdPartialCover,
  negativeLengthHold, holdParticleIntervalRatio, lineLength, lineThicknessScale, lineAlpha, previewStart,
  previewEnd,
  renderBlockArea, simplifiedBlockArea, simplifiedBlockAreaText, blockAreaReuse, blockAreaLava,
  waterScreen, waterOpacity, waterFlowSpeed, waterCellScale, waterHp, waterDrownDelay, waterDamage,
  waterDamageInterval, waterDeathTime, waterDeathParticles, waterSfxVolume, waterSfxMax,
  lavaFall, lavaOpacity, lavaFlowSpeed, lavaBlobSize, lavaLength, lavaHp, lavaBurnDelay,
  lavaDamage, lavaDamageInterval, lavaDeathTime, lavaDeathParticles, lavaSfxVolume, lavaSfxMax,
  blockAreaForcePosition, blockAreaForceHeight, blockAreaForceWidth, blockAreaForceShow,
  blockAreaForceTime, blockAreaForceDelay, blockAreaForceInvert, blockAreaForceKeepNoise, blockAreaColor,
  blockAreaNormalColor, simplifiedBlockAreaTextColor, simplifiedBlockAreaTextPaleColor,
  blockAreaDrawOnTop, blockAreaIgnoreSkin, blockAreaReveal, blockAreaRevealAlpha, blockAreaRevealCutouts, blockAreaRevealOutline, blockAreaSwapActivation, blockAreaAlpha, blockAreaDensity, blockAreaSpark, blockAreaNoiseBlotch, blockAreaDisplaceStrength,
  blockAreaHover, blockAreaHoverRadius,
  blockAreaPixelScale, blockAreaDisplaceSpeed, blockAreaNoiseRadius, blockAreaNoiseSmoothness, blockAreaColorRadius, blockAreaFillStrength,
  blockAreaEdgeNoise, blockAreaEdgeOpacity, blockAreaEdgeColor, blockAreaGlowIntensity, blockAreaGlowColor,
  blockAreaShineSpeed, blockAreaShineBrightness, blockAreaDisabledOpacity, blockAreaColorBlur,
  blockAreaNoiseEvoSpeed, blockAreaSparkColor, blockAreaSparkOpacity, blockAreaSparkHueShift, blockAreaSparkDisplace, blockAreaNoiseTint, blockAreaDisplaceBlend,
  directBlockHollow, blockAreaDistort, renderJudgeRange, judgeRangeWidth,
  judgeRangeWidthFlick, judgeRangeNoiseOcclusion,
  judgeRangeLength, judgeRangeTime, judgeRangeAlpha, judgeRangeColor, preserveFramebuffer,
  renderExtra, bgBlurriness, playStartTime, playEndTime, fadeAbove, fadeBelow, alphaTint, touchSim, touchSimWidth,
  // 「雪降SP」特殊演出的调试参数（谱面 → 调试）
  xuejiangSpFakeNotes, xuejiangSpFakeBarSeconds, xuejiangSpBurstCombo, xuejiangSpRollScale,
  xuejiangSpDiffFake, xuejiangSpDiffReal, xuejiangSpVolumePercentile, xuejiangSpVolumeGamma,
  xuejiangSpVolumeSmooth,
  xuejiangSpFaceHitStart, xuejiangSpFacePeriod, xuejiangSpFaceRounds,
  xuejiangSpFaceLeadShow, xuejiangSpFaceLeadRoll,
  xuejiangSpFaceTextShow, xuejiangSpFaceTextRoll, xuejiangSpFaceTextHit,
  baoyingSpWowHeight, baoyingSpWowOffsetX, baoyingSpWowOffsetY,
  baoyingSpTitleHeight, baoyingSpTitleOffsetX, baoyingSpTitleOffsetY,
  baoyingSpScoreOffsetX, baoyingSpScoreOffsetY,
  baoyingSpScoreHeight, baoyingSpScoreGap, baoyingSpScoreSqueeze,
  baoyingSpComboOffsetX, baoyingSpComboOffsetY,
  baoyingSpComboHeight, baoyingSpComboGap, baoyingSpComboSqueeze,
  baoyingSpComboLabelHeight, baoyingSpComboLabelOffsetX, baoyingSpComboLabelOffset,
  baoyingSpDiffHeight, baoyingSpDiffGapSpLv, baoyingSpDiffGapLvQuestion,
  baoyingSpDiffSqueeze, baoyingSpDiffOffsetX, baoyingSpDiffOffsetY, baoyingSpDigitsRtl,
  baoyingSpHitFxScale, baoyingSpHitFxRotate, baoyingSpParticleCount,
  // 「痉挛SP」特殊演出的插画参数（谱面 → 调试）
  jingluanSpChanHeight, jingluanSpChanOffsetY, jingluanSpChanFadeIn, jingluanSpChanFadeOut,
  jingluanSpGuangHeight, jingluanSpGuangOffsetY, jingluanSpGuangFadeIn, jingluanSpGuangFadeOut,
  jingluanSpMopemopeHeight, jingluanSpMopemopeOffsetY, jingluanSpMopemopeFadeIn, jingluanSpMopemopeFadeOut,
  jingluanSpDim,
  // 「もぺもぺSP」特殊演出的两种红（谱面 → 调试）
  mopemopeSpColorA, mopemopeSpColorB,
  // 「QZKAGO」特殊演出的起点与白屏渐变时长（谱面 → 调试）
  qzkagoSpStart, qzkagoSpWhiteIn, qzkagoSpWhiteOut,
  // 「Clock Paradox」特殊演出的表盘大小与位置（谱面 → 调试）
  clockParadoxSpScale, clockParadoxSpOffsetX, clockParadoxSpOffsetY,
  // 四次出现的亮起与开始淡出时刻（单位秒，谱面时间）
  clockParadoxSpFlash1On, clockParadoxSpFlash1Fade, clockParadoxSpFlash2On, clockParadoxSpFlash2Fade, clockParadoxSpFlash3On, clockParadoxSpFlash3Fade, clockParadoxSpFlash4On, clockParadoxSpFlash4Fade,
  // 界面独占的槽位
  hwAccel, maxParticlesText, judgeRangeTransition, respack, encoder, judgeMode, chartModOrder,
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

/** 选中资源包的缺失说明：包在但缺文件时点名，整个不在时笼统提示。 */
const respackMissingTip = computed(() => {
  const missing = respack?.value?.missing;
  return missing?.length ? t('respack-incomplete-tip', { files: missing.join('、') }) : t('respack-missing-tip');
});

/** 配置里的 `render_bg_dim` 不由界面勾选，而是**跟着数值派生**：`background_dim > 0` 才压暗，
 *  0 就是不压暗。`immediate: true` 让初次挂载与载入预设时也同步一次（老预设里那个勾选框的值会被覆盖）。 */
watch(
  () => (backgroundDim ? Number(backgroundDim.value) : 0),
  (dim) => { if (renderBgDim) renderBgDim.value = dim > 0; },
  { immediate: true },
);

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

/* ---------- 「谱面修改」八类互斥 + 按键那一类按勾选先后落地 ----------
 * 规则（哪几类互斥、次序表怎么维护）搬到了 `../config/chartModOrder`，这里只把那一套 watch 挂上。
 * 渲染页与 DPE 的谱面修改页（`../ChartModView.vue`）共用同一份实现 —— 两边读写的是同一张
 * `chartModOrder`，规则只能有一处。
 * 这一页的模板里不再有「谱面修改」那一块（它的控件搬去 DPE 了），但字段本身仍属于渲染配置：
 * 换页再存盘时这些值要原样写回，所以 ref 与顺序表的同步都不能删。 */
const { chartModIndex, syncChartModOrder } = useChartModOrder({
  chartModOrder,
  pureConfigChart,
  fixedLaneChart,
  rotaryChart,
  sweepChart,
  chartModHide,
  chartModArrange,
  chartModFixedSpeed,
  chartModReplace,
  chartModRandom,
  chartModRandomSpeed,
  chartModRandomPos,
  chartModSpreadHold,
  chartModExtendHold,
  chartModCopy,
});

/* ---------- 「宽 : 高」是配置里的一个比值 ----------
 * 配置（`aspectRatio`）里只存一个数，界面上是并排的两个框，所以这里另存两个**本地** ref
 * （它们不是配置键，只是「16 : 9」这种显示形式），并双向同步：
 *   - `ui.aspectRatio` 变了（载入预设 / 切页回来 / `restoreWorking`）→ 按常见比例表还原成两个框；
 *   - 用户改框 → `commitAspect()` 把比值写回 `ui.aspectRatio`。
 * 比值与当前框相差 1e-6 以内就不动这两个框：否则「17 : 9」这种自定义比例会被格式化改写，
 * 打字打到一半也会被打断。 */
const aspectWidth = ref('16');
const aspectHeight = ref('9');
const ASPECT_PRESETS: [number, number][] = [
  [16, 9], [16, 10], [4, 3], [8, 5], [3, 2], [5, 4], [7, 5], [1, 1],
];
function formatAspect(ratio: number) {
  const w = parseFloat(aspectWidth.value);
  const h = parseFloat(aspectHeight.value);
  if (Number.isFinite(w) && Number.isFinite(h) && h !== 0 && Math.abs(w / h - ratio) < 1e-6) return;
  for (const [pw, ph] of ASPECT_PRESETS) {
    if (Math.abs(pw / ph - ratio) < 1e-4) {
      aspectWidth.value = String(pw);
      aspectHeight.value = String(ph);
      return;
    }
  }
  aspectWidth.value = String(ratio);
  aspectHeight.value = '1';
}
function commitAspect() {
  const w = parseFloat(aspectWidth.value);
  const h = parseFloat(aspectHeight.value);
  if (!Number.isFinite(w) || !Number.isFinite(h) || w <= 0 || h <= 0) return;
  ui.aspectRatio = w / h;
  // 改比例就是改成片画幅：分辨率一起换成同比例（见 useRenderConfig 的 applyAspectRatio）。
  // 不调 markProgrammatic()：这一下是用户改的，预设该亮星号。
  applyAspectRatio(w / h);
}
/**
 * 反过来：手改分辨率就是手改成片画幅，比值跟着这个分辨率走。
 * 两边对不上时「画面按比值居中摆、四周留黑边」，看上去就是画幅没生效。
 */
function commitResolution(value: string) {
  const parts = String(value ?? '').split(/[xX]/g);
  const w = parseInt(parts[0] ?? '');
  const h = parseInt(parts[1] ?? '');
  if (!Number.isFinite(w) || !Number.isFinite(h) || w <= 0 || h <= 0) return;
  const ratio = w / h;
  // 只写比值、不动分辨率这一格：这里本来就是用户刚敲进去的那串。
  if (Math.abs(ratio - Number(ui.aspectRatio)) > 1e-3) ui.aspectRatio = ratio;
}
watch(() => (aspectRatio ? Number(aspectRatio.value) : 16 / 9), (ratio) => formatAspect(ratio), { immediate: true });

async function chooseAvatar() {
  let file = await dialog.open({
    filters: [
      {
        name: t('image-filter'),
        extensions: ['jpg', 'jpeg', 'png', 'webp', 'bmp'],
      },
      anyFilter(),
    ],
  });
  if (file) {
    ui.playerAvatar = file as string;
  }
}

// 材质包列表要**尽早**拿到：`resPackPath` 的 `toUi` 靠它把配置里的路径换成列表框里的那项，
// 列表还没回来时 `applyConfig` 会跳过材质包那一格（回到「列表一到就顺手改成第一项」的坑）。
refreshRespacks();

// 保存前先把几个「界面独有」的东西换算掉：
//   - 表单校验（不通过就 toast + 中止）
//   - 最大粒子数的自定义输入（不合法同样中止）
//   - 预览片段窗口不超过 15 秒（预览开始 / 结束时间现在是配置项，校验自然也该跟着走）
// 其余全部交给规格表生成的 buildConfigFromFields。
async function buildConfig(): Promise<RenderConfig | null> {
  const { valid, errors } = await form.value!.validate();
  if (!valid) {
    // 渲染参数表很长：不把用户带到出错的那一栏，按钮看起来就像「按了没反应」
    jumpToFirstError(errors);
    toast(t('has-error'), 'error');
    return null;
  }

  if (!updateMaxParticles()) {
    return null;
  }

  // `toRefs(ui)` 的索引签名让这两个名字在类型上可能是 undefined（其余键同理），取值时兜一下底
  const start = parseFloat(String(previewStart?.value ?? '')) || 0;
  const end = parseFloat(String(previewEnd?.value ?? '')) || 0;
  if (end && end - start > 15) {
    toast(t('error.preview-start-end-15s'), 'error');
    return null;
  }

  return buildConfigFromFields();
}

const DEFAULT_PRESET: Preset = {
  name: t('default-preset'),
  key: 'default',
  config: DEFAULT_RENDER_CONFIG,
};

async function getPresets() {
  let result = [DEFAULT_PRESET];
  let pairs = (await invoke('get_presets')) as Record<string, RenderConfig>;
  for (let key of Object.keys(pairs).sort()) {
    result.push({
      name: key,
      key,
      config: pairs[key]!,
    });
  }
  return result;
}
/* ---------------------- 改动通知 + 「未存进预设」的星号 ----------------------
   自动保存那套的一部分：界面里改一下就①通知外面存起来（渲染页存本地工作配置、
   批量页更新临时配置），②把预设下拉框里的名字标成 `*原名`（＝界面上的配置已经和原预设不一样了）。

   算「改过」的只有**用户**改的那些。会写 `ui` 的不只是用户：套用预设、材质包列表刷回来、
   谱面解析完按宽高比改分辨率都是程序化写入（写完叫一声 `markProgrammatic()`），
   所以基准是「上一批程序化写入落定之后构建出来的那份配置」(`baseline`)，而不是预设里存的那份。
   拿预设比不行：预设可能少几个键、键序也不同（后端结构体顺序 vs 字段表顺序），套用时既会按默认值补，
   于是「刚选中预设、一个字都没改」也会被算成改过。
   比对的是 `buildConfigFromFields()`（还没过表单校验的那份），所以把某个字段改回原值，星号自己就消失。
   防抖 400ms：拖一次滑杆、连点加减号不要每一下都往外发。 */
const dirty = ref(false);
let changeTimer: ReturnType<typeof setTimeout> | undefined;
/** 「没改过」的基准（怎么比见下面的 `canonical()`） */
let baseline = '';
/** 程序化写入 `ui` 的时间窗：窗口内的改动不算用户改的。用时间而不是布尔标志，
 *  是因为写 `ui` 与防抖回调之间隔着 400ms，标志什么时候被消费掉不好说。 */
let programmaticUntil = 0;
/** 上一次程序化写入落定之后构建出来的那份配置：只有「本批构建结果与它一模一样」才当成那次写入的回声 */
let programmaticBuilt = '';
/** 读回工作配置的那一批里，星号由读进来的那份说了算，别被这次写入的回声立刻抹掉 */
let keepDirtyOnProgrammatic = false;

/** 两份配置串起来比 —— 基准与当前值都出自 `buildConfigFromFields()`，键的先后天然一致，
 *  直接 `JSON.stringify` 就够（别用 `JSON.stringify(config, Object.keys(config))`：那种数组形式
 *  是**过滤键**而不是排序，会把 `resolution` / 颜色这些数组里的元素全变成 `null`）。 */
function canonical(config: RenderConfig): string {
  return JSON.stringify(config);
}

/** 程序化写入 `ui` 之后叫一声（套用配置、材质包列表回来、谱面改分辨率、切页回来读工作配置） */
function markProgrammatic() {
  programmaticUntil = Date.now() + 800;
  // 写入之后构建出来的那份才算「程序化写入的结果」（`applyConfig` 是同步写 `ui` 的，等一个 tick 就够）。
  // 光靠时间窗不行：用户在窗口里改的东西会被一起吞掉 —— 不标星、也不往外发。
  void nextTick(() => {
    programmaticBuilt = canonical(buildConfigFromFields());
  });
}

/** 把星号写进下拉框显示的名字里 —— 下拉框显示的是 model 自己的 `item-title`（`Preset.name`） */
function syncPresetLabel() {
  const base = presets.value.find((x) => x.key === preset.value.key);
  if (!base) return;
  const name = (dirty.value ? '*' : '') + base.name;
  if (preset.value.name !== name) preset.value = { ...base, name };
}

/** 当前界面就是 `preset.value` 的内容了：重新落一次基准（新建 / 替换预设之后用） */
function markClean() {
  baseline = canonical(buildConfigFromFields());
  dirty.value = false;
  syncPresetLabel();
}

/** 预设被删掉之后：界面上的值还在，但它已经不属于下拉框里显示的那个预设了 */
function markDirty() {
  dirty.value = true;
  syncPresetLabel();
}

/** 返回这一批改动算不算用户改的（程序化写入不发 `change`，免得外面把联动的结果当成用户改动） */
function updateDirty(): boolean {
  const built = canonical(buildConfigFromFields());
  // 程序化写入的回声：构建结果与那次写入的一模一样才算（用户在窗口里改过就不一样了）
  const echo = Date.now() <= programmaticUntil && built === programmaticBuilt;
  if (echo) {
    baseline = built;
    if (!keepDirtyOnProgrammatic) dirty.value = false;
    syncPresetLabel();
    return false;
  }
  keepDirtyOnProgrammatic = false;
  // 基准还是空的：这一批之前一次程序化写入都没有落定过（典型情况是弹窗刚打开时界面上的值
  // 恰好与预设一致，那次 `applyConfig` 什么也没改、watch 根本没响）。以前这里把这一批当成
  // 「基准」不发 `change`，于是**用户在弹窗里的第一处改动会整个丢掉**（批量页只听 `change`，
  // 那份工作配置就停在旧值上）。现在照旧发出去，只是没有基准可比，先按「改过」算。
  if (!baseline) {
    baseline = built;
    dirty.value = true;
    syncPresetLabel();
    return true;
  }
  dirty.value = built !== baseline;
  syncPresetLabel();
  return true;
}

/** 套用一份配置（下拉框里选中预设）：这一下不是用户改的，星号也要跟着这个预设重新算 */
function applyPreset(config: RenderConfig) {
  markProgrammatic();
  keepDirtyOnProgrammatic = false;
  applyConfigToUi(config);
  syncChartModOrder();
  // 「总分 / 偏移」的控件在谱面信息表单里（自己一份状态），套用预设时也要跟着这份配置走，
  // 否则预设里存的总分 / 偏移读出来只留在配置里、界面上还是旧值。没谱面时由 RenderView 稍后补写。
  setChartInfoSlots({
    scoreTotal: config.scoreTotal ?? DEFAULT_RENDER_CONFIG.scoreTotal,
    offset: config.offset ?? DEFAULT_RENDER_CONFIG.offset,
  });
}

/** 材质包列表刷新：列表刚到时可能改写界面上的选择，那也不是用户改的 */
async function refreshRespacks() {
  if (await updateRespacks()) markProgrammatic();
}

/** 按配置里的宽高比改分辨率（`RenderView.vue` 解析完谱面后调的）：也不是用户改的 */
function applyAspectRatioFromConfig() {
  markProgrammatic();
  applyAspectRatio(Number(ui.aspectRatio) || 16 / 9);
}

/** 配置侧「总分 / 偏移」的当前值：控件在谱面信息表单里，那边用它回填输入框 */
function chartInfoValues() {
  return { scoreTotal: chartInfoBindings.scoreTotal(), offset: chartInfoBindings.offset() };
}

/** 把「总分 / 偏移」写进配置，并把结果广播给谱面信息表单（程序化改写时用） */
function setChartInfoSlots(values: { scoreTotal?: number; offset?: number }) {
  if (values.scoreTotal !== undefined) bindChartInfoSlot('scoreTotal', values.scoreTotal);
  if (values.offset !== undefined) bindChartInfoSlot('offset', values.offset);
  emit('chartInfo', chartInfoValues());
}

/** `RenderView.vue` 的「调整偏移」拿到后端算出来的秒数后调：写回配置（界面按毫秒编辑） */
function setOffsetSeconds(seconds: number) {
  setChartInfoSlots({ offset: seconds });
}

/** 一批改动落定（防抖到点、或者组件要卸载被提前叫醒）：把工作状态发出去 */
function settleChanges() {
  changeTimer = undefined;
  const built = buildConfigFromFields();
  const changed = updateDirty();
  emit('state', { config: built, presetKey: preset.value.key, presetName: preset.value.name, dirty: dirty.value });
  if (changed) emit('change', built);
}

watch(ui, () => {
  clearTimeout(changeTimer);
  changeTimer = setTimeout(settleChanges, 400);
}, { deep: true });

/* 卸载前把还没到点的那一批补发出去。防抖是 400ms，「调完就切页」时那批改动一次都没发出去，
   而父组件的落盘 watcher（`useStorage`）此刻也已经随作用域停掉了 —— 两边都得补上才不会丢。
   只在真有计时器在等时补发：界面没改过就不该发事件（否则批量页会把「打开弹窗看看、没改」也标成 `*`）。 */
onBeforeUnmount(() => {
  if (changeTimer === undefined) return;
  clearTimeout(changeTimer);
  settleChanges();
});

const presets = ref([DEFAULT_PRESET]);
const preset = ref(DEFAULT_PRESET);
async function updatePresets() {
  presets.value = await getPresets();
  // 列表里找不到当前这个 key（刚读回来的工作配置就属于这种：它可能是个临时名字），
  // 那就留着界面上那个名字 —— 换成列表第一项会把这个名字连星号一起改掉。
  preset.value = presets.value.find((x) => x.key === preset.value.key) || { ...presets.value[0]!, name: preset.value.name };
  syncPresetLabel();
}
updatePresets();

// 「新建预设」的弹窗状态。
// 不用浏览器原生 `prompt(t('preset-create-title'))` —— 在 Tauri 里会弹一个与应用完全两个样子的
// 系统输入框；这里用普通 `v-dialog`：皮肤与「文件名格式」说明弹窗、
// 设置页的重置确认弹窗一致（`.log-card-only-window.phi-config-dialog`），
// 内容 = 标题 + 一个名字输入框 + 取消 / 确定两个按钮。
// 点「创建」时先把配置构建出来（校验不过就不开弹窗），确认时才真正落盘。
const createDialog = ref(false);
const createName = ref('');
/** 「创建」那一刻构建好的配置，等用户在弹窗里敲完名字再落盘 */
let createConfig: RenderConfig | null = null;

/** 父组件把上次离开时的「工作配置」读回界面：值、下拉框里那个名字、星号一起还原。
 *  这一批写入不是用户改的（`markProgrammatic`），但星号要照旧显示（`keepDirtyOnProgrammatic`）；
 *  基准取「回来之后这份」，之后用户再改才重新亮星号。 */
function restoreWorking(state: WorkingState) {
  markProgrammatic();
  applyConfigToUi(state.config);
  syncChartModOrder();
  setChartInfoSlots({
    scoreTotal: state.config.scoreTotal ?? DEFAULT_RENDER_CONFIG.scoreTotal,
    offset: state.config.offset ?? DEFAULT_RENDER_CONFIG.offset,
  });
  // 名字缺了（旧版本这个键里存的是一份裸配置）就用列表第一项的名字兜底，别让下拉框空着
  preset.value = { key: state.presetKey, name: state.presetName || presets.value[0]?.name || '', config: state.config };
  baseline = canonical(buildConfigFromFields());
  dirty.value = state.dirty;
  keepDirtyOnProgrammatic = true;
  syncPresetLabel();
}

async function openRespackFolder() {
  try {
    await invoke('open_respack_folder');
  } catch (e) {
    toastError(e);
  }
}

/** 点「创建」：先把配置构建出来（表单校验不过就直接中止，不打开弹窗），再问名字 */
async function createPreset() {
  let config = await buildConfig();
  if (!config) return;
  createConfig = config;
  createName.value = '';
  openCreateDialog();
}

/** 弹窗里点「确定」（或名字输入框按回车）：名字定下来了才真正落盘 */
async function confirmCreatePreset() {
  const config = createConfig;
  if (!config) return;
  const name = createName.value.trim();
  if (!name.length) return;
  if (name === 'default' || name === t('default-preset')) {
    toast(t('preset-cannot-use-default'), 'error');
    return;
  }
  try {
    await invoke('add_preset', { name, config });
    await updatePresets();
    preset.value = presets.value.find((x) => x.key === name) || presets.value[0]!;
    markClean();
    toast(t('preset-created'), 'success');
    createDialog.value = false;
    createConfig = null;
  } catch (e) {
    toastError(e);
  }
}
async function deletePreset() {
  try {
    await invoke('remove_preset', { name: preset.value.key });
    await updatePresets();
    markDirty();
    toast(t('preset-deleted'), 'success');
  } catch (e) {
    toastError(e);
  }
}
async function replacePreset() {
  let config = await buildConfig();
  if (!config) return;
  try {
    await invoke('remove_preset', { name: preset.value.key });
    await invoke('add_preset', { name: preset.value.key, config });
    await updatePresets();
    markClean();
    toast(t('preset-replaced'), 'success');
  } catch (e) {
    toastError(e);
  }
}

/**
 * 对外暴露的接口 —— `RenderView.vue` / `BatchView.vue` 用模板 ref 拿到的组件实例上只有这里的成员。
 *
 * ⚠️ `<script setup>` 的组件默认是**封闭**的：**没有 `defineExpose` 就一个成员都拿不到**。
 * 一旦这段暴露丢了，症状是预览直接报错、应用预设静默失效：
 *   - `configView.value!.buildConfig()` → `configView.value.buildConfig is not a function`（预览）
 *   - `configView.value?.applyConfig(config)` → 可选链不报错，于是预设读进界面时什么都没发生
 * 以后从父组件调用 ConfigView 的方法，记得同时在这里登记。
 */
defineExpose({
  buildConfig,
  // 谱面信息表单里的「总分 / 偏移」→ 配置里的同名字段（RenderView 解析完谱面、或表单改动时调）
  setChartInfoSlots,
  chartInfoValues,
  // 切页回来时把工作配置（值 + 名字 + 星号）读回界面
  restoreWorking,
  // 下面几个都包了一层：套用配置、材质包列表回来、谱面改分辨率这些**程序化**写入
  // 也要把星号基准重取一次，否则界面上的值明明没被用户动过，星号却过一会儿自己冒出来
  applyConfig: applyPreset,
  applyAspectRatio: applyAspectRatioFromConfig,
  setOffsetSeconds,
  applyResolution,
  updateMaxParticles,
  updateBitrate,
  updateRespacks: refreshRespacks,
});

</script>


<template>
  <!-- 单一根节点：ConfigView 被 RenderView / BatchView 两处复用，
       属性（含 RenderView 传下来的 --config-scroll-max-height）要能落到根元素再往下继承 -->
  <div class="config-root">
  <v-form ref="form" validateOn="eager" class="scroll-mask config-scroll">
    <!-- ===== 谱面信息（含曲绘横幅）=====
         放在整页最上面，作为「当前谱面」的抬头。
         横幅本体由 RenderView 经 chart-head 插槽传入（./ChartHero.vue），
         下方那张可编辑的表单仍写在 RenderView 里、走 chart-info 插槽。
         未导入谱面时不可折叠：横幅只显示一句拖放提示，下面没有字段。 -->
    <PhiSection v-if="hasChart || showDropHint" id="sec-chart-info" variant="hero" :collapsible="!!hasChart">
      <template #head>
        <slot name="chart-head">{{ t('title.chart-info') }}</slot>
      </template>
      <slot v-if="hasChart" name="chart-info"></slot>
    </PhiSection>

    <!-- ===== 渲染页现在是两级结构 =====
         一级 = PhiGroup（渲染 / 谱面 / 更多），二级 = 组里的 PhiSection。
         App.vue 的左栏导航（renderGroups）与这里的层级一一对应，改一边要同步另一边。
         「预设配置」不是一级分组，而是收在「渲染」组里、放在该组最上面。 -->

    <!-- ===== 渲染 ===== -->
    <PhiGroup id="grp-render" :title="t('title.render-group')">
      <!-- 预设配置：组内第一条，按组内规矩用 PhiSection（DOM id 是 sec-preset，
           App.vue 的 renderGroups 与之同步）。 -->
      <PhiSection id="sec-preset" :title="t('presets')">
        <!-- 按钮改成贴着输入框右边的一排小图标按钮（原来每个都占 1/5 宽的深色大按钮，太重）。
             图标含义写在 title 属性里，鼠标悬停能看到；下拉框自己不带 label，标题已在分区上。 -->
        <div class="preset-row">
          <!-- 内置的「默认」预设（`key === 'default'`）里那个名字显示成灰色：
               自己建的预设纯白，内置那份退一档，跟占位符、禁用项一个灰。
               别删按钮上那两条 `:disabled="preset.key === 'default'"` 也是同一个判断。 -->
          <v-combobox density="compact" hide-details="auto" @update:model-value="(val: Preset) => applyPreset(val.config)" :items="presets"
            item-title="name" v-model="preset" style="flex: 1;" :class="{ 'preset-default': preset.key === 'default' }"></v-combobox>
          <v-btn icon="mdi-refresh" variant="text" size="small" :title="t('preset-refresh')" @click="updatePresets"></v-btn>
          <v-btn icon="mdi-plus" variant="text" size="small" :title="t('preset-create')" @click="createPreset"></v-btn>
          <v-btn icon="mdi-delete-outline" variant="text" size="small" :title="t('preset-delete')" :disabled="preset.key === 'default'"
            @click="deletePreset"></v-btn>
          <v-btn icon="mdi-swap-horizontal" variant="text" size="small" :title="t('preset-replace')" :disabled="preset.key === 'default'"
            @click="replacePreset"></v-btn>

        </div>
      </PhiSection>

      <PhiSection id="sec-respack" :title="t('respack')">
        <div class="preset-row">
          <v-combobox density="compact" hide-details="auto" :items="respacks" item-title="name" v-model="respack" style="flex: 1;"></v-combobox>
          <!-- 选中的包不在 appendant/ 里：标出来，免得点了预览才看到下载提示 -->
          <!-- 可选包（appendant.official）缺了不标：它会自动退回内置默认皮肤 -->
          <v-icon v-if="respack && respack.present === false && !isOptionalAppendant(respack.name)" color="warning" :title="respackMissingTip">
            mdi-alert-circle-outline
          </v-icon>
          <v-btn icon="mdi-refresh" variant="text" size="small" :title="t('respack-refresh')" @click="refreshRespacks"></v-btn>
          <v-btn icon="mdi-folder-open-outline" variant="text" size="small" :title="t('respack-open')" @click="openRespackFolder"></v-btn>
        </div>
      </PhiSection>

      <!-- ===== 参数 =====
           本分区对应 DOM id `sec-params`。
           同一个分区内按以下次序重排：勾选框在前，文本框在后，
           最后是「文件名格式」与 Tip（Tip 是 RenderView
           插进来的 `#params-tip`）—— 这两项都是整行宽的长文本框，按惯例**单独放第二个
           `.cfg-grid`**（只有 full 条目的网格才不画栏间竖线，见下面那段注释）。
           谱面侧那几项（强制宽高比 / 折叠式入场 / 宽:高 / 预览开始时间 / 预览结束时间）
           也是**配置项**，所以由本文件直接渲染、不走插槽；「总分」「偏移」则搬进了谱面信息
           （见 RenderView 的 chart-info 插槽）。
           「保留帧缓冲（拖影效果）」也搬到了谱面组的「更多」（`sec-more-chart`）。
           这里只剩一个 `.cfg-grid`（同一分区里多个并列网格早已合并成一个）。 -->
      <PhiSection id="sec-params" :title="t('title.params')">
        <div class="cfg-grid">
          <!-- ===== 勾选框在前 ===== -->
          <!-- MPEG4 是软件编码，`get_encoder()` 在它这里先返回、根本不看「硬件加速」，
               选它时这一项没有作用，灰掉。 -->
          <CfgSwitch field="hardwareAccel" :label="t('hw-accel')" v-model="hwAccel" :tip="t('hw-accel-tips')" :disabled="encoder === encoderList[2]" />
          <!-- 「高性能模式」在设置页（挨着「默认展开侧边栏」）：
               它是 app 配置项、由后端在提交渲染时注入，不是每份渲染配置的开关；
               所以本页不出现第二个「性能」开关。 -->
          <CfgSwitch field="dynamicBitrateControl" v-model="dynamicBitrateControl" />
          <CfgSwitch field="renderLoading" v-model="renderLoading" />
          <!-- 三级菜单：激进优化紧跟渲染管线开关；
               子项收进齿轮弹窗，勾选框只管开关。
              子项不用自己判 `aggressiveChart`：总开关关着时它们在规格表里被灰掉，
              生效值由 `config/couplings.ts` 的 `applyCouplings()` 在发渲染请求时压一遍。 -->
          <PhiSubMenu field="aggressiveChart" :default-value="DEFAULT_RENDER_CONFIG.aggressiveChart" id="sec3-aggressive" :label="t('aggressive-chart')" :tip="t('aggressive-chart-tips')" v-model="aggressiveChart">
            <div class="cfg-grid">
              <CfgSwitch field="aggressiveNote" v-model="aggressiveNote" />
              <CfgSwitch field="aggressiveParticle" v-model="aggressiveParticle" />
            </div>
          </PhiSubMenu>
          <!-- 「附加着色器」（`renderExtra`）在谱面组的「元素」分区末尾：
               它管的是谱面自带 extra.json 里的表演着色器，属于「谱面画什么」，
               不跟渲染管线（编码、抗锯齿）摆在一起。 -->
          <!-- 谱面侧渲染参数：它们是配置项，会进预设、
               进 config.toml，也出现在批量页的预设弹窗里。 -->
          <CfgSwitch field="forceAspectRatio" v-model="forceAspectRatio" />
          <CfgSwitch field="foldAnimation" v-model="foldAnimation" />
          <!-- 「谱面修改」那一整块控件已经搬到 DPE 的谱面修改页（`../ChartModView.vue`）：
               它改的是同一份渲染配置，所以这里的字段与顺序表同步都还留着。 -->
          <!-- ===== 文本框在后 ===== -->
          <!-- 「偏移」与「总分」不在本分区：「渲染参数」的空状态（未导入谱面）里也能改。 -->
          <CfgField field="resolution">
            <v-combobox density="compact" hide-details="auto" :items="resolutionList" :rules="[resolutionRule]" v-model="resolution" @update:model-value="commitResolution"></v-combobox>
          </CfgField>
          <CfgField field="fps">
            <v-combobox density="compact" hide-details="auto" :items="fpsList" type="number" :rules="[RULES.int, RULES.positive]" v-model="fps"></v-combobox>
          </CfgField>
          <CfgField :label="t('anti-aliasing')" :tip="t('sample-count-tips')" field="sampleCount">
            <!-- 拖影画在单采样的累积缓冲上，抗锯齿在这种模式下没有意义，直接锁死 -->
            <v-autocomplete density="compact" hide-details="auto" v-model="sampleCount" :items="antiAliasingList" item-title="title" item-value="value" :disabled="preserveFramebuffer"></v-autocomplete>
          </CfgField>
          <CfgField :label="t('encoder')" :tip="t('video-encoder-tip')" :default="encoderList[0]">
            <v-combobox density="compact" hide-details="auto" v-model="encoder" :items="encoderList"></v-combobox>
          </CfgField>
          <CfgField v-if="encoder !== encoderList[2]" :label="dynamicBitrateControl ? t('bitrate-crf') : t('bitrate')" :tip="dynamicBitrateControl ? t('bitrate-crf-tip') : undefined" field="bitrate">
            <v-combobox v-if="dynamicBitrateControl" density="compact" hide-details="auto" :items="bitrateCrfList" type="number" :rules="[isCrf]" v-model="bitrate"></v-combobox>
            <v-combobox v-else density="compact" hide-details="auto" :items="bitrateList" :rules="[isBitrate]" v-model="bitrate"></v-combobox>
          </CfgField>
          <CfgField :label="`${t('width')} : ${t('height')}`" :tip="t('width-height-tip')" :default="'16 : 9'">
            <!-- 配置里只存一个比值（`aspectRatio`），这两个框是它的显示形式（见本文件上面的
                 `aspectWidth / aspectHeight` 与 `commitAspect()`）；两个框都改完才写回比值。
                 两个框按剩余宽度平分（原来各限 96px，整行比上下两格窄一截）。 -->
            <v-text-field type="number" density="compact" hide-details="auto" style="flex: 1 1 0; min-width: 0" :rules="[RULES.positive]" v-model="aspectWidth" @update:modelValue="commitAspect()"></v-text-field>
            <span class="cfg-colon">:</span>
            <v-text-field type="number" density="compact" hide-details="auto" style="flex: 1 1 0; min-width: 0" :rules="[RULES.positive]" v-model="aspectHeight" @update:modelValue="commitAspect()"></v-text-field>
          </CfgField>
          <!-- 这一格是最大粒子数；「偏移」「总分」在谱面信息里（见 RenderView 的 chart-info 插槽）。 -->
          <CfgField field="maxParticles" :label="t('max-particles')"><v-combobox density="compact" hide-details="auto" :disabled="!particle" :rules="[RULES.notEmpty]" :items="maxParticlesTextList" v-model="maxParticlesText"></v-combobox></CfgField>
          <CfgField field="previewStart" :label="t('info.previewStart')" :tip="t('info.previewStart-tip')">
            <v-text-field type="text" density="compact" hide-details="auto" :rules="[RULES.positiveOrZero]" v-model="previewStart" @change="previewStart = normalizeSecondsText(previewStart)" @keydown.enter="blurOnEnter"></v-text-field>
          </CfgField>
          <CfgField field="previewEnd" :label="t('info.previewEnd')" :tip="t('info.previewEnd-tip')">
            <v-text-field type="text" density="compact" hide-details="auto" v-model="previewEnd" @change="previewEnd = normalizeSecondsText(previewEnd)" @keydown.enter="blurOnEnter"></v-text-field>
          </CfgField>
          <CfgField field="endingLength"><v-text-field density="compact" hide-details="auto" v-model="endingLength" type="text" :rules="[RULES.notEmpty]" @change="endingLength = normalizeSecondsText(endingLength)" @keydown.enter="blurOnEnter"></v-text-field></CfgField>
          <CfgField field="playStartTime" :label="t('render-start-time')" :tip="t('render-start-time-tip')"><v-text-field density="compact" hide-details="auto" v-model="playStartTime" type="text" :rules="[RULES.positiveOrZero]" @change="playStartTime = normalizeSecondsText(playStartTime)" @keydown.enter="blurOnEnter"></v-text-field></CfgField>
          <CfgField field="playEndTime" :label="t('render-end-time')" :tip="t('render-end-time-tip')"><v-text-field density="compact" hide-details="auto" v-model="playEndTime" type="text" :rules="[RULES.positiveOrNull]" @change="playEndTime = normalizeSecondsText(playEndTime)" @keydown.enter="blurOnEnter"></v-text-field></CfgField>
        </div>
        <!-- ===== 文件名格式 + Tip（放在「参数」的最后）=====
             这两项都是整行宽的**长文本框**，**单独放一个「只有 full 条目」的网格**：
             `design/config.css:83` 那条 `:has()` 规则会给这种网格去掉栏间竖线；
             要是跟上面的三栏条目挤在同一个网格里，那两条竖线会横穿这两个长输入框。
             模板往往有几十个字符、放不进一行：`:tip` 会挂成条目根元素的原生 `title`，
             悬停就能看全（提示与说明弹窗里的变量表是同一句话，见 locale 的 `file-name-format-tip`）；
             输入框本身按 `config.css` 的 `.cfg-item--full` 规则占掉除条目名以外的整行。 -->
        <div class="cfg-grid">
          <CfgField field="fileNameFormat" :label="t('file-name-format')" :tip="t('file-name-format-tip')" full><v-text-field density="compact" hide-details="auto" v-model="fileNameFormat" type="text" :rules="[RULES.notEmpty, RULES.notNull]" append-inner-icon="mdi-help-circle-outline" @click:append-inner="openFileNameFormatDialog"></v-text-field></CfgField>
          <slot name="params-tip"></slot>
        </div>
      </PhiSection>
      <PhiSection id="sec-audio" :title="t('title.audio')">
        <!-- 全部挤成一行：音乐音量 / 音效音量 / 声道设定（文本框）
             + 音效限幅（文本框）
             + 无损音频 / 响度均衡 / 混音优化 / 强制限幅（勾选框，格式与「渲染项目」一致） -->
        <div class="cfg-grid"><CfgField :label="t('volume-music')" v-if="!loudnessEqualization" field="volumeMusic"><v-text-field density="compact" hide-details="auto" type="number" :rules="[RULES.positiveOrZero]" v-model="volumeMusic"></v-text-field></CfgField><CfgField :label="t('volume-music-ratio')" v-if="loudnessEqualization" field="volumeMusic"><v-text-field density="compact" hide-details="auto" type="number" :rules="[RULES.positiveOrZero]" v-model="volumeMusic"></v-text-field></CfgField><CfgField field="volumeSfx"><v-text-field density="compact" hide-details="auto" type="number" :rules="[RULES.positiveOrZero]" v-model="volumeSfx"></v-text-field></CfgField><PhiSubMenu id="sec3-channel" :label="t('channel-settings')" :tip="t('channel-settings-tip')" :model-value="false" no-toggle><div class="cfg-grid"><CfgField field="musicLeftGain"><v-text-field density="compact" hide-details="auto" type="number" :rules="[RULES.positiveOrZero]" v-model="musicLeftGain"></v-text-field></CfgField><CfgField field="musicRightGain"><v-text-field density="compact" hide-details="auto" type="number" :rules="[RULES.positiveOrZero]" v-model="musicRightGain"></v-text-field></CfgField><CfgField field="sfxLeftGain"><v-text-field density="compact" hide-details="auto" type="number" :rules="[RULES.positiveOrZero]" v-model="sfxLeftGain"></v-text-field></CfgField><CfgField field="sfxRightGain"><v-text-field density="compact" hide-details="auto" type="number" :rules="[RULES.positiveOrZero]" v-model="sfxRightGain"></v-text-field></CfgField><CfgSwitch field="separateTracks" v-model="separateTracks" /><CfgSwitch field="stereoHit" v-model="stereoHit" /></div></PhiSubMenu><CfgField field="limitThreshold"><v-text-field density="compact" hide-details="auto" type="number" :rules="[RULES.alpha01]" :disabled="!forceLimit" v-model="limitThreshold"></v-text-field></CfgField><CfgSwitch field="hires" v-model="hires" /><CfgSwitch field="loudnessEqualization" v-model="loudnessEqualization" /><CfgSwitch field="audioMixOptimization" v-model="audioMixOptimization" /><CfgSwitch field="forceLimit" v-model="forceLimit" /></div>
      </PhiSection>
      <PhiSection id="sec-player" :title="t('title.player')">
        <!-- 全部挤成一行：头像 / RKS / 课题模式颜色 / 课题模式等级 / 玩家名（各占 1/5） -->
        <div class="cfg-grid"><CfgField :label="t('player-avatar')" :tip="t('player-avatar-tip')" field="playerAvatar"><v-text-field density="compact" hide-details="auto" readonly accept="image/*" @click="chooseAvatar" @click.clear="playerAvatar = undefined" clearable :model-value="playerAvatar ? playerAvatar.split('\\').pop()!.split('/').pop() : ''"></v-text-field></CfgField><CfgField field="playerRks"><v-text-field density="compact" hide-details="auto" :rules="[RULES.positiveOrZero]" type="number" v-model="playerRks"></v-text-field></CfgField><CfgField field="challengeColor"><v-autocomplete density="compact" hide-details="auto" :rules="[RULES.notEmpty]" :items="t('challenge-colors').split(',')" v-model="challengeColor"></v-autocomplete></CfgField><CfgField field="challengeRank"><v-text-field density="compact" hide-details="auto" :rules="[RULES.int, RULES.positiveOrZero]" type="number" v-model="challengeRank"></v-text-field></CfgField><CfgField field="playerName"><v-text-field density="compact" hide-details="auto" v-model="playerName"></v-text-field></CfgField></div>
      </PhiSection>
      <!-- ===== 更多（渲染组的尾巴）=====
           「其他语言」在本组末尾这个二级分区「更多」里，
           形态是「罗马模式」「中文模式」**两条独立开关**（各一个 ✅/❌）。 -->
      <PhiSection id="sec-more-render" :title="t('more')">
        <div class="cfg-grid">
          <!-- 两条各自独立的条目（各一个 ✅/❌）：后端是 `roman` / `chinese`
               两个独立布尔键，两条互不影响。
               `CfgRadio.vue` 因此暂时没有人引用（留在仓库里备用，样式在 `design/config.css` 的 `.cfg-radio*`）。 -->
          <CfgSwitch field="roman" v-model="roman" />
          <!-- 两个都开着时罗马音的优先级更高（`applyCouplings` 把中文压成关），所以中文在罗马音开着时不可点。 -->
          <CfgSwitch field="chinese" v-model="chinese" :disabled="roman" />
          <!-- Milthm 界面还没完工，入口先不露出；配置项（renderUiMilthm）仍可由 config.toml 打开。
               完工后把这一行放回去即可。 -->
          <!-- <CfgSwitch field="renderUiMilthm" v-model="renderUiMilthm" /> -->
        </div>
      </PhiSection>
    </PhiGroup>

    <!-- ===== 谱面 ===== -->
    <PhiGroup id="grp-chart" :title="t('title.chart')">
      <!-- ===== 功能之间的先后关系 =====
           上级没启用时，下级一律绑定 disabled（变灰、不可改），表达式就是「取反那个上级开关」。
           注意要带上整条上级链: 上级被灰掉时它自己的值还留着，所以下级得把链条上每一级都取反写进去
           （例: 关掉「背景」后，「背景暗淡」与「背景模糊」也必须一起灰 -> !renderBg）：
             判定线       → 其他判定线 / 判定线染色 / 判定线调试
             按键         → 按键染色 / 按键缩放 / 按键调试 / 双押提示 / 按键激进优化
             打击特效     → 打击特效染色
             打击特效 或 特效粒子（任一开着）→ 粒子限制
             难度         → 自定义难度         连击数 → COMBO 文字
             背景         → 背景暗淡（0 = 不压暗）/ 背景模糊
             噪域         → 噪域火花 / 噪声斑点 / 噪域扭曲 / 各个噪域参数 /
                            简化噪域 →( 直接镂空 / 简化噪域不透明度 / 简化噪域颜色 /
                                       简化噪域文字 → 文字颜色、文字淡色 )
                            强制定位 →( 强制定位范围着色 / 矩形高度·宽度·时间窗 )
             判定范围     → 显现时间 / 不透明度 / 过渡时间 / 宽度 / 长度 / 颜色
             激进优化     → 按键激进优化 / 粒子激进优化
             拖影效果     → 背景 / 抗锯齿（拖影画在单采样累积缓冲上，见 `config/couplings.ts`）
             罗马音 ↔ 中文（互相关闭：打开一个就把另一个关掉） -->
      <!-- 显示名是「元素」/ "Elements"，但 locale 键 `render-item`、DOM id `sec-render-item`、
           `fields.ts` 里的分组键都还是旧的 `render-item`（只改了显示值）。
           下面两处注释里出现的「谱面元素」是旧显示名的引用，保留。 -->
      <PhiSection id="sec-render-item" :title="t('render-item')">
                  <div class="cfg-grid">
                    <!-- 本网格的次序：按键 双押提示 打击特效 特效粒子 判定线 噪域
                         背景 暂停按钮 曲目名称 分数 难度 定数 连击数 进度条 附加着色器
                         （前半是元素开关，后半是界面叠加项，附加着色器收尾）。
                         「判定线」这一格排第 5，与「判定线」分区表头那个 ⏻ 是同一个
                         `renderLine`，所以那边照样能开关、子项照样跟着变灰。 -->
                    <CfgSwitch field="renderNote" v-model="renderNote" />
                    <CfgSwitch field="renderDoubleHint" v-model="renderDoubleHint" :disabled="!renderNote" />
                    <CfgSwitch field="particle" v-model="particle" />
                    <CfgSwitch field="particleSquare" v-model="particleSquare" :disabled="!particle" />
                    <CfgSwitch :label="t('render-line')" :tip="t('render-line-tip')" v-model="renderLine" field="renderLine" />
                    <CfgSwitch field="renderBlockArea" v-model="renderBlockArea" />
                    <!-- 背景：「拖影效果」开着时必须关掉（那一趟会整屏盖掉上一帧，见 `sec-more-chart`），
                         所以那时这个开关灰掉、点不动 —— 与「打击特效」关掉时它下面那几个一样，
                         用模板上的 `:disabled` 灰；界面上选的值不动，交出去的生效值由
                         `config/couplings.ts` 的 `applyCouplings()` 压成 false。 -->
                    <CfgSwitch field="renderBg" v-model="renderBg" :disabled="preserveFramebuffer" />
                    <CfgSwitch field="renderUiPause" v-model="renderUiPause" />
                    <CfgSwitch field="renderUiName" v-model="renderUiName" />
                    <CfgSwitch field="renderUiScore" v-model="renderUiScore" />
                    <CfgSwitch field="renderUiDifficulty" v-model="renderUiDifficulty" />
                    <CfgSwitch field="renderUiLevel" v-model="renderUiLevel" :disabled="!renderUiDifficulty" />
                    <CfgSwitch field="renderUiCombo" v-model="renderUiCombo" />
                    <CfgSwitch field="renderUiBar" v-model="renderUiBar" />
                    <!-- 「附加着色器」：谱面 extra.json 里的表演着色器开关，
                         与渲染管线无关，所以排在元素网格的最后。 -->
                    <CfgSwitch field="renderExtra" v-model="renderExtra" />
          <!-- `chart-ratio`（谱面缩放）、`judgeOffset`（判定偏移）与
               `fadeAbove` / `fadeBelow`（上隐 / 下隐窗口）都在下面的「界面」分区；
               `speed`（速度）在谱面组的「更多」分区。这个分区剩下的都是开关，网格里不混数值项。 -->
        </div>
      </PhiSection>
      <!-- ===== 界面 =====
           分区显示名是「界面」，locale 键仍是 `title.background`。 -->
      <PhiSection id="sec-chart-bg" :title="t('title.background')">
        <div class="cfg-grid">
          <!-- 「界面调试」：三级菜单行（与「谱面进水」「判定范围」同一种形态）——开关就是 `chartDebugUi`，
               齿轮里上半段调浮层的中心锚点 / 字号 / 不透明度，下半段勾选要显示哪些段；没勾选时齿轮不出现。
               排在本分区最前：它只描述界面调试浮层自己怎么画，与下面「附加着色器限制」无关。 -->
          <PhiSubMenu field="chartDebugUi" :default-value="DEFAULT_RENDER_CONFIG.chartDebugUi" id="sec3-chart-debug-ui" :label="t('chart-debug-ui')" :tip="t('chart-debug-ui-tip')" v-model="chartDebugUi">
            <div class="cfg-grid">
              <!-- 位置 / 外观在前，显示开关在后；中间只留一段空隙，不画线、不写标题。 -->
              <CfgField field="chartDebugUiAnchorX"><v-text-field density="compact" hide-details="auto" v-model="chartDebugUiAnchorX" type="number" :rules="[RULES.notEmpty, RULES.number]"></v-text-field></CfgField>
              <CfgField field="chartDebugUiAnchorY"><v-text-field density="compact" hide-details="auto" v-model="chartDebugUiAnchorY" type="number" :rules="[RULES.notEmpty, RULES.number]"></v-text-field></CfgField>
              <CfgField field="chartDebugUiSize"><v-text-field density="compact" hide-details="auto" v-model="chartDebugUiSize" type="number" :rules="[RULES.notEmpty, RULES.positive]"></v-text-field></CfgField>
              <CfgField field="chartDebugUiAlpha"><v-text-field density="compact" hide-details="auto" v-model="chartDebugUiAlpha" type="number" :rules="[RULES.notEmpty, RULES.alpha01]"></v-text-field></CfgField>
              <div class="cfg-gap" aria-hidden="true"></div>
              <CfgSwitch field="chartDebugUiNoteCount" v-model="chartDebugUiNoteCount" />
              <CfgSwitch field="chartDebugUiTap" v-model="chartDebugUiTap" />
              <CfgSwitch field="chartDebugUiHold" v-model="chartDebugUiHold" />
              <CfgSwitch field="chartDebugUiFlick" v-model="chartDebugUiFlick" />
              <CfgSwitch field="chartDebugUiDrag" v-model="chartDebugUiDrag" />
              <!-- 实时 BPM 自成一个区：与上面的按键数量之间同样只留空隙。 -->
              <div class="cfg-gap" aria-hidden="true"></div>
              <CfgSwitch field="chartDebugUiBpm" v-model="chartDebugUiBpm" />
              <CfgSwitch field="chartDebugUiBpmColor" v-model="chartDebugUiBpmColor" />
              <CfgField field="chartDebugUiBpmTextOffset"><v-text-field density="compact" hide-details="auto" v-model="chartDebugUiBpmTextOffset" type="number" :rules="[RULES.notEmpty, RULES.number]"></v-text-field></CfgField>
              <CfgField field="chartDebugUiBpmTextSize"><v-text-field density="compact" hide-details="auto" v-model="chartDebugUiBpmTextSize" type="number" :rules="[RULES.notEmpty, RULES.positive]"></v-text-field></CfgField>
            </div>
          </PhiSubMenu>
          <CfgSwitch field="effectChartInput" v-model="effectChartInput" />
          <!-- 配置里的 `render_bg_dim` 由下面这个数值派生（见 script 里的 watch），0 就是不压暗。 -->
          <CfgField field="chartRatio" :label="t('chart-ratio')"><v-text-field density="compact" hide-details="auto" type="number" :rules="[RULES.notEmpty, RULES.positive]" :model-value="String(chartRatio)" @update:model-value="(v: string) => { const n = parseFloat(v); if (Number.isFinite(n)) chartRatio = n; }"></v-text-field></CfgField>
          <!-- 判定偏移与上隐 / 下隐窗口都是谱面怎么呈现的数值，挨着「谱面缩放」排：
               缩放 → 偏移 → 窗口。三项都是配置项，会进预设与 config.toml。 -->
          <CfgField field="judgeOffset" :label="t('judgeOffset')" :tip="t('judgeOffset-tip')"><v-text-field density="compact" hide-details="auto" v-model="judgeOffset" type="number" :rules="[RULES.notEmpty]"></v-text-field></CfgField>
          <!-- 上隐 / 下隐裁的是按键的可视窗口，按键关掉时没有作用，跟着灰掉。 -->
          <CfgField field="fadeAbove"><v-text-field density="compact" hide-details="auto" v-model="fadeAbove" type="number" :disabled="!renderNote" :rules="[RULES.notEmpty, RULES.positiveOrZero]"></v-text-field></CfgField>
          <CfgField field="fadeBelow"><v-text-field density="compact" hide-details="auto" v-model="fadeBelow" type="number" :disabled="!renderNote" :rules="[RULES.notEmpty, RULES.positiveOrZero]"></v-text-field></CfgField>
          <!-- 0~1 范围的项用数值输入框（`CfgSlider` 全项目已不再被引用），0 等于不压暗（见上面的 watch）。 -->
          <CfgField field="backgroundDim" :label="t('background-dim')"><v-text-field density="compact" hide-details="auto" type="number" :disabled="!renderBg" :rules="[RULES.notEmpty, RULES.positiveOrZero]" :model-value="String(backgroundDim)" @update:model-value="(v: string) => { const n = parseFloat(v); if (Number.isFinite(n)) backgroundDim = n; }"></v-text-field></CfgField>
          <CfgField field="bgBlurriness"><v-text-field density="compact" hide-details="auto" :disabled="!renderBg" v-model="bgBlurriness" type="number" :rules="[RULES.positiveOrZero, RULES.less10000]"></v-text-field></CfgField>
          <CfgField field="watermark"><v-textarea density="compact" hide-details="auto" rows="1" auto-grow v-model="watermark"></v-textarea></CfgField>
          <CfgField field="combo"><v-textarea density="compact" hide-details="auto" rows="1" auto-grow :disabled="!renderUiCombo" :rules="[RULES.notCOMBO]" v-model="combo"></v-textarea></CfgField>
          <!-- 「纯色背景」：填了十六进制颜色就整屏铺这个颜色（不画背景贴图）；留空 = 用谱面自带背景。 -->
          <CfgField field="solidBg" :label="t('solid-bg')" :tip="t('solid-bg-tip')" :default="null"><v-textarea density="compact" hide-details="auto" rows="1" auto-grow v-model="solidBg" :rules="[RULES.hexColorOptional]"></v-textarea></CfgField>
          <CfgField field="difficulty"><v-textarea density="compact" hide-details="auto" rows="1" auto-grow :disabled="!renderUiDifficulty" v-model="difficulty"></v-textarea></CfgField>
        </div>
      </PhiSection>
      <!-- 二级总开关：「按键」标题行上那个开关就是「渲染项目」里的「按键」开关
           （`renderNote`），两处是同一个值，关掉时整块收起。 -->
      <PhiSection id="sec-chart-key" :title="t('title.keys')" v-model:gate="renderNote" :default-value="DEFAULT_RENDER_CONFIG.renderNote">
        <!-- Note 等比缩放 / Hold 尾部遮罩 / 允许负长度 Hold / 隐藏负透明度判定线 Note /
             Hold 打击特效间隔倍率（它们与谱面信息同名，也是配置项，会进预设与 config.toml） -->
        <div class="cfg-grid">
          <CfgSwitch field="noteUniformScale" v-model="noteUniformScale" />
          <CfgSwitch field="holdPartialCover" v-model="holdPartialCover" />
          <CfgSwitch field="negativeLengthHold" v-model="negativeLengthHold" />
          <CfgSwitch field="hideNotesOnNegativeLineAlpha" v-model="hideNotesOnNegativeLineAlpha" />
          <CfgSwitch field="noteSplitStretch" v-model="noteSplitStretch" :disabled="!renderNote" />
          <!-- Hold 打击特效跟着「打击特效」走，所以它的上级链比上面三个多一条 -->
          <CfgField field="holdParticleIntervalRatio" :label="t('info.hold-particle-interval-ratio')" :tip="t('info.hold-particle-interval-ratio-tip')">
            <v-text-field type="number" density="compact" hide-details="auto" :disabled="!renderNote || !particle" :rules="[RULES.positive]" v-model="holdParticleIntervalRatio"></v-text-field>
          </CfgField>
          <CfgField field="noteScale" :label="t('note-scale')"><v-text-field density="compact" hide-details="auto" type="number" :disabled="!renderNote" :rules="[RULES.notEmpty, RULES.positiveOrZero]" :model-value="String(noteScale)" @update:model-value="(v: string) => { const n = parseFloat(v); if (Number.isFinite(n)) noteScale = n; }"></v-text-field></CfgField>
          <!-- 按键透明度：行里平时显示总透明度，齿轮里是四种键型各自的透明度 -->
          <PhiSubMenu id="sec3-note-alpha" field="noteAlpha" :default-value="DEFAULT_RENDER_CONFIG.noteAlpha" :label="t('note-alpha')" :tip="t('note-alpha-tip')" :disabled="!renderNote" no-toggle>
            <template #inline>
              <v-text-field density="compact" hide-details="auto" type="number" :disabled="!renderNote" v-model="noteAlpha" :rules="[RULES.notEmpty, RULES.alpha01]"></v-text-field>
            </template>
            <div class="cfg-grid">
              <CfgField field="tapAlpha"><v-text-field density="compact" hide-details="auto" type="number" :disabled="!renderNote" v-model="tapAlpha" :rules="[RULES.notEmpty, RULES.alpha01]"></v-text-field></CfgField>
              <CfgField field="holdAlpha"><v-text-field density="compact" hide-details="auto" type="number" :disabled="!renderNote" v-model="holdAlpha" :rules="[RULES.notEmpty, RULES.alpha01]"></v-text-field></CfgField>
              <CfgField field="flickAlpha"><v-text-field density="compact" hide-details="auto" type="number" :disabled="!renderNote" v-model="flickAlpha" :rules="[RULES.notEmpty, RULES.alpha01]"></v-text-field></CfgField>
              <CfgField field="dragAlpha"><v-text-field density="compact" hide-details="auto" type="number" :disabled="!renderNote" v-model="dragAlpha" :rules="[RULES.notEmpty, RULES.alpha01]"></v-text-field></CfgField>
            </div>
          </PhiSubMenu>
          <CfgField field="holdBodyAlpha"><v-text-field density="compact" hide-details="auto" type="number" :disabled="!renderNote" v-model="holdBodyAlpha" :rules="[RULES.notEmpty, RULES.alpha01]"></v-text-field></CfgField>
          <CfgField field="holdWidthScale"><v-text-field density="compact" hide-details="auto" type="number" :disabled="!renderNote" v-model="holdWidthScale" :rules="[RULES.notEmpty, RULES.positive]"></v-text-field></CfgField>
          <CfgField field="chartDebugNote" :label="t('chart-debug-note')"><v-text-field density="compact" hide-details="auto" type="number" :disabled="!renderNote" :rules="[RULES.notEmpty, RULES.positiveOrZero]" :model-value="String(chartDebugNote)" @update:model-value="(v: string) => { const n = parseFloat(v); if (Number.isFinite(n)) chartDebugNote = n; }" :append-inner-icon="chartDebugNote > 0 ? 'mdi-cog-outline' : undefined" @click:append-inner="openDebugNoteDialog"></v-text-field></CfgField>
          <!-- 按键染色 / 打击特效染色都在本分区 -->
          <CfgField field="notecolor"><v-textarea density="compact" hide-details="auto" rows="1" auto-grow :disabled="!renderNote" v-model="notecolor" :rules="[RULES.hexColorOptional]"></v-textarea></CfgField>
          <!-- 打击特效染色：行里平时就显示「打击特效染色」，齿轮常驻；按类型分色的开关与四种类型色收进弹窗 -->
          <PhiSubMenu id="sec3-hit-fx-color" field="hitcolor" :default-value="DEFAULT_RENDER_CONFIG.hitcolor" :label="t('hit-fx-color')" :tip="t('hit-fx-color-tip')" :disabled="!particle" no-toggle>
            <template #inline>
              <v-textarea density="compact" hide-details="auto" rows="1" auto-grow :disabled="!particle" v-model="hitcolor" :rules="[RULES.hexColorOptional]"></v-textarea>
            </template>
            <div class="cfg-grid">
              <CfgField field="hitFxColorTap"><v-textarea density="compact" hide-details="auto" rows="1" auto-grow :disabled="!particle" v-model="hitFxColorTap" :rules="[RULES.hexColorOptional]"></v-textarea></CfgField>
              <CfgField field="hitFxColorHold"><v-textarea density="compact" hide-details="auto" rows="1" auto-grow :disabled="!particle" v-model="hitFxColorHold" :rules="[RULES.hexColorOptional]"></v-textarea></CfgField>
              <CfgField field="hitFxColorFlick"><v-textarea density="compact" hide-details="auto" rows="1" auto-grow :disabled="!particle" v-model="hitFxColorFlick" :rules="[RULES.hexColorOptional]"></v-textarea></CfgField>
              <CfgField field="hitFxColorDrag"><v-textarea density="compact" hide-details="auto" rows="1" auto-grow :disabled="!particle" v-model="hitFxColorDrag" :rules="[RULES.hexColorOptional]"></v-textarea></CfgField>
            </div>
          </PhiSubMenu>
          <!-- 打击特效大小与透明度：与「打击特效染色」同行排在按键分区的最后；
               透明度行里平时显示总透明度，齿轮里是四种键型各自的透明度 -->
          <CfgField field="hitFxScale"><v-text-field density="compact" hide-details="auto" type="number" :disabled="!particle" v-model="hitFxScale" :rules="[RULES.notEmpty, RULES.positive]"></v-text-field></CfgField>
          <PhiSubMenu id="sec3-hit-fx-alpha" field="hitFxAlpha" :default-value="DEFAULT_RENDER_CONFIG.hitFxAlpha" :label="t('hit-fx-alpha')" :tip="t('hit-fx-alpha-tip')" :disabled="!particle" no-toggle>
            <template #inline>
              <v-text-field density="compact" hide-details="auto" type="number" :disabled="!particle" v-model="hitFxAlpha" :rules="[RULES.notEmpty, RULES.alpha01]"></v-text-field>
            </template>
            <div class="cfg-grid">
              <CfgField field="hitFxAlphaTap"><v-text-field density="compact" hide-details="auto" type="number" :disabled="!particle" v-model="hitFxAlphaTap" :rules="[RULES.notEmpty, RULES.alpha01]"></v-text-field></CfgField>
              <CfgField field="hitFxAlphaHold"><v-text-field density="compact" hide-details="auto" type="number" :disabled="!particle" v-model="hitFxAlphaHold" :rules="[RULES.notEmpty, RULES.alpha01]"></v-text-field></CfgField>
              <CfgField field="hitFxAlphaFlick"><v-text-field density="compact" hide-details="auto" type="number" :disabled="!particle" v-model="hitFxAlphaFlick" :rules="[RULES.notEmpty, RULES.alpha01]"></v-text-field></CfgField>
              <CfgField field="hitFxAlphaDrag"><v-text-field density="compact" hide-details="auto" type="number" :disabled="!particle" v-model="hitFxAlphaDrag" :rules="[RULES.notEmpty, RULES.alpha01]"></v-text-field></CfgField>
            </div>
          </PhiSubMenu>
        </div>
      </PhiSection>
      <!-- ===== 判定线 =====
           本二级分区收纳与判定线有关的项，位置在「按键」之后、「噪域」之前。
           下面的「其他判定线」/「判定线染色」/「谱面调试 - 判定线」三项都带 `:disabled="!renderLine"`
           —— 关掉时它们一起变灰（闸门在表头上）。
           「判定线」那个 `<CfgSwitch :label="t('render-line')" v-model="renderLine" field="renderLine" />`
           在上面「元素」的网格里（排在「特效粒子」之后、「噪域」之前）；
           这里只留表头的 ⏻/❌ 闸门（`v-model:gate="renderLine"`），两者本来就是同一个值。 -->
      <PhiSection id="sec-chart-line" :title="t('title.judge-line')" v-model:gate="renderLine" :default-value="DEFAULT_RENDER_CONFIG.renderLine">
        <div class="cfg-grid">
          <CfgSwitch field="renderLineExtra" v-model="renderLineExtra" />
          <CfgField field="linecolor"><v-textarea density="compact" hide-details="auto" rows="1" auto-grow :disabled="!renderLine" v-model="linecolor" :rules="[RULES.hexColorOptional]"></v-textarea></CfgField>
          <CfgField field="chartDebugLine" :label="t('chart-debug-line')"><v-text-field density="compact" hide-details="auto" type="number" :disabled="!renderLine" :rules="[RULES.notEmpty, RULES.positiveOrZero]" :model-value="String(chartDebugLine)" @update:model-value="(v: string) => { const n = parseFloat(v); if (Number.isFinite(n)) chartDebugLine = n; }" :append-inner-icon="chartDebugLine > 0 ? 'mdi-cog-outline' : undefined" @click:append-inner="openDebugLineDialog"></v-text-field></CfgField>
          <!-- 「判定线长度」与谱面信息同名，也是配置项 -->
          <CfgField field="lineLength" :label="t('info.lineLength')" :tip="t('info.lineLength-tip')">
            <v-text-field type="number" density="compact" hide-details="auto" :disabled="!renderLine" :rules="[RULES.less10000]" v-model="lineLength"></v-text-field>
          </CfgField>
          <CfgField field="lineThicknessScale">
            <v-text-field type="number" density="compact" hide-details="auto" :disabled="!renderLine" :rules="[RULES.notEmpty, RULES.positive]" v-model="lineThicknessScale"></v-text-field>
          </CfgField>
          <CfgField field="lineAlpha">
            <v-text-field type="number" density="compact" hide-details="auto" :disabled="!renderLine" :rules="[RULES.notEmpty, RULES.alpha01]" v-model="lineAlpha"></v-text-field>
          </CfgField>
        </div>
      </PhiSection>
      <PhiSection id="sec-block-area" :title="t('title.block-area')" v-model:gate="renderBlockArea" :gate-tip="t('render-block-area-tips')" :default-value="DEFAULT_RENDER_CONFIG.renderBlockArea">
        <!-- 本分区只剩噪域自己的参数：`blockAreaReveal`（噪域调试）与 `simplifiedBlockArea`
             （简化噪域）都是三级闸门行（勾选框只管开关，子项收进齿轮弹窗），其余是完整噪域的数值项。
             注：`blockAreaLava`（岩浆噪域）与 `blockAreaForcePosition`（强制定位）已搬到
             谱面组的「更多」（下面 `sec-more-chart`）；它们与「简化噪域」的互斥、
             对 `renderBlockArea` 的依赖都跟着一起走，没有改。
             另：上面三项（噪声斑点 / 噪域扭曲 / 噪域火花）**不再**因岩浆噪域而禁用或清零 ——
             岩浆噪域开启时由引擎按「有效值」忽略这三项（`DPS/dps/src/core/block_area/native/shader.rs`
             里 `set_fill_style` 的 `|| lava` / `&& !lava`）。 -->
        <div class="cfg-grid">
          <CfgSwitch field="blockAreaNoiseBlotch" v-model="blockAreaNoiseBlotch" />
          <CfgSwitch field="blockAreaDistort" v-model="blockAreaDistort" />
          <CfgSwitch field="blockAreaSpark" v-model="blockAreaSpark" />
          <CfgSwitch field="blockAreaHover" v-model="blockAreaHover" />
          <PhiSubMenu field="simplifiedBlockArea" :default-value="DEFAULT_RENDER_CONFIG.simplifiedBlockArea" id="sec3-simplified-block-area" :label="t('simplified-block-area')" :tip="t('simplified-block-area-tips')" :disabled="!renderBlockArea" v-model="simplifiedBlockArea">
            <div class="cfg-grid">
              <CfgSwitch field="directBlockHollow" v-model="directBlockHollow" />
              <CfgSwitch field="simplifiedBlockAreaText" v-model="simplifiedBlockAreaText" />
              <CfgSwitch field="blockAreaReuse" v-model="blockAreaReuse" />
              <CfgField field="blockAreaAlpha"><v-text-field density="compact" hide-details="auto" :disabled="!renderBlockArea" v-model="blockAreaAlpha" type="number" :rules="[RULES.notEmpty, RULES.alpha01]"></v-text-field></CfgField>
              <CfgField field="blockAreaColor"><v-textarea density="compact" hide-details="auto" rows="1" auto-grow :disabled="!renderBlockArea" v-model="blockAreaColor" :rules="[RULES.hexColorOptional]"></v-textarea></CfgField>
              <CfgField field="simplifiedBlockAreaTextColor"><v-textarea density="compact" hide-details="auto" rows="1" auto-grow :disabled="!renderBlockArea || !simplifiedBlockAreaText" v-model="simplifiedBlockAreaTextColor" :rules="[RULES.hexColorOptional]"></v-textarea></CfgField>
              <CfgField field="simplifiedBlockAreaTextPaleColor"><v-textarea density="compact" hide-details="auto" rows="1" auto-grow :disabled="!renderBlockArea || !simplifiedBlockAreaText" v-model="simplifiedBlockAreaTextPaleColor" :rules="[RULES.hexColorOptional]"></v-textarea></CfgField>
            </div>
          </PhiSubMenu>
          <!-- 「噪域调试」是一条三级闸门行：✅/❌ 就是 `blockAreaReveal`，镂空 / 描边 / 不透明度
               收进齿轮弹窗（只有开着、且分区启用时才有齿轮入口）。排在「简化噪域」之后。 -->
          <PhiSubMenu field="blockAreaReveal" :default-value="DEFAULT_RENDER_CONFIG.blockAreaReveal" id="sec3-block-area-reveal" :label="t('block-area-reveal')" :tip="t('block-area-reveal-tip')" v-model="blockAreaReveal" :disabled="!renderBlockArea">
            <div class="cfg-grid">
              <CfgSwitch field="blockAreaRevealCutouts" v-model="blockAreaRevealCutouts" />
              <CfgSwitch field="blockAreaRevealOutline" v-model="blockAreaRevealOutline" />
              <CfgField field="blockAreaRevealAlpha"><v-text-field v-model="blockAreaRevealAlpha" type="number" min="0" max="1" step="0.05" density="compact" :rules="[RULES.notEmpty, RULES.alpha01]" /></CfgField>
            </div>
          </PhiSubMenu>
          <!-- 「激活性对调」：把噪域「已生效 / 未生效」两种画法互换，原来实心的那段改用未生效的画法。 -->
          <CfgSwitch field="blockAreaSwapActivation" v-model="blockAreaSwapActivation" />
          <!-- 噪域置于着色器上层 / 忽略谱面噪域皮肤：与「噪域调试」同属噪域叠画方式，排在它后面。 -->
          <CfgSwitch field="blockAreaDrawOnTop" v-model="blockAreaDrawOnTop" />
          <CfgSwitch field="blockAreaIgnoreSkin" v-model="blockAreaIgnoreSkin" />
          <!-- 文本框按功能分组，组的顺序与上面的勾选框一致：噪声斑点 → 噪域扭曲 → 噪域火花 →
               噪域悬停，最后是不挂勾选框的外观项。 -->
          <!-- 噪声斑点：往填充色里混的那层噪声（shader 里就是 `_DisplaceBlendIntensity` 这一项），
               跟着是噪声纹理的采样与演化、亮部着色。 -->
          <CfgField field="blockAreaDisplaceBlend"><v-text-field density="compact" hide-details="auto" :disabled="!renderBlockArea || !blockAreaDistort" v-model="blockAreaDisplaceBlend" type="number" :rules="[RULES.notEmpty, RULES.positiveOrZero]"></v-text-field></CfgField>
          <CfgField field="blockAreaNoiseRadius"><v-text-field density="compact" hide-details="auto" :disabled="!renderBlockArea" v-model="blockAreaNoiseRadius" type="number" :rules="[RULES.notEmpty, RULES.positiveOrZero]"></v-text-field></CfgField>
          <CfgField field="blockAreaNoiseSmoothness"><v-text-field density="compact" hide-details="auto" :disabled="!renderBlockArea" v-model="blockAreaNoiseSmoothness" type="number" :rules="[RULES.notEmpty, RULES.positive]"></v-text-field></CfgField>
          <CfgField field="blockAreaNoiseEvoSpeed"><v-text-field density="compact" hide-details="auto" :disabled="!renderBlockArea" v-model="blockAreaNoiseEvoSpeed" type="number" :rules="[RULES.notEmpty, RULES.positiveOrZero]"></v-text-field></CfgField>
          <CfgField field="blockAreaNoiseTint"><v-textarea density="compact" hide-details="auto" rows="1" auto-grow :disabled="!renderBlockArea" v-model="blockAreaNoiseTint" :rules="[RULES.hexColorOptional]"></v-textarea></CfgField>
          <!-- 噪域扭曲：把场景采样推开的那几项（位移幅度、流速、颗粒大小、取色距离与取色模糊）。 -->
          <CfgField field="blockAreaDisplaceStrength"><v-text-field density="compact" hide-details="auto" :disabled="!renderBlockArea" v-model="blockAreaDisplaceStrength" type="number" :rules="[RULES.notEmpty, RULES.positiveOrZero]"></v-text-field></CfgField>
          <CfgField field="blockAreaDisplaceSpeed"><v-text-field density="compact" hide-details="auto" :disabled="!renderBlockArea" v-model="blockAreaDisplaceSpeed" type="number" :rules="[RULES.notEmpty, RULES.positiveOrZero]"></v-text-field></CfgField>
          <CfgField field="blockAreaPixelScale"><v-text-field density="compact" hide-details="auto" :disabled="!renderBlockArea" v-model="blockAreaPixelScale" type="number" :rules="[RULES.notEmpty, RULES.positive]"></v-text-field></CfgField>
          <CfgField field="blockAreaColorRadius"><v-text-field density="compact" hide-details="auto" :disabled="!renderBlockArea || !blockAreaDistort" v-model="blockAreaColorRadius" type="number" :rules="[RULES.notEmpty, RULES.positiveOrZero]"></v-text-field></CfgField>
          <CfgField field="blockAreaColorBlur"><v-text-field density="compact" hide-details="auto" :disabled="!renderBlockArea" v-model="blockAreaColorBlur" type="number" :rules="[RULES.notEmpty, RULES.positiveOrZero]"></v-text-field></CfgField>
          <!-- 噪域火花：颜色、密度与亮度、沿噪声的色相抖动、采样缩放。 -->
          <CfgField field="blockAreaSparkColor"><v-textarea density="compact" hide-details="auto" rows="1" auto-grow :disabled="!renderBlockArea || !blockAreaSpark" v-model="blockAreaSparkColor" :rules="[RULES.hexColorOptional]"></v-textarea></CfgField>
          <CfgField field="blockAreaSparkOpacity"><v-text-field density="compact" hide-details="auto" :disabled="!renderBlockArea || !blockAreaSpark" v-model="blockAreaSparkOpacity" type="number" :rules="[RULES.notEmpty, RULES.positiveOrZero]"></v-text-field></CfgField>
          <CfgField field="blockAreaSparkHueShift"><v-text-field density="compact" hide-details="auto" :disabled="!renderBlockArea || !blockAreaSpark" v-model="blockAreaSparkHueShift" type="number" :rules="[RULES.notEmpty, RULES.positiveOrZero]"></v-text-field></CfgField>
          <CfgField field="blockAreaSparkDisplace"><v-text-field density="compact" hide-details="auto" :disabled="!renderBlockArea || !blockAreaSpark" v-model="blockAreaSparkDisplace" type="number" :rules="[RULES.notEmpty, RULES.positiveOrZero]"></v-text-field></CfgField>
          <!-- 噪域悬停：只有光晕半径一项。 -->
          <CfgField field="blockAreaHoverRadius"><v-text-field density="compact" hide-details="auto" :disabled="!renderBlockArea || !blockAreaHover" v-model="blockAreaHoverRadius" type="number" :rules="[RULES.notEmpty, RULES.positiveOrZero]"></v-text-field></CfgField>
          <!-- 噪域外观（没有对应勾选框）：整体配色、掩码粒度、填充、边界 / 辉光 / 流光、未激活块不透明度。
               三个颜色留空 = 官方色（边界与辉光仍跟着「噪域颜色」的色相旋转）。 -->
          <CfgField field="blockAreaNormalColor"><v-textarea density="compact" hide-details="auto" rows="1" auto-grow :disabled="!renderBlockArea" v-model="blockAreaNormalColor" :rules="[RULES.hexColorOptional]"></v-textarea></CfgField>
          <CfgField field="blockAreaDensity"><v-text-field density="compact" hide-details="auto" :disabled="!renderBlockArea" v-model="blockAreaDensity" type="number" :rules="[RULES.notEmpty, RULES.positive]"></v-text-field></CfgField>
          <CfgField field="blockAreaFillStrength"><v-text-field density="compact" hide-details="auto" :disabled="!renderBlockArea || blockAreaLava" v-model="blockAreaFillStrength" type="number" :rules="[RULES.notEmpty, RULES.positiveOrZero]"></v-text-field></CfgField>
          <CfgField field="blockAreaEdgeNoise"><v-text-field density="compact" hide-details="auto" :disabled="!renderBlockArea" v-model="blockAreaEdgeNoise" type="number" :rules="[RULES.notEmpty, RULES.positiveOrZero]"></v-text-field></CfgField>
          <CfgField field="blockAreaEdgeOpacity"><v-text-field density="compact" hide-details="auto" :disabled="!renderBlockArea" v-model="blockAreaEdgeOpacity" type="number" :rules="[RULES.notEmpty, RULES.alpha01]"></v-text-field></CfgField>
          <CfgField field="blockAreaEdgeColor"><v-textarea density="compact" hide-details="auto" rows="1" auto-grow :disabled="!renderBlockArea" v-model="blockAreaEdgeColor" :rules="[RULES.hexColorOptional]"></v-textarea></CfgField>
          <CfgField field="blockAreaGlowIntensity"><v-text-field density="compact" hide-details="auto" :disabled="!renderBlockArea" v-model="blockAreaGlowIntensity" type="number" :rules="[RULES.notEmpty, RULES.positiveOrZero]"></v-text-field></CfgField>
          <CfgField field="blockAreaGlowColor"><v-textarea density="compact" hide-details="auto" rows="1" auto-grow :disabled="!renderBlockArea" v-model="blockAreaGlowColor" :rules="[RULES.hexColorOptional]"></v-textarea></CfgField>
          <CfgField field="blockAreaShineSpeed"><v-text-field density="compact" hide-details="auto" :disabled="!renderBlockArea" v-model="blockAreaShineSpeed" type="number" :rules="[RULES.notEmpty, RULES.positiveOrZero]"></v-text-field></CfgField>
          <CfgField field="blockAreaShineBrightness"><v-text-field density="compact" hide-details="auto" :disabled="!renderBlockArea" v-model="blockAreaShineBrightness" type="number" :rules="[RULES.notEmpty, RULES.positiveOrZero]"></v-text-field></CfgField>
          <CfgField field="blockAreaDisabledOpacity"><v-text-field density="compact" hide-details="auto" :disabled="!renderBlockArea" v-model="blockAreaDisabledOpacity" type="number" :rules="[RULES.notEmpty, RULES.alpha01]"></v-text-field></CfgField>
        </div>
      </PhiSection>

      <!-- ===== 更多（谱面组的尾巴）=====
           本二级分区收着：
           - 「谱面进水」三级菜单行：✅/❌ 就是 `waterScreen`（配置值，与预设一起存），
             11 个参数排在齿轮弹窗的那个 `.cfg-grid` 里。这一行只占**一格**（一行三个里的第一个）；
           - 「谱面进岩浆」三级菜单行：✅/❌ 就是 `lavaFall`，参数同样收进弹窗；
           - 判定范围三级菜单行 / 判定模式；
           - 从「噪域」搬来的两项：岩浆噪域（`blockAreaLava`）与
             强制定位（`blockAreaForcePosition` 三级菜单行），排在「判定模式」之前；颠倒界面三级菜单行（`flipChart` / `flipUi`）紧跟岩浆噪域。
           本分区按全项目惯例排：勾选框与三级菜单行在前，文本框（判定模式 / 
           速度 / 镜像角度）在后；镜像角度紧跟速度（判定偏移与上隐 / 下隐窗口已移到谱面组的「界面」分区）。 -->
      <!-- ===== 谱面修改 =====
           这些功能同属一层：谱面文件不动，只改内存里刚解析出来的判定线与按键，所以预览、渲染、分屏
           走的是同一份转换，dps 里的入口只有一个（`Chart::apply_chart_mods`）。
           **八类互斥**：纯配置谱面 / 定轨谱面 / 隐藏按键 / 旋转式谱面 / 扫线式谱面 / 陈列按键 / 固定流速 / 按键那一类，同一时刻
           只有一类生效 —— 勾上哪一类，另外几类整个关掉（见 `config/chartModOrder`）。这几类各自都是把
           整张谱面重排一遍（或整体改可见性），叠在一起只会互相覆盖，所以不给选。
           按键那一类（按键替换、随机、随机位置、长条填充、长条延长、复制音符）内部**可以同时开**，
           落地顺序就是界面上勾选的先后：勾上的那一项追加到顺序表末尾，齿轮左边那个数字就是它在这一次
           转换里的次序。配置里记着这张表（`chartModOrder`），dps 按同一个次序逐个落地 —— 先开哪个，
           后面的功能就在它改完的谱面上再改一遍。载入预设 / 手改 config.toml 里没这张表时按下面这个行序补齐。
           只有按键那一类有齿轮序号；纯配置谱面、隐藏按键、旋转式谱面、扫线式谱面、陈列按键都是单独一步。每一行左边 ✅/❌ 是
           这一项的开关、齿轮里是它的参数。 -->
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

      <PhiSection id="sec-more-chart" :title="t('more')">
        <div class="cfg-grid">
          <!-- 透明度染色：普通条目（不是三级菜单行），与下面的「谱面进水」同处一个网格。 -->
          <CfgSwitch field="alphaTint" v-model="alphaTint" />
          <!-- 拖影效果 = 「保留帧缓冲」：每帧先把上一帧整屏铺回来再叠本帧，残影一直留着。
               画在单采样的累积缓冲上，所以开着时抗锯齿会被强制关掉，见 `config/couplings.ts`。 -->
          <CfgSwitch field="preserveFramebuffer" v-model="preserveFramebuffer" />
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

      <!-- 「谱面 · 测试」：与「调试」一样是隐藏分区，只在设置页勾了「显示隐藏选项」时出现
            （`phi.debug.enabled`，入口由 Ctrl+Shift+点击左栏「设置」露出）。
            里面是还没定型的选项（游玩分屏、定轨谱面、固定流速、卡顿变速、落点模拟），排布与别处一致：
            每个功能占一行三级菜单（开关 + 齿轮里的参数）。 -->
      <PhiSection v-if="debugEnabled" id="sec-chart-test" :title="t('title.chart-test')">
        <div class="cfg-grid">
          <!-- 游玩分屏：只管游玩时怎么摆两个画面（左原谱面、右改过的谱面），不改谱面、也不参与
               落地顺序，所以和还在打磨的功能一起放在这里。 -->
          <CfgSwitch field="playSplitView" v-model="playSplitView" />
          <!-- 定轨谱面：把整张谱面拍平成一条横向基准线 + 若干条固定轨道，按键按判定时刻吸附到
               轨道上（正中那条固定给 Flick / Drag，常规单侧两条、拥挤时才启用第三条）。
               它是「谱面修改」六类里的一类：与纯配置谱面 / 隐藏按键 / 陈列按键 / 固定流速 / 按键那
               一类互斥，所以不用序号。 -->
          <PhiSubMenu field="fixedLaneChart" :default-value="DEFAULT_RENDER_CONFIG.fixedLaneChart" id="sec3-fixed-lane" :label="t('fixed-lane-chart')" :tip="t('fixed-lane-chart-tip')" v-model="fixedLaneChart">
            <div class="cfg-grid">
              <CfgField field="fixedLaneGap"><v-text-field density="compact" hide-details="auto" v-model="fixedLaneGap" type="number" :rules="[RULES.notEmpty, RULES.positiveOrZero]"></v-text-field></CfgField>
              <CfgField field="fixedLaneSpeed"><v-text-field density="compact" hide-details="auto" v-model="fixedLaneSpeed" type="number" :rules="[RULES.notEmpty, RULES.positive]"></v-text-field></CfgField>
              <CfgField field="fixedLaneLineY"><v-text-field density="compact" hide-details="auto" v-model="fixedLaneLineY" type="number" :rules="[RULES.notEmpty, RULES.alpha01]"></v-text-field></CfgField>
              <CfgField field="fixedLaneInterval"><v-text-field density="compact" hide-details="auto" v-model="fixedLaneInterval" type="number" :rules="[RULES.notEmpty, RULES.positiveOrZero]"></v-text-field></CfgField>
              <CfgSwitch field="fixedLaneHoldLength" v-model="fixedLaneHoldLength" />
              <CfgSwitch field="fixedLaneThird" v-model="fixedLaneThird" />
            </div>
          </PhiSubMenu>
          <!-- 固定流速：整张谱面的下落节奏钉成一个值，谱面自带的变速事件全部失效。它整张谱面一起改，
               和别的谱面修改叠在一起没有意义，所以同样不进落地顺序、与其余各类互斥。 -->
          <PhiSubMenu field="chartModFixedSpeed" :default-value="DEFAULT_RENDER_CONFIG.chartModFixedSpeed" id="sec3-chart-mod-fixed-speed" :label="t('chart-mod-fixed-speed')" :tip="t('chart-mod-fixed-speed-tip')" v-model="chartModFixedSpeed">
            <div class="cfg-grid">
              <CfgField field="chartModFixedSpeedValue"><v-text-field density="compact" hide-details="auto" v-model="chartModFixedSpeedValue" type="number" :rules="[RULES.notEmpty, RULES.positive]"></v-text-field></CfgField>
            </div>
          </PhiSubMenu>
          <!-- 卡顿变速：整张谱面的滚动速度按固定周期「冻结 + 冲刺」，像原谱开头那种瞬间变速。
               它改的是速度曲线（按键高度按新曲线重新烘焙），不是纯视觉；也不属于「谱面修改」，
               所以和谱面修改可以同时开（引擎侧见 `core::stutter_speed`）。 -->
          <PhiSubMenu field="stutterSpeed" :default-value="DEFAULT_RENDER_CONFIG.stutterSpeed" id="sec3-stutter-speed" :label="t('stutter-speed')" :tip="t('stutter-speed-tip')" v-model="stutterSpeed">
            <div class="cfg-grid">
              <CfgField field="stutterSpeedInterval"><v-text-field density="compact" hide-details="auto" v-model="stutterSpeedInterval" type="number" :rules="[RULES.notEmpty, RULES.positive]"></v-text-field></CfgField>
              <CfgField field="stutterSpeedFreeze"><v-text-field density="compact" hide-details="auto" v-model="stutterSpeedFreeze" type="number" :rules="[RULES.notEmpty, RULES.alpha01]"></v-text-field></CfgField>
            </div>
          </PhiSubMenu>
          <!-- 谱面倒放：整张谱面沿时间轴翻过来（按键从结尾往开头依次落下、落点不变），
               音乐一起倒放；进度条倒着走，分数显示改成从满分往下扣。
               它只改时间的先后顺序，不改落点、速度与判定，所以不属于「谱面修改」那一类。 -->
          <CfgSwitch field="reverse" v-model="reverse" />
          <!-- 落点模拟：AUTOPLAY 下不再无条件 Perfect —— 每颗按键由一根合成的手指自动点击，
               判定走真实游玩那条链路，判定线把按键带离固定落点太远就断连。
               「落点宽度」（方框半宽，0 = 跟随判定范围）收在这一行的齿轮弹窗里。 -->
          <PhiSubMenu field="touchSim" :default-value="DEFAULT_RENDER_CONFIG.touchSim" id="sec3-touch-sim" :label="t('touch-sim')" :tip="t('touch-sim-tip')" v-model="touchSim">
            <div class="cfg-grid">
              <CfgField field="touchSimWidth"><v-text-field density="compact" hide-details="auto" v-model="touchSimWidth" type="number" :rules="[RULES.notEmpty, RULES.alpha01]"></v-text-field></CfgField>
            </div>
          </PhiSubMenu>
        </div>
      </PhiSection>

      <!-- 「谱面 · 调试」：暂不显示 —— 这些演出参数已经在 DPDebugger 里调（参数栏 + 写回
           `assets/chart-animation.toml`），留着两个入口容易调串。要恢复就把下面的
           `v-if="false"` 改回 `v-if="debugEnabled"`。
           原意：整块只在设置页勾了「显示隐藏选项」时出现（`phi.debug.enabled`，入口由
           Ctrl+Shift+点击左栏「设置」露出）。里面每个调试项各占一行三级菜单
           （参数收进齿轮弹窗），以后再加别的调试就再摆一行。 -->
      <PhiSection v-if="false" id="sec-chart-debug" :title="t('title.xuejiang-sp-debug')">
        <div class="cfg-grid">
          <PhiSubMenu id="sec3-clock-paradox-sp" :label="t('clock-paradox-sp-group')" :tip="t('clock-paradox-sp-group-tip')" v-model="clockParadoxSpDebug" no-toggle>
            <div class="cfg-grid">
              <CfgField field="clockParadoxSpScale"><v-text-field density="compact" hide-details="auto" v-model="clockParadoxSpScale" type="number" :rules="[RULES.notEmpty, RULES.positive]"></v-text-field></CfgField>
              <CfgField field="clockParadoxSpOffsetX"><v-text-field density="compact" hide-details="auto" v-model="clockParadoxSpOffsetX" type="number" :rules="[RULES.notEmpty, RULES.number]"></v-text-field></CfgField>
              <CfgField field="clockParadoxSpOffsetY"><v-text-field density="compact" hide-details="auto" v-model="clockParadoxSpOffsetY" type="number" :rules="[RULES.notEmpty, RULES.number]"></v-text-field></CfgField>
              <CfgField field="clockParadoxSpFlash1On"><v-text-field density="compact" hide-details="auto" v-model="clockParadoxSpFlash1On" type="number" :rules="[RULES.notEmpty, RULES.positiveOrZero]"></v-text-field></CfgField>
              <CfgField field="clockParadoxSpFlash1Fade"><v-text-field density="compact" hide-details="auto" v-model="clockParadoxSpFlash1Fade" type="number" :rules="[RULES.notEmpty, RULES.positiveOrZero]"></v-text-field></CfgField>
              <CfgField field="clockParadoxSpFlash2On"><v-text-field density="compact" hide-details="auto" v-model="clockParadoxSpFlash2On" type="number" :rules="[RULES.notEmpty, RULES.positiveOrZero]"></v-text-field></CfgField>
              <CfgField field="clockParadoxSpFlash2Fade"><v-text-field density="compact" hide-details="auto" v-model="clockParadoxSpFlash2Fade" type="number" :rules="[RULES.notEmpty, RULES.positiveOrZero]"></v-text-field></CfgField>
              <CfgField field="clockParadoxSpFlash3On"><v-text-field density="compact" hide-details="auto" v-model="clockParadoxSpFlash3On" type="number" :rules="[RULES.notEmpty, RULES.positiveOrZero]"></v-text-field></CfgField>
              <CfgField field="clockParadoxSpFlash3Fade"><v-text-field density="compact" hide-details="auto" v-model="clockParadoxSpFlash3Fade" type="number" :rules="[RULES.notEmpty, RULES.positiveOrZero]"></v-text-field></CfgField>
              <CfgField field="clockParadoxSpFlash4On"><v-text-field density="compact" hide-details="auto" v-model="clockParadoxSpFlash4On" type="number" :rules="[RULES.notEmpty, RULES.positiveOrZero]"></v-text-field></CfgField>
              <CfgField field="clockParadoxSpFlash4Fade"><v-text-field density="compact" hide-details="auto" v-model="clockParadoxSpFlash4Fade" type="number" :rules="[RULES.notEmpty, RULES.positiveOrZero]"></v-text-field></CfgField>
            </div>
          </PhiSubMenu>
          <PhiSubMenu id="sec3-qzkago-sp" :label="t('qzkago-sp-group')" :tip="t('qzkago-sp-group-tip')" v-model="qzkagoSpDebug" no-toggle>
            <div class="cfg-grid">
              <CfgField field="qzkagoSpStart"><v-text-field density="compact" hide-details="auto" v-model="qzkagoSpStart" type="number" :rules="[RULES.notEmpty, RULES.positive]"></v-text-field></CfgField>
              <CfgField field="qzkagoSpWhiteIn"><v-text-field density="compact" hide-details="auto" v-model="qzkagoSpWhiteIn" type="number" :rules="[RULES.notEmpty, RULES.positiveOrZero]"></v-text-field></CfgField>
              <CfgField field="qzkagoSpWhiteOut"><v-text-field density="compact" hide-details="auto" v-model="qzkagoSpWhiteOut" type="number" :rules="[RULES.notEmpty, RULES.positiveOrZero]"></v-text-field></CfgField>
            </div>
          </PhiSubMenu>
          <PhiSubMenu id="sec3-baoying-sp" :label="t('baoying-sp-group')" :tip="t('baoying-sp-group-tip')" v-model="baoyingSpDebug" no-toggle>
            <div class="cfg-grid">
              <CfgField field="baoyingSpWowHeight"><v-text-field density="compact" hide-details="auto" v-model="baoyingSpWowHeight" type="number" :rules="[RULES.notEmpty, RULES.positive]"></v-text-field></CfgField>
              <CfgField field="baoyingSpWowOffsetX"><v-text-field density="compact" hide-details="auto" v-model="baoyingSpWowOffsetX" type="number" :rules="[RULES.notEmpty, RULES.number]"></v-text-field></CfgField>
              <CfgField field="baoyingSpWowOffsetY"><v-text-field density="compact" hide-details="auto" v-model="baoyingSpWowOffsetY" type="number" :rules="[RULES.notEmpty, RULES.number]"></v-text-field></CfgField>
              <CfgField field="baoyingSpTitleHeight"><v-text-field density="compact" hide-details="auto" v-model="baoyingSpTitleHeight" type="number" :rules="[RULES.notEmpty, RULES.positive]"></v-text-field></CfgField>
              <CfgField field="baoyingSpTitleOffsetX"><v-text-field density="compact" hide-details="auto" v-model="baoyingSpTitleOffsetX" type="number" :rules="[RULES.notEmpty, RULES.number]"></v-text-field></CfgField>
              <CfgField field="baoyingSpTitleOffsetY"><v-text-field density="compact" hide-details="auto" v-model="baoyingSpTitleOffsetY" type="number" :rules="[RULES.notEmpty, RULES.number]"></v-text-field></CfgField>
              <CfgField field="baoyingSpScoreOffsetX"><v-text-field density="compact" hide-details="auto" v-model="baoyingSpScoreOffsetX" type="number" :rules="[RULES.notEmpty, RULES.number]"></v-text-field></CfgField>
              <CfgField field="baoyingSpScoreOffsetY"><v-text-field density="compact" hide-details="auto" v-model="baoyingSpScoreOffsetY" type="number" :rules="[RULES.notEmpty, RULES.number]"></v-text-field></CfgField>
              <CfgField field="baoyingSpScoreHeight"><v-text-field density="compact" hide-details="auto" v-model="baoyingSpScoreHeight" type="number" :rules="[RULES.notEmpty, RULES.positive]"></v-text-field></CfgField>
              <CfgField field="baoyingSpScoreGap"><v-text-field density="compact" hide-details="auto" v-model="baoyingSpScoreGap" type="number" :rules="[RULES.notEmpty, RULES.positiveOrZero]"></v-text-field></CfgField>
              <CfgField field="baoyingSpScoreSqueeze"><v-text-field density="compact" hide-details="auto" v-model="baoyingSpScoreSqueeze" type="number" :rules="[RULES.notEmpty, RULES.positive]"></v-text-field></CfgField>
              <CfgField field="baoyingSpComboOffsetX"><v-text-field density="compact" hide-details="auto" v-model="baoyingSpComboOffsetX" type="number" :rules="[RULES.notEmpty, RULES.number]"></v-text-field></CfgField>
              <CfgField field="baoyingSpComboOffsetY"><v-text-field density="compact" hide-details="auto" v-model="baoyingSpComboOffsetY" type="number" :rules="[RULES.notEmpty, RULES.number]"></v-text-field></CfgField>
              <CfgField field="baoyingSpComboHeight"><v-text-field density="compact" hide-details="auto" v-model="baoyingSpComboHeight" type="number" :rules="[RULES.notEmpty, RULES.positive]"></v-text-field></CfgField>
              <CfgField field="baoyingSpComboGap"><v-text-field density="compact" hide-details="auto" v-model="baoyingSpComboGap" type="number" :rules="[RULES.notEmpty, RULES.positiveOrZero]"></v-text-field></CfgField>
              <CfgField field="baoyingSpComboSqueeze"><v-text-field density="compact" hide-details="auto" v-model="baoyingSpComboSqueeze" type="number" :rules="[RULES.notEmpty, RULES.positive]"></v-text-field></CfgField>
              <CfgField field="baoyingSpComboLabelHeight"><v-text-field density="compact" hide-details="auto" v-model="baoyingSpComboLabelHeight" type="number" :rules="[RULES.notEmpty, RULES.positive]"></v-text-field></CfgField>
              <CfgField field="baoyingSpComboLabelOffsetX"><v-text-field density="compact" hide-details="auto" v-model="baoyingSpComboLabelOffsetX" type="number" :rules="[RULES.notEmpty, RULES.number]"></v-text-field></CfgField>
              <CfgField field="baoyingSpComboLabelOffset"><v-text-field density="compact" hide-details="auto" v-model="baoyingSpComboLabelOffset" type="number" :rules="[RULES.notEmpty, RULES.positiveOrZero]"></v-text-field></CfgField>
              <CfgField field="baoyingSpDiffHeight"><v-text-field density="compact" hide-details="auto" v-model="baoyingSpDiffHeight" type="number" :rules="[RULES.notEmpty, RULES.positive]"></v-text-field></CfgField>
              <CfgField field="baoyingSpDiffGapSpLv"><v-text-field density="compact" hide-details="auto" v-model="baoyingSpDiffGapSpLv" type="number" :rules="[RULES.notEmpty, RULES.positiveOrZero]"></v-text-field></CfgField>
              <CfgField field="baoyingSpDiffGapLvQuestion"><v-text-field density="compact" hide-details="auto" v-model="baoyingSpDiffGapLvQuestion" type="number" :rules="[RULES.notEmpty, RULES.positiveOrZero]"></v-text-field></CfgField>
              <CfgField field="baoyingSpDiffSqueeze"><v-text-field density="compact" hide-details="auto" v-model="baoyingSpDiffSqueeze" type="number" :rules="[RULES.notEmpty, RULES.positive]"></v-text-field></CfgField>
              <CfgField field="baoyingSpDiffOffsetX"><v-text-field density="compact" hide-details="auto" v-model="baoyingSpDiffOffsetX" type="number" :rules="[RULES.notEmpty, RULES.number]"></v-text-field></CfgField>
              <CfgField field="baoyingSpDiffOffsetY"><v-text-field density="compact" hide-details="auto" v-model="baoyingSpDiffOffsetY" type="number" :rules="[RULES.notEmpty, RULES.number]"></v-text-field></CfgField>
              <CfgField :label="t('baoying-sp-switches')" :tip="t('baoying-sp-switches-tip')" :default="null"><v-btn icon="mdi-cog-outline" variant="text" density="comfortable" @click="openBaoyingSpSwitchDialog" /></CfgField>
              <CfgField field="baoyingSpHitFxScale"><v-text-field density="compact" hide-details="auto" v-model="baoyingSpHitFxScale" type="number" :rules="[RULES.notEmpty, RULES.positiveOrZero]"></v-text-field></CfgField>
              <CfgField field="baoyingSpParticleCount"><v-text-field density="compact" hide-details="auto" v-model="baoyingSpParticleCount" type="number" :rules="[RULES.notEmpty, RULES.positiveOrZero]"></v-text-field></CfgField>
            </div>
          </PhiSubMenu>
          <PhiSubMenu id="sec3-rr" :label="t('rr-group')" :tip="t('rr-group-tip')" v-model="rrDebug" no-toggle>
            <div class="cfg-grid">
              <CfgField field="rrHitFxColor"><v-textarea density="compact" hide-details="auto" rows="1" auto-grow v-model="rrHitFxColor" :rules="[RULES.hexColorOptional]"></v-textarea></CfgField>
              <CfgField field="rrHitFxScale"><v-text-field density="compact" hide-details="auto" v-model="rrHitFxScale" type="number" :rules="[RULES.notEmpty, RULES.positive]"></v-text-field></CfgField>
              <CfgField field="rrHitFxSpeed"><v-text-field density="compact" hide-details="auto" v-model="rrHitFxSpeed" type="number" :rules="[RULES.notEmpty, RULES.positive]"></v-text-field></CfgField>
            </div>
          </PhiSubMenu>
          <PhiSubMenu id="sec3-jingluan-sp" :label="t('jingluan-sp-group')" :tip="t('jingluan-sp-group-tip')" v-model="jingluanSpDebug" no-toggle>
            <div class="cfg-grid">
              <CfgField field="jingluanSpChanHeight"><v-text-field density="compact" hide-details="auto" v-model="jingluanSpChanHeight" type="number" :rules="[RULES.notEmpty, RULES.positive]"></v-text-field></CfgField>
              <CfgField field="jingluanSpChanOffsetY"><v-text-field density="compact" hide-details="auto" v-model="jingluanSpChanOffsetY" type="number" :rules="[RULES.notEmpty, RULES.number]"></v-text-field></CfgField>
              <CfgField field="jingluanSpChanFadeIn"><v-text-field density="compact" hide-details="auto" v-model="jingluanSpChanFadeIn" type="number" :rules="[RULES.notEmpty, RULES.positiveOrZero]"></v-text-field></CfgField>
              <CfgField field="jingluanSpChanFadeOut"><v-text-field density="compact" hide-details="auto" v-model="jingluanSpChanFadeOut" type="number" :rules="[RULES.notEmpty, RULES.positiveOrZero]"></v-text-field></CfgField>
              <CfgField field="jingluanSpGuangHeight"><v-text-field density="compact" hide-details="auto" v-model="jingluanSpGuangHeight" type="number" :rules="[RULES.notEmpty, RULES.positive]"></v-text-field></CfgField>
              <CfgField field="jingluanSpGuangOffsetY"><v-text-field density="compact" hide-details="auto" v-model="jingluanSpGuangOffsetY" type="number" :rules="[RULES.notEmpty, RULES.number]"></v-text-field></CfgField>
              <CfgField field="jingluanSpGuangFadeIn"><v-text-field density="compact" hide-details="auto" v-model="jingluanSpGuangFadeIn" type="number" :rules="[RULES.notEmpty, RULES.positiveOrZero]"></v-text-field></CfgField>
              <CfgField field="jingluanSpGuangFadeOut"><v-text-field density="compact" hide-details="auto" v-model="jingluanSpGuangFadeOut" type="number" :rules="[RULES.notEmpty, RULES.positiveOrZero]"></v-text-field></CfgField>
              <CfgField field="jingluanSpMopemopeHeight"><v-text-field density="compact" hide-details="auto" v-model="jingluanSpMopemopeHeight" type="number" :rules="[RULES.notEmpty, RULES.positive]"></v-text-field></CfgField>
              <CfgField field="jingluanSpMopemopeOffsetY"><v-text-field density="compact" hide-details="auto" v-model="jingluanSpMopemopeOffsetY" type="number" :rules="[RULES.notEmpty, RULES.number]"></v-text-field></CfgField>
              <CfgField field="jingluanSpMopemopeFadeIn"><v-text-field density="compact" hide-details="auto" v-model="jingluanSpMopemopeFadeIn" type="number" :rules="[RULES.notEmpty, RULES.positiveOrZero]"></v-text-field></CfgField>
              <CfgField field="jingluanSpMopemopeFadeOut"><v-text-field density="compact" hide-details="auto" v-model="jingluanSpMopemopeFadeOut" type="number" :rules="[RULES.notEmpty, RULES.positiveOrZero]"></v-text-field></CfgField>
              <CfgField field="jingluanSpDim"><v-text-field density="compact" hide-details="auto" v-model="jingluanSpDim" type="number" :rules="[RULES.notEmpty, RULES.positiveOrZero]"></v-text-field></CfgField>
            </div>
          </PhiSubMenu>
          <PhiSubMenu id="sec3-mopemope-sp" :label="t('mopemope-sp-group')" :tip="t('mopemope-sp-group-tip')" v-model="mopemopeSpDebug" no-toggle>
            <div class="cfg-grid">
              <CfgField field="mopemopeSpColorA"><v-textarea density="compact" hide-details="auto" rows="1" auto-grow v-model="mopemopeSpColorA" :rules="[RULES.hexColorOptional]"></v-textarea></CfgField>
              <CfgField field="mopemopeSpColorB"><v-textarea density="compact" hide-details="auto" rows="1" auto-grow v-model="mopemopeSpColorB" :rules="[RULES.hexColorOptional]"></v-textarea></CfgField>
            </div>
          </PhiSubMenu>
          <PhiSubMenu id="sec3-xuejiang-sp" :label="t('xuejiang-sp-group')" :tip="t('xuejiang-sp-group-tip')" v-model="xuejiangSpDebug" no-toggle>
            <div class="cfg-grid">
              <CfgField field="xuejiangSpBurstCombo"><v-text-field density="compact" hide-details="auto" v-model="xuejiangSpBurstCombo" type="number" :rules="[RULES.notEmpty, RULES.positive]"></v-text-field></CfgField>
              <CfgField field="xuejiangSpFakeNotes"><v-text-field density="compact" hide-details="auto" v-model="xuejiangSpFakeNotes" type="number" :rules="[RULES.notEmpty, RULES.positive]"></v-text-field></CfgField>
              <CfgField field="xuejiangSpFakeBarSeconds"><v-text-field density="compact" hide-details="auto" v-model="xuejiangSpFakeBarSeconds" type="number" :rules="[RULES.notEmpty, RULES.positive]"></v-text-field></CfgField>
              <CfgField field="xuejiangSpRollScale"><v-text-field density="compact" hide-details="auto" v-model="xuejiangSpRollScale" type="number" :rules="[RULES.notEmpty, RULES.positiveOrZero]"></v-text-field></CfgField>
              <CfgField field="xuejiangSpVolumePercentile"><v-text-field density="compact" hide-details="auto" v-model="xuejiangSpVolumePercentile" type="number" :rules="[RULES.notEmpty, RULES.alpha01]"></v-text-field></CfgField>
              <CfgField field="xuejiangSpVolumeGamma"><v-text-field density="compact" hide-details="auto" v-model="xuejiangSpVolumeGamma" type="number" :rules="[RULES.notEmpty, RULES.positive]"></v-text-field></CfgField>
              <CfgField field="xuejiangSpVolumeSmooth"><v-text-field density="compact" hide-details="auto" v-model="xuejiangSpVolumeSmooth" type="number" :rules="[RULES.notEmpty, RULES.positiveOrZero]"></v-text-field></CfgField>
              <CfgField field="xuejiangSpDiffFake"><v-text-field density="compact" hide-details="auto" v-model="xuejiangSpDiffFake" :rules="[RULES.notEmpty]"></v-text-field></CfgField>
              <CfgField field="xuejiangSpDiffReal"><v-text-field density="compact" hide-details="auto" v-model="xuejiangSpDiffReal" :rules="[RULES.notEmpty]"></v-text-field></CfgField>
              <CfgField field="xuejiangSpFaceHitStart"><v-text-field density="compact" hide-details="auto" v-model="xuejiangSpFaceHitStart" type="number" :rules="[RULES.notEmpty, RULES.positiveOrZero]"></v-text-field></CfgField>
              <CfgField field="xuejiangSpFacePeriod"><v-text-field density="compact" hide-details="auto" v-model="xuejiangSpFacePeriod" type="number" :rules="[RULES.notEmpty, RULES.positive]"></v-text-field></CfgField>
              <CfgField field="xuejiangSpFaceRounds"><v-text-field density="compact" hide-details="auto" v-model="xuejiangSpFaceRounds" type="number" :rules="[RULES.notEmpty, RULES.positiveOrZero]"></v-text-field></CfgField>
              <CfgField field="xuejiangSpFaceLeadShow"><v-text-field density="compact" hide-details="auto" v-model="xuejiangSpFaceLeadShow" type="number" :rules="[RULES.notEmpty, RULES.positiveOrZero]"></v-text-field></CfgField>
              <CfgField field="xuejiangSpFaceLeadRoll"><v-text-field density="compact" hide-details="auto" v-model="xuejiangSpFaceLeadRoll" type="number" :rules="[RULES.notEmpty, RULES.positiveOrZero]"></v-text-field></CfgField>
              <CfgField field="xuejiangSpFaceTextShow"><v-text-field density="compact" hide-details="auto" v-model="xuejiangSpFaceTextShow" :rules="[RULES.notEmpty]"></v-text-field></CfgField>
              <CfgField field="xuejiangSpFaceTextRoll"><v-text-field density="compact" hide-details="auto" v-model="xuejiangSpFaceTextRoll" :rules="[RULES.notEmpty]"></v-text-field></CfgField>
              <CfgField field="xuejiangSpFaceTextHit"><v-text-field density="compact" hide-details="auto" v-model="xuejiangSpFaceTextHit" :rules="[RULES.notEmpty]"></v-text-field></CfgField>
            </div>
          </PhiSubMenu>
        </div>
      </PhiSection>
    </PhiGroup>


  </v-form>

  <!-- 「判定线调试」「按键调试」的齿轮配置页：只有对应那一项 >0 时齿轮才出现（见上面的输入框）。
       皮肤与「文件名格式」弹窗一致（`.phi-config-dialog*`），内容是一排勾选框，勾中的项
       会拼成逗号名单存进 `chartDebugLineFields` / `chartDebugNoteFields`，由 dps 侧决定调试文本
       显示什么。 -->
  <v-dialog v-model="debugLineDialog" :width="debugLineDialogWidth" class="log-card-bg">
    <v-card class="log-card-only-window phi-config-dialog">
      <div class="phi-config-dialog__head">
        <span class="phi-config-dialog__title" v-t="'chart-debug-line'"></span>
      </div>
      <v-card-text class="config-root phi-config-dialog__body">
        <DebugFieldSettings v-model="chartDebugLineFields" :fields="LINE_DEBUG_FIELDS" prefix="chart-debug-line-field" />
      </v-card-text>
    </v-card>
  </v-dialog>

  <v-dialog v-model="debugNoteDialog" :width="debugNoteDialogWidth" class="log-card-bg">
    <v-card class="log-card-only-window phi-config-dialog">
      <div class="phi-config-dialog__head">
        <span class="phi-config-dialog__title" v-t="'chart-debug-note'"></span>
      </div>
      <v-card-text class="config-root phi-config-dialog__body">
        <DebugFieldSettings v-model="chartDebugNoteFields" :fields="NOTE_DEBUG_FIELDS" prefix="chart-debug-note-field" />
      </v-card-text>
    </v-card>
  </v-dialog>

  <!-- 「报应SP」那两个开关的齿轮弹窗：调试区里不再摆 ✓/✗，统一收进这里。 -->
  <v-dialog v-model="baoyingSpSwitchDialog" :width="baoyingSpSwitchDialogWidth" class="log-card-bg">
    <v-card class="log-card-only-window phi-config-dialog">
      <div class="phi-config-dialog__head">
        <span class="phi-config-dialog__title" v-t="'baoying-sp-switches'"></span>
      </div>
      <v-card-text class="config-root phi-config-dialog__body">
        <div class="cfg-grid">
          <CfgField :label="t('baoying-sp-digits-rtl')" :tip="t('baoying-sp-digits-rtl-tip')" field="baoyingSpDigitsRtl"><CfgSwitch field="baoyingSpDigitsRtl" v-model="baoyingSpDigitsRtl" /></CfgField>
          <CfgField :label="t('baoying-sp-hit-fx-rotate')" :tip="t('baoying-sp-hit-fx-rotate-tip')" field="baoyingSpHitFxRotate"><CfgSwitch field="baoyingSpHitFxRotate" v-model="baoyingSpHitFxRotate" /></CfgField>
        </div>
      </v-card-text>
    </v-card>
  </v-dialog>

  <v-dialog v-model="fileNameFormatDialog" :width="fileNameFormatDialogWidth" class="log-card-bg">
    <!-- 外观与齿轮弹窗（`PhiSubMenu.vue`）一致：
         皮肤写在 `design/config.css` 的 `.phi-config-dialog*` 里
         （底色取内容区那块 + 88% 不透明、直角、标题居中 1.5rem、底下**没有关闭按钮**，
         只靠点空白处或 Esc 关闭），宽度也用齿轮弹窗那套「内容区的 60%」（见上面的
         `openFileNameFormatDialog`）。标题不再是 `v-card-title`，改成和齿轮弹窗一样的
         `div.phi-config-dialog__head > span.phi-config-dialog__title`；正文换成配置页那套
         `.config-root` + `.cfg-grid` + `CfgField`（所以输入框外框 / 条目名纯白都和配置页一致）。
         背景交给 .log-card-only-window，**不要**在这里内联
         `background: rgba(var(--v-theme-dialog), 0.4) !important`：`--v-theme-dialog` 全项目
         从未定义 ⇒ var() 失效让整条声明变成 unset，卡片变透明，下面的设置项直接透出来。 -->
    <v-card class="log-card-only-window phi-config-dialog">
      <div class="phi-config-dialog__head">
        <span class="phi-config-dialog__title" v-t="'file-name-format'"></span>
      </div>
      <v-card-text class="config-root phi-config-dialog__body">
        <div class="cfg-grid">
          <CfgField field="fileNameFormat" :label="t('file-name-format')" :tip="t('file-name-format-tip')" full><v-text-field density="compact" hide-details="auto" v-model="fileNameFormat" type="text" :rules="[RULES.notEmpty, RULES.notNull]"></v-text-field></CfgField>
        </div>
        <pre class="file-name-format-tip">{{ t('file-name-format-tip') }}</pre>
      </v-card-text>
    </v-card>
  </v-dialog>

  <!-- 「新建预设」的名字输入弹窗（不用浏览器原生 prompt()，见上面 createPreset
       的注释）。皮肤与「文件名格式」弹窗一致；宽度也照它的算法（内容区的 40%，
       打开时量一次，见上面的 openCreateDialog）；按钮排照设置页那个重置确认弹窗
       （`v-card-actions.justify-end` + `variant="text"` 两个按钮）。 -->
  <v-dialog v-model="createDialog" :width="createDialogWidth" class="log-card-bg">
    <v-card class="log-card-only-window phi-config-dialog">
      <div class="phi-config-dialog__head">
        <span class="phi-config-dialog__title" v-t="'preset-add-title'"></span>
      </div>
      <v-card-text class="config-root phi-config-dialog__body">
        <div class="cfg-grid">
          <CfgField :label="t('preset-create-title')" :tip="t('preset-create-title-tip')" full :default="''">
            <!-- autofocus：弹出时光标要直接落在输入框里（与原生 prompt() 的行为一致） -->
            <v-text-field autofocus density="compact" hide-details="auto" v-model="createName" type="text"
              :rules="[RULES.notEmpty, RULES.notNull]" @keyup.enter="confirmCreatePreset"></v-text-field>
          </CfgField>
        </div>
      </v-card-text>
      <v-card-actions class="justify-end">
        <v-btn class="hover-scale" variant="text" @click="createDialog = false" v-t="'cancel'"></v-btn>
        <v-btn class="hover-scale" variant="text" :disabled="!createName.trim()" @click="confirmCreatePreset"
          v-t="'confirm'"></v-btn>
      </v-card-actions>
    </v-card>
  </v-dialog>
  </div>
</template>

<style scoped>
.gradient-primary {
  background: var(--phi-accent) !important;
  color: var(--phi-label-inverted) !important;
}

/* 滚动容器。
   渲染页把整页滚动交给外层（.render-view__scroll），传 --config-scroll-max-height: none
   让自己不再自成滚动区；批量页的预设弹窗里没有外层滚动区，就用这个默认上限。 */
.config-scroll {
  max-height: var(--config-scroll-max-height, calc(100vh - 320px));
  margin-top: 0;
  padding-top: 20px;
  overflow-x: hidden;
  overflow-y: auto;
}

/* 「图形 / 其他」里的输入框原本是 cols="3"（12 列栅格的 1/4，一行 4 个）。
   这里改成固定 1/8 宽 —— 一行正好 8 个（默认窗口 1920x1080）；
   只有 4 个的旧行自动占左半边，仍对齐在同一个 8 列网格上。 */
.scroll-mask :deep(.v-col.v-col-3) {
  flex: 0 0 12.5%;
  max-width: 12.5%;
}
/* 输出第二行: 文件名格式独占一整行(8 格) —— 剩下的 8 个字段正好铺满下面一行 */
.scroll-mask :deep(.v-col.v-col-3.output-file-name) {
  flex: 0 0 100%;
  max-width: 100%;
}

/* 预设配置 / 资源包那一行：下拉框占满剩余宽度，右边跟一组小图标按钮。
   按钮之间用 12px，输入框与第一个按钮之间再额外留 8px —— 否则按钮会贴着输入框的下划线。 */
.preset-row {
  display: flex;
  flex-direction: row;
  align-items: center;
  gap: var(--phi-space-3);
}
.preset-row > :first-child {
  margin-right: var(--phi-space-2);
}

/* 选中内置的「默认」预设时，下拉框里的名字用灰色 —— 自己建的预设仍是纯白。
   `.config-root` 那几条纯白规则的选择器权重更低（0,2,0），这里带 scoped 属性就是 0,3,0，
   所以不用 `!important`。`input` 那一行也要写：Vuetify 把名字画在 `<input>` 自己的 color 上。 */
.preset-default :deep(.v-field__input),
.preset-default :deep(.v-field input),
.preset-default :deep(.v-select__selection) {
  color: var(--phi-label-tertiary);
}

/* 「文件名格式」弹窗里的变量说明块。
   用 <pre> 是为了保留换行与缩进对齐，但浏览器默认给 <pre> 的是 monospace 兜底字体，
   中文会掉到难看的默认字体上；这里跟随全局 UI 字体（含中文回退），并放松行距。
   左内边距 = `.cfg-grid` 的 4px + 条目自带的 `0 12px`，让说明文字与上面那个 `full` 条目的
   条目名左边缘对齐（弹窗皮肤见 `design/config.css` 的 `.phi-config-dialog*`）。 */
.file-name-format-tip {
  font-family: var(--phi-font-family);
  font-size: 0.8125rem;
  line-height: 1.75;
  color: var(--phi-label-secondary);
  white-space: pre-wrap;
  margin-top: var(--phi-space-3);
  padding: 0 var(--phi-space-3) 0 calc(var(--phi-space-1) + var(--phi-space-3));
}

/* 齿轮弹窗里的分区空隙：横跨整行的一段留白，不画线、不配标题。
   上半区是「显示哪些段」的开关，下半区是浮层自身的位置、字号与不透明度。 */
.cfg-gap {
  grid-column: 1 / -1;
  height: var(--phi-space-2);
}



</style>
