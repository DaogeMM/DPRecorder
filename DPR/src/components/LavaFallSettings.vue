<script setup lang="ts">
// 「谱面进岩浆」设置面板。
//
// 结构与 `WaterScreenSettings.vue` 一致：面板的 13 个值由父组件 ConfigView 的 ref 通过
// v-model 提供，读写与保存仍走 ConfigView 的 applyConfig / buildConfig。
import { useI18n } from 'vue-i18n';

const { t } = useI18n();

import { RULES } from '../common';
// 这个**必须显式 import**：`<script setup>` 里没注册的 PascalCase 标签不会被当成组件。
// （「谱面进岩浆」那个开关画在三级菜单行 `PhiSubMenu` 的 `v-model` 上，所以本组件只需要 CfgField。）
import CfgField from './CfgField.vue';

const lavaFall = defineModel<boolean>('lavaFall', { required: true });
const lavaOpacity = defineModel<string>('lavaOpacity', { required: true });
const lavaFlowSpeed = defineModel<string>('lavaFlowSpeed', { required: true });
const lavaBlobSize = defineModel<string>('lavaBlobSize', { required: true });
const lavaLength = defineModel<string>('lavaLength', { required: true });
const lavaHp = defineModel<string>('lavaHp', { required: true });
const lavaBurnDelay = defineModel<string>('lavaBurnDelay', { required: true });
const lavaDamage = defineModel<string>('lavaDamage', { required: true });
const lavaDamageInterval = defineModel<string>('lavaDamageInterval', { required: true });
const lavaDeathTime = defineModel<string>('lavaDeathTime', { required: true });
const lavaDeathParticles = defineModel<string>('lavaDeathParticles', { required: true });
const lavaSfxVolume = defineModel<string>('lavaSfxVolume', { required: true });
const lavaSfxMax = defineModel<string>('lavaSfxMax', { required: true });
</script>

<template>
  <div class="cfg-grid">
    <!-- 总开关在三级菜单行（`PhiSubMenu` 的 `v-model`），关掉时整栏收起；
         `lavaFall` 仍由父组件 v-model 传进来，下面 12 个输入框的 `:disabled` 保留。 -->
    <CfgField :label="t('lava-opacity')"><v-text-field density="compact" hide-details="auto" :disabled="!lavaFall" :title="t('lava-opacity-tip')" v-model="lavaOpacity" type="number" :rules="[RULES.notEmpty, RULES.alpha01]"></v-text-field></CfgField>
    <CfgField :label="t('lava-flow-speed')"><v-text-field density="compact" hide-details="auto" :disabled="!lavaFall" :title="t('lava-flow-speed-tip')" v-model="lavaFlowSpeed" type="number" :rules="[RULES.notEmpty, RULES.positiveOrZero]"></v-text-field></CfgField>
    <CfgField :label="t('lava-blob-size')"><v-text-field density="compact" hide-details="auto" :disabled="!lavaFall" :title="t('lava-blob-size-tip')" v-model="lavaBlobSize" type="number" :rules="[RULES.notEmpty, RULES.positive]"></v-text-field></CfgField>
    <CfgField :label="t('lava-length')"><v-text-field density="compact" hide-details="auto" :disabled="!lavaFall" :title="t('lava-length-tip')" v-model="lavaLength" type="number" :rules="[RULES.notEmpty, RULES.positive]"></v-text-field></CfgField>
    <CfgField :label="t('lava-hp')"><v-text-field density="compact" hide-details="auto" :disabled="!lavaFall" :title="t('lava-hp-tip')" v-model="lavaHp" type="number" :rules="[RULES.notEmpty, RULES.positive]"></v-text-field></CfgField>
    <CfgField :label="t('lava-burn-delay')"><v-text-field density="compact" hide-details="auto" :disabled="!lavaFall" :title="t('lava-burn-delay-tip')" v-model="lavaBurnDelay" type="number" :rules="[RULES.notEmpty, RULES.positiveOrZero]"></v-text-field></CfgField>
    <CfgField :label="t('lava-damage')"><v-text-field density="compact" hide-details="auto" :disabled="!lavaFall" :title="t('lava-damage-tip')" v-model="lavaDamage" type="number" :rules="[RULES.notEmpty, RULES.positiveOrZero]"></v-text-field></CfgField>
    <CfgField :label="t('lava-damage-interval')"><v-text-field density="compact" hide-details="auto" :disabled="!lavaFall" :title="t('lava-damage-interval-tip')" v-model="lavaDamageInterval" type="number" :rules="[RULES.notEmpty, RULES.positive]"></v-text-field></CfgField>
    <CfgField :label="t('lava-death-time')"><v-text-field density="compact" hide-details="auto" :disabled="!lavaFall" :title="t('lava-death-time-tip')" v-model="lavaDeathTime" type="number" :rules="[RULES.notEmpty, RULES.positiveOrZero]"></v-text-field></CfgField>
    <CfgField :label="t('lava-death-particles')"><v-text-field density="compact" hide-details="auto" :disabled="!lavaFall" :title="t('lava-death-particles-tip')" v-model="lavaDeathParticles" type="number" :rules="[RULES.notEmpty, RULES.positiveOrZero]"></v-text-field></CfgField>
    <CfgField :label="t('lava-sfx-volume')"><v-text-field density="compact" hide-details="auto" :disabled="!lavaFall" :title="t('lava-sfx-volume-tip')" v-model="lavaSfxVolume" type="number" :rules="[RULES.notEmpty, RULES.alpha01]"></v-text-field></CfgField>
    <CfgField :label="t('lava-sfx-max')"><v-text-field density="compact" hide-details="auto" :disabled="!lavaFall" :title="t('lava-sfx-max-tip')" v-model="lavaSfxMax" type="number" :rules="[RULES.notEmpty, RULES.positive]"></v-text-field></CfgField>
  </div>
</template>
