<script setup lang="ts">
/**
 * 分数计算器：按「指定分数」反推一套判定策略（哪些键漏、哪些键只打 Good），写进谱面包。
 *
 * 版式照 Malody 转谱页：顶部谱面横幅、中间配置、下面策略列表与输出列表、操作条贴底。
 * 计算在引擎侧（`dps::score`），
 * 这一页只负责收输入、展示候选、把选中的策略写成 `<dpe>/score/<原名>.score.pez`。
 * 写进去的 `strategy.json` 只有 AUTOPLAY 会读（渲染 / 试玩），真实游玩不受影响。
 */
import { computed, onMounted, ref } from 'vue';
import { useI18n } from 'vue-i18n';
import { useRouter } from 'vue-router';
import { invoke } from '@tauri-apps/api/core';
import { useStorage } from '@vueuse/core';

import CfgField from '@/components/CfgField.vue';
import ChartHero from '@/components/ChartHero.vue';
import PhiGroup from '@/components/PhiGroup.vue';
import PhiSection from '@/components/PhiSection.vue';
import { toast, toastError, useWindowListen } from '@/common';
import type { ChartInfo } from '@/model';
import { finishPageLoad } from '@/pageLoad';

const { t } = useI18n();
const router = useRouter();

/** 谱面信息栏（后端 `score_calc_probe`） */
interface ScoreChartInfo {
  path: string;
  /** 与渲染页同一份谱面信息（曲名 / 难度 / 曲绘路径 …） */
  info: ChartInfo;
  tap: number;
  hold: number;
  drag: number;
  flick: number;
  total: number;
}

/** 一条候选策略（后端 `dps::score::StrategyOption`） */
interface StrategyOption {
  name: string;
  placement: 'head' | 'middle' | 'tail';
  misses: number;
  goods: number;
  noteCount: number;
  score: number;
  displayed: number;
  accuracy: number;
  maxCombo: number;
  /** `[Perfect, Good, Bad, Miss]` */
  counts: [number, number, number, number];
  notes: PlannedNote[];
}

interface PlannedNote {
  line: number;
  note: number;
  time: number;
  judgement: 'perfect' | 'good' | 'bad' | 'miss';
}

/** 输出目录里的一件产物（复用噪域播放器那条按目录列 `.pez` 的命令） */
interface ToolOutput {
  name: string;
  path: string;
  size: number;
  modified: number;
}

const chartInfo = ref<ScoreChartInfo | null>(null);
const inputPath = useStorage('ScoreCalcView.Input', '');
/** 总分 / 指定分数 / 候选条数：都记在本地，重进页面接着用 */
const totalScore = useStorage('ScoreCalcView.Total', 1000000);
const targetScore = useStorage('ScoreCalcView.Target', 900000);
const limit = useStorage('ScoreCalcView.Limit', 8);
const strategies = ref<StrategyOption[]>([]);
/** 选中的那条候选：点整行选中，选中后才能「写入谱面」 */
const selected = ref<number>(-1);
const probing = ref(false);
const computing = ref(false);
const writing = ref(false);
const fileHovering = ref(false);
const outputs = ref<ToolOutput[]>([]);
const outputDir = ref('');
const previewingPath = ref('');

const current = computed(() => strategies.value[selected.value] ?? null);

/**
 * 结算分的两段：判定分 = 总分 × 90%，连击分 = 总分 × 10%。
 * 每颗 Perfect 拿满「判定分 ÷ 物量」，Good 拿 65%，Bad / Miss 为 0；
 * 连击分按「最大连击 ÷ 物量」给。与引擎 `JUDGE_SCORE` / `COMBO_SCORE` 同一套折算。
 */
function judgePoints(option: StrategyOption) {
  return Math.round(0.9 * computedTotal.value * option.accuracy);
}
function comboPoints(option: StrategyOption) {
  return option.noteCount ? Math.round((0.1 * computedTotal.value * option.maxCombo) / option.noteCount) : 0;
}
const target = computed(() => Number(targetScore.value) || 0);
const total = computed(() => Number(totalScore.value) || 1000000);
/** 上一次「计算」用的总分与指定分数：偏差分数按这一份算，改上面的输入框不会实时改变结果 */
const computedTarget = ref(0);
const computedTotal = ref(0);

/** 结算分与目标的偏差：0 就是精确命中（结算显示的分数与指定分一分不差） */
function offset(option: StrategyOption) {
  return option.displayed - (computedTarget.value || target.value);
}

/** 导入一张谱面：读信息、把总分重置成这张谱的默认值 */
async function probePath(path: string) {
  inputPath.value = path;
  chartInfo.value = null;
  strategies.value = [];
  selected.value = -1;
  probing.value = true;
  try {
    const info = await invoke<ScoreChartInfo>('score_calc_probe', { path });
    chartInfo.value = info;
    // 总分用谱面自己声明的满分（info 里没有时按 100 万），指定分数默认落在满分的 9 折
    totalScore.value = info.info.scoreTotal || 1000000;
    targetScore.value = Math.round(totalScore.value * 0.9);
    computedTarget.value = targetScore.value;
    computedTotal.value = totalScore.value;
  } catch (error) {
    toastError(error);
  } finally {
    probing.value = false;
  }
}

/** 点格式标签清掉已导入的谱面，回到空态 */
function clearInput() {
  inputPath.value = '';
  chartInfo.value = null;
  strategies.value = [];
  selected.value = -1;
  fileHovering.value = false;
}

/** 能收的东西：谱面包（`.pez` / `.zip`）或者摊开的谱面文件夹（文件夹没有后缀） */
function isChartPath(path: string) {
  const at = Math.max(path.lastIndexOf('\\'), path.lastIndexOf('/'));
  const name = path.slice(at + 1);
  return !name.includes('.') || /\.(pez|zip)$/i.test(name);
}

async function dropPath(path: string) {
  if (!isChartPath(path)) {
    toast(t('sc-not-chart'), 'error');
    return;
  }
  await probePath(path);
}

/** 计算候选策略：目标分数按总分换算，交给引擎枚举「漏几颗 / 几颗 Good / 断在哪一段」 */
async function compute() {
  if (!chartInfo.value) return;
  computing.value = true;
  selected.value = -1;
  // 先清空旧结果，计算失败时也不会留着一张对不上新参数的表
  strategies.value = [];
  computedTarget.value = Math.round(target.value);
  computedTotal.value = total.value;
  try {
    strategies.value = await invoke<StrategyOption[]>('score_calc_plan', {
      path: chartInfo.value.path,
      scoreTotal: Math.round(total.value),
      targetScore: computedTarget.value,
      limit: Math.max(1, Math.round(Number(limit.value) || 8)),
    });
    // 默认选最接近目标的那条，少点一次
    selected.value = strategies.value.length ? 0 : -1;
    if (!strategies.value.length) toast(t('sc-no-strategies'), 'warning');
  } catch (error) {
    toastError(error);
  } finally {
    computing.value = false;
  }
}

/** 把选中的策略写进新谱面包，落到 `<程序目录>/dpe/score/` */
async function write() {
  const info = chartInfo.value;
  const option = current.value;
  if (!info || !option) return;
  writing.value = true;
  try {
    const path = await invoke<string>('score_calc_write', {
      source: info.path,
      option: {
        name: option.name,
        noteCount: option.noteCount,
        counts: option.counts,
        maxCombo: option.maxCombo,
        notes: option.notes,
      },
      scoreTotal: Math.round(computedTotal.value || total.value),
      targetScore: Math.round(computedTarget.value || target.value),
    });
    toast(t('sc-written', { path }), 'success');
    await refreshOutputs();
  } catch (error) {
    toastError(error);
  } finally {
    writing.value = false;
  }
}

/** 列一遍输出目录里的谱面包；目录在第一次调用时问后端要 */
async function refreshOutputs() {
  try {
    if (!outputDir.value) outputDir.value = await invoke<string>('get_dpe_score_dir_path');
    outputs.value = await invoke<ToolOutput[]>('noise_player_outputs', { dir: outputDir.value });
  } catch {
    outputs.value = [];
  }
}

function openOutputDir() {
  if (!outputDir.value) return;
  invoke('open_dir', { path: outputDir.value }).catch(toastError);
}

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

async function deleteOutput(row: ToolOutput) {
  try {
    await invoke('delete_file', { path: row.path });
    await refreshOutputs();
  } catch (error) {
    toastError(error);
  }
}

useWindowListen('tauri://drag-over', () => (fileHovering.value = true));
useWindowListen('tauri://drag-leave', () => (fileHovering.value = false));
useWindowListen<{ paths: string[] }>('tauri://drag-drop', (event) => {
  if (router.currentRoute.value.name !== 'score-calc') return;
  fileHovering.value = false;
  const path = event.payload.paths[0];
  if (path) void dropPath(path);
});

/** 刷新后接着用上次导入的谱面：只重探，不弹错误（文件没了就当没导入过） */
async function restorePath() {
  const path = inputPath.value;
  if (!path) return;
  probing.value = true;
  try {
    chartInfo.value = await invoke<ScoreChartInfo>('score_calc_probe', { path });
  } catch {
    chartInfo.value = null;
    inputPath.value = '';
  } finally {
    probing.value = false;
  }
}

onMounted(async () => {
  await restorePath();
  await refreshOutputs();
  finishPageLoad();
});
</script>

<template>
  <div class="render-view">
    <div class="render-view__scroll">
      <div class="config-root">
        <!-- 谱面信息横幅：拖放目标就是这一条；导入后下面列曲名 / 难度 / 物量 / 谱面总分 -->
        <PhiSection
          id="sec-sc-chart"
          class="sc-hero"
          :class="{ 'sc-hero--drop': fileHovering }"
          variant="hero"
          :collapsible="!!chartInfo"
        >
          <template #head>
            <ChartHero
              :info="chartInfo?.info"
              :path="inputPath"
              hide-credits
              format="Phigros 谱面"
              @clear="clearInput"
            ></ChartHero>
          </template>
          <dl v-if="chartInfo" class="sc-info">
            <div>
              <dt>TAP</dt>
              <dd>{{ chartInfo.tap }}</dd>
            </div>
            <div>
              <dt>HOLD</dt>
              <dd>{{ chartInfo.hold }}</dd>
            </div>
            <div>
              <dt>DRAG</dt>
              <dd>{{ chartInfo.drag }}</dd>
            </div>
            <div>
              <dt>FLICK</dt>
              <dd>{{ chartInfo.flick }}</dd>
            </div>
            <div>
              <dt>{{ t('sc-total-notes') }}</dt>
              <dd>{{ chartInfo.total }}</dd>
            </div>
          </dl>
        </PhiSection>

        <PhiGroup id="grp-sc-config" :title="t('sc-config')" :disabled="!chartInfo">
          <PhiSection id="sec-sc-config" :title="t('sc-params')">
            <div class="cfg-grid">
              <CfgField :label="t('sc-total')" :tip="t('sc-total-tip')" :default="1000000">
                <v-text-field
                  density="compact"
                  hide-details="auto"
                  type="number"
                  :min="1"
                  :step="1"
                  v-model.number="totalScore"
                ></v-text-field>
              </CfgField>
              <CfgField :label="t('sc-target')" :tip="t('sc-target-tip')" :default="900000">
                <v-text-field
                  density="compact"
                  hide-details="auto"
                  type="number"
                  :min="0"
                  :max="total"
                  :step="1"
                  v-model.number="targetScore"
                ></v-text-field>
              </CfgField>
              <CfgField :label="t('sc-limit')" :tip="t('sc-limit-tip')" :default="8">
                <v-text-field
                  density="compact"
                  hide-details="auto"
                  type="number"
                  :min="1"
                  :max="24"
                  :step="1"
                  v-model.number="limit"
                ></v-text-field>
              </CfgField>
            </div>
          </PhiSection>
        </PhiGroup>

        <!-- 策略列表：点一行选中，显示的结算分与目标差多少直接标出来 -->
        <PhiGroup id="grp-sc-list" :title="t('sc-strategies')" :disabled="!strategies.length">
          <v-table v-if="strategies.length" class="sc-table" density="compact">
            <thead>
              <tr>
                <th class="sc-col-index">{{ t('sc-col-index') }}</th>
                <th class="sc-col-num">{{ t('sc-col-score') }}</th>
                <th class="sc-col-num">{{ t('sc-col-delta') }}</th>
                <th class="sc-col-num">{{ t('sc-col-perfect') }}</th>
                <th class="sc-col-num">{{ t('sc-col-good') }}</th>
                <th class="sc-col-num">{{ t('sc-col-badmiss') }}</th>
                <th class="sc-col-num">{{ t('sc-col-combo') }}</th>
              </tr>
            </thead>
            <tbody>
              <tr
                v-for="(option, index) in strategies"
                :key="index"
                class="sc-row"
                :class="{ 'sc-row--active': index === selected }"
                @click="selected = index"
              >
                <td class="sc-col-index">{{ index + 1 }}</td>
                <td class="sc-col-num">{{ option.displayed }}</td>
                <td class="sc-col-num" :class="{ 'sc-exact': offset(option) === 0 }">
                  {{ offset(option) === 0 ? t('sc-exact') : (offset(option) > 0 ? '+' : '') + offset(option) }}
                </td>
                <td class="sc-col-num">{{ option.counts[0] }}</td>
                <td class="sc-col-num">{{ option.counts[1] }}</td>
                <td class="sc-col-num">{{ option.counts[2] + option.counts[3] }}</td>
                <td class="sc-col-num">{{ option.maxCombo }}</td>
              </tr>
            </tbody>
          </v-table>
        </PhiGroup>

        <!-- 输出列表：已经写好的谱面包，名字点了用渲染页打开 -->
        <PhiGroup id="grp-sc-output" :title="t('sc-outputs')" :disabled="!outputs.length">
          <v-table v-if="outputs.length" class="sc-table" density="compact">
            <thead>
              <tr>
                <th class="sc-col-name">{{ t('sc-col-file') }}</th>
                <th>{{ t('sc-col-path') }}</th>
                <th class="sc-col-act">{{ t('sc-preview') }}</th>
                <th class="sc-col-act">{{ t('sc-delete') }}</th>
              </tr>
            </thead>
            <tbody>
              <tr v-for="row in outputs" :key="row.path" class="sc-row">
                <td class="sc-col-name">
                  <button type="button" class="sc-link" :title="t('sc-open-render')" @click="openOutput(row)">
                    {{ row.name }}
                  </button>
                </td>
                <td class="sc-path" :title="row.path">{{ row.path }}</td>
                <td class="sc-col-act">
                  <v-btn
                    size="small"
                    variant="text"
                    :loading="previewingPath === row.path"
                    @click="previewOutput(row)"
                  >
                    {{ t('sc-preview') }}
                  </v-btn>
                </td>
                <td class="sc-col-act">
                  <v-btn size="small" variant="text" color="error" @click="deleteOutput(row)">
                    {{ t('sc-delete') }}
                  </v-btn>
                </td>
              </tr>
            </tbody>
          </v-table>
        </PhiGroup>
      </div>
    </div>

    <!-- 贴底操作条：左边状态，右边「打开输出文件夹」与「写入谱面」 -->
    <div class="render-view__actions">
      <span class="sc-status">
        <template v-if="probing || computing || writing">
          {{ probing ? t('sc-loading') : computing ? t('sc-computing') : t('sc-writing') }}
        </template>
        <template v-else-if="current">
          {{ t('sc-judge-part') }} {{ judgePoints(current) }} + {{ t('sc-combo-part') }} {{ comboPoints(current) }}
        </template>
      </span>
      <v-spacer></v-spacer>
      <v-btn variant="text" size="small" @click="openOutputDir">{{ t('sc-open-dir') }}</v-btn>
      <v-btn
        variant="tonal"
        :loading="computing"
        :disabled="!chartInfo"
        @click="compute"
      >
        {{ computing ? t('sc-computing') : t('sc-compute') }}
      </v-btn>
      <v-btn
        variant="tonal"
        class="gradient-primary"
        :loading="writing"
        :disabled="!chartInfo || !current"
        @click="write"
      >
        {{ t('sc-write') }}
      </v-btn>
    </div>
  </div>
</template>

<style scoped>
/* 三段式壳：与 Malody 转谱 / 噪域播放器页同一种排法（整页滚动 + 贴底操作条）。
   这套类名没有全局样式，每个页面各自写一份，漏了就会变成普通块布局。 */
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

/* 谱面横幅：下面接着这张谱的信息，与其他页的「横幅 + 信息」同一种排法 */
.sc-hero {
  margin-bottom: var(--phi-space-4);
}

/* 拖着谱面进来时给横幅加虚线；横幅没有下拉栏，只画左右两侧 */
.sc-hero--drop::after {
  content: '';
  position: absolute;
  inset: 0;
  z-index: 3;
  border: 1px dashed var(--phi-accent);
  pointer-events: none;
}

.sc-info {
  display: grid;
  grid-template-columns: repeat(auto-fit, minmax(120px, 1fr));
  gap: 14px var(--phi-space-6);
  margin: 0;
  padding: 6px 0 4px;
}

.sc-info dt {
  margin-bottom: 2px;
  font-size: 0.78rem;
  color: var(--phi-label-tertiary);
}

.sc-info dd {
  margin: 0;
  font-size: 0.92rem;
  overflow: hidden;
  white-space: nowrap;
  text-overflow: ellipsis;
}

.sc-hint {
  margin: 6px 0 0;
  font-size: 0.8rem;
  color: var(--phi-label-tertiary);
}

/* 两张表同一种形状：只留行间一条细线，数字列右对齐 */
.sc-table {
  width: 100%;
  table-layout: fixed;
  background: transparent;
  font-size: 0.85rem;
  font-variant-numeric: tabular-nums;
}

.sc-table :deep(th) {
  height: 34px;
  font-size: 0.8rem;
  font-weight: 500;
  color: var(--phi-label-tertiary);
  border-bottom: 0.5px solid var(--phi-border-l3);
}

.sc-table :deep(td) {
  height: 38px;
  padding-top: 0;
  padding-bottom: 0;
  border-bottom: 0.5px solid var(--phi-border-l3);
  overflow: hidden;
  white-space: nowrap;
  text-overflow: ellipsis;
}

.sc-table :deep(tbody tr:hover) {
  background: var(--phi-interactive-hover);
}

.sc-col-index {
  width: 7%;
  text-align: left;
}

.sc-table :deep(.sc-col-index) {
  text-align: left;
}

.sc-col-num {
  width: 11%;
  text-align: right;
}

.sc-table :deep(.sc-col-num) {
  text-align: right;
}

.sc-col-name {
  width: 26%;
}

.sc-col-act {
  width: 96px;
  text-align: center;
}

.sc-table :deep(.sc-col-act) {
  text-align: center;
}

/* 路径列：单行、超出加省略号，完整值在 title 里 */
.sc-path {
  overflow: hidden;
  max-width: 0;
  white-space: nowrap;
  text-overflow: ellipsis;
  color: var(--phi-label-caption);
  user-select: text;
}

.sc-link {
  padding: 0;
  border: none;
  background: none;
  font: inherit;
  color: var(--phi-label-primary);
  cursor: pointer;
}

.sc-link:hover {
  text-decoration: underline;
}

/* 策略行：整行可点，选中的那行亮一档并在左边压一道强调条 */
.sc-row {
  cursor: pointer;
  transition: background 0.12s ease;
}

.sc-table :deep(.sc-row--active) {
  background: var(--phi-interactive-hover-accent);
}

.sc-table :deep(.sc-row--active td:first-child) {
  box-shadow: inset 2px 0 0 var(--phi-accent);
}

.sc-exact {
  color: var(--phi-accent);
  font-weight: 500;
}

.sc-status {
  font-size: 0.8rem;
  color: var(--phi-label-tertiary);
}

/* 「计算 / 写入」用渲染页那颗按钮的蓝底：`.gradient-primary` 写在别的页面的 scoped 样式里，这里补一份 */
.gradient-primary {
  background: var(--phi-accent) !important;
  color: var(--phi-label-inverted) !important;
}

.gradient-primary.v-btn--disabled {
  background: var(--phi-bg-layer-3) !important;
  color: var(--phi-label-caption) !important;
}
</style>
