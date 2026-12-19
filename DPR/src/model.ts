import { invoke } from '@tauri-apps/api/core';
import defaults from './config/defaults.json';

export interface ChartInfo {

  name: string;
  difficulty: string;
  lvl: number;
  diff: string;
  charter: string;
  composer: string;
  illustrator: string;

  chart: string;
  /** 引擎判定的谱面格式（`rpe` / `pec` / `pgr` / `pbc` / `rizline`），由后端读谱面内容得出。
   *  界面靠它决定显示哪套谱面配置；查询串带来的旧 info 可能没有这个字段。 */
  format?: string | null;
  music: string;
  illustration: string;
  unlockVideo: string;

  previewStart: number;
  previewEnd: number | null;
  aspectRatio: number;
  forceAspectRatio: boolean;
  backgroundDim: number;
  lineLength: number;
  offset: number;
  tip: string | null;
  tags: string[];

  intro: string,

  holdPartialCover: boolean;
  negativeLengthHold: boolean;
  noteUniformScale: boolean;
  scoreTotal: number;
  holdParticleIntervalRatio: number;
  foldAnimation: boolean;
}

export type TaskStatus =
  | {
      type: 'null';
    }
  | {
      type: 'pending';
    }
  | {
      type: 'loading';
    }
  | {
      type: 'mixing';
    }
  | {
      type: 'mixing_sfx';
      progress: number;
    }
  | {
      type: 'rendering';
      progress: number;
      fps: number;
      estimate: number;
    }
  | {
      type: 'paused';
      progress: number;
    }
  | {
      type: 'done';
      duration: number;
      output: string;
    }
  | {
      type: 'canceled';
      output: string;
    }
  | {
      type: 'failed';
      output: string;
    };

export type TaskKind = 'render' | 'frames';

export interface Task {
  id: number;
  kind: TaskKind;
  name: string;
  output: string;
  path: string;
  info: ChartInfo;
  config: RenderConfig;
  cover: string;
  status: TaskStatus;
}

/**
 * 前端侧的渲染配置（camelCase）。必须和后端 `src-tauri/src/render.rs` 的 `RenderConfig` 逐字段对应：
 * `ConfigView.vue` 的 `buildConfig()` 会把这里的值 JSON 序列化后交给 `post_render`，
 * 后端用 `#[serde(rename_all = "camelCase", default)]` 反序列化。
 *
 * ---------- 新增 / 修改一个渲染参数时的完整步骤（漏一处就会出现「界面有、渲染不认」或反之） ----------
 * 1. 本接口加字段 + 下面 `DEFAULT_RENDER_CONFIG` 加默认值。默认值**必须和后端
 *    `impl Default for RenderConfig` 一致**，否则界面显示的默认值和命令行直接渲染的默认值会不同。
 * 2. `src/components/ConfigView.vue` 四处：顶部按分区加 `ref(DEFAULT_RENDER_CONFIG.xxx)`；
 *    `buildConfig()` 里输出（数字 / 字符串要转换，例 `parseFloat(String(x))`）；
 *    `applyConfig()` 里读回（例 `String(config.xxx)`）；模板在对应分区加控件
 *    （输入框 `class="mx-2"`，勾选用 `TipCheck` 或 `<v-checkbox>`，并放进该区块的勾选行）。
 * 3. 若它是某个开关的下级，控件加 `:disabled="..."`，表达式要写**整条上级链**
 *    （例 `!renderBg || !renderBgDim` —— 上级被禁用后它自己的值仍然留着），并在 `ConfigView.vue`
 *    开头那段「高级页: 功能之间的先后关系」注释里登记；上级与下级要联动时写进 `config/couplings.ts`
 *    的 `applyCouplings()`，界面值不改、只在发渲染请求时换算。
 * 4. i18n：界面只有简体中文，标签键加在 `src/locales/zh-CN/config.json`（漏了会显示字面量 key）；
 *    提示键照邻居的写法（有的叫 `-tip`、有的叫 `-tips`）。
 * 5. 后端步骤见 `src-tauri/src/render.rs` 里 `RenderConfig` 结构体上方的注释（字段 / `to_config()` /
 *    `impl Default` / `src-tauri/config.toml` 与 dev 运行时读的 exe 同目录 `config.toml`）。
 *    只有 DPS 渲染真的要用到这个值时才改它（`DPS/dps/src/config.rs` 加字段并在 `core/` 里读）。
 * 6. 改完跑 `& .\node_modules\.bin\vue-tsc.CMD --noEmit -p tsconfig.app.json --composite false`
 *    （本仓库没有测试套件；`pnpm type-check` 在没有 TTY 的环境里会因 `ERR_PNPM_ABORTED_REMOVE_MODULES_DIR_NO_TTY` 中止）。
 */
export interface RenderConfig {
  resolution: number[];
  /** 渲染分辨率倍率：按比例降采样（0.25~1.0），1 = 原样；与「低分辨率模式」互斥时以 0.5 为准 */
  renderScale: number;
  endingLength: number;
  renderLoading: boolean;
  hires: boolean;
  chartDebugLine: number;
  /** 判定线调试文本显示哪些项，逗号分隔（取值见 dps 的 `core::line` 里拼文本的地方） */
  chartDebugLineFields: string;
  chartDebugNote: number;
  /** 按键调试文本显示哪些项，逗号分隔（取值见 dps 的 `core::note::debug_note_text`） */
  chartDebugNoteFields: string;
  /** 「界面调试」：在界面上叠一行调试文本（目前只有「按键数量」） */
  chartDebugUi: boolean;
  /** 界面调试文本的中心锚点：X 按画面半宽、Y 按画面半高，0 为画面中心、1 为边缘，Y 向上为正 */
  chartDebugUiAnchorX: number;
  chartDebugUiAnchorY: number;
  /** 界面调试文本的字号（dps 的 `Ui::text` 单位） */
  chartDebugUiSize: number;
  /** 界面调试文本的不透明度，0~1 */
  chartDebugUiAlpha: number;
  /** 「按键数量」总开关：`Note: 已判定 / 总数` 那一段 */
  chartDebugUiNoteCount: boolean;
  /** 「按键数量」里各键型的分类计数（拼在 Note 后面的括号里） */
  chartDebugUiTap: boolean;
  chartDebugUiHold: boolean;
  chartDebugUiFlick: boolean;
  chartDebugUiDrag: boolean;
  /** 「实时 BPM」：显示最近一次判定的按键时刻的 BPM 与整谱范围 */
  chartDebugUiBpm: boolean;
  /** 「实时 BPM 染色」：把非主流 BPM 的按键染成按 BPM 区分的深色，并在按键下方标出 BPM */
  chartDebugUiBpmColor: boolean;
  /** 「实时 BPM 染色」的 BPM 文本离按键中心向下多少 */
  chartDebugUiBpmTextOffset: number;
  /** 「实时 BPM 染色」的 BPM 文本字号 */
  chartDebugUiBpmTextSize: number;
  chartRatio: number;
  effectChartInput: boolean;
  allGood: boolean;
  allBad: boolean;
  /** 「落点模拟」：AUTOPLAY 下长条按下时把落点钉在按键当时的中心，之后判定照着这个固定落点
   *  模拟真实手感（落点移出判定范围并持续一小会儿就会断连），不再是无条件 Perfect。 */
  touchSim: boolean;
  /** 「落点宽度」：落点的半径（谱面坐标，画成半透明蓝色球）。0 = 跟随判定范围。 */
  touchSimWidth: number;
  fps: number;
  hardwareAccel: boolean;
  /** 高性能模式：勾选后渲染时尽量把工作交给 GPU（高能显卡偏好 + 帧读回翻转省掉 ffmpeg 的 CPU vflip）。
   *  只影响渲染怎么跑，不改画面；默认关闭（关闭时渲染结果与从前逐字节一致）。
   *  **勾选框不在这一页**（控件在设置页，值存 app 配置 `config.toml`）：
   *  这里保留字段是因为渲染配置本身仍能表达它，CLI 与 `post_render` 注入都走它。 */
  highPerformance: boolean;
  hevc: boolean;
  mpeg4: boolean;
  customEncoder: string | null;
  dynamicBitrateControl: boolean;
  bitrate: string;

  aggressiveChart: boolean;
  aggressiveNote: boolean;
  aggressiveParticle: boolean;
  challengeColor: string;
  challengeRank: number;
  noteScale: number;
  /** 默认皮肤使用描边版按键，关闭后改用原版 */
  noteOutline: boolean;
  /** 按键不透明度：乘在按键的 alpha 上，长按条、贴图、文字一起变。1 = 原样，0 = 完全看不见 */
  noteAlpha: number;
  /** TAP 不透明度：只压暗 TAP 的贴图，其余键型、判定范围与判定规则都不受影响。1 = 原样，0 = 完全看不见 */
  tapAlpha: number;
  /** HOLD 不透明度：只压暗 HOLD 的头尾与条身（条身还要再乘长按条透明度）。1 = 原样，0 = 完全看不见 */
  holdAlpha: number;
  /** FLICK 不透明度：只压暗 FLICK 的贴图。1 = 原样，0 = 完全看不见 */
  flickAlpha: number;
  /** DRAG 不透明度：只压暗 DRAG 的贴图，其余键型、判定范围与判定规则都不受影响。1 = 原样，0 = 完全看不见 */
  dragAlpha: number;
  /** 长按条本体不透明度：只压暗条身，头尾端帽保持原样；曲线 / 扫线 / 旋转式长条整条一起变。1 = 原样，0 = 完全看不见 */
  holdBodyAlpha: number;
  /** 长按条宽度倍率：整条（条身、头尾与噪域方块）一起加宽。1 = 原样 */
  holdWidthScale: number;
  /** 按键分片抗拉伸：只在按键被横向拉伸时生效，端帽与 FLICK 图标保持原比例；长按条宽度不算拉伸 */
  noteSplitStretch: boolean;
  particle: boolean;
  particleSquare: boolean;
  /** 打击特效随机反转：按概率把打击特效贴图做中心对称翻转（同时左右 + 上下，等价于把贴图转 180°）；只作用于 Tap / Drag / Flick，Hold 不翻 */
  hitFxRandomFlip: boolean;
  /** 打击特效随机反转的概率（0~1）：每颗打击特效粒子各自按它决定翻不翻，0 = 永不翻转 */
  hitFxRandomFlipChance: number;
  /** 打击特效跟随按键旋转：开着时打击特效贴图跟着按键的判定线旋转角一起转 */
  hitFxFollowRotation: boolean;
  /** 打击特效大小倍率：叠在资源包与「Rr」的值之上。1 = 原样 */
  hitFxScale: number;
  /** 打击特效不透明度：乘在打击特效染色的 alpha 上。1 = 原样，0 = 完全看不见 */
  hitFxAlpha: number;
  /** 打击特效不透明度 · TAP：只压暗 TAP 的打击特效。1 = 原样，0 = 完全看不见 */
  hitFxAlphaTap: number;
  /** 打击特效不透明度 · DRAG。1 = 原样 */
  hitFxAlphaDrag: number;
  /** 打击特效不透明度 · HOLD（头、尾与持续粒子同一条透明度） */
  hitFxAlphaHold: number;
  /** 打击特效不透明度 · FLICK */
  hitFxAlphaFlick: number;
  /** 打击特效染色 · TAP（#RRGGBB，留空 = 跟随资源包 / 「打击特效染色」） */
  hitFxColorTap: string;
  /** 打击特效染色 · DRAG（留空 = 跟随资源包 / 「打击特效染色」） */
  hitFxColorDrag: string;
  /** 打击特效染色 · HOLD（留空 = 跟随资源包 / 「打击特效染色」） */
  hitFxColorHold: string;
  /** 打击特效染色 · FLICK（留空 = 跟随资源包 / 「打击特效染色」） */
  hitFxColorFlick: string;
  /** 正弦轨迹：按键整体一直上下跳动（纯视觉，不影响判定），轨迹是正弦 A · sin(ω t + φ) */
  noteBounce: boolean;
  /** 正弦轨迹的 A：幅度，世界单位，1 = 屏幕半高 */
  noteBounceAmplitude: number;
  /** 正弦轨迹的 ω：角频率（rad/s） */
  noteBounceOmega: number;
  /** 正弦轨迹的 φ：相位（弧度） */
  noteBouncePhase: number;
  /** 正弦轨迹的整体绝对值：打开后取 |sin|，只朝一个方向跳 */
  noteBounceAbsolute: boolean;
  /** 卡顿变速：全谱按固定周期「停一下、再窜一下」，改滚动速度曲线（不是纯视觉） */
  stutterSpeed: boolean;
  /** 卡顿变速的周期（秒）：每段「冻结 + 冲刺」的总长，0.2 = 每秒 5 闪 */
  stutterSpeedInterval: number;
  /** 卡顿变速每周期里冻结的比例（0~0.99）：前 80% 停住，后 20% 冲刺 */
  stutterSpeedFreeze: number;
  /** 谱面倒放：整张谱面与音乐都从结尾往开头放，按键的落点不变（进度条倒转、分数改为扣分） */
  reverse: boolean;
  playerAvatar: string | null;
  playerName: string;
  playerRks: number | null;
  sampleCount: number;
  fxaa: boolean;
  resPackPath: string | null;
  speed: number;
  volumeMusic: number;
  volumeSfx: number;
  /** 「声道设定」：音乐左/右声道增益（1 = 原样，0 = 该声道静音）。 */
  musicLeftGain: number;
  musicRightGain: number;
  /** 「声道设定」：按键音左/右声道增益（含义同上）。 */
  sfxLeftGain: number;
  sfxRightGain: number;
  /** 「分离音轨」：音乐（含结尾曲）与按键音各一条音轨（0 = 音乐、1 = 按键音）。 */
  separateTracks: boolean;
  /** 「立体按键」：按按键判定时的横向位置把打击音偏向对应声道；只影响成片。 */
  stereoHit: boolean;
  watermark: string;
  notecolor: string;
  rrHitFxColor: string;
  rrHitFxScale: number;
  rrHitFxSpeed: number;
  hitcolor: string;
  linecolor: string;
  roman: boolean;
  chinese: boolean;
  combo: string;
  lvl: number;
  diff: string;
  difficulty: string;
  judgeOffset: number;
  forceLimit: boolean;
  limitThreshold: number;
  loudnessEqualization: boolean;
  audioMixOptimization: boolean;
  fileNameFormat: string;

  renderLine: boolean;
  renderLineExtra: boolean;
  hideNotesOnNegativeLineAlpha: boolean;
  renderNote: boolean;
  /** 「噪域按键」：按键改用噪域材质渲染（默认关） */
  noiseNote: boolean;
  /** 「噪域按键」的染色：勾了就把按键那块噪域方块按按键类型上色（Tap 蓝 / Drag 黄 / Flick 红 / Hold 灰蓝），再乘上按键自己的颜色（默认关） */
  noiseNoteTint: boolean;
  /** 「噪域判定线」：判定线改用噪域材质渲染，只对线段判定线生效（默认关） */
  noiseLine: boolean;
  /** 「噪域判定线」的染色：勾了就把判定线那块噪域方块染成这条判定线自己的颜色（默认关） */
  noiseLineTint: boolean;
  renderDoubleHint: boolean;
  /** 待判按键：把最近一个将要判定的按键染色再画一遍（画在噪域之上）。 */
  renderPendingNote: boolean;
  /** 待判按键染色用的 rgb（0~1），默认红色 */
  pendingNoteColor: [number, number, number];
  renderUiPause: boolean;
  renderUiName: boolean;
  renderUiLevel: boolean;
  renderUiDifficulty: boolean;
  renderUiScore: boolean;
  renderUiCombo: boolean;
  renderUiBar: boolean;
  /** Milthm UI：游玩界面换成 Milthm 的外观（HUD、圆形按键、判定线柔光、背景压暗、噪声命中特效）。 */
  renderUiMilthm: boolean;
  /** Milthm UI的打击特效大小倍率：命中圈直径与散射细条粗细一起乘，1 = 参考工程原大小。 */
  milthmHitFxScale: number;
  /** Milthm UI的粒子散射范围倍率：细条飞出的距离与下沉量一起乘，1 = 参考工程原距离。 */
  milthmHitFxRange: number;
  /** Milthm UI的长条特效间隔（秒）：按住期间每隔这么久放一次散射粒子，参考工程是 0.01。 */
  milthmHoldFxInterval: number;
  /** Milthm UI的散射粒子大小倍率：在「打击特效大小」之外再乘一次细条粗细，只影响细条。 */
  milthmScatterSize: number;
  /** 颠倒界面 · 谱面：谱面相对屏幕的水平中线镜像（判定线、按键、噪域、打击特效一起）。 */
  flipChart: boolean;
  /** 颠倒界面 · 界面：分数 / 连击 / 曲名 / 难度等界面元素原地转 180°（位置不变）。 */
  flipUi: boolean;
  /** 镜像角度：按给定角度（度，自动对 360 取余）镜像谱面；0 表示不镜像，叠加在 flip 之后。 */
  mirrorAngle: number;
  /* ---------- 「雪降SP」特殊演出的调试参数 ----------
   * 演出本身由输入谱面的文件名强制开启（不是配置项，这里没有对应的开关），
   * 下面这些只影响观感，正常出片不用动。 */
  /** 伪装谱面的音符数：分数按 `combo / 这个数 × 总分` 算 */
  xuejiangSpFakeNotes: number;
  /** 伪装阶段进度条按音乐时间匀速走满所需的秒数（120 秒时 240 COMBO 处约 0.72） */
  xuejiangSpFakeBarSeconds: number;
  /** 揭开伪装的 COMBO 数 */
  xuejiangSpBurstCombo: number;
  /** 分数倒滚窗口的倍率（1 = 滚到下一个音符判定的那一刻） */
  xuejiangSpRollScale: number;
  /** 伪装阶段右下角的难度文本 */
  xuejiangSpDiffFake: string;
  /** 揭开伪装后右下角的难度文本 */
  xuejiangSpDiffReal: string;
  /** 音量进度条的归一化分位（0~1） */
  xuejiangSpVolumePercentile: number;
  /** 音量进度条响应的指数（1 = 线性，2 = 平方） */
  xuejiangSpVolumeGamma: number;
  /** 音量进度条的平滑时间常数（秒） */
  xuejiangSpVolumeSmooth: number;
  /** 连击数换成表情的第一次判定时刻（秒） */
  xuejiangSpFaceHitStart: number;
  /** 表情轮次的间隔（秒） */
  xuejiangSpFacePeriod: number;
  /** 表情一共几轮（0 = 不显示） */
  xuejiangSpFaceRounds: number;
  /** 每轮从「展示」到判定提前多少秒开始 */
  xuejiangSpFaceLeadShow: number;
  /** 每轮从「开始滚动」到判定提前多少秒开始 */
  xuejiangSpFaceLeadRoll: number;
  /** 音符刚出现时连击数位置的表情 */
  xuejiangSpFaceTextShow: string;
  /** 音符开始滚动时连击数位置的表情 */
  xuejiangSpFaceTextRoll: string;
  /** 音符被判定时连击数位置的表情 */
  xuejiangSpFaceTextHit: string;
  /** 「报应SP」界面左上角 WOW! 贴图的高度 */
  baoyingSpWowHeight: number;
  /** 「报应SP」界面 WOW! 贴图向右的偏移 */
  baoyingSpWowOffsetX: number;
  /** 「报应SP」界面 WOW! 贴图向下的偏移 */
  baoyingSpWowOffsetY: number;
  /** 「报应SP」界面左下角曲名贴图的高度 */
  baoyingSpTitleHeight: number;
  /** 「报应SP」界面曲名贴图向右的偏移 */
  baoyingSpTitleOffsetX: number;
  /** 「报应SP」界面曲名贴图向下的偏移 */
  baoyingSpTitleOffsetY: number;
  /** 「报应SP」界面右上角分数向右的偏移 */
  baoyingSpScoreOffsetX: number;
  /** 「报应SP」界面右上角分数向下的偏移 */
  baoyingSpScoreOffsetY: number;
  /** 「报应SP」界面右上角分数单个数字的高度 */
  baoyingSpScoreHeight: number;
  /** 「报应SP」界面右上角分数相邻数字之间的间距 */
  baoyingSpScoreGap: number;
  /** 「报应SP」界面分数数字的横向挤压倍率 */
  baoyingSpScoreSqueeze: number;
  /** 「报应SP」界面中上连击数向右的偏移 */
  baoyingSpComboOffsetX: number;
  /** 「报应SP」界面中上连击数向下的偏移 */
  baoyingSpComboOffsetY: number;
  /** 「报应SP」界面中上连击数单个数字的高度 */
  baoyingSpComboHeight: number;
  /** 「报应SP」界面中上连击数相邻数字之间的间距 */
  baoyingSpComboGap: number;
  /** 「报应SP」界面连击数字的横向挤压倍率 */
  baoyingSpComboSqueeze: number;
  /** 「报应SP」界面连击数下方 `COMBO` 贴图的高度 */
  baoyingSpComboLabelHeight: number;
  /** 「报应SP」界面 `COMBO` 贴图向右的偏移 */
  baoyingSpComboLabelOffsetX: number;
  /** 「报应SP」界面 `COMBO` 贴图与连击数字之间的间距 */
  baoyingSpComboLabelOffset: number;
  /** 「报应SP」界面右下角 `SP LV.?` 贴图的高度 */
  baoyingSpDiffHeight: number;
  /** 「报应SP」界面 `SP` 与 `LV.` 之间的间距 */
  baoyingSpDiffGapSpLv: number;
  /** 「报应SP」界面 `LV.` 与 `?` 之间的间距 */
  baoyingSpDiffGapLvQuestion: number;
  /** 「报应SP」界面难度贴图的横向挤压倍率 */
  baoyingSpDiffSqueeze: number;
  /** 「报应SP」界面难度贴图向右的偏移 */
  baoyingSpDiffOffsetX: number;
  /** 「报应SP」界面难度贴图向下的偏移 */
  baoyingSpDiffOffsetY: number;
  /** 「报应SP」界面分数与连击数从右往左排 */
  baoyingSpDigitsRtl: boolean;
  /** 「报应SP」打击特效贴图缩放（小于等于 0 表示沿用资源包设置） */
  baoyingSpHitFxScale: number;
  /** 「报应SP」打击特效贴图是否随判定线旋转 */
  baoyingSpHitFxRotate: boolean;
  /** 「报应SP」打击特效粒子数（0 表示不画粒子） */
  baoyingSpParticleCount: number;
  /** 「痉挛SP」演出第一段（`SpasmodicChan`）插画高度占画面高度的比例 */
  jingluanSpChanHeight: number;
  /** 「痉挛SP」演出第一段插画的上下偏移（正数向下，按画面高度计） */
  jingluanSpChanOffsetY: number;
  /** 「痉挛SP」演出第一段插画淡入的秒数 */
  jingluanSpChanFadeIn: number;
  /** 「痉挛SP」演出第一段插画淡出的秒数 */
  jingluanSpChanFadeOut: number;
  /** 「痉挛SP」演出第二段（「光」）插画高度占画面高度的比例 */
  jingluanSpGuangHeight: number;
  /** 「痉挛SP」演出第二段插画的上下偏移（正数向下，按画面高度计） */
  jingluanSpGuangOffsetY: number;
  /** 「痉挛SP」演出第二段插画淡入的秒数 */
  jingluanSpGuangFadeIn: number;
  /** 「痉挛SP」演出第二段插画淡出的秒数 */
  jingluanSpGuangFadeOut: number;
  /** 「痉挛SP」演出第三段（「もぺもぺ」）插画高度占画面高度的比例 */
  jingluanSpMopemopeHeight: number;
  /** 「痉挛SP」演出第三段插画的上下偏移（正数向下，按画面高度计） */
  jingluanSpMopemopeOffsetY: number;
  /** 「痉挛SP」演出第三段插画淡入的秒数 */
  jingluanSpMopemopeFadeIn: number;
  /** 「痉挛SP」演出第三段插画淡出的秒数 */
  jingluanSpMopemopeFadeOut: number;
  /** 「痉挛SP」演出插画的压暗程度（0 = 不压暗，1 = 全黑；与背景压暗无关） */
  jingluanSpDim: number;
  /** 「もぺもぺSP」演出第一种红的乘算系数 rgb（0~1，用在那一串「闪」上，比第二种亮） */
  mopemopeSpColorA: [number, number, number];
  /** 「もぺもぺSP」演出第二种红的乘算系数 rgb（0~1，用在三段长镜头上，比第一种更暗更纯） */
  mopemopeSpColorB: [number, number, number];
  /** 「MessageSP」演出总开关（只按谱面名强开，界面上不给） */
  messageSp: boolean;
  /** 「MessageSP」演出按 `assets/chart-animation.toml` 的时间轴走；关掉就全部用下面的固定值 */
  messageTimeline: boolean;
  /** 「MessageSP」整条时间轴的平移秒数（正 = 演出更晚） */
  messageTimeOffset: number;
  /** 「MessageSP」背景从第几秒起不再画（0 表示一直画） */
  messageBgHideTime: number;
  /** 「MessageSP」万花筒那趟开关 */
  messagePassKaleido: boolean;
  /** 「MessageSP」暗角那趟开关 */
  messagePassVignette: boolean;
  /** 「MessageSP」故障那趟开关 */
  messagePassGlitch: boolean;
  /** 「MessageSP」光带那趟开关 */
  messagePassBand: boolean;
  /** 「MessageSP」镜头畸变那趟开关 */
  messagePassLens: boolean;
  /** 「MessageSP」曝光 / 饱和 / 对比那趟开关 */
  messagePassEsc: boolean;
  /** 「MessageSP」泛光那趟开关 */
  messagePassBloom: boolean;
  /** 「MessageSP」方块粒子那趟开关 */
  messagePassParticles: boolean;
  /** 「MessageSP」暗角过渡宽度 */
  messageVignetteSmoothness: number;
  /** 「MessageSP」暗角压暗半径（负值 = 整屏压黑） */
  messageVignetteRadius: number;
  /** 「MessageSP」暗角压暗强度（大于 1 会反相） */
  messageVignetteDarkness: number;
  /** 「MessageSP」暗角噪点亮度 */
  messageVignetteNoise: number;
  /** 「MessageSP」暗角横线亮度 */
  messageVignetteLine: number;
  /** 「MessageSP」暗角部分乘在时间轴上的倍率 */
  messageVignetteStrength: number;
  /** 「MessageSP」镜头畸变的缩放半径（越大畸变越弱） */
  messageLensSize: number;
  /** 「MessageSP」镜头畸变的收敛量（负值向内缩） */
  messageLensConvergence: number;
  /** 「MessageSP」镜头畸变的边缘羽化 */
  messageLensEdge: number;
  /** 「MessageSP」镜头畸变按多宽的宽高比算 */
  messageLensAspect: number;
  /** 「MessageSP」故障位移幅度 */
  messageGlitchRange: number;
  /** 「MessageSP」故障部分乘在时间轴上的倍率 */
  messageGlitchStrength: number;
  /** 「MessageSP」光带宽度（1 = 整屏反相） */
  messageBandWidth: number;
  /** 「MessageSP」光带带边的羽化宽度 */
  messageBandSmoothness: number;
  /** 「MessageSP」光带亮度 */
  messageBandBrightness: number;
  /** 「MessageSP」光带是否竖着走 */
  messageBandVertical: boolean;
  /** 「MessageSP」万花筒混合比例（0 = 全用原画面） */
  messageKaleidoMix: number;
  /** 「MessageSP」万花筒部分乘在时间轴上的倍率 */
  messageKaleidoStrength: number;
  /** 「MessageSP」万花筒贴图的对比度 */
  messageKaleidoContrast: number;
  /** 「MessageSP」万花筒贴图的饱和度 */
  messageKaleidoSaturation: number;
  /** 「MessageSP」万花筒贴图的色相偏移（0~1 是一整圈） */
  messageKaleidoHue: number;
  /** 「MessageSP」万花筒中心蒙板的半径 */
  messageKaleidoCenter: number;
  /** 「MessageSP」万花筒中心蒙板的羽化宽度 */
  messageKaleidoSmoothness: number;
  /** 「MessageSP」亮度 */
  messageExposure: number;
  /** 「MessageSP」饱和度 */
  messageSaturation: number;
  /** 「MessageSP」对比度 */
  messageContrast: number;
  /** 「MessageSP」泛光亮度（0 = 不跑这一趟） */
  messageBloomBrightness: number;
  /** 「MessageSP」泛光乘在时间轴上的倍率 */
  messageBloomStrength: number;
  /** 「MessageSP」泛光合成强度（大于 1 更糊） */
  messageBloomIntensity: number;
  /** 「MessageSP」泛光取用的亮部阈值 */
  messageBloomThreshold: number;
  /** 「MessageSP」泛光采样半径 */
  messageBloomRadius: number;
  /** 「MessageSP」方块粒子的出场时刻（秒） */
  messageParticleStart: number;
  /** 「MessageSP」方块粒子的存活秒数 */
  messageParticleLifetime: number;
  /** 「MessageSP」每层方块粒子的个数 */
  messageParticleCount: number;
  /** 「MessageSP」方块边长（按画面高度的一半计） */
  messageParticleSize: number;
  /** 「MessageSP」方块每秒往上飘多少（同上单位） */
  messageParticleSpeed: number;
  /** 「MessageSP」方块淡出的起点（0 = 底边、1 = 顶边） */
  messageParticleHideY: number;
  /** 「MessageSP」方块淡出的羽化宽度 */
  messageParticleHideSmoothness: number;
  /** 「MessageSP」方块是否带一圈光晕 */
  messageParticleGlow: boolean;
  /** 「MessageSP」方块透明度 */
  messageParticleOpacity: number;
  /** 「QZKAGO」演出：整段起点（秒） */
  qzkagoSpStart: number;
  /** 「QZKAGO」演出：白屏渐入时长（秒） */
  qzkagoSpWhiteIn: number;
  /** 「QZKAGO」演出：白屏渐出时长（秒） */
  qzkagoSpWhiteOut: number;
  /** 「Clock Paradox」演出：表盘大小倍率（1 = 与参考录像一致） */
  clockParadoxSpScale: number;
  /** 「Clock Paradox」演出：表盘圆心水平偏移（像素，按 1920×1080 计） */
  clockParadoxSpOffsetX: number;
  /** 「Clock Paradox」演出：表盘圆心垂直偏移（像素，正值向上） */
  clockParadoxSpOffsetY: number;
  /** 「Clock Paradox」演出：第 1 次出现的亮起时刻（秒） */
  clockParadoxSpFlash1On: number;
  /** 「Clock Paradox」演出：第 1 次出现的开始淡出时刻（秒） */
  clockParadoxSpFlash1Fade: number;
  /** 「Clock Paradox」演出：第 2 次出现的亮起时刻（秒） */
  clockParadoxSpFlash2On: number;
  /** 「Clock Paradox」演出：第 2 次出现的开始淡出时刻（秒） */
  clockParadoxSpFlash2Fade: number;
  /** 「Clock Paradox」演出：第 3 次出现的亮起时刻（秒） */
  clockParadoxSpFlash3On: number;
  /** 「Clock Paradox」演出：第 3 次出现的开始淡出时刻（秒） */
  clockParadoxSpFlash3Fade: number;
  /** 「Clock Paradox」演出：第 4 次出现的亮起时刻（秒） */
  clockParadoxSpFlash4On: number;
  /** 「Clock Paradox」演出：第 4 次出现的开始淡出时刻（秒） */
  clockParadoxSpFlash4Fade: number;
  renderBg: boolean;
  renderBgDim: boolean;
  /**
   * 纯色背景：给了 `[r, g, b]`（0~1）就不画谱面背景贴图，整屏铺这一个颜色。
   * `null` = 关（用谱面自带的背景图），界面上对应的输入框留空。
   */
  solidBg: [number, number, number] | null;
  /** 背景暗淡：黑色遮罩的不透明度（0~1），覆盖谱面信息里的同名值，默认 0.1 */
  backgroundDim: number;

  /* ---------- 谱面侧渲染参数（原本只存在于「谱面信息」里，现在也进配置） ----------
   * 这些键与 `dps::info::ChartInfo` 同名：`buildParams()` 会把它们并进发给后端的 `info`
   * （**配置值优先** ⇒ 导入谱面不再覆盖它们），于是它们既进预设、也进 config.toml。
   * 真正属于单张谱面的那些文字框（名称 / 曲师 / 谱师 / 画师 / 难度文本 / 定数 / 简介 / Tip…）
   * 仍然不进配置 —— 见 `RenderView.vue` 的 `#chart-info` 插槽。 */
  /** 强制宽高比：开启时按 `aspectRatio` 强制画面比例，关闭时只保证画面不超过该比例 */
  forceAspectRatio: boolean;
  /** 折叠式入场：按键的入场动画改成折叠式 */
  foldAnimation: boolean;
  /** 透明背景：不画背景图与底色，帧序列 / 单帧 PNG 保留透明通道 */
  transparentBg: boolean;
  /** 画面宽高比（= 宽 ÷ 高，默认 16:9 ≈ 1.7777778） */
  aspectRatio: number;
  /** 音符统一缩放 */
  noteUniformScale: boolean;
  /** 长按部分遮挡 */
  holdPartialCover: boolean;
  /** 长按反向遮挡（负长度长按） */
  negativeLengthHold: boolean;
  /** 长按打击特效的间隔倍率（默认 1） */
  holdParticleIntervalRatio: number;
  /** 判定线长度（默认 6） */
  lineLength: number;
  /** 判定线粗细倍率（1 = 皮肤原样） */
  lineThicknessScale: number;
  /** 判定线不透明度（1 = 皮肤原样，0 = 整条不画） */
  lineAlpha: number;
  /** 总分（默认 1000000） */
  scoreTotal: number;
  /** 预览开始时间（秒，默认 0） */
  previewStart: number;
  /** 预览结束时间（秒，默认 0 = 到谱面结尾） */
  previewEnd: number;
  /** 谱面偏移（**秒**，界面上按毫秒编辑，默认 0）；渲染时与谱面文件自身的偏移相加 */
  offset: number;
  renderBlockArea: boolean;
  simplifiedBlockArea: boolean;
  /** 噪域打击光晕：按键被判中时在噪域上点亮一圈光晕（官方游玩时的触摸效果，默认开） */
  blockAreaHover: boolean;
  /** 噪域打击光晕半径：光晕作用半径（官方默认 0.5） */
  blockAreaHoverRadius: number;
  /** 简化噪域文字：在简化噪域正中间印上噪域编号（disable 白字 / enable 文字色，默认 #FF6094） */
  simplifiedBlockAreaText: boolean;
  /** 噪域复用：把几何与动画形状相同的噪域条目认成同一个噪域的多次出现，编号共享 */
  blockAreaReuse: boolean;
  blockAreaLava: boolean;
  waterScreen: boolean;
  waterOpacity: number;
  waterFlowSpeed: number;
  waterCellScale: number;
  waterHp: number;
  waterDrownDelay: number;
  waterDamage: number;
  waterDamageInterval: number;
  waterDeathTime: number;
  waterDeathParticles: number;
  waterSfxVolume: number;
  /** 受伤 / 死亡音效的并发上限（1~8） */
  waterSfxMax: number;
  /** 谱面进岩浆：打击按键后从屏幕上缘垂下岩浆块，碰到就点燃按键、持续扣血 */
  lavaFall: boolean;
  /** 岩浆的不透明度（0~1） */
  lavaOpacity: number;
  /** 岩浆往下蔓延的速度（屏幕高 / 秒） */
  lavaFlowSpeed: number;
  /** 一块岩浆的半宽（屏幕宽的一半 = 1） */
  lavaBlobSize: number;
  /** 一块岩浆最长能垂多长（屏幕高的几分之几） */
  lavaLength: number;
  /** 按键的血量：被点燃后要扣掉这么多血才烧死 */
  lavaHp: number;
  /** 灼烧延迟（秒）：碰到岩浆后先烧这么久才开始扣血 */
  lavaBurnDelay: number;
  /** 每次扣血扣多少 */
  lavaDamage: number;
  /** 扣血间隔（秒） */
  lavaDamageInterval: number;
  /** 烧死动画时长（秒） */
  lavaDeathTime: number;
  /** 烧死时散落的粒子数 */
  lavaDeathParticles: number;
  /** 灼烧 / 受击音效的音量（0~1） */
  lavaSfxVolume: number;
  /** 灼烧 / 受击音效的并发上限（1~8） */
  lavaSfxMax: number;
  /** 强制定位：忽略谱面自带的噪域，整屏铺一块噪域，并在每个按键周围挖掉一个矩形 */
  blockAreaForcePosition: boolean;
  /** 强制定位：按键矩形的高度 = 该值 × 屏幕高度（默认 0.2 = 20% 屏高） */
  blockAreaForceHeight: number;
  /** 强制定位：按键矩形的半宽 = 该值 × (屏幕高度 / 10)，基准与判定范围一致（默认 1.9） */
  blockAreaForceWidth: number;
  /** 强制定位：把矩形本身也着色画出来（默认关闭 ⇒ 只挖洞） */
  blockAreaForceShow: boolean;
  /** 强制定位：挖洞的时间窗（秒，默认 3）——只有判定时刻进入本值以内的按键才挖洞 */
  blockAreaForceTime: number;
  /** 强制定位延后视窗（秒，默认 0.3）：判定完之后洞再停留这么久才被噪域盖回来 */
  blockAreaForceDelay: number;
  /** 反向强制定位：把强制定位的矩形本身当噪域画出来，其余地方不铺噪域（默认关闭） */
  blockAreaForceInvert: boolean;
  /** 保留原噪域：强制定位不再忽略谱面自带的噪域，而是与整屏那块合成噪域叠着画（原版噪域在上层） */
  blockAreaForceKeepNoise: boolean;
  /** 简化取消合并：每个简化噪域各画一趟，重叠的 enable 噪域不合并成一个连通区域 */
  blockAreaColor: [number, number, number];
  /** 噪域颜色：普通（完整）噪域的颜色（rgb 0~1），只取色相去整体旋转官方配色，默认 #E61A1A */
  blockAreaNormalColor: [number, number, number];
  /** 噪域文字颜色：简化噪域编号在 enable 之后的颜色（rgb 0~1），默认 #FF6094（1 / 0.3765 / 0.5804） */
  simplifiedBlockAreaTextColor: [number, number, number];
  /** 噪域文字淡色：简化噪域编号在 enable 之前的颜色（rgb 0~1），默认白 */
  simplifiedBlockAreaTextPaleColor: [number, number, number];
  blockAreaAlpha: number;
  blockAreaDrawOnTop: boolean;
  blockAreaIgnoreSkin: boolean;
  blockAreaReveal: boolean;
  blockAreaRevealCutouts: boolean;
  blockAreaRevealOutline: boolean;
  blockAreaRevealAlpha: number;
  /** 「激活性对调」：把噪域「已生效 / 未生效」两种画法互换（默认关） */
  blockAreaSwapActivation: boolean;
  /** 噪域密度：噪域边缘那圈像素颗粒的疏密，默认 2.5，越大颗粒越细越密 */
  blockAreaDensity: number;
  /** 噪域火花：完整噪域里那层火花点阵（默认 true） */
  blockAreaSpark: boolean;
  blockAreaNoiseBlotch: boolean;
  blockAreaDisplaceStrength: number;
  /** 取色半径：噪域从周围取色时把取色点再推开的倍数，1 = 官方，0 = 只取原位颜色 */
  blockAreaColorRadius: number;
  /** 背景混入：填充里露出底下画面的比例，0 = 纯填充色，1 = 全是背景，官方 0.667 */
  blockAreaFillStrength: number;
  blockAreaPixelScale: number;
  blockAreaDisplaceSpeed: number;
  blockAreaNoiseRadius: number;
  blockAreaNoiseSmoothness: number;
  blockAreaEdgeNoise: number;
  /** 边界不透明度：噪域外圈描边的 alpha（0~1，官方 0.8） */
  blockAreaEdgeOpacity: number;
  /** 边界颜色：噪域描边的颜色，null = 官方描边色（跟着「噪域颜色」的色相走） */
  blockAreaEdgeColor: [number, number, number] | null;
  /** 辉光强度：描边外侧那圈辉光的强度（官方 0.8） */
  blockAreaGlowIntensity: number;
  /** 辉光颜色：辉光的颜色，null = 官方辉光色 */
  blockAreaGlowColor: [number, number, number] | null;
  /** 流光速度：噪域表面那道光扫过的速度（官方 37.9，0 = 关掉） */
  blockAreaShineSpeed: number;
  /** 流光亮度：流光叠在噪域上的亮度（官方 0.12） */
  blockAreaShineBrightness: number;
  /** 未激活不透明度：还没到生效时间的噪域块的 alpha（官方 0.4） */
  blockAreaDisabledOpacity: number;
  /** 取色模糊：场景快照的模糊半径（单位快照纹素，0 = 官方单点取色） */
  blockAreaColorBlur: number;
  /** 噪点演化速度：噪声图案本身的变化速度（官方 0.03，0 = 静止） */
  blockAreaNoiseEvoSpeed: number;
  /** 火花颜色：null = 官方火花色 */
  blockAreaSparkColor: [number, number, number] | null;
  /** 火花强度：火花点阵的密度 / 亮度（官方 5.69） */
  blockAreaSparkOpacity: number;
  /** 火花抖动：火花点阵沿噪声位移的幅度（官方 0.2） */
  blockAreaSparkHueShift: number;
  /** 火花位移：火花采样噪声的缩放（官方 2.39） */
  blockAreaSparkDisplace: number;
  /** 噪域色调：噪域自身的染色，null = 官方红 */
  blockAreaNoiseTint: [number, number, number] | null;
  /** 明暗对比：填充里噪声阴影的浓度（官方 0.411，0 = 纯色填充） */
  blockAreaDisplaceBlend: number;
  directBlockHollow: boolean;
  /** 噪域扭曲：关掉后噪域不扭曲（填充位移与边缘破碎归零），只剩纯色/场景快照 + 透明度 */
  blockAreaDistort: boolean;
  renderJudgeRange: boolean;
  /** Tap / Hold 判定范围半宽 = 该值 × (屏幕高度 / 10) */
  judgeRangeWidth: number;
  /** Flick / Drag 判定范围半宽 = 该值 × (屏幕高度 / 10)，与 Tap / Hold 同一单位（默认 2.1） */
  judgeRangeWidthFlick: number;
  judgeRangeLength: number;
  judgeRangeTime: number;
  judgeRangeFadeTime: number;
  judgeRangeAlpha: number;
  judgeRangeColor: [number, number, number];
  /** 判定范围与噪域重合的部分是否让给噪域（官方行为 = 开） */
  judgeRangeNoiseOcclusion: boolean;
  preserveFramebuffer: boolean;
  /** 「鬼影效果」：每帧不清外层目标，旧帧画面一直累积；不画背景 */
  ghostEffect: boolean;
  renderExtra: boolean;
  /** 「纯配置谱面」：解析完谱面后把判定线拍平，只留下按键在屏幕上的横向位置（谱面文件不受影响） */
  pureConfigChart: boolean;
  /** 「纯配置谱面」的判定线高度：0 是屏幕底边、1 是屏幕顶边、0.5 是正中 */
  pureConfigChartLineY: number;
  /** 「纯配置谱面」的按键流速：判定线高度与长按尾端都按它算 */
  pureConfigChartSpeed: number;
  /** 「纯配置谱面 · 竖判定线」：判定时刻接近竖直的按键分到屏幕左右两条竖判定线上 */
  pureConfigChartSideLines: boolean;
  /** 「纯配置谱面」竖判定线距最近那条屏幕竖边的距离：0.5 是屏幕正中、0.1 是离边一成 */
  pureConfigChartSideX: number;
  /** 「纯配置谱面」竖直判定的角度阈值：与水平方向相差多少度以内仍算横向按键，默认 45 */
  pureConfigChartAngle: number;
  /** 「纯配置谱面 · 按键噪域」：判定时刻落在噪域里的按键，渲染时在它周围长出一块噪域矩形 */
  pureConfigChartNoise: boolean;
  /** 「纯配置谱面 · 按键噪域」矩形高度：全高 = 该值 × 屏幕高度（默认 0.2 ⇒ 20% 屏高） */
  pureConfigChartNoiseHeight: number;
  /** 「纯配置谱面 · 按键噪域」矩形宽度：半宽 = 该值 × 屏幕高度 / 10（与判定范围同一套基准） */
  pureConfigChartNoiseWidth: number;
  /** 「纯配置谱面 · 按键噪域」时间窗（秒）：判定时刻进入本值以内的按键才长矩形（默认 3） */
  pureConfigChartNoiseTime: number;
  /** 「纯配置谱面 · 按键噪域」延后视窗（秒）：判定完成后矩形再停留这么久才消失（默认 0.3） */
  pureConfigChartNoiseDelay: number;
  /** 「定轨谱面」：把所有判定线拍平成一条横向基准线，按键按判定时刻吸附到固定轨道（谱面文件不受影响） */
  fixedLaneChart: boolean;
  /** 「Rizline · Phi 样式」：Rizline 谱面改用 Phigros 的判定线与按键材质预览，不画 Rizline 的演出线 */
  rizlinePhiStyle: boolean;
  /** 「定轨谱面」相邻轨道间隔：屏宽的几成，0.14 = 屏宽 14% */
  fixedLaneGap: number;
  /** 「定轨谱面」按键流速：越大落得越快 */
  fixedLaneSpeed: number;
  /** 「定轨谱面」判定线高度：0 是屏幕底边、1 是屏幕顶边、0.5 是正中 */
  fixedLaneLineY: number;
  /** 「定轨谱面」同一轨道上两个按键之间至少留几秒（长按按尾巴算） */
  fixedLaneInterval: number;
  /** 「定轨谱面」是否按原谱面画长条（Hold）的长度：关掉只画头部 */
  fixedLaneHoldLength: boolean;
  /** 「定轨谱面」是否启用单侧第 3 条轨道：关掉时排不下的按键会叠在最近的轨道上 */
  fixedLaneThird: boolean;
  /** 「旋转式谱面」：按键钉在以屏幕中心为圆心的圆周上，一条穿过圆心的判定线以固定角速度扫过按键 */
  rotaryChart: boolean;
  /** 「旋转式谱面」扫描角速度（度/秒）：正数逆时针、负数顺时针 */
  rotaryChartSpeed: number;
  /** 「旋转式谱面」圆半径（世界单位，1 是半个屏宽） */
  rotaryChartRadius: number;
  /** 「旋转式谱面」是否让同一时刻的按键完全重叠：关掉时沿半径方向按层错开 */
  rotaryChartOverlap: boolean;
  /** 「旋转式谱面」沿半径方向的层间距（世界单位）：判定时刻太近的按键靠它错开 */
  rotaryChartOffset: number;
  /** 「旋转式谱面」：长按条身是否贴着圆周画成弧。 */
  rotaryChartArc: boolean;
  /** 「扫线式谱面」：按键留在原横坐标上，一条横贯屏幕的判定线沿纵向来回扫过它们 */
  sweepChart: boolean;
  /** 「扫线式谱面」扫动速度（屏幕高度/秒）：越大扫得越快、屏幕上同时看到的按键越少 */
  sweepChartSpeed: number;
  /** 「扫线式谱面」安全区：折返处离上下屏幕边的距离（占屏幕高度的比例） */
  sweepChartSafe: number;
  /** 「扫线式谱面」浮现结束（＝可见范围）：判定前多少趟完全显现，占一趟的比例（0.4 = 四成） */
  sweepChartWindow: number;
  /** 「扫线式谱面」浮现开始：判定前多少趟开始淡入（0.5 = 半趟前） */
  sweepChartFade: number;
  /** 「扫线式谱面」未轮到这一趟的按键（提前露出、属于另一个扫向）的不透明度（0.5 = 半透明） */
  sweepChartEarlyAlpha: number;
  /** 「扫线式谱面」按键皮肤是否跟着扫向提示：开启时往下扫的那一趟用多押皮肤（默认），关闭后与普通谱面一样只看多押提示 */
  sweepChartHintDirection: boolean;
  /** 「谱面修改 · 按键替换」：按下面四组映射把按键换成另一种键型，四种源键型各自独立（谱面文件不受影响） */
  chartModReplace: boolean;
  /** 按键替换：`TAP` 换成哪种键型（tap / drag / hold / flick，换成它自己等于不动） */
  chartModReplaceTap: string;
  /** 按键替换：`DRAG` 换成哪种键型 */
  chartModReplaceDrag: string;
  /** 按键替换：`HOLD` 换成哪种键型 */
  chartModReplaceHold: string;
  /** 按键替换：`FLICK` 换成哪种键型 */
  chartModReplaceFlick: string;
  /** 「谱面修改 · 随机按键」：每个按键在四种键型里随机挑一个 */
  chartModRandom: boolean;
  /** 「谱面修改 · 随机流速」：每个按键随机乘一个倍率（长按连尾端一起乘，判定时刻不变） */
  chartModRandomSpeed: boolean;
  /** 随机流速的倍率下限（1 是不变） */
  chartModRandomSpeedMin: number;
  /** 随机流速的倍率上限 */
  chartModRandomSpeedMax: number;
  /** 「固定流速」：整张谱面的下落节奏钉成 chartModFixedSpeedValue，谱面自带的变速事件全部失效。
   *  整张谱面一起改，单独一类（与其余谱面修改互斥、不进落地顺序），界面上归在「测试」那一栏 */
  chartModFixedSpeed: boolean;
  /** 固定流速的流速 */
  chartModFixedSpeedValue: number;
  /** 「谱面修改 · 长条填充」：每个长按拆成一串按键，其余按键换成指定键型 */
  chartModSpreadHold: boolean;
  /** 长条填充：拆出来的按键换成哪种键型（tap / drag / hold / flick） */
  chartModSpreadHoldNoteType: string;
  /** 长条填充的间隔，单位是 1/32 拍 */
  chartModSpreadHoldInterval: number;
  /** 「谱面修改 · 长条延长」：每个长按的尾端拖到音乐结束前留白这么久 */
  chartModExtendHold: boolean;
  /** 长条延长在音乐结尾留的空白（秒） */
  chartModExtendHoldBlank: number;
  /** 「谱面修改 · 复制音符」：每个按键在同一时刻复制成多份叠在一起 */
  chartModCopy: boolean;
  /** 复制音符：复制后一共几份（1 等于原样） */
  chartModCopyTimes: number;
  /** 复制音符：这几份以原按键的中轴左右对称散开的总跨度（半个屏幕宽是 1，0 = 全部叠在原位） */
  chartModCopyOffset: number;
  /** 「谱面修改 · 随机位置」：每个按键的横向位置随机落在 ±chartModRandomPosRange */
  chartModRandomPos: boolean;
  /** 随机位置的横向幅度（半个屏幕宽是 1） */
  chartModRandomPosRange: number;
  /** 「谱面修改 · 陈列按键」：整张谱面的按键按时间收到一条基准线的四条站位上 */
  chartModArrange: boolean;
  /** 陈列按键：四条站位的横向间隔（半个屏幕宽是 1，站位移在 ±gap 与 ±3gap） */
  chartModArrangeGap: number;
  /** 陈列按键：基准线钉在屏幕纵向的哪个高度（0 屏幕底边、1 屏幕顶边） */
  chartModArrangeLineY: number;
  /** 陈列按键：基准线的按键流速 */
  chartModArrangeSpeed: number;
  /**
   * 「谱面修改」的落地顺序：界面按勾选的先后把功能名写进来
   * （`replace` / `random` / `random_pos` / `spread` / `extend` / `copy`），
   * 齿轮左边那个序号就是下标 + 1。空表、或表里没提到的功能按界面行序排在后面。
   * 纯配置谱面 / 定轨谱面 / 隐藏按键 / 陈列按键 / 固定流速各自是单独一类，不在这张表里。
   */
  chartModOrder: string[];
  /** 「谱面修改 · 隐藏按键」：按键整颗不画出来，判定照常；单独一类，与其余谱面修改互斥 */
  chartModHide: boolean;
  /** 「游玩分屏」：试玩时开两个窗口，主窗口放原谱面、副窗口放改过的谱面（仅对改谱面的功能生效） */
  playSplitView: boolean;
  bgBlurriness: number;

  maxParticles: number;
  playStartTime: number;
  playEndTime: number | null;

  /** 「上隐窗口」：判定前超过这么多秒的按键不画，`0` = 这一侧不裁剪 */
  fadeAbove: number;
  /** 「下隐窗口」：判定前不到这么多秒（判定后也算）的按键不画，`0` = 这一侧不裁剪 */
  fadeBelow: number;
  /** 旧版单值「上隐 / 下隐」（正 = 上隐、负 = 下隐）；只用于读旧预设并换算，界面不再展示。
   *  旧值按半屏距离存的，换算成秒时会照原数值搬过去，观感以默认流速为准。 */
  fade?: number | null;
  alphaTint: boolean;
}

/**
 * 渲染配置默认值：由后端 `RenderConfig::default()` 生成到 `src/config/defaults.json`，
 * 前端不再手抄一份。`cargo test -p dpr defaults_json_matches_rust_default` 会校验两者一致；
 * 改默认值时跑 `DPR_WRITE_DEFAULTS=1 cargo test -p dpr` 重新生成。
 *
 * 几处值得记住的取值：谱面激进优化默认关（打开按键 / 粒子激进优化时由 ConfigView 的 watch 跟着开）；
 * 正弦轨迹 A = 0.05 个屏幕半高、ω = 12.566 rad/s；玩家名默认 "DaogeMM"；判定范围默认关，
 * 显现 1.0s、淡入 0.3s，被噪域遮蔽默认开；定轨 / 旋转式谱面默认关。
 */
export const DEFAULT_RENDER_CONFIG: RenderConfig = {
  ...(defaults as unknown as RenderConfig),
  // Rust 侧 `Option` 颜色在 `None` 时整个键会被跳过（TOML 写不了 `null`），这里补回 `null`。
  solidBg: (defaults as { solidBg?: [number, number, number] | null }).solidBg ?? null,
};

/**
 * 用后端那份演出动画默认值覆盖 `DEFAULT_RENDER_CONFIG` 里对应的字段。
 *
 * 七套演出的默认值只在 `assets/chart-animation.toml` 里写一份，后端读的就是它（`RenderConfig`
 * 的默认值转手取自 `dps::config::Config::default()`）；这份 TS 字面量只是兜底，启动时被覆盖掉，
 * 免得改了 TOML 之后两边对不上。要在任何组件读默认值之前调用（`main.ts` 的启动流程负责）。
 */
export async function syncChartAnimationDefaults(): Promise<void> {
  try {
    const defaults = await invoke<Record<string, unknown>>('chart_animation_defaults');
    Object.assign(DEFAULT_RENDER_CONFIG, defaults);
  } catch (err) {
    // 拿不到就继续用字面量：这些默认值只是兜底，不影响主流程。
    console.warn('[model] 读取演出动画默认值失败，沿用前端字面量:', err);
  }
}

export interface AppConfig {
  rpeDir: string | null;
  outputDir: string | null;
  /** 临时目录的根；留空 = 系统临时目录（`<程序目录>/tmp`）。
   *  根下按部分各开一层：DPR 的中间产物在 `DPR`，DPE 的谱面缓存在 `DPE`。 */
  tempDir: string | null;
  encoderAvc: string | null;
  encoderHevc: string | null;
  ffmpegPath: string | null;
  printStderr: boolean;
  /** 是否把预览帧率（每秒一行 AVG / NOW / MIN）打到控制台。默认关闭。 */
  printPreviewStats: boolean;
  showDetailedLog: boolean;
  /** 是否在渲染页显示「游玩」与「逐帧导出」按钮（默认关闭）。 */
  enablePlayButton: boolean;
  /** 预览 / 试玩 / 调整偏移的窗口是否全屏（默认关闭）。 */
  previewFullscreen: boolean;
  /** 高性能模式（默认关闭）：只影响渲染进程**怎么跑**，不改画面。
   *  勾选后提交渲染 / 游玩时由后端套用到那个渲染进程上：Windows 下优先挑高性能显卡
   *  （独显），并在用上硬件编码器时让 GPU 的帧读回直接给出翻转好的画面、省掉 ffmpeg 的
   *  `-vf vflip`。它是「这台机器该怎么跑」的偏好，所以住在 app 配置里而不是每份渲染配置里。 */
  highPerformance: boolean;
}

export const DEFAULT_APP_CONFIG: AppConfig = {
  rpeDir: null,
  outputDir: null,
  tempDir: null,
  encoderAvc: null,
  encoderHevc: null,
  ffmpegPath: null,
  printStderr: false,
  printPreviewStats: false,
  showDetailedLog: true,
  enablePlayButton: false,
  previewFullscreen: false,
  // 高性能模式默认关闭：默认渲染流程保持与从前一致
  highPerformance: false,
}

export interface RPEChart {
  name: string;
  id: string;
  path: string;
  illustration: string;
  charter: string;
}

export type Assets = {
  browser_download_url: string,
  name: string,
}

export type Release = {
  id: number,
  assets: Assets[],
  tag_name: string,
  body: string,
  message: string, // error message
};

export interface RenderChart {
  id: number;
  path: string;
  isSelect: boolean;
  /** 勾选顺序：后勾的序号更大，取消勾选时清掉。谱面融合拿它认出「最后勾的那张」当基谱，
   *  光看列表顺序认不出来（列表还会被排序 / 筛选挪动）。 */
  selectSeq?: number;
  chartInfo: ChartInfo;

  taskId: number | null;
  output: string;
  status: TaskStatus;
}

export interface Preset {
  name: string;
  key: string;
  config: RenderConfig;
}

export interface FileDropEvent {
  paths: string[];
  position: { x: number; y: number };
}

/** 主轨道（谱面 / 音乐 / 曲绘）：每种只收同种素材，轨道本身就是这份素材。 */
export type DraftTrackKind = 'chart' | 'music' | 'cover';

/**
 * 编辑窗口素材库里的一项能是什么：三条主轨道各自一种，另外还有歌词。
 *
 * 歌词不占固定轨道：拖到时间轴上时按文件里的时间摊成一条特效轨（一句一个文字噪域），
 * 所以它只在素材库里出现，不会落到 `chart` / `music` / `cover` 上。
 */
export type DraftMediaKind = DraftTrackKind | 'lyric';

/**
 * 草稿里的一项素材：就是磁盘上的某个文件（目录型谱面则是那个目录）。
 *
 * 草稿只记路径，不复制文件 —— 原文件被挪走时这一项会显示成缺失，草稿本身不会坏。
 */
export interface DraftMedia {
  path: string;
  /** 显示名（文件名或目录名）。 */
  name: string;
  kind: DraftMediaKind;
  /** 归在素材库的哪个文件夹里；空着就是摊在根上。 */
  folder?: string | null;
}

/** 素材库里的一个文件夹：导入一个谱面包时按包名建一个，也可以自己新建来归类。 */
export interface DraftFolder {
  id: string;
  name: string;
  /** 上级文件夹的 id；空着就是「全部素材」底下那一层。 */
  parent?: string | null;
}

/** 素材库最多几级文件夹：「导入素材 → 选文件夹」按真实目录建，再深就摊在第三十一级里。 */
export const MAX_FOLDER_DEPTH = 31;

/**
 * 导入回来的一项素材：素材本身 + 它在选中的目录 / 压缩包里的相对目录。
 *
 * 压缩包（`.pez` / `.zip`）不按文件出现：解开后第一段目录就是包名（去掉扩展名）。
 */
export interface MediaInDir {
  /** 相对目录（`/` 分隔）：空串是根上，其余形如 `专辑/曲目`。 */
  dir: string;
  media: DraftMedia;
}

/**
 * 草稿自己填的谱面信息（曲名 / 难度 / 谱师 / 曲师），由用户自己写。
 *
 * 谱面里自带的那份（`info.txt`、谱面 json 的 META）只当兜底；草稿里填了就以草稿为准，
 * 预览时按这份内容拼一份 `info.txt` 交给引擎。
 */
export interface DraftInfo {
  name: string;
  /** 形如 `IN Lv.15`，引擎会从中拆出难度标签与定数。 */
  difficulty: string;
  charter: string;
  composer: string;
}

/**
 * 自己加的轨道分两种摆放位置：往上加只能放画面与文字，往下加只能放音频。
 *
 * 「画面」是图片素材（`image`），「文字」是纯文字效果（`text`，没有素材文件），
 * 「音频」是音乐素材（`audio`），「特效」是引擎渲染的噪域之类（`effect`，参数写在轨道上）。
 */
export type DraftLaneKind = 'image' | 'text' | 'audio' | 'effect';

/**
 * 文字噪域的参数：把一段文字铺成一块块噪域方块（引擎的 `blockAreaList`），
 * 笔画所在的地方是噪域；打开「反转」就整屏铺满、文字的位置挖空。
 *
 * 尺寸与位置都按屏幕比例算（换分辨率不变形），时间由轨道自己的起止秒给。
 * 字号是「一个字的高度占屏幕高度的比例」，颗粒是「一个噪域格子的边长占屏幕高度的比例」。
 */
export interface TextNoiseEffect {
  /** 文字内容，`\n` 分行。 */
  text: string;
  /** 字体族：默认用引擎那份 `assets/font.ttf`（界面里注册成 `Phigros`），也可以填系统字体名。 */
  fontFamily: string;
  /** 噪域颜色（`#RRGGBB`）：等于引擎原生红（`#E61A1A`）时按原生色走，不写进谱面。 */
  color: string;
  /** 字号：字高占屏幕高度的比例。 */
  fontSize: number;
  /** 颗粒：一个噪域格子的边长占屏幕高度的比例（越小越细，方块越多）。 */
  cell: number;
  /** 文字块中心在屏幕上的位置（0~1，x 从左往右、y 从上往下）。 */
  x: number;
  y: number;
  /** 行距（字高的倍数）。 */
  lineHeight: number;
  /** 字间距（em，正数拉开、负数收紧）。 */
  letterSpacing: number;
  /** 整段文字绕自己的中心转多少度（正数顺时针）。 */
  rotation: number;
  /**
   * 激活：关掉这一段就不生成噪域（谱面里留着，预览与成片都不画）。
   *
   * 只在这一段没激活时才把 `enable: false` 写进谱面，缺省（不写）就是激活。
   */
  enable: boolean;
  /** 反转：噪域铺满整屏，文字的位置挖空（用补集矩形拼出来，不依赖引擎的减算通道）。 */
  invert: boolean;
  /**
   * 反相：只把生成方块的 `isSubtract` 标成 true（引擎的减算通道），几何不变。
   *
   * 与 `invert` 互不影响，可以同时开着 —— 一个改方块的减算标记，一个改铺哪些方块。
   */
  subtract: boolean;
  /**
   * 融入原谱：不带颜色、材质覆盖，完全按谱面自己的噪域渲染设置画。
   *
   * 谱面自带的噪域长什么样，这段文字就长什么样（颜色、火花、扭曲都跟着全局走），
   * 适合让文字看起来是谱面本身的一部分，而不是后贴上去的一层。
   */
  blend: boolean;
  /**
   * 这条特效轨自己的噪域材质：引擎按方块带材质，所以同一张谱面里两条特效轨可以长得不一样。
   * 老草稿没有这一项时退回 `EditorDraft.noise` 或 `DEFAULT_NOISE_MATERIAL`。
   */
  material: NoiseMaterial;
}

/**
 * 噪域材质：噪域方块里那层噪声长什么样。
 *
 * 引擎把这些当**整张谱面共用的渲染配置**（不是每个方块各带一份），所以一份草稿只有一套。
 * 导出时写进谱面包根上的 `config.toml`：DPRecorder 渲染这张谱面时会把它合并进渲染配置，
 * 编辑器预览也读同一份（塞进内存文件表交给 wasm 引擎）。键名与 `RenderConfig` 一致，
 * 前后端（`drafts.rs`）用同一套名字，省掉一层映射。
 */
export interface NoiseMaterial {
  /** 噪声斑点：底噪里那些大块斑。 */
  blockAreaNoiseBlotch: boolean;
  /** 噪域火花：方块边缘飞溅的小点。 */
  blockAreaSpark: boolean;
  /** 噪域扭曲：整块噪域随时间扭动。 */
  blockAreaDistort: boolean;
  /** 扭曲强度。 */
  blockAreaDisplaceStrength: number;
  /** 噪声半径。 */
  blockAreaNoiseRadius: number;
  /** 噪声平滑度。 */
  blockAreaNoiseSmoothness: number;
  /** 流动速度。 */
  blockAreaDisplaceSpeed: number;
  /** 边缘破碎。 */
  blockAreaEdgeNoise: number;
  /** 噪域密度（引擎目前不拿它画格子，按渲染页的取值原样带上）。 */
  blockAreaDensity: number;
  /** 颗粒大小：噪声格子的边长。 */
  blockAreaPixelScale: number;
  /** 简化噪域：走引擎的简化管线。 */
  simplifiedBlockArea: boolean;
  /** 噪域打击光晕。 */
  blockAreaHover: boolean;
  /** 打击光晕半径。 */
  blockAreaHoverRadius: number;
  /** 噪域透明度。 */
  blockAreaAlpha: number;
}

/** 与渲染页的默认值一致（`DEFAULT_RENDER_CONFIG`），改一处要两边一起改。 */
export const DEFAULT_NOISE_MATERIAL: NoiseMaterial = {
  blockAreaNoiseBlotch: true,
  blockAreaSpark: true,
  blockAreaDistort: true,
  blockAreaDisplaceStrength: 0.15,
  blockAreaNoiseRadius: 0.48,
  blockAreaNoiseSmoothness: 1,
  blockAreaDisplaceSpeed: 1.5,
  blockAreaEdgeNoise: 1,
  blockAreaDensity: 2.5,
  blockAreaPixelScale: 6,
  simplifiedBlockArea: false,
  blockAreaHover: true,
  blockAreaHoverRadius: 0.5,
  blockAreaAlpha: 0.25,
};

/**
 * 特效轨上的一个片段：一段起止时间 + 这一段自己的效果参数。
 *
 * 一条特效轨可以放好几个片段（比如同一行在 3 秒和 12 秒各出现一次文字噪域），
 * 片段之间互不影响，拖动片段可以换到别的特效轨上（换层级）。片段数组的顺序就是
 * 同一行里后画的顺序，时间上不重叠时顺序没有意义。
 */
export interface DraftClip {
  id: string;
  /** 片段起点（秒）。 */
  start: number;
  /** 片段长度（秒）。 */
  length: number;
  /** 这一段的文字噪域参数（`effect` 轨专用）。 */
  effect?: TextNoiseEffect | null;
}

/**
 * 自己加上去的一条轨道上的片段：放的一样是素材库里的某一项。
 *
 * 主轨道（音乐 / 谱面 / 曲绘）的长度由音乐定；这些轨道的长度由 `length` 自己定，
 * 所以可以比音乐还长（比如把曲绘铺到曲子结束之后）。`start` 与 `length` 都能在时间轴上
 * 直接拖（拖片段本身改起点、拖两端改长度），右栏那两个数字框是同一份数据的另一种改法。
 *
 * 特效轨不用 `start` / `length` / `effect`，改用 `clips`（一行多段）；老草稿里这三项还在，
 * 载入时由后端迁移成一个片段。
 */
export interface DraftLane {
  id: string;
  /** 轨道名，空着时界面显示「轨道 n」。 */
  name: string;
  media: DraftMedia | null;
  /** 片段起点（秒）。 */
  start: number;
  /** 片段长度（秒）。 */
  length: number;
  /** 这条轨道放什么：图片 / 文字 / 音频 / 特效。 */
  kind: DraftLaneKind;
  /** 文字轨上的文字（只有 `text` 用）。 */
  text: string;
  /** 特效轨上的效果参数（只有 `effect` 用，现在只有文字噪域；老草稿的单片段）。 */
  effect?: TextNoiseEffect | null;
  /** 特效轨上的片段列表（一行可以有好几段）。 */
  clips?: DraftClip[];
}

/** 一份草稿（剪映那样的项目）：三条主轨道 + 自己加的轨道 + 素材库，落在 `<程序目录>/dpe/editor/drafts/<id>/draft.json`。 */
export interface EditorDraft {
  id: string;
  name: string;
  /** Unix 毫秒。 */
  created: number;
  updated: number;
  /** 谱面信息，用户自己填。 */
  info: DraftInfo;
  /** 草稿目录的绝对路径，只给界面显示用。 */
  dir: string;
  chart: DraftMedia | null;
  music: DraftMedia | null;
  cover: DraftMedia | null;
  /** 自己加的轨道：主轨道之外还能往上排，长度不受音乐限制。 */
  lanes: DraftLane[];
  /** 导入过的全部素材（素材库），轨道上那三项是这里的引用。 */
  media: DraftMedia[];
  /** 素材库里的文件夹（只分组，素材仍在原处）。 */
  folders: DraftFolder[];
  /**
   * 噪域材质（`effect` 轨用到时才写）：整张谱面共用一套，导出时进谱面包的 `config.toml`。
   * 没加过特效轨的草稿是 `null`，导出就不带这份配置。
   */
  noise?: NoiseMaterial | null;
}
