/**
 * 字段名与界面文案键的换算。
 *
 * 约定：`renderNote` 这条配置的标题键是 `render-note`、提示键是 `render-note-tip`，
 * 所以控件只写 `field="renderNote"` 就能拿到文案；只有键名对不上（`particle` 对应
 * `render-particle`）时才在 fields.ts 里写 `label` / `tip` 覆盖。
 */
export function kebab(key: string) {
  return key.replace(/[A-Z]/g, (m) => `-${m.toLowerCase()}`);
}
