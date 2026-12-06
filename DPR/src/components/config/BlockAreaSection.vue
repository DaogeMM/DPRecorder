<script setup lang="ts">
import { toRefs } from 'vue';
import { useI18n } from 'vue-i18n';

import { RULES } from '../../common';
import { useConfigUi } from '../../config/uiContext';
import { DEFAULT_RENDER_CONFIG } from '../../model';

import CfgField from '../CfgField.vue';
import CfgSwitch from '../CfgSwitch.vue';
import PhiSection from '../PhiSection.vue';
import PhiSubMenu from '../PhiSubMenu.vue';

const { t } = useI18n();

// 分区组件：界面状态由 ConfigView 用 `provideConfigUi(ui)` 提供，这里取的是同一份 reactive 对象，
// 不复制、不重建 —— 抽出来只是让单个文件小一点，字段名与搬走之前完全一致。
const ui = useConfigUi();
if (!ui) throw new Error('BlockAreaSection 需要 ConfigView 提供的配置界面状态');
const {
  renderBlockArea, blockAreaLava, blockAreaNoiseBlotch, blockAreaDistort, blockAreaSpark, blockAreaHover,
  simplifiedBlockArea, directBlockHollow, simplifiedBlockAreaText, blockAreaReuse,
  blockAreaAlpha, blockAreaColor, simplifiedBlockAreaTextColor, simplifiedBlockAreaTextPaleColor,
  blockAreaReveal, blockAreaRevealCutouts, blockAreaRevealOutline, blockAreaRevealAlpha,
  blockAreaSwapActivation, blockAreaDrawOnTop, blockAreaIgnoreSkin,
  blockAreaDisplaceBlend, blockAreaNoiseRadius, blockAreaNoiseSmoothness, blockAreaNoiseEvoSpeed,
  blockAreaNoiseTint, blockAreaDisplaceStrength, blockAreaDisplaceSpeed, blockAreaPixelScale,
  blockAreaColorRadius, blockAreaColorBlur,
  blockAreaSparkColor, blockAreaSparkOpacity, blockAreaSparkHueShift, blockAreaSparkDisplace,
  blockAreaHoverRadius, blockAreaNormalColor, blockAreaDensity, blockAreaFillStrength,
  blockAreaEdgeNoise, blockAreaEdgeOpacity, blockAreaEdgeColor, blockAreaGlowIntensity,
  blockAreaGlowColor, blockAreaShineSpeed, blockAreaShineBrightness, blockAreaDisabledOpacity,
} = toRefs(ui);

</script>

<template>
  <PhiSection id="sec-block-area" :title="t('title.block-area')" v-model:gate="renderBlockArea" :gate-tip="t('render-block-area-tips')" :default-value="DEFAULT_RENDER_CONFIG.renderBlockArea">
    <!-- 本分区只剩噪域自己的参数：`blockAreaReveal`（噪域调试）与 `simplifiedBlockArea`
         （简化噪域）都是三级闸门行（勾选框只管开关，子项收进齿轮弹窗），其余是完整噪域的数值项。
         注：`blockAreaLava`（岩浆噪域）与 `blockAreaForcePosition`（强制定位）已搬到
         谱面组的「更多」（下面 `sec-more-chart`）；它们与「简化噪域」的互斥、
         对 `renderBlockArea` 的依赖都跟着一起走，没有改。
         另：上面三项（噪声斑点 / 噪域扭曲 / 噪域火花）**不再**因岩浆噪域而禁用或清零 ——
         岩浆噪域开启时由引擎按「有效值」忽略这三项（`DPS/dps/src/core/block_area/native/shader.rs`
         里 `set_fill_style` 的 `|| lava` / `&& !lava`）。 -->
    <div class="cfg-grid">
      <CfgSwitch field="blockAreaNoiseBlotch" v-model="blockAreaNoiseBlotch" />
      <CfgSwitch field="blockAreaDistort" v-model="blockAreaDistort" />
      <CfgSwitch field="blockAreaSpark" v-model="blockAreaSpark" />
      <CfgSwitch field="blockAreaHover" v-model="blockAreaHover" />
      <PhiSubMenu field="simplifiedBlockArea" :default-value="DEFAULT_RENDER_CONFIG.simplifiedBlockArea" id="sec3-simplified-block-area" :label="t('simplified-block-area')" :tip="t('simplified-block-area-tips')" :disabled="!renderBlockArea" v-model="simplifiedBlockArea">
        <div class="cfg-grid">
          <CfgSwitch field="directBlockHollow" v-model="directBlockHollow" />
          <CfgSwitch field="simplifiedBlockAreaText" v-model="simplifiedBlockAreaText" />
          <CfgSwitch field="blockAreaReuse" v-model="blockAreaReuse" />
          <CfgField field="blockAreaAlpha"><v-text-field density="compact" hide-details="auto" :disabled="!renderBlockArea" v-model="blockAreaAlpha" type="number" :rules="[RULES.notEmpty, RULES.alpha01]"></v-text-field></CfgField>
          <CfgField field="blockAreaColor"><v-textarea density="compact" hide-details="auto" rows="1" auto-grow :disabled="!renderBlockArea" v-model="blockAreaColor" :rules="[RULES.hexColorOptional]"></v-textarea></CfgField>
          <CfgField field="simplifiedBlockAreaTextColor"><v-textarea density="compact" hide-details="auto" rows="1" auto-grow :disabled="!renderBlockArea || !simplifiedBlockAreaText" v-model="simplifiedBlockAreaTextColor" :rules="[RULES.hexColorOptional]"></v-textarea></CfgField>
          <CfgField field="simplifiedBlockAreaTextPaleColor"><v-textarea density="compact" hide-details="auto" rows="1" auto-grow :disabled="!renderBlockArea || !simplifiedBlockAreaText" v-model="simplifiedBlockAreaTextPaleColor" :rules="[RULES.hexColorOptional]"></v-textarea></CfgField>
        </div>
      </PhiSubMenu>
      <!-- 「噪域调试」是一条三级闸门行：✅/❌ 就是 `blockAreaReveal`，镂空 / 描边 / 不透明度
           收进齿轮弹窗（只有开着、且分区启用时才有齿轮入口）。排在「简化噪域」之后。 -->
      <PhiSubMenu field="blockAreaReveal" :default-value="DEFAULT_RENDER_CONFIG.blockAreaReveal" id="sec3-block-area-reveal" :label="t('block-area-reveal')" :tip="t('block-area-reveal-tip')" v-model="blockAreaReveal" :disabled="!renderBlockArea">
        <div class="cfg-grid">
          <CfgSwitch field="blockAreaRevealCutouts" v-model="blockAreaRevealCutouts" />
          <CfgSwitch field="blockAreaRevealOutline" v-model="blockAreaRevealOutline" />
          <CfgField field="blockAreaRevealAlpha"><v-text-field v-model="blockAreaRevealAlpha" type="number" min="0" max="1" step="0.05" density="compact" :rules="[RULES.notEmpty, RULES.alpha01]" /></CfgField>
        </div>
      </PhiSubMenu>
      <!-- 「激活性对调」：把噪域「已生效 / 未生效」两种画法互换，原来实心的那段改用未生效的画法。 -->
      <CfgSwitch field="blockAreaSwapActivation" v-model="blockAreaSwapActivation" />
      <!-- 噪域置于着色器上层 / 忽略谱面噪域皮肤：与「噪域调试」同属噪域叠画方式，排在它后面。 -->
      <CfgSwitch field="blockAreaDrawOnTop" v-model="blockAreaDrawOnTop" />
      <CfgSwitch field="blockAreaIgnoreSkin" v-model="blockAreaIgnoreSkin" />
      <!-- 文本框按功能分组，组的顺序与上面的勾选框一致：噪声斑点 → 噪域扭曲 → 噪域火花 →
           噪域悬停，最后是不挂勾选框的外观项。 -->
      <!-- 噪声斑点：往填充色里混的那层噪声（shader 里就是 `_DisplaceBlendIntensity` 这一项），
           跟着是噪声纹理的采样与演化、亮部着色。 -->
      <CfgField field="blockAreaDisplaceBlend"><v-text-field density="compact" hide-details="auto" :disabled="!renderBlockArea || !blockAreaDistort" v-model="blockAreaDisplaceBlend" type="number" :rules="[RULES.notEmpty, RULES.positiveOrZero]"></v-text-field></CfgField>
      <CfgField field="blockAreaNoiseRadius"><v-text-field density="compact" hide-details="auto" :disabled="!renderBlockArea" v-model="blockAreaNoiseRadius" type="number" :rules="[RULES.notEmpty, RULES.positiveOrZero]"></v-text-field></CfgField>
      <CfgField field="blockAreaNoiseSmoothness"><v-text-field density="compact" hide-details="auto" :disabled="!renderBlockArea" v-model="blockAreaNoiseSmoothness" type="number" :rules="[RULES.notEmpty, RULES.positive]"></v-text-field></CfgField>
      <CfgField field="blockAreaNoiseEvoSpeed"><v-text-field density="compact" hide-details="auto" :disabled="!renderBlockArea" v-model="blockAreaNoiseEvoSpeed" type="number" :rules="[RULES.notEmpty, RULES.positiveOrZero]"></v-text-field></CfgField>
      <CfgField field="blockAreaNoiseTint"><v-textarea density="compact" hide-details="auto" rows="1" auto-grow :disabled="!renderBlockArea" v-model="blockAreaNoiseTint" :rules="[RULES.hexColorOptional]"></v-textarea></CfgField>
      <!-- 噪域扭曲：把场景采样推开的那几项（位移幅度、流速、颗粒大小、取色距离与取色模糊）。 -->
      <CfgField field="blockAreaDisplaceStrength"><v-text-field density="compact" hide-details="auto" :disabled="!renderBlockArea" v-model="blockAreaDisplaceStrength" type="number" :rules="[RULES.notEmpty, RULES.positiveOrZero]"></v-text-field></CfgField>
      <CfgField field="blockAreaDisplaceSpeed"><v-text-field density="compact" hide-details="auto" :disabled="!renderBlockArea" v-model="blockAreaDisplaceSpeed" type="number" :rules="[RULES.notEmpty, RULES.positiveOrZero]"></v-text-field></CfgField>
      <CfgField field="blockAreaPixelScale"><v-text-field density="compact" hide-details="auto" :disabled="!renderBlockArea" v-model="blockAreaPixelScale" type="number" :rules="[RULES.notEmpty, RULES.positive]"></v-text-field></CfgField>
      <CfgField field="blockAreaColorRadius"><v-text-field density="compact" hide-details="auto" :disabled="!renderBlockArea || !blockAreaDistort" v-model="blockAreaColorRadius" type="number" :rules="[RULES.notEmpty, RULES.positiveOrZero]"></v-text-field></CfgField>
      <CfgField field="blockAreaColorBlur"><v-text-field density="compact" hide-details="auto" :disabled="!renderBlockArea" v-model="blockAreaColorBlur" type="number" :rules="[RULES.notEmpty, RULES.positiveOrZero]"></v-text-field></CfgField>
      <!-- 噪域火花：颜色、密度与亮度、沿噪声的色相抖动、采样缩放。 -->
      <CfgField field="blockAreaSparkColor"><v-textarea density="compact" hide-details="auto" rows="1" auto-grow :disabled="!renderBlockArea || !blockAreaSpark" v-model="blockAreaSparkColor" :rules="[RULES.hexColorOptional]"></v-textarea></CfgField>
      <CfgField field="blockAreaSparkOpacity"><v-text-field density="compact" hide-details="auto" :disabled="!renderBlockArea || !blockAreaSpark" v-model="blockAreaSparkOpacity" type="number" :rules="[RULES.notEmpty, RULES.positiveOrZero]"></v-text-field></CfgField>
      <CfgField field="blockAreaSparkHueShift"><v-text-field density="compact" hide-details="auto" :disabled="!renderBlockArea || !blockAreaSpark" v-model="blockAreaSparkHueShift" type="number" :rules="[RULES.notEmpty, RULES.positiveOrZero]"></v-text-field></CfgField>
      <CfgField field="blockAreaSparkDisplace"><v-text-field density="compact" hide-details="auto" :disabled="!renderBlockArea || !blockAreaSpark" v-model="blockAreaSparkDisplace" type="number" :rules="[RULES.notEmpty, RULES.positiveOrZero]"></v-text-field></CfgField>
      <!-- 噪域悬停：只有光晕半径一项。 -->
      <CfgField field="blockAreaHoverRadius"><v-text-field density="compact" hide-details="auto" :disabled="!renderBlockArea || !blockAreaHover" v-model="blockAreaHoverRadius" type="number" :rules="[RULES.notEmpty, RULES.positiveOrZero]"></v-text-field></CfgField>
      <!-- 噪域外观（没有对应勾选框）：整体配色、掩码粒度、填充、边界 / 辉光 / 流光、未激活块不透明度。
           三个颜色留空 = 官方色（边界与辉光仍跟着「噪域颜色」的色相旋转）。 -->
      <CfgField field="blockAreaNormalColor"><v-textarea density="compact" hide-details="auto" rows="1" auto-grow :disabled="!renderBlockArea" v-model="blockAreaNormalColor" :rules="[RULES.hexColorOptional]"></v-textarea></CfgField>
      <CfgField field="blockAreaDensity"><v-text-field density="compact" hide-details="auto" :disabled="!renderBlockArea" v-model="blockAreaDensity" type="number" :rules="[RULES.notEmpty, RULES.positive]"></v-text-field></CfgField>
      <CfgField field="blockAreaFillStrength"><v-text-field density="compact" hide-details="auto" :disabled="!renderBlockArea || blockAreaLava" v-model="blockAreaFillStrength" type="number" :rules="[RULES.notEmpty, RULES.positiveOrZero]"></v-text-field></CfgField>
      <CfgField field="blockAreaEdgeNoise"><v-text-field density="compact" hide-details="auto" :disabled="!renderBlockArea" v-model="blockAreaEdgeNoise" type="number" :rules="[RULES.notEmpty, RULES.positiveOrZero]"></v-text-field></CfgField>
      <CfgField field="blockAreaEdgeOpacity"><v-text-field density="compact" hide-details="auto" :disabled="!renderBlockArea" v-model="blockAreaEdgeOpacity" type="number" :rules="[RULES.notEmpty, RULES.alpha01]"></v-text-field></CfgField>
      <CfgField field="blockAreaEdgeColor"><v-textarea density="compact" hide-details="auto" rows="1" auto-grow :disabled="!renderBlockArea" v-model="blockAreaEdgeColor" :rules="[RULES.hexColorOptional]"></v-textarea></CfgField>
      <CfgField field="blockAreaGlowIntensity"><v-text-field density="compact" hide-details="auto" :disabled="!renderBlockArea" v-model="blockAreaGlowIntensity" type="number" :rules="[RULES.notEmpty, RULES.positiveOrZero]"></v-text-field></CfgField>
      <CfgField field="blockAreaGlowColor"><v-textarea density="compact" hide-details="auto" rows="1" auto-grow :disabled="!renderBlockArea" v-model="blockAreaGlowColor" :rules="[RULES.hexColorOptional]"></v-textarea></CfgField>
      <CfgField field="blockAreaShineSpeed"><v-text-field density="compact" hide-details="auto" :disabled="!renderBlockArea" v-model="blockAreaShineSpeed" type="number" :rules="[RULES.notEmpty, RULES.positiveOrZero]"></v-text-field></CfgField>
      <CfgField field="blockAreaShineBrightness"><v-text-field density="compact" hide-details="auto" :disabled="!renderBlockArea" v-model="blockAreaShineBrightness" type="number" :rules="[RULES.notEmpty, RULES.positiveOrZero]"></v-text-field></CfgField>
      <CfgField field="blockAreaDisabledOpacity"><v-text-field density="compact" hide-details="auto" :disabled="!renderBlockArea" v-model="blockAreaDisabledOpacity" type="number" :rules="[RULES.notEmpty, RULES.alpha01]"></v-text-field></CfgField>
    </div>
  </PhiSection>
</template>
