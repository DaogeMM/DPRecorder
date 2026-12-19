<script setup lang="ts">
// 谱面 / 视频横幅的空态：左上角常驻格式标签，中间一行拖放提示。
// 所有需要拖放的页面共用这一份，保证高度、字号和水平垂直居中一致。
defineProps<{
  /** 左上角的格式标签（如「Phigros 谱面」「视频文件」），点击后清掉已导入内容 */
  format?: string;
  /** 中间的拖放提示文案 */
  hint: string;
}>();

const emit = defineEmits<{
  (e: 'clear'): void;
}>();
</script>

<template>
  <div class="hero-empty">
    <button v-if="format" type="button" class="hero-empty__format" @click.stop="emit('clear')">{{ format }}</button>
    <span class="hero-empty__hint">{{ hint }}</span>
  </div>
</template>

<style scoped>
.hero-empty {
  position: relative;
  display: flex;
  align-items: center;
  justify-content: center;
  min-height: 96px;
  padding: var(--phi-space-5);
  overflow: hidden;
  background: var(--phi-bg-layer-2);
}

.hero-empty__format {
  position: absolute;
  top: 0;
  left: 0;
  z-index: 2;
  padding: 3px 8px;
  border: 0;
  background: color-mix(in srgb, var(--phi-bg-layer-3) 88%, transparent);
  color: var(--phi-label-caption);
  font-family: inherit;
  font-size: 0.68rem;
  line-height: 1.35;
  letter-spacing: 0.04em;
  white-space: nowrap;
  cursor: pointer;
}

.hero-empty__format:hover {
  color: var(--phi-label-primary);
}

.hero-empty__hint {
  font-size: 0.95rem;
  line-height: 1;
  text-align: center;
  color: var(--phi-label-caption);
}
</style>
