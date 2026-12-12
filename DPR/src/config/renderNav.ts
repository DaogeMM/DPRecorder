import { ref } from 'vue';

/**
 * 渲染页当前是不是 Rizline 谱面（格式由引擎按谱面内容判定，`RenderView` 同步过来，App.vue 只读）。
 *
 * Rizline 谱面包自己决定判定线、按键、演出，Phigros 那套「谱面」配置改了不生效，
 * 所以那组换成它自己的分区 `sec-rizline`；左栏 `renderGroups` 里的子项也要跟着换，
 * 否则点进去只会落到页面顶部（锚点不存在）。
 */
export const rizlineChartActive = ref(false);
