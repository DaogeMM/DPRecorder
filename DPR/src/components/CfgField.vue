<script setup lang="ts">
/**
 * 一个配置条目：左边配置名、右边控件（插槽）。
 *
 * 排布是「一行两个」的一半宽度，样式来自全局的 `src/design/config.css`。
 * 提示不做 ⓘ 圆圈，直接写到根元素的原生 `title` 上 —— 悬停即显示。
 * `full` 用于多行文本 / 长文本，让它横跨整行。
 *
 * 传了 `field` 就按字段名从规格表取标题与提示（`renderNote` → `render-note` / `render-note-tip`），
 * 免得同一个键在模板和语言包里各写一遍、改一处漏一处；键名对不上的在 fields.ts 里用 `label` / `tip` 覆盖。
 */
import { computed } from 'vue';
import { useI18n } from 'vue-i18n';

import { RENDER_FIELDS } from '../config/fields';
import { kebab } from '../config/labels';

const props = defineProps<{
  label?: string;
  tip?: string;
  full?: boolean;
  /** 配置键名，见 ../config/labels.ts */
  field?: string;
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
</script>

<template>
  <div class="cfg-item" :class="{ 'cfg-item--full': full }" :title="hint || undefined">
    <span v-if="text" class="cfg-item__label">{{ text }}</span>
    <div class="cfg-item__control">
      <slot />
    </div>
  </div>
</template>
