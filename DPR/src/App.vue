<script lang="ts">
import { computed, onMounted, onUnmounted, ref, watch } from 'vue';
import { useRoute, useRouter } from 'vue-router';

import { useI18n } from 'vue-i18n';

import { VSonner } from 'vuetify-sonner';
import { invoke } from '@tauri-apps/api/core';
import { listen } from '@tauri-apps/api/event';
// 打开外部链接一律走 `./common` 的 `openExternal`（它转给 Rust 的 `open_external`）。
// 不再用 `@tauri-apps/plugin-opener` 的 `openUrl`：它在 Windows 上从 Tauri 命令线程调
// ShellExecuteExW 时缺 `SEE_MASK_NOASYNC`，启动请求被静默丢弃 ——
// 表现为点击链接无法唤醒浏览器。
import { clamp, useStorage } from '@vueuse/core';

const onLoaded = ref<() => void>();
const component = ref();

watch(component, (comp) => {
  if (comp && onLoaded.value) onLoaded.value();
});

export function useOnLoaded() {
  return onLoaded;
}

declare global {
  interface Window {
    goto: (name: string) => void;
  }
}

export default {
  data() {
    return {};
  },
};
</script>

<script setup lang="ts">
import { fetch } from '@tauri-apps/plugin-http';
import { open } from '@tauri-apps/plugin-shell';
import { useTheme } from 'vuetify';
import { getCurrentWindow, ProgressBarStatus } from '@tauri-apps/api/window';
import { getVersion } from '@tauri-apps/api/app';
import { toast, openExternal } from './common';
import { applyPhiTheme } from './design/theme';
import { sectionDisabled, sectionGateState } from './config/sectionGate';
import { rizlineChartActive } from './config/renderNav';
import TaskStrip from './components/TaskStrip.vue';
import { pickActiveTask, useTasks } from './tasks';
import { pageReady } from './pageLoad';
import { PARTS, usePart, type PartId } from './parts';
const appWindow = getCurrentWindow();
/** 标题栏上显示的版本号：取自 `src-tauri/Cargo.toml` 的 `version`（`tauri.conf.json` 里没有版本号） */
const appVersion = ref('');
const theme = useTheme();

// 批量页的谱面列表、所选预设，连同弹窗里改过的谱面信息都要作为界面记忆留下来
// （存储本身是 `BatchView.vue` 里的 `useStorage`），所以这里不能主动 removeItem ——
// 启动时删掉它们会让这些内容一关程序就没了。

let count = 0;
let timer: number | null = null;

document.addEventListener('contextmenu', (e) => {
  count++;
  if (timer) {
    window.clearTimeout(timer);
  }

  timer = window.setTimeout(() => {
    count = 0;
    timer = null;
  }, 2000);

  if (count >= 7) {
    count = 0;
    let rand = Math.floor(Math.random() * 102); // 0 - 101
    toast(`${t('luck-value')}: ${rand}`, 'info');
    rand = clamp(rand, 0, 100);
    let zoomValue = 300 - rand * 2;
    let blurValue = (100 - rand) * 0.02;
    let hueValue = 270 - rand * 2.70;
    let saturateValue = rand;
    let contrastValue = 150 - rand * 0.5;
    document.body.style.zoom = `${zoomValue}%`;
    document.body.style.filter = `blur(${blurValue}px) hue-rotate(${hueValue}deg) saturate(${saturateValue}%) contrast(${contrastValue}%`;
    
    if (rand === 0) {
      document.body.classList.add('shake-distort');
      open(t('rick-roll'));
    }
  }
}, { passive: true });

const { t } = useI18n();

const route = useRoute(),
  router = useRouter();

function routerPush(name: string) {
  router.push({ name });
}

/**
 * 窗口当前显示哪一部分（DPR / DPE / 将来的 DPS）。
 * 切换器在标题栏左边、`DPRecorder` 名字右边：换部分只换左栏导航与首页路由，窗口本身不重建
 * （渲染任务、批量列表这些状态在页面组件里，切走再切回来仍然在）。
 */
const part = usePart();
const currentPart = computed(() => PARTS.find((it) => it.id === part.value) ?? PARTS[0]!);

function switchPart(id: PartId) {
  const target = PARTS.find((it) => it.id === id);
  if (!target || target.id === part.value) return;
  part.value = target.id;
  router.push({ name: target.home });
}

/**
 * 路由可以被直接打开（刷新、外部跳转），也可能被页面自己跳走；
 * 这里按路由把切换器对回来，免得出现「左栏是 DPR 的、内容是 DPE 的」。
 * 两个部分共用的路由（设置页）只要当前部分也认就不动，否则会从 DPE 被弹回 DPR。
 */
watch(
  () => route.name,
  (name) => {
    const key = String(name ?? '');
    const current = PARTS.find((it) => it.id === part.value);
    if (current?.routes.includes(key)) return;
    const owner = PARTS.find((it) => it.routes.includes(key));
    if (owner) part.value = owner.id;
  },
  { immediate: true },
);

/**
 * 外壳导航。
 * primaryNav = 一级区域（对应路由）；renderHero / renderGroups = 渲染页左栏的两级子项。
 * 子项的 id 就是渲染页里锚点元素的 DOM id（<PhiGroup> 是 grp-xxx、<PhiSection> 是 sec-xxx），
 * 找不到锚点就退化为回到顶部，不会报错。
 */
const primaryNav = computed(() => currentPart.value.nav);

/**
 * 一级导航的选中态。左栏每一项都对应一条自己的路由，所以直接比路由名。
 */
function navActive(name: string) {
  return route.name === name;
}

/**
 * 「设置」固定在左栏最下面（和上面几个一级区域分开，中间用弹性空白撑开）。
 * 设置页两个部分共用一份，只有标题写着是谁的设置（`settings-dpr` / `settings-dpe`）——
 * 标签与设置页里那一组的标题取同一个键，免得两处各写一份、以后改漏一处。
 */
const settingsNav = computed(() => [{ name: 'settings', icon: 'mdi-cog', label: t('settings') }]);

/**
 * 设置页里「显示隐藏选项」那一条的入口开关：默认藏着，只有 **Ctrl+Shift+点击左栏的「设置」** 才切换。
 * 键与 `SettingsView.vue` 共用。两处各自持有一份 `useStorage` 引用、互相不同步，
 * 所以这里以 localStorage 里的值为准来取反（设置页是导航后才挂载的，挂载时读到的就是新值）。
 */
const debugRevealed = useStorage<boolean>('phi.debug.revealed', false);
function onSettingsClick(name: string, event: MouseEvent) {
  if (event.ctrlKey && event.shiftKey) {
    const next = localStorage.getItem('phi.debug.revealed') !== 'true';
    localStorage.setItem('phi.debug.revealed', String(next));
    debugRevealed.value = next;
  }
  routerPush(name);
}

/*
 * 渲染页左栏分两级：
 *   一级 = renderGroups 里的组，对应 ConfigView 里的 <PhiGroup>，DOM id 就是 grp-xxx；
 *   二级 = 组里的叶子，对应 <PhiSection>，DOM id 是 sec-xxx。
 * 「谱面信息」（页面最上面的曲绘横幅）不属于任何组，单独排在最前面。
 * renderOrder 是「按页面顺序拍平」的结果，滚动联动高亮按它遍历 ——
 * 顺序必须与 ConfigView 模板里各块先后一致（取「最后一个 top ≤ 判定线」的那一项）。
 */
interface RenderLeaf {
  id: string;
  label: string;
  icon: string;
}
interface RenderGroup extends RenderLeaf {
  children: RenderLeaf[];
}

const renderHero: RenderLeaf = { id: 'sec-chart-info', label: 'title.chart-info', icon: 'mdi-image-outline' };

const allRenderGroups: RenderGroup[] = [
  {
    id: 'grp-render',
    label: 'title.render-group',
    icon: 'mdi-export-variant',
    children: [
      // 「预设配置」是本组第一条（顺序 = 页面顺序）
      { id: 'sec-preset', label: 'presets', icon: 'mdi-bookmark-outline' },
      // 资源包排在预设配置下面（顺序 = 页面顺序）
      { id: 'sec-respack', label: 'respack', icon: 'mdi-package-variant' },
      // 「画面参数」与「渲染参数」整合成这一条「参数」，
      // 没有 sec-output / sec-performance 这两个 id
      { id: 'sec-params', label: 'title.params', icon: 'mdi-tune-variant' },
      { id: 'sec-audio', label: 'title.audio', icon: 'mdi-music-note' },
    ],
  },
  {
    id: 'grp-chart',
    label: 'title.chart',
    icon: 'mdi-music-circle-outline',
    children: [
      { id: 'sec-render-item', label: 'render-item', icon: 'mdi-layers-outline' },
      { id: 'sec-chart-bg', label: 'title.background', icon: 'mdi-image-outline' },
      // 「玩家」排在「界面」后面（顺序 = 页面顺序）
      { id: 'sec-player', label: 'title.player', icon: 'mdi-account' },
      { id: 'sec-chart-key', label: 'title.keys', icon: 'mdi-music-note' },
      // 判定线分区紧跟在按键之后（顺序 = 页面顺序）
      { id: 'sec-chart-line', label: 'title.judge-line', icon: 'mdi-minus' },
      // 噪域排在按键下面：顺序 = 页面顺序，必须与 ConfigView 模板一致
      { id: 'sec-block-area', label: 'title.block-area', icon: 'mdi-blur' },
      // 「谱面修改」这一页和 Editor 的谱面修改页是同一段控件（`../components/ConfigView.vue` 与
      // `./ChartModView.vue`），两边都能改，落盘的是同一份工作配置
      { id: 'sec-chart-mod', label: 'title.chart-mod', icon: 'mdi-pencil-ruler' },
      // 「判定」「谱面进水」「罗马音 / 中文」都在本组末尾的「更多」分区里，不单列
      { id: 'sec-more-chart', label: 'more', icon: 'mdi-dots-horizontal' },
      // 本组最后的「谱面·调试」不列进左栏：它默认整块关着（纯界面总开关），只在页面上留一行标题。
    ],
  },
];

/** Rizline 谱面：「谱面」组换成它自己的那一页（判定线 / 按键 / 演出由谱面包决定，
 *  Phigros 那套开关改了不生效），左栏子项跟着换。 */
const renderGroups = computed(() =>
  allRenderGroups.map((group) =>
    group.id === 'grp-chart' && rizlineChartActive.value
      ? { ...group, children: [{ id: 'sec-rizline', label: 'title.rizline', icon: 'mdi-music-circle-outline' }] }
      : group,
  ),
);

// 页面顺序：hero → 每个组 → 组里的叶子
const renderOrder = computed<RenderLeaf[]>(() => [
  renderHero,
  ...renderGroups.value.flatMap((g) => [g as RenderLeaf, ...g.children]),
]);

const railCollapsed = useStorage<boolean>('navRailCollapsed', false);
const activeSection = ref(renderHero.id);

// 左栏里每个组的展开状态（默认展开，localStorage 记忆）
const navGroupOpen = useStorage<Record<string, boolean>>('navGroupOpen', {});
function isGroupOpen(id: string) {
  return navGroupOpen.value[id] !== false;
}
function toggleGroup(id: string) {
  navGroupOpen.value = { ...navGroupOpen.value, [id]: !isGroupOpen(id) };
  scrollToSection(id);
}

/**
 * 左栏宽度可以拖动右边缘调整。
 * 拖动期间加 .phi-nav--resizing 关掉 width 过渡，否则跟手会有一拍延迟。
 */
const NAV_MIN_WIDTH = 200;
const NAV_MAX_WIDTH = 520;
const navWidth = useStorage<number>('navWidth', 280);
const navResizing = ref(false);

function startNavResize(e: PointerEvent) {
  if (railCollapsed.value) return;
  const startX = e.clientX;
  const startWidth = navWidth.value;
  navResizing.value = true;
  document.body.style.cursor = 'col-resize';

  const onMove = (ev: PointerEvent) => {
    const next = startWidth + (ev.clientX - startX);
    navWidth.value = Math.min(NAV_MAX_WIDTH, Math.max(NAV_MIN_WIDTH, Math.round(next)));
  };
  const onUp = () => {
    navResizing.value = false;
    document.body.style.cursor = '';
    window.removeEventListener('pointermove', onMove);
    window.removeEventListener('pointerup', onUp);
    window.removeEventListener('pointercancel', onUp);
  };

  window.addEventListener('pointermove', onMove);
  window.addEventListener('pointerup', onUp);
  window.addEventListener('pointercancel', onUp);
}

// 收起态由 .phi-nav--collapsed 的固定轨道宽度接管，不能再给内联 width
const navStyle = computed(() => (railCollapsed.value ? undefined : { width: `${navWidth.value}px` }));

/** 左栏里的 id 就是 ConfigView 里锚点元素的 DOM id（sec-xxx / grp-xxx），直接用 */
function anchorEl(id: string) {
  return document.getElementById(id);
}

// 点击左栏子项后短暂屏蔽滚动联动，否则平滑滚动途中高亮会被沿途的分区抢走
let spyMuteUntil = 0;

function scrollToSection(id: string) {
  activeSection.value = id;
  spyMuteUntil = Date.now() + 900;
  const el = anchorEl(id);
  if (el) {
    el.scrollIntoView({ behavior: 'smooth', block: 'start' });
    return;
  }
  document.querySelector('.render-view__scroll')?.scrollTo({ top: 0, behavior: 'smooth' });
}

/**
 * 滚动联动高亮。渲染页的滚动容器由 RenderView 提供（.render-view__scroll），
 * 所以监听 document 捕获阶段的 scroll，不依赖具体是哪个容器在滚。
 */
let spyFrame = 0;
function onAnyScroll() {
  if (Date.now() < spyMuteUntil) return;
  if (spyFrame) return;
  spyFrame = requestAnimationFrame(() => {
    spyFrame = 0;
    if (route.name !== 'render') return;
    const scroller = document.querySelector('.render-view__scroll');
    if (!scroller) return;
    const line = scroller.getBoundingClientRect().top + 28;
    let current = renderOrder.value[0]!.id;
    for (const s of renderOrder.value) {
      const el = anchorEl(s.id);
      if (el && el.getBoundingClientRect().top <= line) current = s.id;
    }
    activeSection.value = current;
  });
}

window.goto = (name: string) => {
  router.push({ name });
};

function appClose() {
  appWindow.close();
}

/** 渲染中关窗口的确认框：后端拦下 `CloseRequested` 后发 `close-render-confirm`，这里弹。 */
const closeRenderDialog = ref(false);
/** 点了「确定」之后到进程退出之间，按钮先禁掉，避免连点 */
const closeRenderExiting = ref(false);

/** 确认退出：先取消正在跑的任务（`cancel_task` 会 kill 渲染子进程），再留一点时间退出。 */
async function confirmExitDuringRender() {
  closeRenderExiting.value = true;
  const active = pickActiveTask(tasks.value);
  if (active) {
    try {
      await invoke('cancel_task', { id: active.id });
    } catch (e) {
      console.error('Error cancelling render before exit:', e);
    }
  }
  // `cancel_task` 只置标志，渲染侧 50ms 轮询里才 kill 子进程 —— 给它一点时间收掉再退
  await new Promise((resolve) => setTimeout(resolve, 300));
  try {
    await invoke('exit_program', { code: 0 });
  } catch (e) {
    // 退不出去就把按钮放开，至少还能继续渲染或再点一次
    closeRenderExiting.value = false;
    console.error('Error exiting program:', e);
  }
}

function appMinimize() {
  appWindow.minimize();
}

function appMaximize() {
  appWindow.toggleMaximize();
}

// 主题只有一套：DeepDark（深色），设置页里也没有主题选项，所以这里没有切换逻辑 ——
// Light / Dark / LightBlue、F2 轮换与「跟随系统主题」都不存在。
theme.global.name.value = 'DeepDark';
// 同步设计令牌层：tokens.css 按 body[data-phi-theme] 切换
applyPhiTheme();

// FFmpeg
const ffmpegDialog = ref(false);
const ffmpegDialogFilter = ref(false);
/** 自动下载的弹窗：真正下载 ffmpeg 的整个过程中一直开着，`persistent` 不让点外面关掉 */
const ffmpegDownloading = ref(false);
/** 下载阶段：`download` 在拉 zip，`extract` 在解出 ffmpeg.exe */
const ffmpegDlStage = ref<'download' | 'extract'>('download');
const ffmpegDlDone = ref(0);
const ffmpegDlTotal = ref(0);
/** 进度条百分比；服务器没给长度（或已经在解压）时是 `null`，界面画不确定进度 */
const ffmpegDlPercent = computed(() => {
  if (ffmpegDlStage.value === 'extract') return 100;
  if (ffmpegDlTotal.value <= 0) return null;
  return Math.min(100, Math.round((ffmpegDlDone.value / ffmpegDlTotal.value) * 100));
});

/** 点过「取消」还没收尾的那一小段时间：按钮转圈、不让人连点 */
const ffmpegCancelling = ref(false);

// ---------------------------------------------------------------- 更新提醒
/** GitHub 最新 release 比当前版本新时才有值；查询失败或已是最新都是 `null`。 */
interface UpdateInfo {
  version: string;
  url: string;
  notes: string;
}
const pendingUpdate = ref<UpdateInfo | null>(null);
/** 更新内容弹窗：查到了新版本就自动弹出，标题栏的小标签点开也能再看。 */
const updateDialog = ref(false);

/** release 说明（GitHub 上没填说明时给一句兜底）。 */
const updateNotes = computed(() => pendingUpdate.value?.notes.trim() || t('update-no-notes'));

/**
 * 启动时查一次最新版本。只提示、不下载：真正的自动更新要 updater 插件 + 签名 + CI，
 * 这里只让用户知道「有新版本，去 release 页下载」。
 */
async function checkForUpdate() {
  try {
    const info = await invoke<UpdateInfo | null>('check_update');
    if (info) {
      pendingUpdate.value = info;
      updateDialog.value = true;
    }
  } catch (error) {
    // 查询失败按「没有更新」处理：不能因为 GitHub 连不上就让启动流程报错
    console.error('Error checking update:', error);
  }
}

function openUpdatePage() {
  if (pendingUpdate.value) void openExternal(pendingUpdate.value.url);
}

/**
 * 自动下一份 FFmpeg 并放到程序目录。
 *
 * 成功返回 `true`；失败或用户取消返回 `false`，由调用方退回手动下载的窗口。
 * 进度不在这里读，走 `ffmpeg-download` 事件（见 `onMounted` 里的监听）。
 */
async function downloadFFmpeg() {
  ffmpegDownloading.value = true;
  ffmpegDlStage.value = 'download';
  ffmpegDlDone.value = 0;
  ffmpegDlTotal.value = 0;
  try {
    await invoke('download_ffmpeg');
    return true;
  } catch (error) {
    // 具体原因 Rust 侧已经写进日志，界面上只需要退回手动下载
    console.error('Error downloading ffmpeg:', error);
    return false;
  } finally {
    ffmpegDownloading.value = false;
    ffmpegCancelling.value = false;
  }
}

/**
 * 取消下载。只给 Rust 侧置个开关，下载循环读到就把 `.part` 删掉退出；
 * 弹窗要等那个 `invoke` 返回才会自己关（`downloadFFmpeg` 的 `finally`）。
 */
async function cancelFFmpegDownload() {
  ffmpegCancelling.value = true;
  try {
    await invoke('cancel_ffmpeg_download');
  } catch (error) {
    console.error('Error cancelling ffmpeg download:', error);
    ffmpegCancelling.value = false;
  }
}

/** 查一遍滤镜够不够用（`aresample`/`alimiter`/`volume` 那些），缺了就弹提示窗口 */
async function checkFFmpegFilter() {
  try {
    ffmpegDialogFilter.value = !(await invoke('check_ffmpeg_filter', { path: null }));
  } catch (error) {
    console.error('Error running check_ffmpeg_filter:', error);
  }
}

/**
 * 启动时确认 FFmpeg：本机已经有就只查滤镜；没有就弹提示窗口，等用户点「尝试下载」再下 ——
 * 一进来就闷头拉 190 MB 太越界，网络受限的用户会以为程序卡死了。
 */
async function ensureFFmpeg() {
  let found = false;
  try {
    found = (await invoke('check_ffmpeg')) as boolean;
  } catch (error) {
    console.error('Error running check_ffmpeg:', error);
  }
  if (!found) {
    ffmpegDialog.value = true;
    return;
  }
  await checkFFmpegFilter();
}

/** 手动窗口里的「尝试下载」：自动下好就直接关窗往下走 */
async function retryDownloadFFmpeg() {
  if (!(await downloadFFmpeg())) {
    return;
  }
  ffmpegDialog.value = false;
  await checkFFmpegFilter();
}

async function openAppFolder() {
  await invoke('open_app_folder');
}

onMounted(async () => {
  // 监听要先挂上再开始下载，否则前几个进度事件会漏掉
  await listen<{ stage: 'download' | 'extract' | 'done'; downloaded: number; total: number | null }>(
    'ffmpeg-download',
    (event) => {
      const { stage, downloaded, total } = event.payload;
      if (stage === 'extract') {
        ffmpegDlStage.value = 'extract';
        return;
      }
      if (stage === 'download') {
        ffmpegDlStage.value = 'download';
        ffmpegDlDone.value = downloaded;
        ffmpegDlTotal.value = total ?? 0;
      }
    }
  );
  // 渲染中关主窗口：后端拦下 CloseRequested 后发这个事件，弹应用内确认框（与任务页的取消询问同款）。
  // 确认后先取消当前任务 —— `cancel_task` 会 kill 渲染子进程；不取消的话父进程一退，
  // 子进程会留在后台继续渲染，而它的进度再也没人接手。
  await listen('close-render-confirm', () => {
    closeRenderDialog.value = true;
  });
  ensureFFmpeg();
  // 更新检查放在后台跑，不 await：GitHub 慢或连不上时不能拖住界面
  void checkForUpdate();
  try {
    appVersion.value = await getVersion();
  } catch (error) {
    // 拿不到就当没有版本号，标题栏少一段字，不影响别的功能
    console.error('Error reading app version:', error);
  }

  document.addEventListener('scroll', onAnyScroll, true);
});

/** 渲染弹窗（`components/TaskStrip.vue`）与窗口任务栏进度都盯着这一份全局任务列表 */
const tasks = useTasks();

// 任务栏进度：与底部那条渲染弹窗盯的是**同一条任务**（`pickActiveTask`），两边不会各说各话 ——
// 以前这里自己写了一份筛选条件，队列里挂着好几条时未必和弹窗显示的是同一条。
// 有百分比的画进度条，暂停画黄色暂停态，加载 / 混音还不知道进度就画滚动条，没在跑就收掉。
watch(tasks, async () => {
  const status = pickActiveTask(tasks.value)?.status;
  try {
    if (!status) {
      await appWindow.setProgressBar({ status: ProgressBarStatus.None });
    } else if (status.type === 'rendering' || status.type === 'mixing_sfx') {
      await appWindow.setProgressBar({
        progress: Math.round(status.progress * 100),
        status: ProgressBarStatus.Normal,
      });
    } else if (status.type === 'paused') {
      await appWindow.setProgressBar({
        progress: Math.round(status.progress * 100),
        status: ProgressBarStatus.Paused,
      });
    } else {
      await appWindow.setProgressBar({ status: ProgressBarStatus.Indeterminate });
    }
  } catch (e) {
    console.error('Error updating taskbar progress:', e);
  }
});

onUnmounted(() => {
  document.removeEventListener('scroll', onAnyScroll, true);
  if (spyFrame) cancelAnimationFrame(spyFrame);
});
</script>

<template>
  <v-app id="dpr">
    <v-sonner position="top-right" :offset="52" />

    <!-- 标题栏：整条可拖拽。左边是 Render / Editor 切换器（挨着 DPRecorder 名字），右边是窗口按钮 -->
    <header class="phi-titlebar" data-tauri-drag-region>
      <div class="phi-titlebar__brand" data-tauri-drag-region>
        <img src="./assets/favicon.png" alt="icon" class="phi-titlebar__logo" />
        <span class="phi-titlebar__name">DPRecorder</span>
        <span v-if="appVersion" class="phi-titlebar__version">v{{ appVersion }}</span>
        <button
          v-if="pendingUpdate"
          class="phi-titlebar__update"
          type="button"
          :title="t('update-available-title')"
          @click="openUpdatePage"
        >
          {{ t('update-available', { version: pendingUpdate.version }) }}
        </button>
      </div>
      <div class="phi-parts" role="tablist">
        <button
          v-for="item in PARTS"
          :key="item.id"
          class="phi-parts__item"
          :class="{ 'phi-parts__item--active': item.id === part }"
          type="button"
          role="tab"
          :aria-selected="item.id === part"
          @click="switchPart(item.id)"
        >
          {{ item.label }}
        </button>
      </div>
      <div class="phi-titlebar__spacer" data-tauri-drag-region></div>
      <div class="phi-titlebar__controls">
        <button class="phi-winbtn" type="button" :title="t('minimize')" @click="appMinimize">
          <i class="mdi mdi-window-minimize"></i>
        </button>
        <button class="phi-winbtn" type="button" :title="t('maximize')" @click="appMaximize">
          <i class="mdi mdi-window-maximize"></i>
        </button>
        <button class="phi-winbtn phi-winbtn--close" type="button" :title="t('close')" @click="appClose()">
          <i class="mdi mdi-window-close"></i>
        </button>
      </div>
    </header>

    <div class="phi-frame">
      <!-- 侧栏：折叠按钮在最左上角（图标贴左边），下面是一级导航 + 渲染页的分区导航，
           「设置」用弹性空白顶到最下面 -->
      <aside class="phi-nav" :class="{ 'phi-nav--collapsed': railCollapsed, 'phi-nav--resizing': navResizing }" :style="navStyle">
        <div class="phi-nav__brand">
          <button class="phi-nav__collapse" type="button" :title="t('render')" @click="railCollapsed = !railCollapsed">
            <i class="mdi" :class="railCollapsed ? 'mdi-chevron-right' : 'mdi-chevron-left'"></i>
          </button>
        </div>
        <nav class="phi-nav__section">
          <button
            v-for="item in primaryNav"
            :key="item.name"
            class="phi-nav__item"
            :class="{ 'phi-nav__item--active': navActive(item.name) }"
            type="button"
            :title="t(item.name)"
            @click="routerPush(item.name)"
          >
            <i class="mdi" :class="item.icon"></i>
            <span class="phi-nav__label">{{ t(item.name) }}</span>
          </button>
        </nav>
        <template v-if="route.name === 'render' && !railCollapsed">
          <nav class="phi-nav__section phi-nav__section--sub">
            <!-- 谱面信息（顶部曲绘横幅）不属于任何组，单独一项 -->
            <button
              class="phi-nav__item phi-nav__item--sub"
              :class="{ 'phi-nav__item--active': activeSection === renderHero.id }"
              type="button"
              @click="scrollToSection(renderHero.id)"
            >
              <i class="mdi" :class="renderHero.icon"></i>
              <span class="phi-nav__label">{{ t(renderHero.label) }}</span>
            </button>
            <!-- 二级：一级是组标题（点击展开/收起并跳转），下面是缩进的叶子 -->
            <template v-for="group in renderGroups" :key="group.id">
              <button
                class="phi-nav__item phi-nav__item--sub phi-nav__item--group"
                :class="{
                  'phi-nav__item--active': activeSection === group.id,
                  // 整组失效（渲染页未导入谱面）时和分区总开关没勾一样变灰
                  'phi-nav__item--gated-off': sectionDisabled(group.id),
                }"
                type="button"
                @click="toggleGroup(group.id)"
              >
                <i class="mdi" :class="group.icon"></i>
                <span class="phi-nav__label">{{ t(group.label) }}</span>
                <i
                  v-if="group.children.length"
                  class="mdi phi-nav__caret"
                  :class="isGroupOpen(group.id) ? 'mdi-chevron-up' : 'mdi-chevron-down'"
                ></i>
              </button>
              <button
                v-for="leaf in group.children"
                v-show="isGroupOpen(group.id)"
                :key="leaf.id"
                class="phi-nav__item phi-nav__item--leaf"
                :class="{
                  'phi-nav__item--active': activeSection === leaf.id,
                  // 二级分区总开关没勾时整项变灰（状态由 PhiSection 登记，见 config/sectionGate.ts）
                  'phi-nav__item--gated-off': sectionGateState(leaf.id) === 'off' || sectionDisabled(leaf.id),
                }"
                type="button"
                @click="scrollToSection(leaf.id)"
              >
                <i class="mdi" :class="leaf.icon"></i>
                <span class="phi-nav__label">{{ t(leaf.label) }}</span>
              </button>
            </template>
          </nav>
        </template>
        <div class="phi-nav__spacer"></div>
        <!-- 「设置」只有一页（页内分通用 / DPR / DPE 三组），左栏一项 -->
        <nav class="phi-nav__section phi-nav__section--bottom">
          <button
            v-for="item in settingsNav"
            :key="item.name"
            class="phi-nav__item"
            :class="{ 'phi-nav__item--active': route.name === item.name }"
            type="button"
            :title="item.label"
            @click="onSettingsClick(item.name, $event)"
          >
            <i class="mdi" :class="item.icon"></i>
            <span class="phi-nav__label">{{ item.label }}</span>
          </button>
        </nav>
      </aside>

      <!-- 左栏右边缘的拖拽把手：8px 宽、左右各 -4px 抵消，压在分界线上 -->
      <div
        v-if="!railCollapsed"
        class="phi-nav__handle"
        :style="{ left: `${navWidth - 4}px` }"
        @pointerdown.prevent="startNavResize"
      ></div>

      <!-- 内容区：单栏，左上角圆角与侧栏之间以 0.5px 描边分隔 -->
      <main class="phi-center">
        <router-view v-slot="{ Component }">
          <Suspense timeout="0">
            <template #default>
              <component :is="Component" ref="component" />
            </template>
            <template #fallback>
              <div class="phi-fallback">
                <v-progress-circular class="waitIn" indeterminate size="large" />
              </div>
            </template>
          </Suspense>
        </router-view>

        <!-- 页面初始化遮罩：由 `./pageLoad` 的 `pageReady` 控制，挡住「默认值 → 实际值」的那一跳。
             盖在内容区上、但不盖住下面的渲染弹窗（它比这一层高）。 -->
        <Transition name="phi-veil">
          <div v-if="!pageReady" class="phi-page-loading">
            <v-progress-circular indeterminate size="large" />
          </div>
        </Transition>
      </main>
        <!-- 悬浮条只给 DPR：渲染进度条（当前正在渲染的谱面，见 components/TaskStrip.vue）。
             DPE 那边原来还有一条「已选几首 + 曲绘」的悬浮条，谱面列表折进「谱面修改」页之后就去掉了。 -->
        <TaskStrip v-if="part === 'dpr'" />
    </div>
    <!-- 自动下载 FFmpeg：没装过的机器第一次启动就会看到这一层，下完自己关掉。
         `persistent` 是故意的 —— 点旁边不算数，要退出就点「取消」，让下载循环把半截文件收掉。 -->
    <v-dialog v-model="ffmpegDownloading" width="auto" min-width="400px" persistent class="log-card-bg">
      <v-card class="log-card-window">
        <v-card-title v-t="t('ffmpeg-downloading')"> </v-card-title>
        <v-card-text>
          <div class="block whitespace-pre overflow-auto log-card-msg log-card-msg-ui select wrap" style="max-height: 60vh; white-space: pre-wrap">
            {{ ffmpegDlStage === 'extract' ? t('ffmpeg-download-extract') : t('ffmpeg-downloading-detail') }}
          </div>
          <div class="mt-4">
            <v-progress-linear
              :model-value="ffmpegDlPercent ?? 0"
              :indeterminate="ffmpegDlPercent === null"
              height="6"
              color="btn"
            />
          </div>
          <div v-if="ffmpegDlStage === 'download' && ffmpegDlTotal > 0" class="mt-2 text-caption">
            {{ (ffmpegDlDone / 1048576).toFixed(1) }} / {{ (ffmpegDlTotal / 1048576).toFixed(1) }} MB
          </div>
        </v-card-text>
        <v-card-actions class="justify-end">
          <v-btn variant="text" :loading="ffmpegCancelling" :disabled="ffmpegCancelling" @click="cancelFFmpegDownload" v-t="t('cancel')"></v-btn>
        </v-card-actions>
      </v-card>
    </v-dialog>
    <v-dialog v-model="ffmpegDialog" width="auto" min-width="400px" class="log-card-bg">
      <v-card class="log-card-window">
        <v-card-title v-t="t('ffmpeg-not-found')"> </v-card-title>
        <v-card-text>
          <div class="block whitespace-pre overflow-auto log-card-msg log-card-msg-ui select wrap" style="max-height: 60vh; white-space: pre-wrap">{{ t('ffmpeg-not-found-detail') }}</div>
        </v-card-text>
        <v-card-actions class="justify-end">
          <v-btn variant="text" @click="retryDownloadFFmpeg" :loading="ffmpegDownloading" v-t="t('try-download')"></v-btn>
          <v-btn variant="text" @click="openExternal('https://github.com/BtbN/FFmpeg-Builds/releases')" v-t="t('open-download')"></v-btn>
          <v-btn variant="text" @click="openAppFolder" v-t="t('open-app-folder')"></v-btn>
          <v-btn color="btn" class="hover-scale" variant="text" @click="ffmpegDialog = false" v-t="t('confirm')"></v-btn>
        </v-card-actions>
      </v-card>
    </v-dialog>
    <v-dialog v-model="ffmpegDialogFilter" width="auto" min-width="400px" class="log-card-bg">
      <v-card class="log-card-only-window">
        <v-card-title v-t="t('ffmpeg-check')"> </v-card-title>
        <v-card-text>
          <div class="block whitespace-pre overflow-auto select wrap" style="max-height: 60vh; white-space: pre-wrap">{{ t('ffmpeg-check-detail') }}</div>
        </v-card-text>
        <v-card-actions class="justify-end">
          <v-btn color="btn" class="hover-scale" variant="text" @click="ffmpegDialogFilter = false" v-t="t('confirm')"></v-btn>
        </v-card-actions>
      </v-card>
    </v-dialog>
    <!-- 更新提醒：格式与「未找到 FFmpeg」那个弹窗一致 —— 标题、正文、右下角两个按钮。
         查到新版本时自动弹出；点了「稍后」之后，标题栏上的小标签还能再打开它。 -->
    <v-dialog v-model="updateDialog" width="auto" min-width="400px" class="log-card-bg">
      <v-card class="log-card-window">
        <v-card-title>{{ t('update-found-title', { version: pendingUpdate?.version ?? '' }) }}</v-card-title>
        <v-card-text>
          <div class="block whitespace-pre overflow-auto log-card-msg log-card-msg-ui select wrap" style="max-height: 50vh; white-space: pre-wrap">{{ updateNotes }}</div>
        </v-card-text>
        <v-card-actions class="justify-end">
          <v-btn variant="text" @click="updateDialog = false" v-t="t('update-later')"></v-btn>
          <v-btn color="btn" class="hover-scale" variant="text" @click="openUpdatePage" v-t="t('update-download')"></v-btn>
        </v-card-actions>
      </v-card>
    </v-dialog>
    <!-- 渲染中关窗口：后端拦下关闭请求后发 `close-render-confirm`，弹窗格式与任务页的取消询问一致 -->
    <v-dialog v-model="closeRenderDialog" width="auto" min-width="400px" class="log-card-bg">
      <v-card class="log-card-only-window">
        <v-card-title v-t="t('close-render-title')"> </v-card-title>
        <v-card-text>
          <div class="block whitespace-pre overflow-auto">{{ t('close-render-body') }}</div>
        </v-card-text>
        <v-card-actions class="justify-end">
          <v-btn class="hover-scale" variant="text" :disabled="closeRenderExiting" @click="closeRenderDialog = false" v-t="t('cancel')"></v-btn>
          <v-btn class="hover-scale" variant="text" :loading="closeRenderExiting" @click="confirmExitDuringRender" v-t="t('confirm')"></v-btn>
        </v-card-actions>
      </v-card>
    </v-dialog>
  </v-app>
</template>

<style>
/* ============================================================
   外壳：标题栏 + 侧栏 + 内容区
   取值来自 src/design/tokens.css（--phi-*），视觉规格参照 DSH Desktop：
   全直角分区、0.5px 描边分层、状态只变颜色不做位移、无毛玻璃。
   ============================================================ */

*[data-tauri-drag-region] {
  app-region: drag;
  -webkit-app-region: drag;
}

/* 拖拽区里的按钮要单独标成 no-drag：整条标题栏是拖拽区，落在里面的
   Render / Editor 切换与最小化 / 最大化 / 关闭不标就点不动（点上去等于抓标题栏拖窗口）。 */
.phi-parts,
.phi-titlebar__controls {
  app-region: no-drag;
  -webkit-app-region: no-drag;
}

html {
  scroll-behavior: smooth;
}

/* 全局不可选中（.select / .log-card-msg 会在需要的文字上放开） */
* {
  -webkit-user-select: none;
  -moz-user-select: none;
  -ms-user-select: none;
  user-select: none;
}

#dpr {
  background-color: var(--phi-bg-page);
  color: var(--phi-label-primary);
}

/* ---------- 标题栏 ---------- */
.phi-titlebar {
  position: fixed;
  inset: 0 0 auto 0;
  z-index: 120;
  display: flex;
  align-items: center;
  height: var(--phi-titlebar-height);
  padding: 0 var(--phi-space-2) 0 var(--phi-space-4);
  background: var(--phi-nav-fill);
  user-select: none;
}

.phi-titlebar__brand {
  display: flex;
  flex: none;
  gap: var(--phi-space-2);
  align-items: center;
  pointer-events: none;
}

.phi-titlebar__logo {
  width: 18px;
  height: 18px;
}

.phi-titlebar__name {
  font-size: var(--phi-font-size-secondary);
  font-weight: 600;
  color: var(--phi-label-primary);
  letter-spacing: 0.02em;
}

/* 版本号挨着名字，比名字小一号、颜色更淡，不抢名字的注意力 */
.phi-titlebar__version {
  font-size: 0.72rem;
  font-weight: 400;
  color: var(--phi-label-caption);
  letter-spacing: 0.02em;
}

/* 有新版本时标题栏上的小标签：点开看更新内容。
   颜色用绿色（--phi-success）与渲染状态区分，字体与界面一致；不做位移 */
.phi-titlebar__update {
  margin-left: var(--phi-space-2);
  padding: 1px 8px;
  border: 1px solid var(--phi-success);
  border-radius: var(--phi-radius-pill);
  background: transparent;
  color: var(--phi-success);
  font-family: var(--phi-font-family);
  /* 与标题栏左边的版本号同一号字 */
  font-size: 0.72rem;
  line-height: 18px;
  cursor: pointer;
  app-region: no-drag;
  -webkit-app-region: no-drag;
}

.phi-titlebar__update:hover {
  background: color-mix(in srgb, var(--phi-success) 14%, transparent);
}

.phi-titlebar__spacer {
  flex: 1;
  min-width: var(--phi-space-2);
  height: 100%;
}

.phi-titlebar__controls {
  display: flex;
  flex: none;
  gap: var(--phi-space-1);
  align-items: center;
}

.phi-winbtn {
  display: inline-flex;
  align-items: center;
  justify-content: center;
  width: var(--phi-nav-icon-button);
  height: var(--phi-nav-icon-button);
  font-size: 16px;
  color: var(--phi-label-secondary);
  cursor: pointer;
  background: transparent;
  border: none;
  border-radius: 0;
  transition:
    background-color var(--phi-duration) var(--phi-ease),
    color var(--phi-duration) var(--phi-ease);
}

.phi-winbtn:hover {
  color: var(--phi-label-primary);
  background: var(--phi-interactive-hover);
}

.phi-winbtn--close:hover {
  color: #fff;
  background: var(--phi-danger);
}

/* ---------- 部分切换器：Render / Editor ----------
   挨着左边的 `DPRecorder` 名字；靠 1px 容器底色做出分隔线。直角、无圆角，与外壳的取法一致。
   两格等宽：用 grid 的 `1fr` 均分，不让标签字数与字宽把格子拉得不一样宽。 */
.phi-parts {
  display: inline-grid;
  grid-auto-flow: column;
  grid-auto-columns: 1fr;
  flex: none;
  gap: 1px;
  margin-left: var(--phi-space-3);
  overflow: hidden;
  background: var(--phi-border-l2);
  border-radius: 0;
}

.phi-parts__item {
  height: 24px;
  padding: 0 var(--phi-space-3);
  font-size: var(--phi-font-size-caption);
  color: var(--phi-label-tertiary);
  letter-spacing: 0.06em;
  cursor: pointer;
  background: var(--phi-bg-base);
  border: none;
  border-radius: 0;
  transition:
    background-color var(--phi-duration) var(--phi-ease),
    color var(--phi-duration) var(--phi-ease);
}

.phi-parts__item:hover {
  color: var(--phi-label-primary);
  background: var(--phi-nav-item-hover);
}

.phi-parts__item--active,
.phi-parts__item--active:hover {
  color: var(--phi-accent);
  background: var(--phi-nav-item-active);
}

/* ---------- 框架：侧栏 + 内容区 ---------- */
.phi-frame {
  position: relative;
  display: flex;
  height: 100vh;
  padding-top: var(--phi-titlebar-height);
  overflow: hidden;
}

/* 拖拽把手：压在侧栏与内容区的分界线上（宽 8px，定位时左移 4px 居中） */
.phi-nav__handle {
  position: absolute;
  top: var(--phi-titlebar-height);
  bottom: 0;
  z-index: 30;
  width: 8px;
  cursor: col-resize;
  background: transparent;
  transition: background-color var(--phi-duration) var(--phi-ease);
}

.phi-nav__handle:hover,
.phi-nav__handle:active {
  background: var(--phi-accent);
  opacity: 0.4;
}

.phi-nav {
  display: flex;
  flex: none;
  flex-direction: column;
  gap: var(--phi-space-1);
  width: var(--phi-nav-width);
  padding: var(--phi-space-2) var(--phi-nav-inline-padding) var(--phi-space-3);
  overflow-x: hidden;
  overflow-y: auto;
  background: var(--phi-nav-fill);
  transition: width var(--phi-duration) var(--phi-ease);
}

.phi-nav--collapsed {
  width: var(--phi-nav-width-rail);
  padding-right: 0;
  padding-left: 0;
  align-items: center;
}

/* 拖动期间关掉宽度过渡，避免跟手延迟 */
.phi-nav--resizing {
  transition: none;
}

/* 折叠按钮贴在最左上角。padding-left 取 4px 是为了让 28px 按钮里的 16px 图标
   正好落在下面导航条目图标的同一条竖线上（12 + 2 + 8 = 12 + 4 + 6 = 22px）。 */
.phi-nav__brand {
  display: flex;
  flex: none;
  align-items: center;
  justify-content: flex-start;
  height: var(--phi-nav-logo-height);
  padding-left: var(--phi-space-1);
  margin-bottom: var(--phi-space-2);
}

.phi-nav--collapsed .phi-nav__brand {
  justify-content: center;
  padding-left: 0;
}

.phi-nav__collapse {
  display: inline-flex;
  align-items: center;
  justify-content: center;
  width: var(--phi-nav-icon-button);
  height: var(--phi-nav-icon-button);
  font-size: 16px;
  color: var(--phi-label-secondary);
  cursor: pointer;
  background: transparent;
  border: none;
  border-radius: var(--phi-radius-sm);
  transition:
    background-color var(--phi-duration) var(--phi-ease),
    color var(--phi-duration) var(--phi-ease);
}

.phi-nav__collapse:hover {
  color: var(--phi-label-primary);
  background: var(--phi-interactive-hover);
}

.phi-nav__section {
  display: flex;
  flex: none;
  flex-direction: column;
  gap: var(--phi-space-1);
  margin-bottom: var(--phi-space-3);
}

/* 渲染页的分区列表：与上面的一级导航之间用一条细分隔线分开，
   不用分组标题（DSH 侧栏本身就是扁平列表） */
.phi-nav__section--sub {
  padding-top: var(--phi-space-3);
  margin-top: var(--phi-space-1);
  border-top: 0.5px solid var(--phi-border-l3);
}

/* 把「设置」顶到左栏最下面 */
.phi-nav__spacer {
  flex: 1 1 auto;
  min-height: var(--phi-space-3);
}

.phi-nav__section--bottom {
  padding-top: var(--phi-space-2);
  margin-bottom: 0;
  border-top: 0.5px solid var(--phi-border-l3);
}

.phi-nav__item {
  display: flex;
  flex: none;
  gap: var(--phi-space-2);
  align-items: center;
  width: 100%;
  min-height: var(--phi-nav-item-height);
  padding: 0 var(--phi-space-2);
  margin: 0 var(--phi-nav-item-margin);
  overflow: hidden;
  font: inherit;
  font-size: var(--phi-font-size);
  line-height: 22px;
  color: var(--phi-label-primary);
  text-align: left;
  cursor: pointer;
  background: transparent;
  border: none;
  border-radius: var(--phi-radius-md);
  transition: background-color var(--phi-duration) var(--phi-ease);
}

.phi-nav__item .mdi {
  flex: none;
  font-size: 18px;
  color: var(--phi-label-secondary);
}

.phi-nav__item:hover {
  background: var(--phi-nav-item-hover);
}

.phi-nav__item--active {
  background: var(--phi-nav-item-active);
}

.phi-nav__item--active .mdi {
  color: var(--phi-accent);
}

.phi-nav__item--sub {
  min-height: 32px;
  font-size: var(--phi-font-size-secondary);
}

/* 二级里的「组标题」：比下面的叶子重一点，点它展开/收起 */
.phi-nav__item--sub.phi-nav__item--group {
  font-weight: 600;
  color: var(--phi-label-primary);
}

/* 组标题右端的展开箭头 */
.phi-nav__caret {
  flex: none;
  margin-left: auto;
  font-size: 16px;
  color: var(--phi-label-tertiary);
}

/* 组里的叶子条目：再缩进一级，字号与图标都小一档 */
.phi-nav__item--leaf {
  min-height: 30px;
  padding-left: calc(var(--phi-space-2) + var(--phi-space-5));
  font-size: var(--phi-font-size-secondary);
  color: var(--phi-label-secondary);
}

.phi-nav__item--leaf .mdi {
  font-size: 16px;
}

.phi-nav__item--leaf.phi-nav__item--active {
  color: var(--phi-label-primary);
}

/* 二级项的总开关没勾时整项（图标 + 文字）变灰。
   二级项在左侧目录里也区分启用与未启用：没勾总开关的整项变灰。
   状态由 PhiSection 登记到 src/config/sectionGate.ts，这里只读；点击照常滚动跳转。
   放在 --active 规则之后，好让「正高亮但没启用」的项也是灰的。 */
.phi-nav__item--leaf.phi-nav__item--gated-off,
.phi-nav__item--leaf.phi-nav__item--gated-off .mdi,
.phi-nav__item--group.phi-nav__item--gated-off,
.phi-nav__item--group.phi-nav__item--gated-off .mdi {
  color: var(--phi-label-tertiary);
}

.phi-nav__label {
  overflow: hidden;
  text-overflow: ellipsis;
  white-space: nowrap;
}

.phi-nav--collapsed .phi-nav__label {
  display: none;
}

.phi-nav--collapsed .phi-nav__item {
  justify-content: center;
  width: var(--phi-nav-item-height);
  padding: 0;
}

/* ---------- 内容区 ---------- */
.phi-center {
  position: relative;
  display: flex;
  flex: 1;
  flex-direction: column;
  min-width: 0;
  overflow: hidden;
  background: var(--phi-bg-base);
  border-left: 0.5px solid var(--phi-border-l3);
  border-radius: var(--phi-content-radius) 0 0 0;
}

/* 内容区底部不给渲染弹窗让位（避免全局给它强制空出一段空间）：
   `components/TaskStrip.vue` 直接 absolute 浮在内容之上，有任务时也不再撑出 padding-bottom，
   所以页面内容不会因为有无任务而上下跳。`.phi-center` 保留 `position: relative` 当它的定位父级。 */

.phi-fallback {
  display: flex;
  align-items: center;
  justify-content: center;
  padding: var(--phi-space-8);
}

/* 页面初始化遮罩：不透明地铺满内容区（底色与内容区一致，看不出是一层遮罩），
   把「先画默认值、随后跳成实际值」的过程挡在后面。 */
.phi-page-loading {
  position: absolute;
  inset: 0;
  z-index: 5;
  display: flex;
  align-items: center;
  justify-content: center;
  background: var(--phi-bg-base);
}

.phi-veil-enter-active,
.phi-veil-leave-active {
  transition: opacity 0.15s ease;
}

.phi-veil-enter-from,
.phi-veil-leave-to {
  opacity: 0;
}

/* 左栏子项跳转时给分区标题留一点上边距，别顶到容器边缘 */
[id^='sec-'] {
  scroll-margin-top: var(--phi-space-2);
}

/* ---------- 全局细节 ---------- */
/* Vuetify 输入框的 details 行不占额外布局空间 */
.v-input__details {
  min-height: 16px;
  padding-top: 2px;
  margin-bottom: -6px;
}

/* 通用容器：卡片外观，取值走令牌 */
.container {
  margin: var(--phi-space-8);
  background: var(--phi-bg-layer-1);
  border: 1px solid var(--phi-border-l2);
  border-radius: var(--phi-radius-lg);
  box-shadow: var(--phi-elevation-panel);
}

.select {
  user-select: text;
}

.icon {
  font-size: 250%;
}

.v-list {
  background-color: transparent !important; /* tag editor 里需要保留输入框底色 */
}

/* 下拉弹层（v-combobox / v-select / v-autocomplete 的菜单）：
   上面的 `.v-list` 把它刷成了全透明，弹层于是变成"裸文字盖在页面上"、后面的分区标题
   直接透出来。这里给菜单面板补一层半透明底 + 描边 —— 用 color-mix 而不是 backdrop-filter
   （全项目去毛玻璃）。只作用于 `.v-menu` 里的 list，不影响 tag editor。 */
.v-menu > .v-overlay__content > .v-list,
.v-menu > .v-overlay__content > .v-sheet {
  background: color-mix(in srgb, var(--phi-bg-layer-2) 88%, transparent) !important;
  border: 0.5px solid var(--phi-border-l3);
  border-radius: 0;
}

/* 下拉栏去掉圆角：Vuetify 在 `.v-menu > .v-overlay__content` 上写了
   `border-radius: 4px`（vuetify.css:23511-23513），里面的 `.v-list` 又用
   `border-radius: inherit`（vuetify.css:23514-23521）继承过去 —— 两处都清零，
   面板与全项目其余部分一样是直角。 */
.v-menu > .v-overlay__content {
  border-radius: 0;
}

/* 弹窗遮罩与 `.log-card-*` 那套弹窗基底在 `design/dialog.css`：主界面与编辑窗口都要用，
   跟着组件样式走会有一边拿不到。 */

/* 日志/详情卡片里的等宽文本块 */
.log-card-msg {
  padding: var(--phi-space-4);
  font-family: var(--phi-font-family-code) !important;
  background: var(--phi-code-block) !important;
  border: 1px solid var(--phi-border-l2);
  border-radius: var(--phi-radius-md) !important;
  user-select: text;
  white-space: pre;
}

/* 同样一块底色，但正文用界面字体：这条是给人读的说明文字，不是日志。
   等宽那套（`--phi-font-family-code`）没有中文字形，中文会掉到 monospace 的宋体上。 */
.log-card-msg.log-card-msg-ui {
  font-family: var(--phi-font-family) !important;
  line-height: 1.6;
}

.v-btn {
  color: var(--phi-label-primary);
  transition: background-color var(--phi-duration) var(--phi-ease);
}

@keyframes Up {
  to {
    visibility: visible;
  }
}

/* 拖放文件的提示浮层（RenderView / BatchView 共用这个类名） */
.drop-zone-overlay {
  background: color-mix(in srgb, var(--phi-bg-base) 80%, transparent) !important;
  outline: 2px dashed var(--phi-accent);
  outline-offset: calc(-1 * var(--phi-space-6));
}

html {
  scrollbar-width: none;
  -ms-overflow-style: none;
}

html::-webkit-scrollbar {
  display: none;
}

@keyframes shake-distort {
  0% { transform: translate(-10px, 4px) skew(5deg, 3deg); }
  10% { transform: translate(12px, -6px) skew(-6deg, -4deg); }
  20% { transform: translate(-8px, 5px) skew(4deg, 2deg); }
  30% { transform: translate(10px, -3px) skew(-5deg, -3deg); }
  40% { transform: translate(-12px, 6px) skew(6deg, 4deg); }
  50% { transform: translate(8px, -5px) skew(-4deg, -2deg); }
  60% { transform: translate(-10px, 3px) skew(5deg, 3deg); }
  70% { transform: translate(12px, -6px) skew(-6deg, -4deg); }
  80% { transform: translate(-8px, 4px) skew(4deg, 2deg); }
  90% { transform: translate(10px, -5px) skew(-5deg, -3deg); }
  100% { transform: translate(-10px, 4px) skew(5deg, 3deg); }
}

.shake-distort {
  animation: shake-distort 1s ease-in-out infinite;
}

/* ---------- 提示弹窗（`<v-sonner>`） ----------
   从顶上弹：`offset` 让开标题栏（40px 的 `--phi-titlebar-height`）再落下来。
   宽度上限是窗口宽度的 95%（短消息按内容收窄，见 `common.ts` 里那段 `cardProps.style`）。
   sonner 的样式是运行时注入的、选择器都是 `:where(...)`（特异性 0），这里多带一层 `#dpr` 就压得住；
   只有 `--width` 是写在元素行内样式上的，得靠 `!important` 才盖得掉。 */
#dpr [data-sonner-toaster][data-y-position='top'] {
  width: 95vw;
  --width: 95vw !important;
}

/* 提示贴住定位框的右侧：宽了往左长，窄的时候也不会跑到屏幕左边去
   （sonner 的提示是绝对定位、没有 left/right，默认按定位框的左边缘摆） */
#dpr [data-sonner-toaster][data-x-position='right'] [data-sonner-toast] {
  right: 0;
  left: auto;
}

#dpr [data-sonner-toast][data-mounted='false'] {
  transform: translateX(120%);
}

/* 收起时也往右退（只改正要消失的那一张，后面排队的不受影响） */
#dpr [data-sonner-toast][data-removed='true'][data-front='true'] {
  --y: translateX(120%);
}
</style>
