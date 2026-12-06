<script setup lang="ts">
/**
 * PJSK 转谱页：把一个谱面包（文件夹或 `.zip`，里面是 `manifest.json` + `score.json` + 音乐 + 曲绘）
 * 转成 Phigros 谱面包（`.pez`）。版式与「Berry Melody 转谱」页同款。
 *
 * 转换在 Rust 侧做（`src-tauri/src/dpe/pjsk.rs`），这一页只负责三件事：挑输入、选要转的那张谱面、
 * 给几个排版参数；产物落进 `<程序目录>/dpe/PjskToPhi/`。
 *
 * 与 Berry 那一页的区别：一个 PJSK 谱面包通常只有一张 `score.json`，难度与定数写在
 * `manifest.json` 里（`musicDifficultyType` / `playLevel`），所以定数为 0 时后端会直接用谱面自带的定数。
 */
import { computed, onMounted, onUnmounted, ref } from 'vue';
import { useI18n } from 'vue-i18n';
import { useRouter } from 'vue-router';
import { invoke } from '@tauri-apps/api/core';
import { listen, type UnlistenFn } from '@tauri-apps/api/event';
import { useStorage } from '@vueuse/core';

import CfgField from '@/components/CfgField.vue';
import ChartHero from '@/components/ChartHero.vue';
import PhiGroup from '@/components/PhiGroup.vue';
import PhiSection from '@/components/PhiSection.vue';
import { toast, toastError } from '@/common';
import type { ChartInfo } from '@/model';
import { finishPageLoad } from '@/pageLoad';

const { t } = useI18n();
const router = useRouter();

/**
 * 五个量：前三个与 DPR「定轨谱面」的同名参数同义（`fixed_lane_line_y` / `fixed_lane_speed`），
 * 难度定数留 0 时用 `manifest.json` 的 `playLevel`，延迟用来对齐音画。
 */
const OPTION_DEFAULTS = {
  lineY: 0.12,
  speed: 2.7,
  width: 1,
  dragWidth: 1,
  level: 0,
  delay: 0,
};

const options = useStorage('PjskImportView.Options', { ...OPTION_DEFAULTS });

/** 包内的一张谱面（字段与 `src-tauri/src/dpe/pjsk.rs` 的 `Entry` 一一对应） */
interface PjskEntry {
  index: number;
  file: string;
  title: string;
  artist: string;
  charter: string;
  /** 难度名：`EASY` / `NORMAL` / `HARD` / `EXPERT` / `MASTER` / `APPEND` */
  difficulty: string;
  /** `manifest.json` 里的 `playLevel`（定数） */
  level: number;
  notes: number;
  duration: number;
  bpm: number;
  audio: string | null;
  illustration: string | null;
}

interface PjskProbe {
  charts: PjskEntry[];
  audio: string[];
  illustration: string[];
  /** 真正打开的包根：拖进来的是文件夹或单个 `score.json`，读曲绘都用它 */
  root: string;
}

interface Converted {
  path: string;
  notes: number;
  name: string;
}

/** 输出目录里的一件产物（后端 `noise_player::ToolOutput`，那个命令只按目录列 `.pez`） */
interface ToolOutput {
  name: string;
  path: string;
  size: number;
  modified: number;
}

/* 上一次导入的包记在 localStorage 里，刷新页面接着用（重进时重新探一遍元数据，
   包要是被删了/搬走了就把记录清掉，页面回到空态）。 */
const inputPath = useStorage('PjskImportView.Input', '');
const probe = ref<PjskProbe | null>(null);
const probing = ref(false);
/** 选中包里第几张谱面 */
const selected = useStorage('PjskImportView.Selected', 0);
const converting = ref(false);
const previewingPath = ref('');
/** 拖放时给横幅加一圈虚线，告诉用户「这里能放」 */
const fileHovering = ref(false);
/** 产物列表，以及它所在的目录（目录由后端给，页面上不给改） */
const outputs = ref<ToolOutput[]>([]);
const outputDir = ref('');

const chart = computed(() => probe.value?.charts.find((it) => it.index === selected.value) ?? null);
const statusText = computed(() => (probing.value ? t('pjsk-loading') : converting.value ? t('pjsk-converting') : ''));

/**
 * 喂给横幅的谱面信息。曲名与曲师来自 `manifest.json`，
 * 难度串显示成 `APPEND` 或 `APPEND 38`，定数取页面上的那个（0 时用谱面自带的）。
 */
const heroInfo = computed<Partial<ChartInfo> | undefined>(() => {
  const entry = chart.value;
  if (!entry) return undefined;
  const lvl = Number(options.value.level) || entry.level || 0;
  const name = entry.difficulty || 'PJSK';
  return {
    name: entry.title,
    composer: entry.artist,
    charter: entry.charter,
    difficulty: lvl > 0 ? `${name} ${lvl}` : name,
    diff: name,
    lvl,
    illustration: entry.illustration ?? probe.value?.illustration[0] ?? '',
  };
});

/** 读曲绘的根：后端给的包根（单个 `score.json` 时是它所在的文件夹）。 */
const assetRoot = computed(() => probe.value?.root || inputPath.value);

async function probePath(path: string) {
  inputPath.value = path;
  probe.value = null;
  selected.value = 0;
  probing.value = true;
  try {
    probe.value = await invoke<PjskProbe>('dpe_pjsk_probe', { path });
    if (!probe.value.charts.length) toast(t('pjsk-no-charts'), 'warning');
  } catch (error) {
    toastError(error);
  } finally {
    probing.value = false;
  }
}

/** 能收的东西：谱面包文件夹（没有后缀）、`.zip` 谱面包，或者一个 `score.json` */
function isPjskPath(path: string) {
  const name = path.split(/[\\/]/).pop() ?? '';
  return !name.includes('.') || /\.(json|zip)$/i.test(name);
}

async function dropPath(path: string) {
  if (!isPjskPath(path)) {
    toast(t('pjsk-not-pjsk'), 'warning');
    return;
  }
  await probePath(path);
}

async function convert() {
  if (!probe.value) return;
  converting.value = true;
  try {
    const result = await invoke<Converted>('dpe_pjsk_convert', {
      path: inputPath.value,
      chart: selected.value,
      options: {
        line_y: Number(options.value.lineY),
        speed: Number(options.value.speed),
        width: Number(options.value.width ?? 1),
        drag_width: Number(options.value.dragWidth ?? 1),
        level: Number(options.value.level ?? 0),
        delay: Number(options.value.delay ?? 0),
      },
    });
    toast(t('pjsk-done', { notes: result.notes }), 'success');
    await refreshOutputs();
  } catch (error) {
    toastError(error);
  } finally {
    converting.value = false;
  }
}

/** 列一遍输出目录里的谱面包；目录在第一次调用时问后端要 */
async function refreshOutputs() {
  try {
    if (!outputDir.value) outputDir.value = await invoke<string>('get_dpe_pjsk_dir_path');
    outputs.value = await invoke<ToolOutput[]>('noise_player_outputs', { dir: outputDir.value });
  } catch {
    // 列不出来（目录还不存在 / 权限）就当空的，不要把整页卡住
    outputs.value = [];
  }
}

function openOutputDir() {
  if (!outputDir.value) return;
  invoke('open_dir', { path: outputDir.value }).catch(toastError);
}

/** 点产物名字直接用渲染页打开它 */
function openOutput(row: ToolOutput) {
  router.push({ name: 'render', query: { chart: row.path } });
}

async function previewOutput(row: ToolOutput) {
  previewingPath.value = row.path;
  try {
    await invoke('dpe_preview', { path: row.path });
  } catch (error) {
    toastError(error);
  } finally {
    previewingPath.value = '';
  }
}

/** 产物列表里的「移除」：直接从磁盘删掉，不弹确认框 —— 删错了重新转一次就是。 */
async function deleteOutput(row: ToolOutput) {
  try {
    await invoke('delete_file', { path: row.path });
    await refreshOutputs();
  } catch (error) {
    toastError(error);
  }
}

/** 拖放的解绑函数：不解绑的话，离开这一页之后拖东西还会被这里抢走 */
const unlisteners: UnlistenFn[] = [];

/** 刷新后接着用上次导入的那个包：只重探，不弹错误（包没了就当没导入过）。 */
async function restorePath() {
  const path = inputPath.value;
  if (!path) return;
  probing.value = true;
  try {
    probe.value = await invoke<PjskProbe>('dpe_pjsk_probe', { path });
    if (!probe.value.charts.length) toast(t('pjsk-no-charts'), 'warning');
    // 记住的那张谱面可能已经不在包里了（包被换过），那就退回第一张
    if (!probe.value.charts.some((it) => it.index === selected.value)) {
      selected.value = probe.value.charts[0]?.index ?? 0;
    }
  } catch {
    probe.value = null;
    inputPath.value = '';
  } finally {
    probing.value = false;
  }
}

onMounted(async () => {
  unlisteners.push(await listen('tauri://drag-over', () => (fileHovering.value = true)));
  unlisteners.push(await listen('tauri://drag-leave', () => (fileHovering.value = false)));
  unlisteners.push(
    await listen<{ paths: string[] }>('tauri://drag-drop', (event) => {
      fileHovering.value = false;
      const path = event.payload.paths[0];
      if (path) void dropPath(path);
    }),
  );
  await restorePath();
  await refreshOutputs();
  finishPageLoad();
});

onUnmounted(() => {
  for (const unlisten of unlisteners) unlisten();
});
</script>

<template>
  <!-- 版式照「Berry Melody 转谱」页：顶部横幅 + 分组参数 + 输出列表，操作条贴底 -->
  <div class="render-view">
    <div class="render-view__scroll">
      <div class="config-root">
        <!-- 曲目信息横幅：拖放谱面文件夹或单个 `score.json` 到此处即可导入；
              它下面跟着这个包里能转的谱面（导入之后才有内容，也才有折叠箭头） -->
        <PhiSection
          id="sec-pjsk-chart"
          class="pjsk-hero"
          :class="{ 'pjsk-hero--drop': fileHovering }"
          variant="hero"
          :collapsible="!!chart"
        >
          <template #head>
            <ChartHero :info="heroInfo" :path="inputPath" :asset-path="assetRoot"></ChartHero>
          </template>
          <v-table v-if="probe?.charts.length" class="pjsk-table" density="compact">
            <thead>
              <tr>
                <th class="pjsk-col-diff">{{ t('pjsk-col-diff') }}</th>
                <th class="pjsk-col-notes">{{ t('pjsk-col-notes') }}</th>
                <th>{{ t('pjsk-col-file') }}</th>
              </tr>
            </thead>
            <tbody>
              <tr
                v-for="row in probe.charts"
                :key="row.file"
                class="pjsk-row"
                :class="{ 'pjsk-row--active': row.index === selected }"
                @click="selected = row.index"
              >
                <td class="pjsk-col-diff">{{ row.difficulty || '-' }}</td>
                <td class="pjsk-col-notes">{{ row.notes }}</td>
                <td class="pjsk-path" :title="row.file">{{ row.file }}</td>
              </tr>
            </tbody>
          </v-table>
        </PhiSection>

        <PhiGroup id="grp-pjsk-config" :title="t('pjsk-config')">
          <PhiSection id="sec-pjsk-layout" :title="t('pjsk-layout')">
            <div class="cfg-grid">
              <CfgField :label="t('pjsk-line-y')" :tip="t('pjsk-line-y-tip')" :default="OPTION_DEFAULTS.lineY">
                <v-text-field
                  density="compact"
                  hide-details="auto"
                  type="number"
                  :min="0"
                  :max="1"
                  :step="0.01"
                  v-model.number="options.lineY"
                ></v-text-field>
              </CfgField>
              <CfgField :label="t('pjsk-width')" :tip="t('pjsk-width-tip')" :default="OPTION_DEFAULTS.width">
                <v-text-field
                  density="compact"
                  hide-details="auto"
                  type="number"
                  :min="0.2"
                  :max="3"
                  :step="0.05"
                  v-model.number="options.width"
                ></v-text-field>
              </CfgField>
              <CfgField :label="t('pjsk-drag-width')" :tip="t('pjsk-drag-width-tip')" :default="OPTION_DEFAULTS.dragWidth">
                <v-text-field
                  density="compact"
                  hide-details="auto"
                  type="number"
                  :min="0.2"
                  :max="3"
                  :step="0.05"
                  v-model.number="options.dragWidth"
                ></v-text-field>
              </CfgField>
              <CfgField :label="t('pjsk-speed')" :tip="t('pjsk-speed-tip')" :default="OPTION_DEFAULTS.speed">
                <v-text-field
                  density="compact"
                  hide-details="auto"
                  type="number"
                  :min="0.5"
                  :max="10"
                  :step="0.1"
                  v-model.number="options.speed"
                ></v-text-field>
              </CfgField>
              <CfgField :label="t('pjsk-level')" :tip="t('pjsk-level-tip')" :default="OPTION_DEFAULTS.level">
                <v-text-field
                  density="compact"
                  hide-details="auto"
                  type="number"
                  :min="0"
                  :max="20"
                  :step="0.1"
                  v-model.number="options.level"
                ></v-text-field>
              </CfgField>
              <CfgField :label="t('pjsk-delay')" :tip="t('pjsk-delay-tip')" :default="OPTION_DEFAULTS.delay">
                <v-text-field
                  density="compact"
                  hide-details="auto"
                  type="number"
                  :step="1"
                  v-model.number="options.delay"
                ></v-text-field>
              </CfgField>
            </div>
          </PhiSection>
        </PhiGroup>

        <!-- 输出列表：目录里已有的谱面包，名字点了直接用渲染页打开 -->
        <PhiGroup id="grp-pjsk-list" :title="t('pjsk-output')">
          <v-table v-if="outputs.length" class="pjsk-table" density="compact">
            <thead>
              <tr>
                <th class="pjsk-col-name">{{ t('pjsk-col-name') }}</th>
                <th>{{ t('pjsk-col-path') }}</th>
                <th class="pjsk-col-act">{{ t('pjsk-preview') }}</th>
                <th class="pjsk-col-act">{{ t('pjsk-col-delete') }}</th>
              </tr>
            </thead>
            <tbody>
              <tr v-for="row in outputs" :key="row.path">
                <td class="pjsk-col-name">
                  <button type="button" class="pjsk-link" :title="t('pjsk-open-render')" @click="openOutput(row)">
                    {{ row.name }}
                  </button>
                </td>
                <td class="pjsk-path" :title="row.path">{{ row.path }}</td>
                <td class="pjsk-col-act">
                  <v-btn
                    size="small"
                    variant="text"
                    :loading="previewingPath === row.path"
                    @click="previewOutput(row)"
                    >{{ t('pjsk-preview') }}</v-btn>
                  </td>
                <td class="pjsk-col-act">
                  <v-btn size="small" variant="text" color="error" @click="deleteOutput(row)">
                    {{ t('pjsk-col-delete') }}
                  </v-btn>
                </td>
              </tr>
            </tbody>
          </v-table>
        </PhiGroup>
      </div>
    </div>

    <!-- 贴底操作条：左边状态，右边只放「打开输出文件夹」与「转换」 -->
    <div class="render-view__actions">
      <span class="pjsk-status">{{ statusText }}</span>
      <v-spacer></v-spacer>
      <v-btn variant="text" size="small" @click="openOutputDir">{{ t('pjsk-open-dir') }}</v-btn>
      <v-btn
        variant="tonal"
        class="gradient-primary"
        :loading="converting"
        :disabled="!chart"
        @click="convert"
      >
        {{ t('pjsk-convert') }}
      </v-btn>
    </div>
  </div>
</template>

<style scoped>
/* 三段式壳：与「Berry Melody 转谱」页同款（整页滚动 + 贴底操作条） */
.render-view {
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

.render-view__actions {
  display: flex;
  flex: none;
  align-items: center;
  gap: var(--phi-space-2);
  padding: var(--phi-space-2) var(--phi-space-6);
  border-top: 0.5px solid var(--phi-border-l3);
}

/* 曲目信息横幅：下面接着这一组谱面，与渲染页「横幅 + 谱面信息」同一种排法 */
.render-view .pjsk-hero {
  margin-bottom: var(--phi-space-4);
}

/* 拖着谱面进来时给横幅加一圈虚线，位置与大小都不变，不会让整页抖一下 */
.render-view .pjsk-hero--drop {
  outline: 1px dashed var(--phi-accent);
  outline-offset: -1px;
}

/* 两张表同一种形状：只留行间一条细线，列宽按内容走 */
.pjsk-table {
  width: 100%;
  table-layout: fixed;
  background: transparent;
  font-size: 0.85rem;
  font-variant-numeric: tabular-nums;
}

.pjsk-table :deep(th) {
  height: 34px;
  font-size: 0.8rem;
  font-weight: 500;
  color: var(--phi-label-tertiary);
  border-bottom: 0.5px solid var(--phi-border-l3);
}

.pjsk-table :deep(td) {
  height: 38px;
  padding-top: 0;
  padding-bottom: 0;
  border-bottom: 0.5px solid var(--phi-border-l3);
}

.pjsk-table :deep(tbody tr:hover) {
  background: var(--phi-interactive-hover);
}

/* 谱面列表：难度一列宽一点，音符数一列定宽居中 */
.pjsk-col-diff {
  width: 26%;
}

.pjsk-col-notes {
  width: 96px;
  text-align: right;
  font-variant-numeric: tabular-nums;
}

.pjsk-table :deep(.pjsk-col-notes) {
  text-align: right;
}

.pjsk-table :deep(.pjsk-col-diff) {
  color: var(--phi-label-primary);
  font-weight: 500;
}

/* 产物列表：名字一列、操作列定宽居中 */
.pjsk-col-name {
  width: 26%;
}

.pjsk-col-act {
  width: 110px;
  text-align: center;
}

.pjsk-table :deep(.pjsk-col-act) {
  text-align: center;
}

/* 路径列：单行、超出加省略号，完整值在 title 里 */
.pjsk-path {
  overflow: hidden;
  max-width: 0;
  white-space: nowrap;
  text-overflow: ellipsis;
  color: var(--phi-label-caption);
  user-select: text;
}

.pjsk-link {
  padding: 0;
  border: none;
  background: none;
  font: inherit;
  color: var(--phi-label-primary);
  cursor: pointer;
}

.pjsk-link:hover {
  text-decoration: underline;
}

/* 难度选取：整行可点，hover 有底色，选中的那行再亮一档并在左边压一道强调条 */
.pjsk-row {
  cursor: pointer;
  transition: background 0.12s ease;
}

.pjsk-row--active {
  background: var(--phi-interactive-hover-accent);
}

.pjsk-table :deep(.pjsk-row--active td:first-child) {
  box-shadow: inset 2px 0 0 var(--phi-accent);
}

/* 操作条左边的状态字：探明 / 转换的进度没有百分比，只报一句在做什么 */
.pjsk-status {
  font-size: 0.8rem;
  color: var(--phi-label-tertiary);
}

/* 「转换」用渲染页那颗按钮的蓝底：`.gradient-primary` 原本写在 `ConfigView.vue` 的 scoped 样式里，
   别的页面拿不到，这里补一份同样的规则。 */
.gradient-primary {
  background: var(--phi-accent) !important;
  color: var(--phi-label-inverted) !important;
}
</style>
