<script setup lang="ts">
/**
 * 配置条目的两段悬停提示：上面一个框写默认值（含单位），下面一个框写介绍文本，跟在鼠标旁边。
 *
 * 为什么不用原生 `title`：原生提示只能出一个框，没法把「默认」和「介绍」分开，也不会跟着鼠标走。
 * 气泡用 `Teleport` 挂到 `body` 上并固定定位 —— 条目常在滚动容器或三级菜单弹窗里，
 * 画在原地会被 `overflow: hidden` 切掉；跟着鼠标也就不会挡住条目本身。
 *
 * 用 `mouseover` / `mouseout` / `mousemove` 而不是 `mouseenter` / `mouseleave`：本组件的根元素是
 * `display: contents`（没有自己的盒子，好让插槽里的 `.cfg-item` 仍是网格的直接子项），
 * 而 enter / leave 不冒泡，挂在没有盒子的父级上收不到。
 * 模板里的事件必须直接绑函数名，别写成 `silent ? undefined : handler` —— Vue 会把三元表达式
 * 当内联语句包成 `$event => …`，只返回函数而不会调用；`silent` 的判断放在处理函数里。
 */
import { computed, nextTick, onBeforeUnmount, onMounted, ref, watch } from 'vue';

const props = defineProps<{
  /** 第一段：默认值那行（见 `formatDefaultValue`）。空就不画这个框 */
  defaultValue?: string | null;
  /** 第二段：介绍文本。空就不画这个框 */
  text?: string | null;
  /** 整圈不弹提示：外层还有一层提示（如三级菜单行）时，内层不要再叠一个 */
  silent?: boolean;
}>();

/** 气泡离视口边至少留这么多，免得贴边被切 */
const MARGIN = 8;
/** 气泡相对鼠标往右下让开这么多，免得盖住指针底下的控件 */
const OFFSET_X = 14;
const OFFSET_Y = 18;

const root = ref<HTMLElement>();
const bubble = ref<HTMLElement>();
const visible = ref(false);
const left = ref(0);
const top = ref(0);

const shown = computed(() => !props.silent && visible.value && Boolean(props.defaultValue || props.text));

/** 摆位置：鼠标右下；右边 / 下边放不下就翻到左侧 / 上方，再夹进视口 */
function place(clientX: number, clientY: number) {
  const box = bubble.value;
  const width = box?.offsetWidth ?? 0;
  const height = box?.offsetHeight ?? 0;
  const x = clientX + OFFSET_X + width <= window.innerWidth - MARGIN ? clientX + OFFSET_X : clientX - OFFSET_X - width;
  const y = clientY + OFFSET_Y + height <= window.innerHeight - MARGIN ? clientY + OFFSET_Y : clientY - OFFSET_Y - height;
  left.value = Math.min(Math.max(MARGIN, x), Math.max(MARGIN, window.innerWidth - MARGIN - width));
  top.value = Math.min(Math.max(MARGIN, y), Math.max(MARGIN, window.innerHeight - MARGIN - height));
}

/** 键盘聚焦（没有鼠标坐标）时退回条目自己的位置 */
function placeAtElement() {
  const anchor = root.value?.firstElementChild as HTMLElement | null;
  if (!anchor) return;
  const rect = anchor.getBoundingClientRect();
  place(rect.right - OFFSET_X, rect.top);
}

function show(event?: MouseEvent) {
  if (props.silent || (!props.defaultValue && !props.text)) return;
  const first = !visible.value;
  visible.value = true;
  if (event) {
    place(event.clientX, event.clientY);
    // 第一帧还没量到气泡尺寸，先按 0 尺寸摆一次，挂载后再按真实尺寸校正一遍
    if (first) void nextTick(() => place(event.clientX, event.clientY));
  } else if (first) {
    // 键盘聚焦（没有鼠标坐标）才退回条目位置；已经从鼠标那儿弹出来的就别再跳一下
    void nextTick(placeAtElement);
  }
}

function hide() {
  visible.value = false;
}

/** 离鼠标 / 焦点最近的那圈提示；`silent` 的壳不参与，让外层接管 */
function nearestHint(target: EventTarget | null): Element | null {
  return target instanceof Element ? target.closest('.cfg-hint:not([data-silent])') : null;
}

/** 事件是不是落在自己这一圈（内层非 silent 提示会自己接管） */
function owns(event: Event): boolean {
  return !props.silent && nearestHint(event.target) === root.value;
}

function onHover(event: MouseEvent) {
  if (!owns(event)) {
    if (visible.value) hide();
    return;
  }
  show(event);
}

/** 离开自己这圈就收起；移进嵌套提示时让内层接管 */
function onOut(event: MouseEvent) {
  if (props.silent) return;
  const to = event.relatedTarget;
  if (to instanceof Node && root.value?.contains(to)) {
    if (!(to instanceof Element) || nearestHint(to) === root.value) return;
  }
  hide();
}

function onFocus(event: FocusEvent) {
  if (!owns(event)) {
    if (visible.value) hide();
    return;
  }
  show();
}

function onFocusOut(event: FocusEvent) {
  if (props.silent) return;
  const to = event.relatedTarget;
  if (to instanceof Node && root.value?.contains(to)) {
    if (!(to instanceof Element) || nearestHint(to) === root.value) return;
  }
  hide();
}

/** 改窗口大小后夹边结果会变，直接收起，下次悬停重算 */
function onResize() {
  hide();
}

/** 滚动后固定定位的提示会停在旧位置，收起；离开窗口也收起，避免残留 */
function onScroll() {
  hide();
}

function onWindowBlur() {
  hide();
}

watch(
  () => props.silent,
  (value) => {
    if (value) hide();
  }
);

onMounted(() => {
  window.addEventListener('resize', onResize);
  window.addEventListener('blur', onWindowBlur);
  window.addEventListener('scroll', onScroll, true);
});
onBeforeUnmount(() => {
  window.removeEventListener('resize', onResize);
  window.removeEventListener('blur', onWindowBlur);
  window.removeEventListener('scroll', onScroll, true);
});
</script>

<template>
  <div
    ref="root"
    class="cfg-hint"
    :data-silent="silent || undefined"
    @mouseover="onHover"
    @mousemove="onHover"
    @mouseout="onOut"
    @focusin="onFocus"
    @focusout="onFocusOut"
  >
    <slot />
    <Teleport to="body">
      <div v-if="shown" ref="bubble" class="cfg-hint__stack" :style="{ left: `${left}px`, top: `${top}px` }">
        <div v-if="defaultValue" class="cfg-hint__box cfg-hint__box--value">{{ defaultValue }}</div>
        <div v-if="text" class="cfg-hint__box cfg-hint__box--text">{{ text }}</div>
      </div>
    </Teleport>
  </div>
</template>

<style scoped>
/* 不生成盒子：插槽里的条目仍然直接排进 `.cfg-grid` 的格子 */
.cfg-hint {
  display: contents;
}
</style>
