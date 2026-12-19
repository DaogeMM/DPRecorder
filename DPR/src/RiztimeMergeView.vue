<script setup lang="ts">
/**
 * Riztime 合并页：把一张 Rizline 谱面的 Riztime（挑战时段与主题色）合并进一张 Phigros 谱面。
 *
 * 版式照「Berry Melody 转谱」页：顶部曲目信息横幅与分组参数、下面输出列表、操作条贴底。
 * 两个输入各自一块横幅，拖入后按内容自动分辨是 Rizline 还是 Phigros 谱面并放进对应位置。
 */
import { computed, onMounted, ref } from 'vue';
import { useI18n } from 'vue-i18n';
import { useRouter } from 'vue-router';
import { invoke } from '@tauri-apps/api/core';
import { useStorage } from '@vueuse/core';

import CfgField from '@/components/CfgField.vue';
import CfgSwitch from '@/components/CfgSwitch.vue';
import ChartHero from '@/components/ChartHero.vue';
import PhiGroup from '@/components/PhiGroup.vue';
import PhiSection from '@/components/PhiSection.vue';
import { toast, toastError, useWindowListen } from '@/common';
import type { ChartInfo } from '@/model';
import { finishPageLoad } from '@/pageLoad';

const { t } = useI18n();
const router = useRouter();

const OPTION_DEFAULTS = {
  offset: 0,
};

const options = useStorage('RiztimeMergeView.Options', { ...OPTION_DEFAULTS });
const nonRiztimeBg = useStorage('RiztimeMergeView.NonRiztimeBg', true);
const noteOutline = useStorage('RiztimeMergeView.NoteOutline', true);

interface RizlineProbe {
  name: string;
  composer: string;
  charter: string;
  diff: string;
  lvl: number;
  difficulty: string;
  illustration: string;
  notes: number;
  challenges: number;
  themes: number;
  root: string;
}

interface PhigrosProbe {
  name: string;
  composer: string;
  charter: string;
  diff: string;
  lvl: number;
  difficulty: string;
  illustration: string;
  music: string;
  aspectRatio: number;
  notes: number;
  root: string;
  hasRiztime: boolean;
}

interface ImportProbe {
  kind: 'rizline' | 'phigros';
  rizline: RizlineProbe | null;
  phigros: PhigrosProbe | null;
}

interface Converted {
  path: string;
  notes: number;
  name: string;
}

interface ToolOutput {
  name: string;
  path: string;
  size: number;
  modified: number;
}

const rizlinePath = useStorage('RiztimeMergeView.Rizline', '');
const phigrosPath = useStorage('RiztimeMergeView.Phigros', '');
const rizlineProbe = ref<RizlineProbe | null>(null);
const phigrosProbe = ref<PhigrosProbe | null>(null);
const probing = ref(false);
const merging = ref(false);
const previewingPath = ref('');
type DropSlot = 'rizline' | 'phigros';
const dropSlot = ref<DropSlot | null>(null);
const outputs = ref<ToolOutput[]>([]);
const outputDir = ref('');

// 拖动时按鼠标位置只高亮光标所在的那张卡：两个输入框各自接受一种谱面，
// 同时亮蓝框会让人分不清落点。
function dropSlotAt(position?: { x: number; y: number }): DropSlot | null {
  if (!position) return null;
  const scale = window.devicePixelRatio || 1;
  const x = position.x / scale;
  const y = position.y / scale;
  const slots: [DropSlot, string][] = [
    ['rizline', 'sec-rz-rizline'],
    ['phigros', 'sec-rz-phigros'],
  ];
  for (const [slot, id] of slots) {
    const rect = document.getElementById(id)?.getBoundingClientRect();
    if (rect && x >= rect.left && x <= rect.right && y >= rect.top && y <= rect.bottom) return slot;
  }
  return null;
}

const rzlInfo = computed<Partial<ChartInfo> | undefined>(() => {
  const entry = rizlineProbe.value;
  if (!entry) return undefined;
  const diff = entry.diff || entry.difficulty || 'Rizline';
  return {
    name: entry.name,
    composer: entry.composer,
    charter: entry.charter,
    difficulty: entry.lvl > 0 ? `${diff} ${entry.lvl}` : diff,
    diff,
    lvl: entry.lvl,
    illustration: entry.illustration,
  };
});

const pgrInfo = computed<Partial<ChartInfo> | undefined>(() => {
  const entry = phigrosProbe.value;
  if (!entry) return undefined;
  const diff = entry.diff || entry.difficulty || 'Phigros';
  return {
    name: entry.name,
    composer: entry.composer,
    charter: entry.charter,
    difficulty: entry.lvl > 0 ? `${diff} ${entry.lvl}` : diff,
    diff,
    lvl: entry.lvl,
    illustration: entry.illustration,
  };
});

const statusText = computed(() => (probing.value ? t('rz-loading') : merging.value ? t('rz-merging') : ''));
const canMerge = computed(() => !!rizlinePath.value && !!phigrosPath.value);

/** 点格式标签清掉对应那一栏已导入的谱面 */
function clearSlot(slot: DropSlot) {
  dropSlot.value = null;
  if (slot === 'rizline') {
    rizlinePath.value = '';
    rizlineProbe.value = null;
  } else {
    phigrosPath.value = '';
    phigrosProbe.value = null;
  }
}

async function probePath(path: string) {
  probing.value = true;
  try {
    const probe = await invoke<ImportProbe>('dpe_riztime_import', { path });
    if (probe.kind === 'rizline' && probe.rizline) {
      rizlinePath.value = path;
      rizlineProbe.value = probe.rizline;
    } else if (probe.kind === 'phigros' && probe.phigros) {
      phigrosPath.value = path;
      phigrosProbe.value = probe.phigros;
    } else {
      toast(t('rz-not-supported'), 'error');
    }
  } catch (error) {
    toastError(error);
  } finally {
    probing.value = false;
  }
}

async function restorePath(path: string): Promise<ImportProbe | null> {
  if (!path) return null;
  try {
    return await invoke<ImportProbe>('dpe_riztime_import', { path });
  } catch {
    return null;
  }
}

async function restoreAll() {
  probing.value = true;
  try {
    const [rzl, pgr] = await Promise.all([restorePath(rizlinePath.value), restorePath(phigrosPath.value)]);
    if (rzl?.kind === 'rizline' && rzl.rizline) {
      rizlineProbe.value = rzl.rizline;
    } else {
      rizlineProbe.value = null;
      if (!rzl || rzl.kind !== 'rizline') rizlinePath.value = '';
    }
    if (pgr?.kind === 'phigros' && pgr.phigros) {
      phigrosProbe.value = pgr.phigros;
    } else {
      phigrosProbe.value = null;
      if (!pgr || pgr.kind !== 'phigros') phigrosPath.value = '';
    }
  } finally {
    probing.value = false;
  }
}

async function merge() {
  if (!canMerge.value) {
    toast(t('rz-need-both'), 'warning');
    return;
  }
  merging.value = true;
  try {
    const result = await invoke<Converted>('dpe_riztime_merge', {
      rizlinePath: rizlinePath.value,
      phigrosPath: phigrosPath.value,
      options: {
        offset: Number(options.value.offset ?? 0),
        nonRiztimeBg: nonRiztimeBg.value,
        noteOutline: noteOutline.value,
      },
    });
    toast(t('rz-done', { notes: result.notes }), 'success');
    await refreshOutputs();
  } catch (error) {
    toastError(error);
  } finally {
    merging.value = false;
  }
}

async function refreshOutputs() {
  try {
    if (!outputDir.value) outputDir.value = await invoke<string>('get_dpe_riztime_dir_path');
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

useWindowListen<{ position?: { x: number; y: number } }>('tauri://drag-over', (event) => {
  dropSlot.value = dropSlotAt(event.payload?.position);
});
useWindowListen<{ position?: { x: number; y: number } }>('tauri://drag-enter', (event) => {
  dropSlot.value = dropSlotAt(event.payload?.position);
});
useWindowListen('tauri://drag-leave', () => (dropSlot.value = null));
useWindowListen<{ paths: string[] }>('tauri://drag-drop', (event) => {
  if (router.currentRoute.value.name !== 'riztime-merge') return;
  dropSlot.value = null;
  const path = event.payload.paths[0];
  if (path) void probePath(path);
});

onMounted(async () => {
  await restoreAll();
  await refreshOutputs();
  finishPageLoad();
});
</script>

<template>
  <div class="render-view">
    <div class="render-view__scroll">
      <div class="config-root">
        <PhiSection
          id="sec-rz-rizline"
          class="rz-hero"
          :class="{ 'rz-hero--drop': dropSlot === 'rizline' }"
          variant="hero"
          :collapsible="false"
        >
          <template #head>
            <ChartHero
              :info="rzlInfo"
              :path="rizlinePath"
              :asset-path="rizlineProbe?.root || rizlinePath"
              format="Rizline 谱面"
              @clear="clearSlot('rizline')"
            ></ChartHero>
          </template>
        </PhiSection>

        <PhiSection
          id="sec-rz-phigros"
          class="rz-hero"
          :class="{ 'rz-hero--drop': dropSlot === 'phigros' }"
          variant="hero"
          :collapsible="false"
        >
          <template #head>
            <ChartHero
              :info="pgrInfo"
              :path="phigrosPath"
              :asset-path="phigrosProbe?.root || phigrosPath"
              format="Phigros 谱面"
              @clear="clearSlot('phigros')"
            ></ChartHero>
          </template>
        </PhiSection>

        <PhiGroup id="grp-rz-config" :title="t('rz-config')" :disabled="!canMerge">
          <PhiSection id="sec-rz-options" :title="t('rz-option')">
            <div class="cfg-grid">
              <CfgField :label="t('rz-offset')" :tip="t('rz-offset-tip')" :default="OPTION_DEFAULTS.offset">
                <v-text-field
                  density="compact"
                  hide-details="auto"
                  type="number"
                  :step="0.001"
                  v-model.number="options.offset"
                ></v-text-field>
              </CfgField>
              <CfgSwitch
                v-model="nonRiztimeBg"
                :label="t('rz-non-riztime-bg')"
                :tip="t('rz-non-riztime-bg-tip')"
                :default="true"
              ></CfgSwitch>
              <CfgSwitch
                v-model="noteOutline"
                :label="t('rz-note-outline')"
                :tip="t('rz-note-outline-tip')"
                :default="true"
              ></CfgSwitch>
            </div>
          </PhiSection>
        </PhiGroup>

        <PhiGroup id="grp-rz-list" :title="t('rz-output')" :disabled="!outputs.length">
          <v-table v-if="outputs.length" class="rz-table" density="compact">
            <thead>
              <tr>
                <th class="rz-col-name">{{ t('rz-col-name') }}</th>
                <th>{{ t('rz-col-path') }}</th>
                <th class="rz-col-act">{{ t('rz-preview') }}</th>
                <th class="rz-col-act">{{ t('rz-col-delete') }}</th>
              </tr>
            </thead>
            <tbody>
              <tr v-for="row in outputs" :key="row.path">
                <td class="rz-col-name">
                  <button type="button" class="rz-link" :title="t('rz-open-render')" @click="openOutput(row)">
                    {{ row.name }}
                  </button>
                </td>
                <td class="rz-path" :title="row.path">{{ row.path }}</td>
                <td class="rz-col-act">
                  <v-btn
                    size="small"
                    variant="text"
                    :loading="previewingPath === row.path"
                    @click="previewOutput(row)"
                    >{{ t('rz-preview') }}</v-btn
                  >
                </td>
                <td class="rz-col-act">
                  <v-btn size="small" variant="text" color="error" @click="deleteOutput(row)">
                    {{ t('rz-col-delete') }}
                  </v-btn>
                </td>
              </tr>
            </tbody>
          </v-table>
        </PhiGroup>
      </div>
    </div>

    <div class="render-view__actions">
      <span class="rz-status">{{ statusText }}</span>
      <v-spacer></v-spacer>
      <v-btn variant="text" size="small" @click="openOutputDir">{{ t('rz-open-dir') }}</v-btn>
      <v-btn
        variant="tonal"
        class="gradient-primary"
        :loading="merging"
        :disabled="!canMerge"
        @click="merge"
      >
        {{ t('rz-merge') }}
      </v-btn>
    </div>
  </div>
</template>

<style scoped>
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

.render-view .rz-hero {
  margin-bottom: var(--phi-space-4);
}

.render-view .rz-hero--drop::after {
  content: '';
  position: absolute;
  inset: 0;
  z-index: 3;
  border: 1px dashed var(--phi-accent);
  pointer-events: none;
}

.rz-table {
  width: 100%;
  table-layout: fixed;
  background: transparent;
  font-size: 0.85rem;
  font-variant-numeric: tabular-nums;
}

.rz-table :deep(th) {
  height: 34px;
  font-size: 0.8rem;
  font-weight: 500;
  color: var(--phi-label-tertiary);
  border-bottom: 0.5px solid var(--phi-border-l3);
}

.rz-table :deep(td) {
  height: 38px;
  padding-top: 0;
  padding-bottom: 0;
  border-bottom: 0.5px solid var(--phi-border-l3);
}

.rz-table :deep(tbody tr:hover) {
  background: var(--phi-interactive-hover);
}

.rz-col-name {
  width: 26%;
}

.rz-col-act {
  width: 110px;
  text-align: center;
}

.rz-table :deep(.rz-col-act) {
  text-align: center;
}

.rz-path {
  overflow: hidden;
  max-width: 0;
  white-space: nowrap;
  text-overflow: ellipsis;
  color: var(--phi-label-caption);
  user-select: text;
}

.rz-link {
  padding: 0;
  border: none;
  background: none;
  font: inherit;
  color: var(--phi-label-primary);
  cursor: pointer;
}

.rz-link:hover {
  text-decoration: underline;
}

.rz-status {
  font-size: 0.8rem;
  color: var(--phi-label-tertiary);
}

.gradient-primary {
  background: var(--phi-accent) !important;
  color: var(--phi-label-inverted) !important;
}

.gradient-primary.v-btn--disabled {
  background: var(--phi-bg-layer-3) !important;
  color: var(--phi-label-caption) !important;
}
</style>
