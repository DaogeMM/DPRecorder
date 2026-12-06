import { nextTick } from 'vue';
import { createRouter, createWebHistory } from 'vue-router';

import { useOnLoaded } from '../App.vue';
import { beginPageLoad } from '../pageLoad';

const onLoaded = useOnLoaded();

const router = createRouter({
  history: createWebHistory(import.meta.env.BASE_URL),
  // 视图全部懒加载：每个页面单独一个 chunk，首屏只下载当前页。
  // 切页时路由遮罩（`beginPageLoad`）已经把内容区盖上，等 chunk 到位再揭开。
  routes: [
    { path: '/', name: 'render', component: () => import('../RenderView.vue') },
    { path: '/batch', name: 'batch', component: () => import('../BatchView.vue') },
    // DPE 的「编辑窗口」：从谱面列表挑谱面，进到编辑界面（目前只有列表本身）。
    { path: '/chart-edit', name: 'chart-edit', component: () => import('../ChartEditView.vue') },
    // DPE 的「谱面修改」：谱面列表也在这页顶部（批量页开 `listOnly` + `scope: 'dpe'` 的那份嵌进去），
    // 所以不再单独给谱面列表开一条路由。
    { path: '/chart-mod', name: 'chart-mod', component: () => import('../ChartModView.vue') },
    // DPE 的「分数计算器」：导入一张谱面，按指定分数反推判定策略，写成新谱面包。
    { path: '/score-calc', name: 'score-calc', component: () => import('../ScoreCalcView.vue') },
    { path: '/bind', name: 'bind', component: () => import('../RPEView.vue') },
    { path: '/tasks', name: 'tasks', component: () => import('../TasksView.vue') },
    { path: '/noise', name: 'noise-player', component: () => import('../VideoNoiseView.vue') },
    { path: '/malody', name: 'malody-import', component: () => import('../MalodyImportView.vue') },
    { path: '/berry', name: 'berry-import', component: () => import('../BerryImportView.vue') },
    { path: '/pjsk', name: 'pjsk-import', component: () => import('../PjskImportView.vue') },
    { path: '/rizline', name: 'rizline-import', component: () => import('../RizlineImportView.vue') },
    { path: '/settings', name: 'settings', component: () => import('../SettingsView.vue') },
  ],
  scrollBehavior(_to, from, savedPosition) {
    return new Promise((resolve) => {
      onLoaded.value = () => {
        resolve(savedPosition ? savedPosition : { top: 0 });
      };
    });
  },
});

import { i18n } from '../main';
import { setTitle } from '../common';

// 每次导航先把内容区盖起来，等这一页自己的异步初始化结束（`finishPageLoad`）才揭开，
// 免得「先画一屏默认值、数据到了再跳一下」。见 `../pageLoad`。
// 原地重复导航（点的是当前这一页）不盖：那种情况下组件不会重建，没人会去揭开这层遮罩。
router.beforeEach((to, from) => {
  if (to.fullPath !== from.fullPath) beginPageLoad();
});

router.afterEach((to) => {
  nextTick(() => {
    const title = i18n.global.t('title-' + ((to.name as string | undefined | null) || 'default'));
    setTitle(title);
  });
});

export default router;
