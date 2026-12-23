import { inject, provide, type InjectionKey, type Ref } from 'vue';

import type { AppendantStatus } from '../appendant';

/** 配置页读取的附带资源包状态；渲染前异步取得，取得前按缺包处理。 */
const APPENDANT_STATUS: InjectionKey<Ref<AppendantStatus | null>> = Symbol('appendant-status');

export function provideAppendantStatus(status: Ref<AppendantStatus | null>) {
  provide(APPENDANT_STATUS, status);
}

export function useAppendantStatus(): Ref<AppendantStatus | null> | null {
  return inject(APPENDANT_STATUS, null);
}
