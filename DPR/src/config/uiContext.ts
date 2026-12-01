import { inject, provide, type InjectionKey } from 'vue';

import type { UiState } from './types';

/**
 * 界面状态树。控件（CfgSwitch / CfgField）的可用性判断写在 fields.ts 的 `enabled` 里，
 * 那里拿到的是整棵界面状态，所以 ConfigView 把自己的 `ui` 用 provide 发给下游控件；
 * 单独用控件的地方（其它设置页）没有 provider，`useConfigUi()` 返回 null，控件就退回自己传的 `disabled`。
 */
const CONFIG_UI: InjectionKey<UiState> = Symbol('config-ui');

export function provideConfigUi(ui: UiState) {
  provide(CONFIG_UI, ui);
}

export function useConfigUi(): UiState | null {
  return inject(CONFIG_UI, null);
}
