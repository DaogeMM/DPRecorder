<script setup lang="ts">
/**
 * 带数值读出条的配置条目：左边配置名、右边「拉动进度条 + 当前值」。
 *
 * 用于值域明确的数字配置（音量、0~1 的透明度/倍率、粒子限制、速度…），
 * 值域不明确或必须是精确输入的（总分、渲染起止时间）仍用文本框。
 *
 * 悬停提示与 `CfgField` 一致：`CfgHint` 画两格，上面是出厂值、下面是介绍文本。
 * 传了 `field` 就按字段名从规格表取标题/提示/单位；不在 `RenderConfig` 里的界面偏好
 * （滑块的渲染弹窗宽度、噪域播放器的采样参数）用 `default` + `unit` + `range` 显式给。
 *
 * `inheritAttrs: false` + `v-bind="$attrs"`：根元素是 `CfgHint`（`display: contents`，没有盒子），
 * 透传下来的 `class` 必须落到里面那个 `.cfg-item` 上。
 */
import { computed } from 'vue';
import { useI18n } from 'vue-i18n';

import { formatDefaultValue } from '../config/convert';
import { RENDER_FIELDS } from '../config/fields';
import { kebab } from '../config/labels';
import type { FieldSpec } from '../config/types';
import { DEFAULT_RENDER_CONFIG, type RenderConfig } from '../model';
import CfgHint from './CfgHint.vue';

defineOptions({ inheritAttrs: false });

const props = withDefaults(
  defineProps<{
    modelValue: number;
    label?: string;
    /** 标签右侧的小字（如换算出来的等效值），只占位、不参与交互 */
    note?: string;
    tip?: string;
    /** 配置键名，见 ../config/labels.ts */
    field?: string;
    /** 出厂值，给不在 `DEFAULT_RENDER_CONFIG` 里的界面偏好用；有 `field` 时忽略 */
    default?: unknown;
    /** 提示括号里的单位（如 `%`），没传 `field` 时用 */
    unit?: string;
    /** 提示括号里的取值范围（如 `15~100`），没传 `field` 时用 */
    range?: string;
    min?: number;
    max?: number;
    step?: number;
    disabled?: boolean;
    full?: boolean;
    /** 显示几位小数，默认按 step 推 */
    decimals?: number;
    /** 数值后面的单位（如 `%`），不传就不显示 */
    suffix?: string;
  }>(),
  { min: 0, max: 1, step: 0.01 },
);

const emit = defineEmits<{ 'update:modelValue': [number] }>();

const { t, te } = useI18n();

/** 规格：有 `field` 就查表；否则用显式给的单位/范围临时拼一个（只用来写提示括号） */
const spec = computed<FieldSpec | undefined>(() => {
  if (props.field) return RENDER_FIELDS[props.field as keyof typeof RENDER_FIELDS];
  return props.unit || props.range ? { widget: 'number', unit: props.unit, range: props.range } : undefined;
});

const labelKey = computed(() => {
  if (!props.field) return null;
  const explicit = spec.value?.label;
  return explicit ?? (te(kebab(props.field)) ? kebab(props.field) : null);
});

const tipKey = computed(() => {
  if (!props.field) return null;
  const explicit = spec.value?.tip;
  return explicit ?? (te(`${kebab(props.field)}-tip`) ? `${kebab(props.field)}-tip` : null);
});

const labelText = computed(() => props.label ?? (labelKey.value ? t(labelKey.value) : ''));
const hint = computed(() => props.tip ?? (tipKey.value ? t(tipKey.value) : undefined));

/** 提示第一段：这个键的**出厂值**（`field` 读 `DEFAULT_RENDER_CONFIG`，否则用 `default`） */
const defaultText = computed(() => {
  const key = props.field as keyof RenderConfig | undefined;
  const value = key && key in DEFAULT_RENDER_CONFIG ? DEFAULT_RENDER_CONFIG[key] : props.default;
  if (value === undefined) return null;
  const text = formatDefaultValue(spec.value, value);
  return text == null ? null : t('hint-default', { value: text });
});

function onInput(value: unknown) {
  const n = Number(Array.isArray(value) ? value[0] : value);
  if (Number.isFinite(n)) emit('update:modelValue', n);
}

function valueText(): string {
  const d = props.decimals ?? (props.step < 0.1 ? 2 : 0);
  return Number(props.modelValue ?? 0).toFixed(d);
}
</script>

<template>
  <CfgHint :default-value="defaultText" :text="hint">
    <div class="cfg-item" v-bind="$attrs" :class="{ 'cfg-item--full': full }">
      <span v-if="labelText" class="cfg-item__label">{{ labelText }}</span>
      <span v-if="note" class="cfg-slider__note">{{ note }}</span>
      <div class="cfg-item__control">
        <v-slider
          class="cfg-slider"
          :model-value="modelValue"
          :min="min"
          :max="max"
          :step="step"
          :disabled="disabled"
          color="btn"
          hide-details
          density="compact"
          thumb-size="14"
          @update:model-value="onInput"
        ></v-slider>
        <span class="cfg-slider__value">{{ valueText() }}<template v-if="suffix">{{ suffix }}</template></span>
      </div>
    </div>
  </CfgHint>
</template>

<style scoped>
/* 标签右侧的换算值：小一号、次要色，贴在标签后面，不挤压滑条（滑条仍占 40%） */
.cfg-slider__note {
  flex: none;
  margin-left: var(--phi-space-2);
  font-size: 12px;
  color: var(--phi-label-tertiary);
  font-variant-numeric: tabular-nums;
}
</style>
