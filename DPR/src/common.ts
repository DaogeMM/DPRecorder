import { toast as sonnerToast } from 'vuetify-sonner';
import { invoke } from '@tauri-apps/api/core';
import { listen, type Event, type UnlistenFn } from '@tauri-apps/api/event';
import { getCurrentInstance, onBeforeUnmount, onScopeDispose } from 'vue';

import { i18n } from './main';

export function anyFilter() {
  return {
    name: i18n.global.t('any-filter'),
    extensions: ['*'],
  };
}

export function isString(s: unknown): s is string {
  return typeof s === 'string';
}

/** COMBO 的每个字母还能写成哪些字：大小写、全角、同形字。与后端 `validate_combo` 保持一致。 */
const COMBO_LETTERS: Record<string, string> = {
  c: 'C', C: 'C', 'с': 'C', 'С': 'C', 'ϲ': 'C', 'Ϲ': 'C', 'ⅽ': 'C', 'Ⅽ': 'C', 'ｃ': 'C', 'Ｃ': 'C',
  o: 'O', O: 'O', 'о': 'O', 'О': 'O', 'օ': 'O', 'Օ': 'O', 'ο': 'O', 'Ο': 'O', '0': 'O', 'ȯ': 'O', 'Ȯ': 'O', 'ό': 'O', 'Ό': 'O', 'ｏ': 'O', 'Ｏ': 'O',
  m: 'M', M: 'M', 'м': 'M', 'М': 'M', 'ⅿ': 'M', 'Ⅿ': 'M', 'ϻ': 'M', 'Ϻ': 'M', 'ｍ': 'M', 'Ｍ': 'M',
  b: 'B', B: 'B', 'в': 'B', 'В': 'B', 'ь': 'B', 'Ь': 'B', '8': 'B', 'Ɓ': 'B', 'β': 'B', 'Β': 'B', 'ｂ': 'B', 'Ｂ': 'B',
};

/** `combo` 这格文本是不是在冒充「COMBO」：大小写、全角、同形字、夹杂标点都算。
 *  `AUTOPLAY` / `RECORD` 是允许的写法（前者还是默认值），不算冒充。 */
function isComboText(value: string) {
  if (/^autoplay$/i.test(value) || /^record$/i.test(value)) return false;
  let folded = '';
  for (const ch of value) folded += COMBO_LETTERS[ch] ?? '';
  return folded === 'COMBO';
}

export const RULES = {
  notEmpty: (value: string) => value.trim().length > 0 || i18n.global.t('rules.not-empty'),
  notNull: (value: string) => (value != null) || i18n.global.t('rules.not-null'),
  int: (value: string) => (isNumeric(value) && Math.abs(Number(value) - Math.round(Number(value))) < 1e-4) || i18n.global.t('rules.int'),
  positive: (value: string) => (isNumeric(value) && Number(value) > 0) || i18n.global.t('rules.positive'),
  number: (value: string) => isNumeric(value) || i18n.global.t('rules.number'),
  positiveOrZero: (value: string) => (isNumeric(value) && Number(value) >= 0) || i18n.global.t('rules.positive'),
  positiveOrNull: (value: string | null) => (value == null || value == '' || (isNumeric(value) && Number(value) > 0)) || i18n.global.t('rules.positive'),
  alpha01: (value: string) => (isNumeric(value) && Number(value) >= 0 && Number(value) <= 1) || i18n.global.t('rules.alpha'),
  less10000: (value: string) => {
    if (isNumeric(value)) {
      if (Number(value) > 10000 && Number(value) < -10000) return i18n.global.t('rules.big');
    }
    return true;
  },
  less100: (value: string) => {
    if (isNumeric(value)) {
      if (Number(value) > 100 && Number(value) < -100) return i18n.global.t('rules.big');
    }
    return true;
  },
  less4000000000: (value: string) => {
    if (isNumeric(value)) {
      if (Number(value) > 4000000000 && Number(value) < -4000000000) return i18n.global.t('rules.big');
    }
    return true;
  },
  greater0_01: (value: string) => {
    if (isNumeric(value)) {
      if (Number(value) < 0.01 && Number(value) > -0.01) return i18n.global.t('rules.small');
    }
    return true;
  },
  nonSpaces: (value: string) => !/\s/.test(value) || i18n.global.t('rules.non-spaces'),
  notZero: (value: string) => (Number(value) != 0) || i18n.global.t('rules.not-zero'),
  notCOMBO: (value: string) => {
    if (value.length > 50) {
      return i18n.global.t('rules.long');
    }
    return !isComboText(value) || i18n.global.t('rules.not-combo');
  },
  hexColorOptional: (value: string) => {
    const val = value.trim();
    if (val === '') return true;
    const reg = /^#([0-9a-fA-F]{3}|[0-9a-fA-F]{6})$/;
    return reg.test(val) || i18n.global.t('rules.hex-color');
  }
};

export function isNumeric(num: any) {
  return (typeof num === 'number' || (typeof num === 'string' && num.trim() !== '')) && !isNaN(num as number);
}

export function setTitle(title: string) {
  document.title = title.length ? title + ' - Phi' : 'Phi';
}

/**
 * 监听窗口级事件（`tauri://drag-drop` 等），组件卸载时自动解绑。
 *
 * 不能写成 `onMounted(async () => { unlisteners.push(await listen(...)) })`：
 * 页面在 `listen` 返回前被切走时，稍后才拿到的监听不会进数组、也永远不会被解绑，
 * 之后在别的页面拖文件仍会触发这一页的处理（每访问过一页就多一个）。
 */
export function useWindowListen<T>(event: string, handler: (event: Event<T>) => void) {
  let unlisten: UnlistenFn | null = null;
  let disposed = false;
  const instance = getCurrentInstance();
  void listen<T>(event, (e) => {
    // 解绑是异步的：组件卸掉之后、unlisten 落地之前到达的事件直接丢掉
    if (disposed || instance?.isUnmounted) return;
    handler(e);
  }).then((fn) => {
    if (disposed) fn();
    else unlisten = fn;
  });
  const dispose = () => {
    if (disposed) return;
    disposed = true;
    unlisten?.();
    unlisten = null;
  };
  // 组件卸载走 onBeforeUnmount，比 setup 作用域的 onScopeDispose 更直接
  if (instance) onBeforeUnmount(dispose);
  else onScopeDispose(dispose);
}


export function toast(message: string, kind?: 'success' | 'info' | 'warning' | 'error') {
  sonnerToast(message, {
    duration: 2000,
    // 提示一律走同一个位置（`<v-sonner>` 的 `position="top-right"`）：贴着标题栏下沿从右边滑进来，
    // 不挡下方的列表与按钮。宽度按内容收（短消息就是一小条），最多撑到窗口的 95%，长错误也读得完。
    cardProps: {
      color: kind,
      // @ts-ignore
      style: 'width: max-content; max-width: 95vw; user-select: text;',
    },
  });
}

export function toastError(error: any) {
  console.error(error);
  const msg = error instanceof Error ? error.message : String(error);
  if (msg.length) toast(msg, 'error');
}

/**
 * 用系统默认浏览器打开外部链接。
 *
 * 为什么不直接用 `@tauri-apps/plugin-opener` 的 `openUrl()`：它在 Windows 上落到
 * `open` crate 的 `ShellExecuteExW`，而那里 `fMask = 0`、缺了 MSDN 要求的
 * `SEE_MASK_NOASYNC`；从没有消息循环的 Tauri 命令线程调用时，启动请求会被
 * **静默丢弃** —— 点了没反应、也不报错（表现为点击链接无法唤醒浏览器）。
 * Rust 侧 `open_external` 改成 `cmd /c start`，失败会把真实错误抛回来，
 * 这里统一弹成 toast，不再有静默失败。
 */
export async function openExternal(url: string) {
  try {
    await invoke('open_external', { url });
  } catch (e) {
    toastError(e);
  }
}
