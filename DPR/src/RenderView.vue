<script setup lang="ts">
import { ref, onMounted, onBeforeUnmount, watch, nextTick, computed } from 'vue';
import { useRouter } from 'vue-router';

import { useI18n } from 'vue-i18n';
const { t } = useI18n();

import { invoke } from '@tauri-apps/api/core';
import { event } from '@tauri-apps/api';

import { toastError, RULES, toast, anyFilter, isString, openExternal, useWindowListen } from './common';
import { DEFAULT_APP_CONFIG, DEFAULT_RENDER_CONFIG } from './model';
import {
  APPENDANT_DOWNLOAD_PASSWORD,
  APPENDANT_DOWNLOAD_URL,
  appendantItem,
  appendantUrl,
  chartAnimationFamily,
  fetchAppendants,
  fetchRespacks,
  fetchRespackDir,
  isBaoyingSpChart,
  isJingluanSpChart,
  isMessageSpChart,
  isOptionalAppendant,
  isClockParadoxChart,
  isQzkagoChart,
  isRrChart,
  lavaPack,
  lavaFallPack,
  milthmPack,
  missingAppendant,
  openAppendantDir,
  waterPack,
} from './appendant';
import type { AppendantItem } from './appendant';
import { formatLvl, useLvlField } from './lvl';
import type { AppConfig, ChartInfo, FileDropEvent, RenderConfig } from './model';
import type { WorkingState } from './config/types';
import { chartModMarker, chartSideOf } from './config/chartSide';
import { rizlineChartActive } from './config/renderNav';
import { alignResolution } from './config/resolution';
import { readChartConfig, withChartConfig } from './chartConfig';
import { jumpToFirstError } from './formError';

import { VForm } from 'vuetify/components';

import ConfigView from './components/ConfigView.vue';
import ChartHero from './components/ChartHero.vue';
import CfgField from './components/CfgField.vue';

import moment from 'moment';
import * as dialog from "@tauri-apps/plugin-dialog"

import { StorageSerializers, useStorage } from '@vueuse/core';
import { finishPageLoad } from './pageLoad';
import { applyCouplings } from './config/couplings';

const router = useRouter();

// 流程顺序: 只有一步「渲染参数」(谱面信息就在这一页最下面); 提交后只弹绿色提示, 没有「渲染视频」完成页
// 谱面只支持拖动导入, 没有"选择谱面 / 谱面信息"两个独立步骤
//
// 渲染参数(分辨率 / 编码器 / 音频 / 高级开关…)的控件都在 ./components/ConfigView.vue，
// 新增参数的完整步骤见那个文件顶部的注释（以及 ../model.ts、src-tauri/src/render.rs 里同样的说明）。
// 这个文件负责的是另外三件事:
//   - 谱面信息表单（chart-info 插槽: 名称 / 难度文本 / 谱师 / 音乐制作 / 插画设计 / 简介 / 标签 …），
//     直接绑定 chartInfo —— 这些文字框是用户明确排除在配置之外的「谱面信息」
//   - 最近一次导入的谱面本身（chartPath / chartInfo）与 Tip 的本地记忆（见下面的 ChartRowState）
//   - buildParams() 调用 configView 的 buildConfig()，再把 { path, info, config } 交给 invoke('post_render')
// 谱面侧的渲染参数（宽高比 / 强制宽高比 / 折叠式入场 / 判定线长度 / 总分 / 预览起止 / 偏移 /
// Note 等比缩放等）现在是 `RenderConfig` 的字段，控件都在 ConfigView.vue：
// buildParams() 里用 chartSideOf(config) 把它们覆盖进 info（配置值优先，导入谱面不再回填）。
// 整页只有渲染参数一页(谱面信息就在这一页最下面)。提交渲染后不再切到「渲染视频」完成页,
// 只弹一个绿色提示(见 moveNext), 进度与结果都在「任务」页里看。
// 整页直接铺满内容区（外面没有 v-stepper 卡片）。

// 只有"选择谱面"之后才知道谱面宽高比, 由此决定是否允许自动调整分辨率
const aspectRatioApplied = ref(false);

const chartInfo = ref<ChartInfo>();

// 谱面信息里的「定数」输入框：显示按定数格式规整（整数不带小数位，见 `./lvl.ts`），
// 输入过程仍然随手打（`13.` 不会被改写），数值照旧写回 `chartInfo.lvl`。
const { text: lvlText, normalize: normalizeLvl } = useLvlField(
  () => chartInfo.value?.lvl,
  (value) => {
    if (chartInfo.value) chartInfo.value.lvl = value;
  },
);

// 「难度文本」整串默认由「难度标识」+「定数」拼出来（`AT` + `18` → `AT Lv.18`）。
// 只在两者变化时覆盖，手改过的「难度文本」会一直留到下一次改动它们为止。
//
// 例外是刚载入的谱面：`diff` / `lvl` 从空跳到文件里的值，这一步不是用户在改，
// 而文件里的难度文本不一定是拼出来的（`SP Lv.?` 那种定数根本就不是数字）。
// 所以记下载入时这一对值，它们没变就说明还没人动过，别拿自动拼的串盖掉文件里的文本。
let loadedDiffLvl: [string, number] = ['', 0];
/** 记下谱面信息里的「难度标识 + 定数」，给下面那个 watch 判断「这一跳是不是载入」 */
function markLoadedDiffLvl() {
  loadedDiffLvl = [
    String(chartInfo.value?.diff ?? '').trim(),
    Number(chartInfo.value?.lvl ?? 0),
  ];
}
watch(
  [() => chartInfo.value?.diff, () => chartInfo.value?.lvl],
  ([diff, lvl]) => {
    if (!chartInfo.value) return;
    const tier = String(diff ?? '').trim();
    const lvlValue = formatLvl(lvl);
    const [loadedDiff, loadedLvl] = loadedDiffLvl;
    if (tier === loadedDiff && Number(lvl ?? 0) === loadedLvl) return;
    loadedDiffLvl = [tier, Number(lvl ?? 0)];
    const parts = [tier, lvlValue ? `Lv.${lvlValue}` : ''].filter(Boolean);
    if (parts.length) chartInfo.value.difficulty = parts.join(' ');
  },
);

// 谱面信息里的「偏移」（毫秒）与「总分」：值住在渲染配置里（`RenderConfig.offset` / `scoreTotal`），
// 控件在本页的谱面信息表单里。下面两个字符串是表单那一侧的镜像：
//   - 解析完谱面 / 套用预设时，ConfigView 通过 `setChartInfoSlots()` 把配置里的值写进来；
//   - 用户在这里改了，就回写进 ConfigView（`configView.setChartInfoSlots()`）——buildConfig() 会取它。
// 用字符串是为了跟其它输入框一样随手打、不清空中间态；换算与校验交给 buildConfig() 与 rules。
// 初值取默认配置而不是空串：`ConfigView` 还没把配置推过来（它在 `Suspense` 里，父组件的
// `onMounted` 时可能还没挂载、`configView.value` 还是空）时，空串会让 `rules` 直接判
// 「不能为空」，整张谱面都渲不了。真实配置一到就会被 `onChartInfoSlots` 覆盖。
const offsetText = ref(String(Math.round(DEFAULT_RENDER_CONFIG.offset * 1000)));
const scoreTotalText = ref(String(DEFAULT_RENDER_CONFIG.scoreTotal));
const chartInfoSlotsReady = ref(false); // 配置里的值还没拿到之前，别把空字符串写回去

// 「游玩」按钮默认不显示, 由「设置」里的「开启游玩按键」决定(读的是后端 config.toml)
const appConfig = ref(DEFAULT_APP_CONFIG);
// 不在 `onMounted` 里等它：读得早、也方便页面初始化遮罩把它一起盖住（见 `./pageLoad`）
const appConfigReady = invoke('read_config')
  .then((config) => {
    appConfig.value = config as AppConfig;
  })
  .catch(() => {
    // 读不到配置就按默认值处理: 不显示「游玩」
  });

const chartPath = ref('');

// 「调试」按钮：只在「设置」里开了「显示隐藏选项」（Ctrl+Shift+点左栏「设置」才露出来的那条），
// 且当前谱面属于那七张带演出动画的谱面之一时出现。它打开 DPDebugger —— 窗口里改的就是这一页
// 这份配置，改完通过 `debug-config` 事件回传，下一次预览 / 渲染直接用调好的值。
const debugEnabled = useStorage<boolean>('phi.debug.enabled', false);
const debugFamily = computed(() => chartAnimationFamily(chartPath.value));
const loadingDebugger = ref(false);

/**
 * 谱面自带的强制渲染配置：谱面包根上的 `config.toml`（只有 DPR 认它，引擎不读）。
 * 导入谱面时读出来，渲染 / 试玩 / 预览时盖在工作配置上 —— 谱面自己决定怎么被画。
 * `null` 表示这张谱面没有这个文件（常态）。
 */
const chartForcedConfig = ref<Partial<RenderConfig> | null>(null);

async function loadChartConfig(file: string) {
  chartForcedConfig.value = null;
  if (!file) return;
  try {
    chartForcedConfig.value = await readChartConfig(file);
  } catch (e) {
    // 谱面带了这个文件却读不出来（写错键名、不是合法 TOML）：提示出来，
    // 静默忽略会让「谱面配置没生效」查不出原因。
    toast(t('chart-config-failed', { err: String(e) }), 'warning');
  }
}

const loadingParsingChart = ref(false);

// 谱面宽高比只在第一次拿到时同步到分辨率, 之后尊重用户自己的设置。
// 「宽 : 高」现在是配置项（`RenderConfig.aspectRatio`），所以这里同步的是**配置里那个比值**，
// 两个输入框与换算都在 `ConfigView.vue`（`aspectWidth / aspectHeight` + `commitAspect()`）。
async function applyChartAspectRatio() {
  if (aspectRatioApplied.value) return;
  if (!chartInfo.value) return;
  aspectRatioApplied.value = true;
  await nextTick();
  configView.value?.applyAspectRatio();
}

async function loadChart(file: string, info?: ChartInfo, config?: RenderConfig) {
  try {
    loadingParsingChart.value = true;
    if (info) {
      chartPath.value = file;
      chartInfo.value = info;
      markLoadedDiffLvl();
      await new Promise(r => setTimeout(r, 0));
    } else {
      // 先解析再落到界面上：拖入图片之类的非谱面文件会在这里被后端拒绝，
      // 不能让它把旧的谱面信息顶掉、只留下一条图片路径。
      const parsed = (await invoke('parse_chart', { path: file })) as ChartInfo;
      chartPath.value = file;
      chartInfo.value = parsed;
      markLoadedDiffLvl();
    }
    // 从查询串带进来的 info 可能是旧结构、没有 `format`：补问一次后端，
    // 否则「谱面」组会因为判不出格式而一直收着。
    void fillChartFormat(file);
    // Tip 的输入框绑的是 `chartTip`、不是 `chartInfo.tip`（见下面的 ChartRowState）：
    // 换谱面时把谱面自带的那句搬进文本框，否则框里还是上一张谱面的 Tip。
    chartTip.value = chartInfo.value?.tip ?? '';
    // 谱面里带的那批值（宽高比 / 偏移 / 判定线长度 / 总分 / 预览起止 / 各开关）不能覆盖配置：
    // 它们是**配置项**（见 model.ts 的「谱面侧渲染参数」与 config/chartSide.ts）——
    // 配置里存的是什么就用什么，否则「把预设存下来」就没有意义了。
    // 例外是谱面自带的 `config.toml`：那是谱面作者写明「这张谱面就该这么画」的强制项，
    // 在 buildParams() 里盖住工作配置（不写回配置本身，用户之后换谱面就恢复）。
    await loadChartConfig(file);
    // 不强制跳转: 不切页签、不改当前步骤, 用户就停在自己正在看的地方
    await nextTick();
    if (config) {
      await nextTick();
      configView.value?.applyConfig(config);
    }
    applyChartAspectRatio();
    // 顺手探一下这张谱面是不是 Rizline 的：是的话谱面信息那一块整块换成 Rizline 的只读条目。
    // 普通谱面包探不出来就不动（见 `refreshRizline`）。
    void refreshRizline(file);
  } catch (e) {
    toastError(e);
  } finally {
    loadingParsingChart.value = false;
  }
}

/** 点格式标签清掉已导入的谱面，回到空态 */
function clearChart() {
  chartInfo.value = undefined;
  chartPath.value = '';
  chartTip.value = '';
  chartForcedConfig.value = null;
  rizline.value = null;
  rizlineChartIndex.value = 0;
  rizlineToken++;
  chartRowStorage.value = null;
}

/* ------------------------ Rizline 谱面（原生渲染，不转制） ------------------------
 * 渲染页读 Rizline 谱面跟读普通谱面一样：`.zip` / 文件夹 / `chart.json` 拖进来、或从别的页
 * 跳过来都行。引擎按 Rizline 的口径画（`DPS/dps/src/parse/rizline.rs`），比例与按键美术
 * 仍是 Phigros 那套；谱面信息那一块的条目换成 Rizline 自己的（`chart.json` + 包根上的 `info`）。
 * 一个包里有多张谱面时渲染只能看其中一张：选中的那张先收进
 * `<程序目录>/dpe/RizlineToPhi/<曲名>.<难度>.pez`（`chart.json` 原样带进去，只补一份 `info`），
 * 再照常载入。 */
interface RizlineEntry {
  index: number;
  file: string;
  title: string;
  artist: string;
  charter: string;
  illustrator: string;
  difficulty: string;
  level: number;
  notes: number;
  duration: number;
  bpm: number;
  audio: string | null;
  illustration: string | null;
}

interface RizlineProbe {
  charts: RizlineEntry[];
  audio: string | null;
  illustration: string | null;
  root: string;
}

interface RizlineConverted {
  path: string;
  notes: number;
  name: string;
}

const rizline = ref<{ path: string; charts: RizlineEntry[] } | null>(null);
const rizlineChartIndex = ref(0);
const loadingRizline = ref(false);
/** 一次性的「这次载入是多张谱面包里挑出来的一张」：`loadRizlineChart` 置上，
 *  `refreshRizline` 见到它就跳过探测，免得把包信息换成那张临时 `.pez` 的信息。 */
let rizlinePinned = false;
/** 探测只认最后一次：连着拖两张谱面时，先回来的那次不许覆盖后一次的结果 */
let rizlineToken = 0;

/** 引擎判出来的谱面格式（`rpe` / `pec` / `pgr` / `pbc` / `rizline`），没载入谱面时是 `null`。 */
const chartFormat = computed<string | null>(() => chartInfo.value?.format ?? null);

/** 当前谱面是不是 Rizline —— 「谱面」这一组换成 Rizline 自己的分区，
 *  同时告诉 App.vue：左栏的子项也跟着换。 */
const isRizline = computed(() => chartFormat.value === 'rizline');

/** 当前谱面是不是 Rizline（格式由引擎按谱面内容判）：是的话「谱面」组换成它自己的分区，
 *  左栏子项也跟着换。 */
const rizlineChart = computed(() => chartFormat.value === 'rizline');
watch(rizlineChart, (active) => (rizlineChartActive.value = active), { immediate: true });

const rizlineItems = computed(() =>
  (rizline.value?.charts ?? []).map((chart, index) => ({
    title: [chart.difficulty || '?', `${chart.notes} ${t('rl-notes')}`].join('　'),
    value: index,
  })),
);

/** 谱面格式只问后端（它读谱面文件内容来判，扩展名和目录名都不作数）。
 *  已经带了 `format` 就不问；解析失败保持 `null`，界面按「还没判出来」处理。 */
async function fillChartFormat(path: string) {
  if (chartInfo.value?.format) return;
  try {
    const parsed = (await invoke('parse_chart', { path })) as ChartInfo;
    if (chartInfo.value && !chartInfo.value.format) {
      chartInfo.value.format = parsed.format ?? null;
    }
  } catch {
    // 谱面读不出来时保持未知，交给载入那一步报错
  }
}

/** 载入一张谱面后探一次：是 Rizline 谱面包就记下来，谱面信息那一块据此多出 Rizline 的只读条目。
 *
 *  `rizlinePinned` 是「这次载入的是刚从同一个包里的另一张谱面收出来的临时 `.pez`」：
 *  那种情况下探测到的是那张临时包，不能用它盖掉包信息（否则难度下拉里只剩一张、切不回去），
 *  所以只保留原来的 `rizline`，其它情况按探测结果刷新。**标志一次性消费**，用完立刻清掉，
 *  中途抛错也不会留下粘住的标志位（粘住会让之后所有谱面都被当成普通谱面）。 */
async function refreshRizline(path: string) {
  const token = ++rizlineToken;
  const pinned = rizlinePinned;
  rizlinePinned = false;
  try {
    const probe = (await invoke('dpe_rizline_probe', { path })) as RizlineProbe | null;
    if (token !== rizlineToken) return;
    if (pinned) return;
    if (!probe?.charts?.length) {
      rizline.value = null;
      rizlineChartIndex.value = 0;
      return;
    }
    rizline.value = { path, charts: probe.charts };
    rizlineChartIndex.value = Math.min(rizlineChartIndex.value, probe.charts.length - 1);
  } catch {
    if (pinned || token !== rizlineToken) return;
    // 普通谱面包（`.pez` / 官方格式）：没有 Rizline 那套 `chart.json`，什么都不用做
    rizline.value = null;
    rizlineChartIndex.value = 0;
  }
}

/** 多张谱面的包：把第 `index` 张收成 `.pez` 再载入（单张的包不走这里） */
async function loadRizlineChart(index: number) {
  const pack = rizline.value;
  if (!pack) return;
  loadingRizline.value = true;
  try {
    const converted = (await invoke('dpe_rizline_convert', {
      path: pack.path,
      chart: index,
      // 定数用谱面自带的（0 = 不覆盖）；延迟归零，音画偏移交给渲染配置里的「偏移」
      options: { level: 0, delay: 0 },
    })) as RizlineConverted;
    rizlineChartIndex.value = index;
    rizlinePinned = true;
    await loadChart(converted.path);
  } catch (e) {
    toastError(e);
  } finally {
    loadingRizline.value = false;
  }
}

/* 「谱面信息」插槽里剩下的那点东西 —— Tip（简介下面那个文本框）—— 与**最近一次导入的谱面本身**
   （`chartPath` + `chartInfo`，也就是谱面信息里那些文字框和标签）常驻本地，照工作配置存一份：
   切页/重启回来还在。

    宽高比 / 偏移 / 判定线长度 / 总分 / 预览起止 /
    Note 等比缩放等开关，以及 `aspectWidth / aspectHeight / offsetText` 全部是
   **配置项**（`RenderConfig`，见 ../model.ts 的「谱面侧渲染参数」），控件与换算都在
   `components/ConfigView.vue`，所以这里不保存它们。 */
type ChartRowState = {
  /** 「谱面信息」的 Tip（唯一还留在这边的谱面侧文本） */
  tip?: string;
  chartPath?: string;
  chartInfo?: ChartInfo | null;
};
const chartTip = ref('');
const chartRowStorage = useStorage<ChartRowState | null>('RenderView.ChartRow', null, localStorage, { serializer: StorageSerializers.object });
let chartRowTimer: ReturnType<typeof setTimeout> | undefined;

function saveChartRow() {
  chartRowTimer = undefined;
  const state: ChartRowState = {
    tip: chartTip.value,
    chartPath: chartPath.value,
    chartInfo: chartInfo.value ?? null,
  };
  chartRowStorage.value = state;
  // 与工作配置同理：`useStorage` 的落盘 watcher 会随组件卸载停掉，这里同步写一份
  localStorage.setItem('RenderView.ChartRow', JSON.stringify(state));
}

watch(
  () => JSON.stringify({
    tip: chartTip.value,
    chartPath: chartPath.value,
    chartInfo: chartInfo.value,
  }),
  () => {
    clearTimeout(chartRowTimer);
    chartRowTimer = setTimeout(saveChartRow, 400);
  },
);

onBeforeUnmount(() => {
  // 窗口级监听与快捷键都跟着本页走：留在窗口上会让别的页面也吃到拖入 / PageDown。
  document.removeEventListener('keydown', onPageDown);

  if (chartRowTimer === undefined) return;
  clearTimeout(chartRowTimer);
  saveChartRow();
});

const fileHovering = ref(false);

useWindowListen('tauri://drag-over', () => (fileHovering.value = true));
useWindowListen('tauri://drag-leave', () => (fileHovering.value = false));
useWindowListen<FileDropEvent>('tauri://drag-drop', async (event) => {
  if (router.currentRoute.value.name !== 'render') return;
  const files = event.payload.paths;

  // 只支持拖动导入谱面: 拖入后直接解析, 并回到"渲染参数"页(谱面信息就在这一页最下面)
  fileHovering.value = false;
  await loadChart(files[0] as string);
});

async function onPageDown(event: KeyboardEvent) {
  if (document.hasFocus() && event.key === 'PageDown') {
    await moveNext();
  }
}
document.addEventListener('keydown', onPageDown);

const form = ref<VForm>();

const configView = ref<typeof ConfigView>();

/* ------------------------- 附带资源包（appendant） -------------------------
 * 皮肤包与 Minecraft 材质包不随程序分发，用户自己下载 zip 放进 `<程序目录>/appendant`。
 * 选中了缺的包（或开了需要 Minecraft 材质的特效）时，不发请求，先弹窗告诉用户下载与放哪。 */
const appendantDialog = ref(false);
const appendantMissing = ref<AppendantItem[]>([]);
const appendantDir = ref('');

const appendantMissingText = computed(() =>
  appendantMissing.value
    .map((it) => {
      const dir = it.dir ?? appendantDir.value;
      // 包在、只是缺文件：把缺的名字列出来，用户才分得清「没下载」和「下载坏了」
      if (it.found && it.missing?.length)
        return t('appendant-incomplete-detail', { file: it.file, files: it.missing.join('、'), dir });
      return t('appendant-missing-detail', { file: it.file, dir });
    })
    .join('\n\n')
);

/**
 * 检查这次渲染要用到的资源包是不是都在。
 *
 * 缺包就弹窗并返回 `false`：资源加载不了，渲染进程会直接报错退出，不如在界面先拦一道。
 * 读不到状态（后端异常）时不拦，交给后面的正常流程报错。
 */
async function checkAppendants(config: RenderConfig) {
  let status;
  try {
    status = await fetchAppendants();
  } catch (e) {
    console.warn(e);
    return true;
  }
  const missing: AppendantItem[] = [];
  const addMissing = (item: AppendantItem | null | undefined) => {
    // 可选包（`appendant.outline` / `appendant.official`）缺了不算缺：后端会自动退回内置默认皮肤
    if (item && !item.present && !isOptionalAppendant(item.file) && !missing.some((it) => it.file.toLowerCase() === item.file.toLowerCase()))
      missing.push(item);
  };
  addMissing(missingAppendant(status, config.resPackPath));
  // 下拉框里选的是 `respack/` 里的自备皮肤：包在、但缺文件时也要拦（缺文件的包加载到一半就报错，
  // 错误位置离用户的操作很远）。路径指到 `appendant/` 里的包时上面已经查过了。
  const respackFile = (config.resPackPath ?? '').replace(/\\/g, '/').split('/').pop() ?? '';
  if (config.resPackPath && !appendantItem(status, respackFile)) {
    try {
      const item = (await fetchRespacks()).find((it) => it.path === config.resPackPath);
      if (item && !item.present)
        addMissing({
          file: item.name,
          path: item.path,
          found: true,
          present: false,
          missing: item.missing,
          dir: await fetchRespackDir(),
        });
    } catch (e) {
      console.warn(e);
    }
  }
  // 岩浆噪域读 appendant.lava.zip（基岩贴图 + 岩浆帧），屏幕进水（含水下受伤音效）读 appendant.water.zip，
  // 谱面进岩浆（含灼烧 / 受击音效）读 appendant.lavafall.zip
  if (config.blockAreaLava) addMissing(lavaPack(status));
  if (config.waterScreen) addMissing(waterPack(status));
  if (config.lavaFall) addMissing(lavaFallPack(status));
  // 「Milthm 界面」读 appendant.milthm.zip 里的主字体、进度条与暂停键，缺了退回默认界面
  if (config.renderUiMilthm) addMissing(milthmPack(status));
  // 「报应SP」谱面固定钉在 appendant.retri.zip 上，配置里选别的皮肤也换不掉
  if (isBaoyingSpChart(chartPath.value)) addMissing(appendantItem(status, 'appendant.retri.zip'));
  // 「痉挛SP」的演出插图只有 appendant.spas.zip 里有，缺了这段演出就什么都不画
  if (isJingluanSpChart(chartPath.value)) addMissing(appendantItem(status, 'appendant.spas.zip'));
  // 「QZKAGO」的 7 张整屏静图只有 appendant.qzk.zip 里有，缺了那 7.10 秒什么都不画
  if (isQzkagoChart(chartPath.value)) addMissing(appendantItem(status, 'appendant.qzk.zip'));
  // 「Rr」的按键贴图与 AP 打击特效只有 appendant.rr.zip 里有，缺包会退回默认皮肤
  if (isRrChart(chartPath.value)) addMissing(appendantItem(status, 'appendant.rr.zip'));
  // 「Clock Paradox」的表盘贴图只有 appendant.cp.zip 里有，缺了那四次出现就什么都不画
  if (isClockParadoxChart(chartPath.value)) addMissing(appendantItem(status, 'appendant.cp.zip'));
  // 「MessageSP」的万花筒 / 故障 / 方块贴图只有 appendant.message.zip 里有，缺了这几趟就画不出来
  if (isMessageSpChart(chartPath.value)) addMissing(appendantItem(status, 'appendant.message.zip'));
  if (!missing.length) return true;
  appendantDir.value = status.dir;
  appendantMissing.value = missing;
  appendantDialog.value = true;
  return false;
}

async function openMissingDownload() {
  const url = appendantMissing.value.map((it) => appendantUrl(it.file)).find((it) => !!it);
  if (!url) {
    toast(t('appendant-no-download'), 'info');
    return;
  }
  await openExternal(url);
}

async function buildParams() {
  if (!(await checkInfo())) return null;
  let config = await configView.value!.buildConfig();
  if (!config) return null;
  // 谱面自带的 `config.toml`：盖在工作配置上 —— 谱面要求怎么画就怎么画（它不许改的分辨率 /
  // 编码器之类不在白名单里，见后端的 chart_config.rs）。渲染 / 试玩 / 预览都走这里。
  config = withChartConfig(config, chartForcedConfig.value);
  // 谱面自己写了 `resolution` 就以它为准；否则按比值对齐分辨率（谱面可能只改了 `aspectRatio`，
  // 那样成片仍是原分辨率的画幅、四周留黑边，见 `alignResolution`）。
  if (!chartForcedConfig.value?.resolution) config = alignResolution(config);
  // 「一个配置压住另一个」的换算只在发请求这一刻做：界面与工作配置里保留用户原先的选择
  // （开着拖影刷新界面，背景不会再被永久关掉），这里给后端的是生效值。
  config = applyCouplings(config);
  if (!(await checkAppendants(config))) return null;
  // 谱面侧渲染参数（宽高比 / 强制宽高比 / 折叠式入场 / 判定线长度 / 总分 / 预览起止 / 偏移 /
  // 背景压暗 …）现在是配置项：**以配置为准**，所以展开在谱面信息**之后**覆盖同名键。
  // 其余键（名称 / 难度 / 曲绘 …）仍然来自解析出来的 chartInfo；Tip 来自渲染页的输入框，
  // 已经在 checkInfo() 里并进 chartInfo.tip（引擎拿不到 Tip 就会从 tips.txt 随机抽）。
  // 难度文本也在配置这一侧：开着「谱面修改」时换成 `（功能名 → 功能名）` 的标记（见 config/chartSide.ts），
  // 融合过的谱面把「谱面融合」摆在最前面。
  return {
    path: chartPath.value,
    info: chartInfo.value
      ? { ...chartInfo.value, ...chartSideOf(config, chartModMarker(config, t, chartInfo.value.difficulty)) }
      : chartInfo.value,
    config,
  };
}

// 物量过大的谱面预览 / 渲染会非常慢：先数一遍物量，超限就提示一次。
// 结果按谱面路径缓存，同一个谱面改配置不必重数。
const PERF_NOTE_LIMIT = 10000;
const noteCounts = new Map<string, number>();
const perfDialog = ref(false);
const perfMessage = ref('');
let perfResolve: ((ok: boolean) => void) | null = null;

async function noteCount(params: { path: string; config?: { chartMods?: unknown } }): Promise<number | null> {
  // 谱面修改（复制音符 / 排列）会改变物量，所以缓存键里带上它
  const key = `${params.path}|${JSON.stringify(params.config?.chartMods ?? null)}`;
  const cached = noteCounts.get(key);
  if (cached != null) return cached;
  try {
    const count = await invoke<number>('count_notes', { params });
    noteCounts.set(key, count);
    return count;
  } catch {
    // 数不出来时不挡预览 / 渲染，交给后面的流程报错
    return null;
  }
}

function openPerfDialog(count: number): Promise<boolean> {
  perfMessage.value = t('perf-warn-body', { count: count.toLocaleString() });
  perfDialog.value = true;
  return new Promise((resolve) => {
    perfResolve = resolve;
  });
}

function resolvePerf(ok: boolean) {
  perfDialog.value = false;
  perfResolve?.(ok);
  perfResolve = null;
}

async function confirmPerfIfNeeded(params: { path: string; config?: { chartMods?: unknown } }): Promise<boolean> {
  const count = await noteCount(params);
  if (count == null || count <= PERF_NOTE_LIMIT) return true;
  return openPerfDialog(count);
}

// 渲染参数(ConfigView)与谱面信息都走各自的表单校验, 这里不再重复弹 toast
async function postRender() {
  try {
    let params = await buildParams();
    if (!params) return false;
    if (!(await confirmPerfIfNeeded(params))) return false;
    await invoke('post_render', { params });
    return true;
  } catch (e) {
    toastError(e);
    return false;
  }
}

const loadingNext = ref(false);
const loadingPreview = ref(false);
const loadingPlay = ref(false);
const loadingTweakoffset = ref(false);
const loadingFrames = ref(false);

async function previewChart() {
  loadingPreview.value = true;
  try {
    let params = await buildParams();
    if (!params) return false;
    if (!(await confirmPerfIfNeeded(params))) return false;
    await invoke('preview_chart', { params });
    return true;
  } catch (e) {
    toastError(e);
    return false;
  } finally {
    loadingPreview.value = false;
  }
}

async function previewTweakoffset() {
  loadingTweakoffset.value = true;
  try {
    let params = await buildParams();
    if (!params) return false;
    let offset = await invoke('preview_tweakoffset', { params });
    if (offset != null) {
      // 偏移是配置项：后端算回来的秒数写回「偏移」那一格（界面按毫秒显示），
      // 下一次 buildParams() 会带着这个值再发给后端
      const ms = Math.round((offset as number) * 1000);
      offsetText.value = String(ms);
      configView.value?.setChartInfoSlots({ offset: ms / 1000 });
    }
    return true;
  } catch (e) {
    toastError(e);
    return false;
  } finally {
    loadingTweakoffset.value = false
  }
}

async function previewPlay() {
  loadingPlay.value = true;
  try {
    let params = await buildParams();
    if (!params) return false;
    if (!(await confirmPerfIfNeeded(params))) return false;
    await invoke('preview_play', { params });
    return true;
  } catch (e) {
    toastError(e);
    return false;
  } finally {
    loadingPlay.value = false;
  }
}

/** 逐帧导出：排进任务队列，音频与每帧 PNG 写进输出目录下的同名文件夹。 */
async function exportFrames() {
  loadingFrames.value = true;
  try {
    let params = await buildParams();
    if (!params) return false;
    if (!(await confirmPerfIfNeeded(params))) return false;
    await invoke<number>('export_frames', { params });
    toast(t('export-frames-queued'), 'success');
    return true;
  } catch (e) {
    toastError(e);
    return false;
  } finally {
    loadingFrames.value = false;
  }
}

interface CheckIssue {
  level: string;
  text: string;
}
interface ChartCheck {
  ok: boolean;
  duration: number;
  frames: number;
  issues: CheckIssue[];
}

const loadingCheck = ref(false);
const checkDialog = ref(false);
const checkResult = ref<ChartCheck | null>(null);
const snapshotDialog = ref(false);
const snapshotTime = ref('');
const snapshotSaving = ref(false);

/** 两项概览放进带边框的文本框，与 FFmpeg 弹窗同款。 */
const checkSummary = computed(() => {
  const result = checkResult.value;
  if (!result) return '';
  return [
    `${t('check-duration')}：${result.duration.toFixed(2)}s`,
    `${t('check-frames')}：${result.frames}`,
  ].join('\n');
});

/** 问题列表放在文本框外；没有问题时显示一句「未发现谱面问题」。 */
const checkIssues = computed(() => {
  const result = checkResult.value;
  if (!result) return '';
  if (result.issues.length === 0) return t('check-ok');
  return result.issues
    .map((it) => `${it.level === 'error' ? t('check-error') : t('check-warn')}：${it.text}`)
    .join('\n');
});

/** 谱面测试：能否解析、音频在不在、按键/判定线有没有问题，外加时长与体积/耗时估计。 */
async function checkChart() {
  loadingCheck.value = true;
  try {
    const params = await buildParams();
    if (!params) return;
    checkResult.value = await invoke<ChartCheck>('check_chart', { params });
    checkDialog.value = true;
  } catch (e) {
    toastError(e);
  } finally {
    loadingCheck.value = false;
  }
}

/** 时间点接受 `90`、`90.5`、`1:30`、`01:30.5` 几种写法。 */
function parseSnapshotTime(text: string): number | null {
  const value = text.trim();
  if (!value) return null;
  const clock = value.match(/^(\d+):([0-5]?\d(?:\.\d+)?)$/);
  if (clock) return Number(clock[1]) * 60 + Number(clock[2]);
  const seconds = Number(value);
  return Number.isFinite(seconds) && seconds >= 0 ? seconds : null;
}

/**
 * 截图默认文件名里的「谱面文件名」：取谱面路径的 stem（与 `task.rs` 的 `%file%` 同义）。
 * `chart.json` / `maidata.txt` 这类通用名换成所在文件夹名，否则一批截图全叫 `chart.…`；
 * 路径为空时退回谱面信息里的曲名。
 */
function chartStemOf(path: string, name: string): string {
  const parts = path.split(/[\\/]/).filter(Boolean);
  const base = parts.pop() || '';
  const stem = base.replace(/\.[^./\\]*$/, '');
  if (!stem || /^(chart|info|song|maidata|maimai|music)$/i.test(stem)) return parts.pop() || name;
  return stem;
}

/** 静帧导出：选好保存位置后交给后端跑一遍渲染管线，只把目标时刻那一帧写成 PNG。 */
async function exportSnapshot() {
  const time = parseSnapshotTime(snapshotTime.value);
  if (time == null) {
    toast(t('snapshot-time-invalid'), 'warning');
    return;
  }
  const params = await buildParams();
  if (!params) return;
  const name = chartStemOf(chartPath.value, chartInfo.value?.name || 'frame').replace(/[\\/:*?"<>|]/g, '_');
  const output = await dialog.save({
    title: t('snapshot-save-title'),
    defaultPath: `${name}.${time.toFixed(3)}.png`,
    filters: [{ name: 'PNG', extensions: ['png'] }],
  });
  if (!output) return;
  snapshotSaving.value = true;
  try {
    // 后端返回实际截到的时间点：请求的时刻落在谱面之外时会被夹到范围内，这里如实提示。
    const used = (await invoke('export_frame', { params, time, output })) as number;
    if (Math.abs(used - time) > 0.001) {
      toast(t('snapshot-time-clamped', { time: used.toFixed(2) }), 'warning');
    } else {
      toast(t('snapshot-done'), 'success');
    }
    snapshotDialog.value = false;
  } catch (e) {
    toastError(e);
  } finally {
    snapshotSaving.value = false;
  }
}

/** 打开 DPDebugger：把这一页当前这套参数（含谱面自带的 `config.toml`）带过去。 */
async function openDebugger() {
  loadingDebugger.value = true;
  try {
    const params = await buildParams();
    if (!params) return;
    await invoke('open_debug_window', { path: params.path, config: params.config });
  } catch (e) {
    toastError(e);
  } finally {
    loadingDebugger.value = false;
  }
}

const renderMsg = ref(''),
  renderProgress = ref<number>(),
  renderDuration = ref<number>();
event.listen('render-msg', (msg) => (renderMsg.value = msg.payload as string));
event.listen('render-progress', (msg) => {
  let payload = msg.payload as { progress: number; fps: number; estimate: number };
  // 不能写 `t('render-status', …)`：语言包里没有这个键（i18n 的 missing 处理器会把键名原样返回），
  // 渲染中会显示字面量「render-status」。同一套占位符（progress / fps / estimate）现成的键是
  // `task.status.rendering`，用它。
  renderMsg.value = t('task.status.rendering', {
    progress: (payload.progress * 100).toFixed(2),
    fps: payload.fps,
    estimate: moment.duration(payload.estimate, 'seconds').humanize(true, { ss: 1 }),
  });
  renderProgress.value = payload.progress * 100;
  console.log(renderProgress.value);
});
event.listen('render-done', (msg) => {
  renderDuration.value = Math.round(msg.payload as number);
});

// DPDebugger 那边每改一个参数就把整份渲染配置发回来：直接套进这一页，
// 之后无论预览、游玩还是渲染，用的都是调试窗口里调好的这份值。
useWindowListen<RenderConfig>('debug-config', (payload) => {
  configView.value?.applyConfig(payload.payload);
});

async function moveNext() {
  // 只有一步: 校验谱面信息与渲染参数, 提交成功后弹个绿色提示(进度/结果在「任务」页看)
  if (!chartInfo.value) return; // 与"渲染"按钮的禁用条件保持一致
  loadingNext.value = true;
  if (await postRender()) {
    toast(t('render-started'), 'success');
  }
  loadingNext.value = false;
}

const chartInQuery = router.currentRoute.value.query.chart;
const infoInQuery = router.currentRoute.value.query.info;
const configInQuery = router.currentRoute.value.query.config;

// 外部(绑定页/批量/任务)带谱面跳转: 直接载入谱面, 停在"渲染参数"页(谱面信息就在这一页最下面)
// 参数(分辨率等)沿用跳转方传来的内容
if (isString(chartInQuery)) {
  onMounted(async () => {
    await loadChart(chartInQuery, isString(infoInQuery) ? (JSON.parse(infoInQuery) as ChartInfo) : undefined, isString(configInQuery) ? (JSON.parse(configInQuery) as RenderConfig) : undefined);
    // 谱面解析完、那枚「游玩」按钮的状态也定下来之后，才揭开内容区那层转圈（见 `./pageLoad`）
    await appConfigReady;
    await nextTick();
    finishPageLoad();
  });
}

/* ---------------------- 渲染页的「工作配置」 ----------------------
   界面上改一下就往本地存一下（`localStorage`，`ConfigView` 发 `change` 事件过来），重启还在，
   而且**绝不写进任何命名预设** —— 预设那边只会把下拉框里的名字显示成 `*原名`。
   默认那份是 `null` 而不是 `{}`：vueuse 按默认值猜序列化器，`null` 会猜成「原样字符串」，
   所以这里显式指定用 JSON。带 `?config=` 跳进来时（批量页 / 任务页「载入到渲染页」）
   以传进来的那份为准，不拿本地这份去覆盖它。 */
const workingConfig = useStorage<WorkingState | null>('RenderView.Config', null, localStorage, { serializer: StorageSerializers.object });

/** 兼容老值：可能是一份没有预设名字的裸 `RenderConfig`，读到也要能用 */
function readWorking(): WorkingState | null {
  const saved = workingConfig.value as WorkingState | RenderConfig | null;
  if (!saved) return null;
  if ('config' in saved) return saved;
  return { config: saved as RenderConfig, presetKey: '', presetName: '', dirty: false };
}

function onConfigState(state: WorkingState) {
  workingConfig.value = state;
  // `useStorage` 的落盘是 setup 作用域里的一个 watch（vueuse 内部的 `pausableWatch`），
  // 组件卸载时它已经停了 —— 切页那一刻发出来的最后一批改动会丢，所以这里同步写一份。
  localStorage.setItem('RenderView.Config', JSON.stringify(state));
}

/** ConfigView 程序化改写了「总分 / 偏移」（套用预设、读回工作配置、调整偏移算回新值）：
 *  把值回填进谱面信息表单里那两个输入框。 */
let pushingFromForm = false;
function onChartInfoSlots(values: { scoreTotal: number; offset: number }) {
  chartInfoSlotsReady.value = true;
  // 这一批是表单自己改出来的回声：不要再写回去（会把正在敲的「12.3」取整成「12」）
  if (pushingFromForm) return;
  // 配置里这两个槽位还没被写过（比如工作配置是旧版本存的、缺这两个键）时，回填
  // 「没值」会让输入框空着、`rules` 直接判「不能为空」，整张谱面都渲染不了。
  // 所以取不到有限数就退回默认值 —— 后端拿到的参数本来就是配置值优先。
  const offset = Number.isFinite(values.offset) ? values.offset : DEFAULT_RENDER_CONFIG.offset;
  const scoreTotal = Number.isFinite(values.scoreTotal) ? values.scoreTotal : DEFAULT_RENDER_CONFIG.scoreTotal;
  offsetText.value = String(Math.round(offset * 1000));
  scoreTotalText.value = String(scoreTotal);
}

/** 表单里改了「总分 / 偏移」：写回配置（配置是唯一的存储，这两个输入框只是它的控件） */
watch([offsetText, scoreTotalText], ([offset, scoreTotal]) => {
  if (!chartInfoSlotsReady.value) return;
  // 空串 / 半截输入（"-"、"1."）不算数：等用户敲出个数再写，别把配置写成 NaN
  const offsetMs = Number(offset);
  const total = Number(scoreTotal);
  if (!Number.isFinite(offsetMs) || !Number.isFinite(total)) return;
  pushingFromForm = true;
  try {
    configView.value?.setChartInfoSlots({ offset: offsetMs / 1000, scoreTotal: total });
  } finally {
    pushingFromForm = false;
  }
});

if (!isString(chartInQuery)) {
  onMounted(async () => {
    try {
      // 先把「谱面信息」这边的常驻值放回去（Tip 与最近一次导入的谱面本身；
      // 谱面侧渲染参数已经是配置项，由下面 `restoreWorking(saved)` 一并读回）
      const savedChart = chartRowStorage.value;
      if (savedChart) {
        // 旧版本把 Tip 存在 `chartRow.tip` 里，这里兼容着读一次（读不到就算了）
        const tip = savedChart.tip ?? (savedChart as { chartRow?: { tip?: string } }).chartRow?.tip;
        if (tip) chartTip.value = tip;
        // 最近一次导入的谱面本身也放回去：谱面信息里那些文字框、标签、以及「渲染」要用的路径
        if (savedChart.chartPath) chartPath.value = savedChart.chartPath;
        if (savedChart.chartInfo) {
          chartInfo.value = savedChart.chartInfo;
          markLoadedDiffLvl();
          // 没存过 Tip 时退回谱面信息里带的那条（旧版本把 Tip 只写在 chartInfo.tip 上）
          if (!tip) chartTip.value = savedChart.chartInfo.tip ?? '';
        }
        // 谱面自带的 config.toml 也要跟着重新读：不然重启后「以谱面为准」的那几项会失效
        await loadChartConfig(savedChart.chartPath ?? '');
      }
      const saved = readWorking();
      if (!saved) return;
      // 材质包列表要先到位：`applyConfig` 是按**路径**在列表里找材质包的
      // （`config/fields.ts` 的 `resPackPath.toUi`），列表还没加载完就会退回默认材质包，
      // 工作配置里存的材质包选择就白存了。
      await configView.value?.updateRespacks();
      configView.value?.restoreWorking(saved);
    } finally {
      // 「总分 / 偏移」的输入框要显示配置里的值（没存过工作配置时就是默认值）：
      // 那两个值由 ConfigView 持有，这里主动拉一次（restoreWorking / 套用预设也会推过来）
      const slots = configView.value?.chartInfoValues();
      if (slots) onChartInfoSlots(slots);
      // 工作配置（含下拉框名字与星号）已经落到界面上，这才揭开内容区那层转圈（见 `./pageLoad`）
      await appConfigReady;
      await nextTick();
      finishPageLoad();
    }
  });
}

const tagEditor = ref(false);
async function checkInfo() {
  // 谱面还没载入（解析失败 / 页面上还没有谱面）：预览与渲染都不该往下走，直接返回，
  // 否则下面 `chartInfo.value!.tip` 会抛「Cannot read properties of null」。
  if (!chartInfo.value) return false;
  // Tip 的输入框绑的是 `chartTip`（见 ChartRowState），不是 `chartInfo.tip`：
  // 渲染 / 预览 / 存 info.yml 之前先并回谱面信息，空串写 null —— 引擎在 `info.tip` 为 None 时
  // 会从 tips.txt 里随机抽一条，不并回去的话用户写的那句就白写了。
  chartInfo.value!.tip = chartTip.value.trim().length ? chartTip.value : null;
  // 表单还没挂上（换谱面途中、或谱面信息那一块被替换掉）：不校验，放行
  if (!form.value) return true;
  const { valid, errors } = await form.value.validate();
  if (!valid) {
    // 谱面信息在整页最下面，标红的小字用户看不到：把用户带到出错的控件上再提示
    toast(jumpToFirstError(errors) ?? t('has-error'), 'error');
    return false;
  }
  // 「偏移」与「预览开始 / 结束」是配置项（`RenderConfig`，见 ../model.ts）：
  // 它们由 ConfigView 的控件负责，并在 buildParams() 里覆盖进 info（config/chartSide.ts），
  // 所以这里不能从谱面信息这边取值（那会把谱面信息里的同名值改写成界面上的值）。

  return true;
}

async function saveInfo() {
  if (!(await checkInfo())) return;
  let outputPath = await dialog.save({
    title: t('phira-chart-info'),
    filters: [
      { name: 'Phira Chart Info File', extensions: ['yml'] },
      anyFilter(),
    ],
    defaultPath: 'info.yml',
  });
  if (!outputPath) return;
  try {
    await invoke('save_info', { path: outputPath, info: chartInfo.value });
    dialog.message(t('save-success'), { title: t('save-info') })
} catch (e) {
    toastError(e);
  }
}

async function readInfo() {
  let inputPath = await dialog.open({
    title: t('phira-chart-info'),
    filters: [
      { name: 'Phira Chart Info File', extensions: ['yml'] },
      anyFilter(),
    ],
  });
  if (!inputPath) return;
  try {
    chartInfo.value = await invoke('read_info', { path: inputPath }) as ChartInfo;
    chartTip.value = chartInfo.value?.tip ?? '';
    markLoadedDiffLvl();
    // 宽高比是配置项，导入谱面不回填；这里只按谱面画幅比调一下分辨率（见 applyChartAspectRatio）
    applyChartAspectRatio();
    dialog.message(t('read-success'), { title: t('read-info') })
} catch (e) {
    toastError(e);
  }
}

const tagListText = t('info.tag-list').split(','); // wtf bro
const tagList = ['Regular', 'Troll', 'Plain', 'Visual']
const tagitems = [
    tagList[0],
    tagList[1],
    tagList[2],
    tagList[3],
]

watch(() => chartInfo.value?.tags ?? [], (newVal, oldVal) => {
  let addedPreset = newVal.find(item =>
    tagList.some(tag => tag.toLowerCase() === item.toLowerCase()) &&
    !oldVal.some(tag => tag === item) // 比较旧值
  );

  if (addedPreset) {
    const matchedTag = tagList.find(tag => tag.toLowerCase() === addedPreset?.toLowerCase());
    if (matchedTag) {
      addedPreset = matchedTag;
    }

    const customItems = newVal.filter(item =>
      !tagList.some(tag => tag.toLowerCase() === item.toLowerCase())
    );
    
    chartInfo.value!.tags = [...customItems, addedPreset];
  }
});

</script>

<template>
  <div class="render-view">
    <!-- 整页滚动交给这一层；ConfigView 自己不滚动（--config-scroll-max-height: none） -->
    <div class="render-view__scroll">
      <!-- 谱面信息固定在整页最上面(ConfigView 的 chart-head 横幅 + chart-info 表单两个插槽)
           横幅 = 曲绘背景 + 曲名/难度/定数/谱师; 未导入谱面时横幅自己显示拖放提示 -->
      <ConfigView ref="configView" :has-chart="!!chartInfo" :show-drop-hint="true" :rizline-chart="rizlineChart" style="--config-scroll-max-height: none" @state="onConfigState" @chart-info="onChartInfoSlots">
          <template #chart-head>
            <ChartHero :class="{ 'chart-hero--drop': fileHovering }" :info="chartInfo" :path="chartPath" format="Phigros | RPE | Rizline 谱面" @clear="clearChart"></ChartHero>
          </template>
          <template #chart-info>
            <!-- Rizline 谱面与普通谱面共用这一张谱面信息表单（曲名 / 曲师 / 难度… 都能改），
                 只在网格里多出「音符 / BPM / 时长」三条只读值，难度标识在多张谱面的包里换成下拉。 -->
            <v-form ref="form" validateOn="eager" v-if="chartInfo">
          <!-- 格式与配置页一致：曲名、曲师、谱师、画师一行两个，谱面文件、音乐文件、
               曲绘文件、难度、定数一行三个，简介与 Tip 各自一行一个。用配置页那套
               `.cfg-grid` + `CfgField`（名称在左、控件在右，条目之间有栏间竖线）而不是 v-row / v-col。
               曲名 / 曲师 / 谱师 / 画师用 `cfg-grid--two`（两栏、栏间只留中间那一条竖线），
               简介仍是 `full` 独占整行。
               九个条目同属**一个网格**（曲名│曲师 / 谱师│画师 / 谱面文件│音乐文件 / 曲绘文件│难度 / 定数），
               只剩 简介 那个 `full` 网格单独一块。
               分网格的理由：`design/config.css:55-60` 的 `:has()` 规则只给「里面全是 full 条目」的网格
               去掉栏间竖线，full 与普通条目混在一个网格里时竖线会横穿整行的长输入框（Tip / 文件名格式踩过）。 -->
          <!-- 谱面自带的 `config.toml` 写明了这张谱面要强制用的渲染项（噪域谱面只留噪域、
               偏移 0、总分 1）。这里不放提示：以谱面配置为准的是发给后端的参数
               （`buildParams()` 里盖在工作配置上），下面输入框照旧显示用户自己的值。 -->
          <div class="cfg-grid cfg-grid--two">
            <CfgField :label="t('info.name')" :tip="t('info.name-tip')" :default="''">              <v-textarea rows="1" auto-grow density="compact" hide-details="auto" v-model="chartInfo.name"></v-textarea>
            </CfgField>
            <CfgField :label="t('info.composer')" :tip="t('info.composer-tip')" :default="''">
              <v-textarea rows="1" auto-grow density="compact" hide-details="auto" v-model="chartInfo.composer"></v-textarea>
            </CfgField>
            <CfgField :label="t('info.charter')" :tip="t('info.charter-tip')" :default="''">
              <v-textarea rows="1" auto-grow density="compact" hide-details="auto" v-model="chartInfo.charter"></v-textarea>
            </CfgField>
            <CfgField :label="t('info.illustrator')" :tip="t('info.illustrator-tip')" :default="''">
              <v-textarea rows="1" auto-grow density="compact" hide-details="auto" v-model="chartInfo.illustrator"></v-textarea>
            </CfgField>
            <!-- 谱面文件 / 音乐文件 / 曲绘文件 + 难度标识 / 定数 / 难度文本 / 偏移 / 总分：紧接在上面那四个后面，同属**一个**网格
                 （判定线长度在「谱面-判定线」）。
                 「难度文本」是整串（`AT Lv.18`），默认由难度标识 + 定数拼出来，也能手改。
                 「偏移」「总分」是**配置项**（`RenderConfig.offset` / `scoreTotal`，随预设存），
                 但它们的值每谱面都要调，所以控件留在这里、值由 RenderView 与 ConfigView 互通
                 （见下面的 watch 与 `setChartInfoSlots`）。 -->
            <CfgField :label="t('info.chart')" :tip="t('info.chart-tip')" :default="''">
              <v-text-field type="text" density="compact" hide-details="auto" v-model="chartInfo.chart"></v-text-field>
            </CfgField>
            <CfgField :label="t('info.music')" :tip="t('info.music-tip')" :default="''">
              <v-text-field type="text" density="compact" hide-details="auto" v-model="chartInfo.music"></v-text-field>
            </CfgField>
            <CfgField :label="t('info.illustration')" :tip="t('info.illustration-tip')" :default="''">
              <v-text-field type="text" density="compact" hide-details="auto" v-model="chartInfo.illustration"></v-text-field>
            </CfgField>
            <CfgField :label="t('info.diff')" :tip="rizlineItems.length > 1 ? t('rl-multi-tip') : t('info.diff-tip')" :default="''">
              <!-- Rizline 包里有多张谱面：这一格换成下拉，选哪张就把哪张收成临时谱面再载入 -->
              <v-select
                v-if="isRizline && rizlineItems.length > 1"
                :model-value="rizlineChartIndex"
                :items="rizlineItems"
                :loading="loadingRizline"
                density="compact"
                hide-details="auto"
                variant="outlined"
                @update:model-value="(value) => loadRizlineChart(Number(value))"
              ></v-select>
              <v-text-field v-else type="text" density="compact" hide-details="auto" v-model="chartInfo.diff"></v-text-field>
            </CfgField>
            <CfgField :label="t('info.lvl')" :tip="t('info.lvl-tip')" :default="''">
              <!-- 定数可以是 0 / 空（官谱里常见 `Lv.0.0`、也可能没写）：只拦负数和乱写，不拦空 -->
              <v-text-field type="number" density="compact" hide-details="auto" :rules="[RULES.positiveOrNull]" v-model="lvlText" @blur="normalizeLvl"></v-text-field>
            </CfgField>
            <CfgField :label="t('info.difficulty')" :tip="t('info.difficulty-tip')" :default="''">
              <v-textarea rows="1" auto-grow density="compact" hide-details="auto" v-model="chartInfo.difficulty"></v-textarea>
            </CfgField>
            <!-- 偏移（毫秒）与总分：值住在渲染配置里，控件在这里。
                 偏移的「调整偏移」按钮在整页底部（`loadingTweakoffset` 也是那边的本地状态） -->
            <CfgField :label="t('info.offset')" :tip="t('info.offset-tip')" :default="DEFAULT_RENDER_CONFIG.offset">
              <v-text-field type="number" density="compact" hide-details="auto" :rules="[RULES.notEmpty]" v-model="offsetText"></v-text-field>
            </CfgField>
            <CfgField :label="t('info.score-total')" :tip="t('info.score-total-tip')" :default="DEFAULT_RENDER_CONFIG.scoreTotal">
              <v-text-field type="number" density="compact" hide-details="auto" :rules="[RULES.less4000000000, RULES.positive]" v-model="scoreTotalText"></v-text-field>
            </CfgField>
          </div>

          <!-- 简介 / Tip: 各独占一行 —— 单独一个网格：
               它们要是和上面那九项混在一个网格里，栏间那条竖线会从这一整行里穿过去。
               Tip 排在简介正下方。
               这个网格里全是 `full` 条目，`design/config.css:55-60` 的 `:has()` 规则会给它去掉栏间竖线。 -->
          <div class="cfg-grid">
            <CfgField :label="t('info.intro')" :tip="t('info.intro-tip')" class="cfg-item--intro" full :default="''">
              <v-text-field type="text" density="compact" hide-details="auto" v-model="chartInfo.intro"></v-text-field>
            </CfgField>
            <CfgField :label="t('info.tip')" :tip="t('info.tip-tip')" class="cfg-item--tip" full :default="''">
              <v-textarea rows="1" auto-grow density="compact" hide-details="auto" :placeholder="t('info.tip-placeholder')" v-model="chartTip"></v-textarea>
            </CfgField>
          </div>
          <!-- 「标签编辑器 / 读取信息 / 保存信息」三个按钮暂时隐藏; 要恢复就把下面的 v-if="false" 去掉 -->
          <div v-if="false" class="d-flex flex-row justify-end align-center my-2">
            <v-btn class="hover-scale mr-2" variant="text" @click="tagEditor = true" v-t="'info.tag-editor'"></v-btn>
            <v-btn class="hover-scale mr-2" variant="text" @click="readInfo" v-t="'read-info'"></v-btn>
            <v-btn class="hover-scale" variant="text" @click="saveInfo" v-t="'save-info'"></v-btn>
          </div>
            </v-form>
          </template>
          <!-- 「谱面侧渲染参数」的控件不在这一页：它们是**配置项**（`RenderConfig`，见 model.ts 的
               「谱面侧渲染参数」），控件与换算都在 `ConfigView.vue`，所以这里没有任何插槽
               （`#chart-extra` / `#line-extra` / `#params-switches` / `#params-fields` /
               `#params-preview` / `#params-offset` / `#params-score` 这 7 个都已移除）。
               这些值在 `buildParams()` 里通过 `chartSideOf(config)` 覆盖进发给后端的 info。 -->
      </ConfigView>
    </div>

    <!-- 内容区底部的固定操作条：这排按钮贴底、不随页面滚动 -->
    <div class="render-view__actions">
      <v-btn :loading="loadingTweakoffset" :disabled="!chartInfo" variant="text" @click="previewTweakoffset">{{ t('tweakoffset') }}</v-btn>
      <v-btn :loading="loadingCheck" :disabled="!chartInfo" variant="text" @click="checkChart">{{ t('check') }}</v-btn>
      <v-btn :disabled="!chartInfo" variant="text" @click="snapshotDialog = true">{{ t('snapshot') }}</v-btn>
      <!-- 带演出动画的谱面才有：打开 DPDebugger 调这套演出（只有开了「显示隐藏选项」才露面） -->
      <v-btn v-if="debugEnabled && debugFamily && chartInfo" :loading="loadingDebugger" variant="text" @click="openDebugger">{{ t('debug-open') }}</v-btn>
      <v-spacer />
      <!-- 「逐帧导出」与「游玩」默认关闭, 在「设置」里打开才显示 -->
      <v-btn v-if="appConfig.enablePlayButton" :loading="loadingFrames" :disabled="!chartInfo" variant="tonal" @click="exportFrames">{{ t('export-frames') }}</v-btn>
      <v-btn v-if="appConfig.enablePlayButton" :loading="loadingPlay" :disabled="!chartInfo" variant="tonal" @click="previewPlay">{{ t('play') }}</v-btn>
      <v-btn :loading="loadingPreview" :disabled="!chartInfo" variant="tonal" @click="previewChart" class="gradient-primary">{{ t('preview') }}</v-btn>
      <v-btn :loading="loadingNext" variant="tonal" :disabled="!chartInfo" @click="moveNext" class="gradient-primary">{{ t('render') }}</v-btn>
    </div>

      <v-dialog v-model="perfDialog" width="auto" min-width="400px" persistent class="log-card-bg">
        <v-card class="log-card-only-window">
          <v-card-title v-t="'perf-warn-title'"></v-card-title>
          <v-card-text>
            <div class="block whitespace-pre-wrap overflow-auto">{{ perfMessage }}</div>
          </v-card-text>
          <v-card-actions class="justify-end">
            <v-btn class="hover-scale" variant="text" @click="resolvePerf(false)" v-t="'cancel'"></v-btn>
            <v-btn color="btn" class="hover-scale" variant="text" @click="resolvePerf(true)" v-t="'continue'"></v-btn>
          </v-card-actions>
        </v-card>
      </v-dialog>

      <v-dialog v-model="checkDialog" width="auto" min-width="400px" class="log-card-bg">
        <v-card class="log-card-window">
          <v-card-title v-t="'check-title'"></v-card-title>
          <v-card-text>
            <div class="block whitespace-pre overflow-auto log-card-msg log-card-msg-ui select wrap">{{ checkSummary }}</div>
            <div v-if="checkIssues" class="block whitespace-pre-wrap overflow-auto mt-3" style="max-height: 40vh">{{ checkIssues }}</div>
          </v-card-text>
          <v-card-actions class="justify-end">
            <v-btn color="btn" class="hover-scale" variant="text" @click="checkDialog = false" v-t="'close'"></v-btn>
          </v-card-actions>
        </v-card>
      </v-dialog>

      <!-- 宽度与「谱面测试」弹窗同一套写法（`auto` + 下限 400px，由内容撑开），
           两个弹窗并排看不会一个宽一个窄。 -->
      <v-dialog v-model="snapshotDialog" width="auto" min-width="400px" class="log-card-bg">
        <v-card class="log-card-only-window phi-config-dialog">
          <div class="phi-config-dialog__head">
            <span class="phi-config-dialog__title" v-t="'snapshot-title'"></span>
          </div>
          <v-card-text class="config-root phi-config-dialog__body">
            <div class="cfg-grid">
              <CfgField field="snapshotTime" :label="t('snapshot-time')" :tip="t('snapshot-time-hint')" full>
                <v-text-field
                  v-model="snapshotTime"
                  density="compact"
                  hide-details="auto"
                  autofocus
                ></v-text-field>
              </CfgField>
            </div>
            <pre class="snapshot-time-tip">{{ t('snapshot-time-info') }}</pre>
          </v-card-text>
          <v-card-actions class="justify-end">
            <v-btn class="hover-scale" variant="text" :disabled="snapshotSaving" @click="snapshotDialog = false" v-t="'cancel'"></v-btn>
            <v-btn class="hover-scale" variant="text" :loading="snapshotSaving" @click="exportSnapshot" v-t="'save'"></v-btn>
          </v-card-actions>
        </v-card>
      </v-dialog>

      <v-dialog v-model="tagEditor" width="auto" min-width="90%" class="log-card-bg">
        <v-card class="log-card-only-window">
          <v-card-title v-t="'info.tag-editor'"> </v-card-title>
          <v-card-text>

            <v-form v-if="chartInfo">
              <v-row>
                <v-col cols="12">
                  <v-combobox
                    v-model="chartInfo.tags"
                    :items="tagitems"
                    multiple
                    chips
                    :clearable="true"
                    :label="t('info.tags')"
                    :item-props="true"
                    allow-custom
                  ></v-combobox>
                </v-col>
                
              </v-row>

            </v-form>
          </v-card-text>
          <v-card-actions class="justify-end">
            <v-btn class="hover-scale" variant="text" @click="tagEditor = false" v-t="'close'"></v-btn>
          </v-card-actions>
        </v-card>
      </v-dialog>

    <!-- 拖入谱面后的解析遮罩 -->
    <v-overlay v-model="loadingParsingChart" contained class="align-center justify-center" persistent :close-on-content-click="false">
      <v-progress-circular indeterminate> </v-progress-circular>
    </v-overlay>
    <!-- 附带资源包缺失：皮肤包与材质包要用户自己下载后放进 appendant/ -->
    <v-dialog v-model="appendantDialog" width="auto" min-width="400px" class="log-card-bg">
      <v-card class="log-card-window">
        <v-card-title v-t="'appendant-missing-title'"></v-card-title>
        <v-card-text>
          <div class="block select wrap" style="max-height: 60vh; white-space: pre-wrap">{{ appendantMissingText }}</div>
          <!-- 两段文案里都有 `\n`：必须 pre-wrap，否则整个提示挤成一行 -->
          <div class="mt-3" style="white-space: pre-wrap">
            {{ t('appendant-download-hint', { url: APPENDANT_DOWNLOAD_URL, password: APPENDANT_DOWNLOAD_PASSWORD }) }}
          </div>
        </v-card-text>
        <v-card-actions class="justify-end">
          <v-btn variant="text" v-t="'appendant-open-download'" @click="openMissingDownload"></v-btn>
          <v-btn variant="text" v-t="'appendant-open-folder'" @click="openAppendantDir()"></v-btn>
          <v-btn color="btn" class="hover-scale" variant="text" @click="appendantDialog = false" v-t="'confirm'"></v-btn>
        </v-card-actions>
      </v-card>
    </v-dialog>
  </div>
</template>

<style scoped>

/* 截图弹窗里那条写法说明：排布照「文件名格式」弹窗的变量表（等宽换行、次要色），
   内容区不是 `ConfigView`，所以样式得在这里再写一份。 */
.snapshot-time-tip {
  font-family: var(--phi-font-family);
  font-size: 0.8125rem;
  line-height: 1.75;
  color: var(--phi-label-secondary);
  white-space: pre-wrap;
  margin-top: var(--phi-space-3);
  padding: 0 var(--phi-space-3) 0 calc(var(--phi-space-1) + var(--phi-space-3));
}

.v-progress-linear,
.v-progress-linear__determinate {
  transition: none;
}

/* 主操作按钮：用主题强调色，不做悬停位移/阴影抬升 */
.gradient-primary {
  background: var(--phi-accent) !important;
  color: var(--phi-label-inverted) !important;
}

/* 无谱面时「预览 / 渲染」是 disabled：压掉强调色，看起来就是失效状态 */
.gradient-primary.v-btn--disabled {
  background: var(--phi-bg-layer-3) !important;
  color: var(--phi-label-caption) !important;
}

/* 谱面自带 `config.toml` 时谱面信息顶部的那条提示：左侧强调色竖条 + 深底，
   只解释「哪些项由谱面钉死」，不参与布局（不挡下面那些输入框）。 */
/* 整页铺满内容区（外面没有卡片、也没有 pa-8 内边距） */
.render-view {
  position: relative;
  display: flex;
  flex: 1;
  flex-direction: column;
  min-height: 0;
  overflow: hidden;
}

.render-view__scroll {
  flex: 1;
  min-height: 0;
  overflow-x: hidden;
  overflow-y: auto;
  padding: var(--phi-space-6) var(--phi-space-6) 0;
}

/* 贴底的固定操作条 */
.render-view__actions {
  display: flex;
  flex: none;
  align-items: center;
  gap: var(--phi-space-2);
  padding: var(--phi-space-2) var(--phi-space-6);
  border-top: 0.5px solid var(--phi-border-l3);
}

.v-text-field :deep(.v-field--focused) {
  border-color: var(--phi-accent) !important;
}

h2 {
  font-weight: 600;
  letter-spacing: -0.025em;
  background: linear-gradient(45deg, var(--phi-accent), var(--phi-static-brand-500));
  background-clip: text;
  -webkit-text-fill-color: transparent;
}


/* 拖着谱面进来时给横幅加虚线，与各转谱页的拖入提示一致 */
.chart-hero--drop::after {
  content: '';
  position: absolute;
  inset: 0;
  z-index: 3;
  border: 1px dashed var(--phi-accent);
  pointer-events: none;
}

:deep(.v-slider__thumb) {
  background: var(--phi-accent) !important;
}

:deep(.v-slider__track-fill) {
  background: var(--phi-accent) !important;
}

</style>
