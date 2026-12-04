<script setup lang="ts">
/**
 * 一个配置条目：左边配置名、右边控件（插槽）。
 *
 * 排布是「一行两个」的一半宽度，样式来自全局的 `src/design/config.css`。
 * 悬停提示由 `CfgHint` 画两个气泡：上面是默认值（带单位），下面是介绍文本 ——
 * 默认值取自 `DEFAULT_RENDER_CONFIG`（= 后端默认值），单位写在 `fields.ts` 的 `unit` 上。
 * `full` 用于多行文本 / 长文本，让它横跨整行。
 *
 * 传了 `field` 就按字段名从规格表取标题与提示（`renderNote` → `render-note` / `render-note-tip`），
 * 免得同一个键在模板和语言包里各写一遍、改一处漏一处；键名对不上的在 fields.ts 里用 `label` / `tip` 覆盖。
 *
 * `inheritAttrs: false` + `v-bind="$attrs"`：根元素是 `CfgHint`（`display: contents`，没有盒子），
 * 透传下来的 `class` 必须落到里面那个 `.cfg-item` 上，不然 `cfg-item--intro` 这类类名会挂在空壳上。
 */
import { computed } from 'vue';
import { useI18n } from 'vue-i18n';

import { formatDefaultValue } from '../config/convert';
import { RENDER_FIELDS } from '../config/fields';
import { kebab } from '../config/labels';
import { DEFAULT_RENDER_CONFIG, type RenderConfig } from '../model';
import CfgHint from './CfgHint.vue';

defineOptions({ inheritAttrs: false });

const props = defineProps<{
  label?: string;
  tip?: string;
  full?: boolean;
  /** 配置键名，见 ../config/labels.ts */
  field?: string;
  /**
   * 出厂值。只给**不在 `DEFAULT_RENDER_CONFIG` 里**的条目用（设置页的 app 配置等），
   * 有 `field` 时忽略 —— 那条路直接读 `DEFAULT_RENDER_CONFIG`。
   */
  default?: unknown;
}>();

const { t, te } = useI18n();

const spec = computed(() => (props.field ? RENDER_FIELDS[props.field as keyof typeof RENDER_FIELDS] : undefined));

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

const text = computed(() => props.label ?? (labelKey.value ? t(labelKey.value) : ''));
const hint = computed(() => props.tip ?? (tipKey.value ? t(tipKey.value) : undefined));

/**
 * 提示第一段：这个键的**出厂值**。
 *
 * 有 `field` 时读 `DEFAULT_RENDER_CONFIG`；显式传了 `default` 时用那个值（设置页的 app 配置）；
 * 两者都没有（只传了 label 的表单条目）就留空，只画介绍那个框。
 */
const defaultText = computed(() => {
  const key = props.field as keyof RenderConfig | undefined;
  const value = key && key in DEFAULT_RENDER_CONFIG ? DEFAULT_RENDER_CONFIG[key] : props.default;
  if (value === undefined) return null;
  const text = formatDefaultValue(spec.value, value);
  return text == null ? null : t('hint-default', { value: text });
});
</script>

<template>
  <CfgHint :default-value="defaultText" :text="hint">
    <div class="cfg-item" v-bind="$attrs" :class="{ 'cfg-item--full': full }">
      <span v-if="text" class="cfg-item__label">{{ text }}</span>
      <div class="cfg-item__control">
        <slot />
      </div>
    </div>
  </CfgHint>
</template>
