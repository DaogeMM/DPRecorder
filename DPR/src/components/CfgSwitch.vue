<script setup lang="ts">
/**
 * 方形开关（取代勾选框）：左边打勾、右边打叉的两格式控件。
 *
 * 刻意不用 Vuetify 的 `v-switch`：它的轨道是胶囊形。本控件要直角、
 * 并且做成「左边 ✅ 右边 ❌ 的那种」，所以这里是自己写的 `<button role="switch">`：
 * 左右各占一半，选中那半填色高亮（开=左格勾、关=右格叉），外观全在全局 `.cfg-switch*` 里。
 *
 * 根元素额外挂两个类给全局样式用（`design/config.css`）：
 *   - `cfg-item--switch`：标记「这是个 ✅/❌ 开关条目」（记号配色的规则挂在这一节里）；
 *   - `cfg-item--bare`：`bare` 时不画条目名、不留行高，只给开关本体
 *     （三级菜单 PhiSubMenu 的标题行要把开关摆在标题右边）。
 *
 * 悬停提示同样是 `CfgHint` 的两个气泡；开关的「默认值」就是开 / 关。
 * `inheritAttrs: false` + `v-bind="$attrs"`：透传的 `class` 要落到 `.cfg-item` 上，而不是 `CfgHint` 那个空壳上。
 */
import { computed } from 'vue';
import { useI18n } from 'vue-i18n';

import { formatDefaultValue } from '../config/convert';
import { RENDER_FIELDS } from '../config/fields';
import { kebab } from '../config/labels';
import { useConfigUi } from '../config/uiContext';
import { DEFAULT_RENDER_CONFIG, type RenderConfig } from '../model';
import CfgHint from './CfgHint.vue';

defineOptions({ inheritAttrs: false });

const props = defineProps<{
  modelValue: boolean;
  label?: string;
  tip?: string;
  disabled?: boolean;
  full?: boolean;
  /** 只渲染开关本体，不渲染条目名（给 PhiSubMenu 的标题行用） */
  bare?: boolean;
  /** 不自己弹提示：外层行已经套了 CfgHint 时用（PhiSubMenu 的标题行开关） */
  noHint?: boolean;
  /** 半尺寸开关（96×42 → 48×21）。给二级分区 PhiSection 的标题行用 ——
   *  勾选框放在二级菜单标题右边，留一点间隙，尺寸缩小 50%。 */
  small?: boolean;
  /** 配置键名：标题/提示/可用性都从 fields.ts 的规格表取，见 ../config/labels.ts */
  field?: string;
  /**
   * 出厂状态。只给**不在 `DEFAULT_RENDER_CONFIG` 里**的开关用（设置页的 app 配置等），
   * 有 `field` 时忽略。
   */
  default?: unknown;
}>();

const emit = defineEmits<{
  'update:modelValue': [boolean];
  change: [];
}>();

const { t, te } = useI18n();
const ui = useConfigUi();

/** 规格表里的条目；没传 `field`（其它设置页复用本控件）时为空 */
const spec = computed(() => (props.field ? RENDER_FIELDS[props.field as keyof typeof RENDER_FIELDS] : undefined));

/** 标题键：条目里写了就用它，否则按字段名转 kebab 并确认译文存在 */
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

/** 提示第一段：开关的出厂状态；有 `field` 时读 `DEFAULT_RENDER_CONFIG`，没有就用显式 `default` */
const defaultText = computed(() => {
  const key = props.field as keyof RenderConfig | undefined;
  const value = key && key in DEFAULT_RENDER_CONFIG ? DEFAULT_RENDER_CONFIG[key] : props.default;
  if (value === undefined) return null;
  const text = formatDefaultValue(spec.value, value);
  return text == null ? null : t('hint-default', { value: text });
});

/** 可用性：模板显式传 `disabled` 时以模板为准，否则取规格表的 `enabled(ui)` */
const isDisabled = computed(() => {
  if (props.disabled !== undefined) return props.disabled;
  if (spec.value?.enabled && ui) return !spec.value.enabled(ui);
  return false;
});

function toggle() {
  if (isDisabled.value) return;
  emit('update:modelValue', !props.modelValue);
  emit('change');
}
</script>

<template>
  <CfgHint :silent="noHint" :default-value="defaultText" :text="hint">
    <div
      class="cfg-item cfg-item--switch"
      v-bind="$attrs"
      :class="{ 'cfg-item--full': full, 'cfg-item--bare': bare }"
    >
      <span v-if="text && !bare" class="cfg-item__label">{{ text }}</span>
      <div class="cfg-item__control">
        <button
          type="button"
          class="cfg-switch"
          :class="{ 'cfg-switch--on': modelValue, 'cfg-switch--small': small }"
          role="switch"
          :aria-checked="modelValue"
          :disabled="isDisabled"
          @click="toggle"
        >
          <span class="cfg-switch__opt cfg-switch__opt--yes"><v-icon icon="mdi-check" :size="small ? 12 : 18" /></span>
          <span class="cfg-switch__opt cfg-switch__opt--no"><v-icon icon="mdi-close" :size="small ? 12 : 18" /></span>
        </button>
      </div>
    </div>
  </CfgHint>
</template>
