/** 渲染页工作配置在 localStorage 里的键，渲染页读写与设置页重置共用。 */
export const WORKING_CONFIG_STORAGE_KEY = 'RenderView.Config';

/** 清除配置页的工作配置，下次进入渲染页按默认值重新初始化。 */
export function resetWorkingConfig() {
  localStorage.removeItem(WORKING_CONFIG_STORAGE_KEY);
}
