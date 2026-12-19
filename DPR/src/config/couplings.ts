import type { RenderConfig } from '@/model';

/**
 * 「一个配置压住另一个」的换算：只在真正发渲染请求时调，返回一份副本，界面上的选择原样保留。
 *
 * 以前这些关系靠 `watch` 改别的字段（开拖影把背景关掉、开罗马音把中文关掉……），副作用会写进
 * 工作配置与预设 —— 刷新一次界面，被压掉的那项就回不来了。现在界面值只管显示，相关控件在
 * `fields.ts` 里灰掉，发给后端的才是这份按优先级算出来的生效值。
 *
 * - 拖影 / 鬼影压住背景与抗锯齿：它们画在一张单采样的累积缓冲上，背景会跟着残影拖出重影
 *   （鬼影则靠透明底保留上一帧），抗锯齿拿不到残影还会白算一遍。
 * - 鬼影效果靠每帧保留上一帧累积，整屏背景会把旧帧盖掉。
 * - 透明背景压住背景：引擎在透明背景下本来就不画背景，界面把背景项灰掉，生效值压成关。
 * - 强判定图的子项跟着总开关走（总开关关着时子项不生效）。
 * - 强制限幅、响度均衡只把最终数值卡进各自的合法范围，不写回界面上的音量。
 */
export function applyCouplings(config: RenderConfig): RenderConfig {
  const out: RenderConfig = { ...config };
  // 鬼影 / 拖影 / 透明背景互斥；界面已经互相关闭，这里兜底旧预设或直接传进来的组合
  if (out.ghostEffect) {
    out.preserveFramebuffer = false;
    out.transparentBg = false;
  } else if (out.preserveFramebuffer) {
    out.transparentBg = false;
  }
  if (out.preserveFramebuffer || out.ghostEffect) {
    out.renderBg = false;
    out.sampleCount = 1;
    out.fxaa = false;
  }
  if (out.transparentBg || out.ghostEffect) out.renderBg = false;
  if (out.roman) out.chinese = false;
  if (!out.aggressiveChart) {
    out.aggressiveNote = false;
    out.aggressiveParticle = false;
  }
  if (out.forceLimit) out.volumeSfx = Math.min(out.volumeSfx || 0, out.limitThreshold || 0);
  if (out.loudnessEqualization && (out.volumeMusic || 0) < 0.6) out.volumeMusic = 1.0;
  return out;
}
