<script setup lang="ts">
/**
 * 三级菜单（闸门行 + 齿轮弹窗）。
 *
 * 层级：一级 = PhiGroup（渲染 / 谱面 / 更多）、二级 = PhiSection（渲染参数…）、这里就是**三级**。
 * 一条「闸门行」= 条目名 + ✅/❌ 开关 + 一枚齿轮按钮；它自己的三级内容**不再就地展开**，
 * 而是收进齿轮点开的弹窗里。
 * 闸门行由父组件摆在平铺网格里它自己的位置（不是分区末尾的一条下拉栏）；
 * 齿轮放在勾选框**左侧**，内容进弹窗。
 * 行高与内边距跟同级条目齐平；标题不加粗（16px / 400 / 纯白），
 * 且**不带** 0.5px 顶线、标题前也没有 3px 短竖条。
 * `App.vue` 的左栏导航**不列**三级内容（所以不要往 renderGroups 里加）；弹窗默认关闭。
 * 弹窗底色用内容区那块（`--phi-bg-base`）、
 * 卡片内边距清 0（让条目与配置页里同位置）、标题行复用闸门行那套外观（不用 `v-card-title`）。
 * 宽度**不是**固定的：打开时量内容区 `<main class="phi-center">` 的宽度取 60%
 * （弹窗 teleport 到 body，写百分比只会按视口算，会把左侧导航也算进去）。
 * 卡片圆角清 0；标题 1.5rem、上下留出间距；底色由本地变量控制的半透明（见 `.phi-submenu__dialog`）。
 * 卡片底部没有 action 排，靠 v-dialog 默认的点遮罩关闭（`Esc` 也仍能关）。
 * 开关关着、或所在二级分区关着时，齿轮连同弹窗入口一起不渲染；没有默认插槽（纯开关、没有可配参数）
 * 时也不给齿轮入口。
 * `inline` 插槽给「行里平时就要显示一个输入框」的三级菜单用（例如「打击特效颜色」：行里平时就是
 * 「打击特效染色」，齿轮里才放分色开关与四种颜色）；配 `noToggle` 用时齿轮常驻、开关收进弹窗。
 * 弹窗标题**水平居中**，标题前与 body 左侧都没有竖线。
 *
 * `id` 只用于定位/调试，不参与左栏滚动联动。
 */
import { computed, onMounted, onUnmounted, ref, useSlots } from 'vue';
import { useI18n } from 'vue-i18n';
import CfgSwitch from './CfgSwitch.vue';
import CfgHint from './CfgHint.vue';
import { formatDefaultValue } from '../config/convert';
import { RENDER_FIELDS } from '../config/fields';

const props = withDefaults(defineProps<{
  /** 三级菜单的总开关（即某个配置项，如 aggressiveChart）；`noToggle` 的行可以不传 */
  modelValue?: boolean;
  /** 标题（已翻译） */
  label: string;
  /** 悬停提示（已翻译）；留空则不加 title */
  tip?: string;
  /** 可选 DOM id（形如 `sec3-aggressive`） */
  id?: string;
  disabled?: boolean;
  /**
   * 不要 ✅/❌ 开关，只留齿轮。
   * 调试用的那几个三级菜单没有「关掉这一组」的语义，挂个开关反而像配置项，所以只给齿轮。
   */
  noToggle?: boolean;
  /**
   * 齿轮左边的序号（不传就没有）。
   * 「谱面修改」按勾选的先后落地，这个数字就是这一项的落地次序：1 = 最先落地。
   */
  badge?: number;
  /**
   * 齿轮弹窗标题**右侧**的附注（不传就没有），例如这一项背后的公式。
   * 只出现在弹窗标题上，闸门行那边不显示 —— 行里要留空位给齿轮与开关。
   */
  suffix?: string;
  /** 本行的配置键（如 `aggressiveChart`）：用来查规格表里的单位 / 范围 / 格式；
   *  传了它，提示气泡才会多出「默认值」那一格。 */
  field?: string;
  /** 出厂值（一般是 `DEFAULT_RENDER_CONFIG.<键>`）；不传就不显示默认值那一格 */
  defaultValue?: unknown;
}>(), { modelValue: false });

const emit = defineEmits<{
  'update:modelValue': [boolean];
}>();

/** 齿轮弹窗的开合。弹窗里的内容由父组件用默认插槽塞进来。 */
const dialog = ref(false);

/**
 * 有没有可配的内容。
 * 没有默认插槽的那些三级菜单（例如「随机按键」，开了就是这一个动作、没有参数）只渲染闸门行与开关：
 * 齿轮点开只会是一张空卡片，所以干脆不给入口。
 */
const slots = useSlots();
const hasBody = computed(() => !!slots.default);

const { t } = useI18n();

/** 提示气泡上格：出厂值（按规格表补单位 / 范围 / 格式）；没传 `defaultValue` 时为 null */
const defaultText = computed(() => {
  if (props.defaultValue === undefined) return null;
  const spec = props.field ? RENDER_FIELDS[props.field as keyof typeof RENDER_FIELDS] : undefined;
  const text = formatDefaultValue(spec, props.defaultValue);
  return text == null ? null : t('hint-default', { value: text });
});

/**
 * 齿轮入口是否渲染：开关开着（或 `noToggle`）、所在分区没被禁用、且弹窗里确实有内容。
 * 带 `inline` 插槽的行（主体是输入框、开关只是附带功能）齿轮常驻，关着也能进弹窗。
 */
const gearVisible = computed(
  () => (props.modelValue || props.noToggle || !!slots.inline) && !props.disabled && hasBody.value,
);

/**
 * 弹窗宽度 = **内容区宽度的 60%**（一行两个条目，再宽反而空）。
 * 弹窗会被 teleport 到 body，写百分比会按**视口**算（把左侧导航也算进去），所以这里在打开时量一下
 * 内容区 `<main class="phi-center">`（`App.vue` 里那层）的实际宽度，并在窗口缩放时实时更新；
 * 找不到它（组件被用在别的容器里）时退回视口宽度。下限 480px，免得窄窗口下弹窗挤成一条。
 */
const dialogWidth = ref(880);
function measureDialogWidth() {
  const content = document.querySelector<HTMLElement>('.phi-center');
  const base = content?.clientWidth || window.innerWidth;
  dialogWidth.value = Math.max(480, Math.round(base * 0.6));
}
function openDialog() {
  measureDialogWidth();
  dialog.value = true;
}
let resizeHandler: (() => void) | null = null;
onMounted(() => {
  resizeHandler = () => {
    if (dialog.value) measureDialogWidth();
  };
  window.addEventListener('resize', resizeHandler);
});
onUnmounted(() => {
  if (resizeHandler) window.removeEventListener('resize', resizeHandler);
});
</script>

<template>
  <div :id="id" class="phi-submenu" :class="{ 'phi-submenu--disabled': disabled }">
    <!-- 整行（标题、齿轮、开关）的提示都走 `CfgHint` 的气泡，和配置条目一致；
         里面若还有自己的 `CfgHint`（行内控件），离鼠标最近的那圈自己弹，外层不会叠。 -->
    <CfgHint :text="tip" :default-value="defaultText">
      <div class="phi-submenu__head">
        <span class="phi-submenu__title">{{ label }}</span>
        <v-spacer></v-spacer>
        <!-- 齿轮：打开这个三级菜单的配置弹窗。有行内控件时贴在输入框**左侧**，
             没有行内控件时放在 ✅/❌ 开关**左边**（`noToggle` 时开关不渲染）。
             图标 22px、按钮不带 `density`；到开关的间距靠 `.phi-submenu__gear`
             的 `margin-right` 给正边距（不能用负边距去抵消 v-btn 内边距贴紧开关）。
             **没启用就不显示** —— 开关关着、或所在二级分区关着，都没什么可配的。 -->
        <v-btn
          v-if="$slots.inline && gearVisible"
          class="phi-submenu__gear phi-submenu__gear--inline"
          icon
          variant="text"
          size="small"
          @click="openDialog"
        >
          <v-icon size="22">mdi-cog-outline</v-icon>
        </v-btn>
        <!-- 行内控件：有些三级菜单的主体就是一个输入框（如「打击特效颜色」的行里平时就显示「打击特效染色」），
             由父组件塞进这个插槽，占标题右侧、齿轮右侧的宽度。 -->
        <span v-if="$slots.inline" class="phi-submenu__inline"><slot name="inline"></slot></span>
        <!-- 序号：谱面修改那九项按勾选的先后落地，齿轮左边这个数字就是落地次序（1 = 最先落地）。
             只有开着的时候才有序号，所以跟齿轮一样在关着 / 分区关着时不渲染。 -->
        <span v-if="badge && (modelValue || noToggle) && !disabled" class="phi-submenu__badge">{{ badge }}</span>
        <v-btn
          v-if="!$slots.inline && gearVisible"
          class="phi-submenu__gear"
          icon
          variant="text"
          size="small"
          @click="openDialog"
        >
          <v-icon size="22">mdi-cog-outline</v-icon>
        </v-btn>
        <CfgSwitch
          v-if="!noToggle"
          bare
          :disabled="disabled"
          :field="field"
          :default="defaultValue"
          :model-value="modelValue"
          @update:model-value="(value: boolean) => emit('update:modelValue', value)"
        />
      </div>
    </CfgHint>

    <!-- 配置弹窗。弹窗会被 teleport 到 body，`config.css` 里的条目样式都挂在 `.config-root` 上，
         所以这里再包一层 `.config-root`，输入框外框 / 条目名纯白才和配置页一致。
         外观与配置页的内容区一致：底色用内容区那块
         （`--phi-bg-base`，而不是通用弹窗的 layer-2）、内边距不加、标题行照抄闸门行/分区标题；
         宽度是内容区的 60%（见 `dialogWidth`）；里面的条目排**一行两个**（普通配置页仍是一行三个，
         见下面 `.phi-submenu__dialog-body :deep(.cfg-grid)` 那段）。
         **没有关闭按钮**（只支持点击空白处关闭），
         靠 v-dialog 默认的「点遮罩关闭」。（`Esc` 也仍能关，要一并禁掉得加 `persistent`，
         那样连点空白处也关不掉了。） -->
    <v-dialog v-model="dialog" :width="dialogWidth">
      <v-card class="log-card-only-window phi-submenu__dialog">
        <div class="phi-submenu__head phi-submenu__dialog-head">
          <span class="phi-submenu__title">{{ label }}</span>
          <span v-if="suffix" class="phi-submenu__suffix">{{ suffix }}</span>
        </div>
        <v-card-text class="config-root phi-submenu__dialog-body">
          <slot></slot>
        </v-card-text>
      </v-card>
    </v-dialog>
  </div>
</template>

<style scoped>
/* 闸门行：现在是平铺网格里的一个普通条目（`.cfg-grid` 的一格），所以行高与内边距
   都对齐 `.cfg-item`（`config.css:59-66`：min-height 36px、padding 0 12px），
   只是里面多了一枚齿轮。 */
.phi-submenu {
  position: relative;
  min-width: 0;
}
.phi-submenu__head {
  display: flex;
  align-items: center;
  gap: var(--phi-space-2);
  min-height: 36px;
  padding: 0 var(--phi-space-3);
  user-select: none;
}

/* 标题：不加粗、字号与字色都跟「二级分区下的选项文本」一致
   —— 也就是 `.cfg-item__label` 的 16px，以及 `config.css:112-124` 给
   `.config-root` 里所有条目名/输入文字统一成的纯白。
   标题前没有那根 3px 短竖条。 */
.phi-submenu__title {
  display: inline-flex;
  align-items: center;
  gap: var(--phi-space-2);
  flex: 0 1 auto;
  min-width: 0;
  overflow: hidden;
  text-overflow: ellipsis;
  white-space: nowrap;
  font-size: 16px;
  font-weight: 400;
  line-height: 1.3;
  color: var(--phi-static-bluish-00);
}
/* 整块被禁用（如所在分区关着）时标题降为淡色，和 `config.css:135` 对条目名的处理一致 */
.phi-submenu--disabled .phi-submenu__title {
  color: var(--phi-label-tertiary);
}

/* 序号：贴在齿轮左边。18px 的小圆角块，与齿轮同一条基线；底色用一层很淡的白，
   免得跟开关和齿轮抢注意力，同时保证深色底上读得出来。 */
.phi-submenu__badge {
  flex: none;
  display: inline-flex;
  align-items: center;
  justify-content: center;
  min-width: 18px;
  height: 18px;
  padding: 0 4px;
  border-radius: 0;
  background: rgb(255 255 255 / 14%);
  color: var(--phi-static-bluish-00);
  font-size: 12px;
  line-height: 1;
  user-select: none;
}

/* 行内控件：宽度与普通条目的控件一致（`.cfg-item__control` 的 `flex: 0 0 40%`），
   靠右对齐；齿轮贴在它左边。 */
.phi-submenu__inline {
  flex: 0 1 40%;
  min-width: 0;
}
.phi-submenu__inline :deep(.v-input) {
  width: 100%;
}

/* 齿轮按钮：贴在开关左边，中间留出间距（见下面的 `margin-right`）。 */
.phi-submenu__gear {
  flex: none;
  /* 与开关拉开间距：用正的外边距，不要用负外边距去抵消 v-btn 自带内边距把齿轮贴到开关上；
     连上 `.phi-submenu__head` 的 `gap: var(--phi-space-2)` 一共 16px。 */
  margin-right: var(--phi-space-2);
  color: var(--phi-label-tertiary);
}
.phi-submenu__gear:hover {
  color: var(--phi-static-bluish-00);
}
/* 行内控件那一行：齿轮紧跟标题，与标题的间距交给 `.phi-submenu__head` 的 `gap`。 */
.phi-submenu__gear--inline {
  margin-right: 0;
}

/* 弹窗：外观与「配置页的内容区」一致。
   - 底色：`.phi-center`（内容区）用的是 `--phi-bg-base`，比 `.log-card-only-window` 默认的
     `--phi-bg-layer-2` 更暗 ⇒ 这里覆盖掉，让弹窗看起来就是内容区的一小块。
     （`.log-card-only-window` 那条在 `App.vue` 里带 `!important`，所以这里也得 `!important`；
     本组件 scoped 规则多一个 data-v 属性，同权重下胜出。）
     **带一点透明度**：`--phi-bg-base` 在深色主题就是
     `--phi-static-bluish-950` = `#151517` = `rgb(21 21 23)`，这里直接写它的分解值、留一个本地变量
     方便调（85–95% 之间比较合适；再低就会透出后面的配置页文字）。只有 DeepDark 一套主题，硬写没问题。
   - 圆角：v-dialog 会给里面那张卡 `border-radius: 4px`（`vuetify.css:21289-21296`），这里清 0。
   - 内边距：`v-card-text` 默认 16px 会把条目整体右移；内容区里条目由 `.cfg-grid` 的
     `padding: 8px 4px 12px` 定位，所以这里把卡片内边距清成 0，条目与配置页里**逐像素同位置**。
   - 标题行：直接复用闸门行那一套（标题前那根短竖条在闸门行里也没有），
     但字号放大、并留出上下间隔，不用 Vuetify 的 `v-card-title`（它的字号/字重与内容区里的
     标题不是一套）。
   - 弹窗里没有关闭按钮 ⇒ 底下只剩内容，所以给内容补一点下内边距，免得最后一行贴着卡片边缘。 */
.phi-submenu__dialog {
  --phi-submenu-dialog-alpha: 88%;
  background: rgb(21 21 23 / var(--phi-submenu-dialog-alpha)) !important;
  border-radius: 0 !important;
  /* 卡片钉成整宽：
     `v-dialog` 的 `.v-overlay__content` 是 `position: absolute` 的块，卡片本身是它的
     普通块级子元素、按内容收缩，一旦内容比 `:width` 窄，卡片和标题行就都少一截、
     横线跟着只画到那里。显式 `width: 100%` 让卡片吃满 `:width` 给的宽度。 */
  width: 100%;
}
/* 标题行：**标题居中**，且没有左侧竖线。
   这一行是 flex（继承 `.phi-submenu__head`），里面只有标题这一个子元素，
   所以 `justify-content: center` 就是水平居中；左右内边距同为一档，居中不会偏。
   标题 1.5rem，标题行上内边距 `--phi-space-3 + --phi-space-2`(20px)。
   注意 `-body` 的内边距仍是 0 —— 条目位置靠 `.cfg-grid` 自带的
   `8px 4px 12px` 撑，跟配置页里逐像素对齐（弹窗样式与配置页的内容区一致）。 */
.phi-submenu__dialog-head {
  /* 标题行同样钉成整宽（同在 `-dialog` 里的理由）。 */
  position: relative;
  width: 100%;
  justify-content: center;
  padding: calc(var(--phi-space-3) + var(--phi-space-2)) calc(var(--phi-space-3) * 2.2) var(--phi-space-2);
  cursor: default;
}
.phi-submenu__dialog-head .phi-submenu__title {
  font-size: 1.5rem;
}
/* 标题右侧的附注（例如公式）：比标题小一档、颜色淡一档，不抢标题。
   标题行里的标题是**居中**的，附注如果参与那道居中就会把标题挤偏，所以这里改成绝对定位、
   钉在标题行的最右边（右侧留出和标题同样的内边距），标题的居中不受影响。 */
.phi-submenu__suffix {
  position: absolute;
  top: 50%;
  right: calc(var(--phi-space-3) * 2.2);
  transform: translateY(-50%);
  font-size: 1rem;
  line-height: 1.3;
  color: var(--phi-label-tertiary);
  white-space: nowrap;
  user-select: text;
}
.phi-submenu__dialog-body {
  padding: 0 0 var(--phi-space-3);
}
/* 弹窗里的条目排**一行两个**；
   普通配置页仍是一行三个 —— 全局规则在 `config.css:18-24`（`repeat(3, minmax(0, 1fr))`）。
   必须用 `:deep()`：插槽内容由父组件（`ConfigView.vue`）渲染，元素上挂的是父组件的 `data-v`，
   本组件的 scoped 选择器直接写 `.cfg-grid` 匹配不到。 */
.phi-submenu__dialog-body :deep(.cfg-grid) {
  grid-template-columns: repeat(2, minmax(0, 1fr));
}
/* 三栏时那两条竖线在 1/3、2/3 处，两栏只剩中间一条：`::after` 关掉，`::before` 挪到 50%
   （`column-gap` 为 0，所以中缝正好在 50%）。这里只改位置、不强制 `display: block`，
   这样 `config.css` 里「整行网格不画竖线」那条 `:has()` 规则仍然生效。 */
.phi-submenu__dialog-body :deep(.cfg-grid)::before {
  left: calc(var(--phi-space-1) + (100% - var(--phi-space-1) * 2) / 2);
}
.phi-submenu__dialog-body :deep(.cfg-grid)::after {
  display: none;
}
</style>
