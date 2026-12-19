//! 渲染配置：`RenderConfig` 的字段、默认值，以及「谱面动画」TOML 的读写。

use super::*;

/// 演出动画默认值里属于八套演出的那些键的前缀。
///
/// 只有这些键来自 `assets/chart-animation.toml`：前端 `model.ts` 里那份字面量是
/// 「文件读不到」时的兜底，两边各写各的迟早会不一致，所以启动时按这些前缀整批覆盖。
pub(crate) const CHART_ANIMATION_PREFIXES: [&str; 9] = [
    "xuejiangSp",
    "baoyingSp",
    "jingluanSp",
    "qzkagoSp",
    "clockParadoxSp",
    "mopemopeSp",
    "message",
    "rrSp",
    "rrHitFx",
];

mod chart_animation;
mod debug_preview;
mod default;

pub(crate) use chart_animation::*;
pub(crate) use debug_preview::*;

#[derive(Deserialize, Serialize, Debug, Clone)]
#[serde(rename_all = "camelCase", default)]
pub struct RenderConfig {
    pub resolution: (u32, u32),
    /// 渲染分辨率倍率：按比例降采样（0.25~1.0），1 = 原样；与「低分辨率模式」互斥时以 0.5 为准。
    pub render_scale: f32,
    pub ending_length: f64,
    pub render_loading: bool,
    pub hires: bool,
    pub chart_debug_line: f32,
    /// 判定线调试文本里显示哪些项：逗号分隔的名单，由 dps 侧拼文本时读取。
    pub chart_debug_line_fields: String,
    pub chart_debug_note: f32,
    /// 按键调试文本显示哪些项（逗号分隔，见 dps 的 `core::note::debug_note_text`）。
    pub chart_debug_note_fields: String,
    /// 「界面调试」：在界面上叠一行调试文本（目前只有「按键数量」）。
    pub chart_debug_ui: bool,
    /// 界面调试文本的中心锚点：X 以画面半宽为单位、Y 以画面半高为单位，0 为画面中心，1 为边缘，Y 向上为正。
    pub chart_debug_ui_anchor_x: f32,
    pub chart_debug_ui_anchor_y: f32,
    /// 界面调试文本的字号，与 dps 的 `Ui::text` 的 size 同单位。
    pub chart_debug_ui_size: f32,
    /// 界面调试文本的不透明度，0~1。
    pub chart_debug_ui_alpha: f32,
    /// 「按键数量」总开关：`Note: 已判定 / 总数` 那一段。
    pub chart_debug_ui_note_count: bool,
    /// 「按键数量」里各键型的分类计数，拼在 `Note` 那段后面的括号里，顺序 TAP / HOLD / FLICK / DRAG。
    pub chart_debug_ui_tap: bool,
    pub chart_debug_ui_hold: bool,
    pub chart_debug_ui_flick: bool,
    pub chart_debug_ui_drag: bool,
    /// 「实时 BPM」：显示最近一次判定的按键时刻的 BPM，括号里是整张谱面的 BPM 范围。
    pub chart_debug_ui_bpm: bool,
    /// 「实时 BPM 染色」：把 BPM 与全谱主流 BPM 不同的按键染成按 BPM 区分的深色，并在按键下方标出该 BPM。
    /// 不依赖「实时 BPM」的文本开关，两者可以各开各的。
    pub chart_debug_ui_bpm_color: bool,
    /// 「实时 BPM 染色」的 BPM 文本离按键中心向下多少（谱面坐标，1 约等于画面半高）。
    pub chart_debug_ui_bpm_text_offset: f32,
    /// 「实时 BPM 染色」的 BPM 文本字号，与 `Ui::text` 的 size 同单位。
    pub chart_debug_ui_bpm_text_size: f32,
    pub chart_ratio: f32,
    pub effect_chart_input: bool,
    pub all_good: bool,
    pub all_bad: bool,
    /// 「落点模拟」（默认关闭）：AUTOPLAY 下长条按下时把落点钉在按键当时的中心，
    /// 之后判定照着这个固定落点模拟真实手感（落点移出判定范围就会断连），不是无条件 Perfect。
    pub touch_sim: bool,
    /// 「落点宽度」：落点的半径（谱面坐标，画成半透明蓝色球，同时是断连判据）。0 = 跟随判定范围；默认 0.12。
    pub touch_sim_width: f32,
    pub fps: u32,
    pub hardware_accel: bool,
    /// 高性能模式（默认关闭）：让渲染进程尽量把帧数据留在 GPU 侧。
    /// 只影响「怎么跑渲染」，不改画面 —— 所以不进 `to_config()`、引擎侧也不需要对应字段。
    /// 目前做两件事：① Windows 下给进程设高能显卡偏好（`NvOptimusEnablement` /
    /// `AmdPowerXpressRequestHighPerformance`，双显卡机器上让 GL 上下文落在独显而不是核显）；
    /// ② 帧读回时直接在 `glReadPixels` 里上下翻转，省掉 ffmpeg 那一整趟 CPU 的 `-vf vflip`
    ///    （只在硬件编码器下启用，见 `mark_readback_flip`）。关掉时一切与从前逐字节一致。
    ///
    /// **勾选框不在渲染页**：它住在设置页，值存进 app 配置（`common::AppConfig`），
    /// 提交渲染时由 `lib.rs` 的 `post_render` / `preview_play` 现读现注入这个字段。
    /// 这里留着字段是为了 CLI（`dpr --render` + JSON 配置）仍能直接开关它。
    pub high_performance: bool,
    pub hevc: bool,
    pub mpeg4: bool,
    pub custom_encoder: Option<String>,
    pub dynamic_bitrate_control: bool,
    pub bitrate: String,

    pub aggressive_chart: bool,
    pub aggressive_note: bool,
    pub aggressive_particle: bool,
    pub challenge_color: ChallengeModeColor,
    pub challenge_rank: u32,
    pub note_scale: f32,
    /// 按键不透明度：乘在按键的 alpha 上，长按条、贴图、文字一起变。1 = 原样，0 = 完全看不见。
    pub note_alpha: f32,
    /// TAP 不透明度：只压暗 TAP 的贴图，其余键型、判定范围与判定规则都不受影响。1 = 原样。
    pub tap_alpha: f32,
    /// HOLD 不透明度：只压暗 HOLD 的头尾与条身（条身还要再乘「长按条透明度」）。1 = 原样。
    pub hold_alpha: f32,
    /// FLICK 不透明度：只压暗 FLICK 的贴图。1 = 原样，0 = 完全看不见。
    pub flick_alpha: f32,
    /// DRAG 不透明度：只压暗 DRAG 的贴图，其余键型、判定范围与判定规则都不受影响。1 = 原样。
    pub drag_alpha: f32,
    /// 长按条本体不透明度：只压暗条身，头尾端帽保持原样；曲线 / 扫线 / 旋转式长条整条一起变。
    pub hold_body_alpha: f32,
    /// 长按条宽度倍率：整条（条身、头尾与噪域方块）一起加宽。1 = 原样。
    pub hold_width_scale: f32,
    /// 拉伸按键优化：按键被横向拉伸时把贴图拆成固定片与拉伸片画，端帽与 FLICK 图标保持原比例。
    /// 只在真的存在横向拉伸时生效；「长按条宽度」不算拉伸。
    pub note_split_stretch: bool,
    //pub offset: f32,
    pub particle: bool,
    pub particle_square: bool,
    /// 打击特效随机反转：按概率把打击特效贴图做中心对称翻转（同时左右 + 上下，等价于把贴图转 180°）
    pub hit_fx_random_flip: bool,
    /// 打击特效随机反转的概率（0~1）：每颗打击特效粒子各自按它决定翻不翻，0 = 永不翻转
    pub hit_fx_random_flip_chance: f32,
    /// 打击特效跟随按键旋转：开启时打击特效贴图跟着按键的判定线旋转角一起转
    pub hit_fx_follow_rotation: bool,
    /// 打击特效大小倍率：叠在资源包与「Rr」的值之上。1 = 原样。
    pub hit_fx_scale: f32,
    /// 打击特效不透明度：乘在打击特效染色的 alpha 上。1 = 原样，0 = 完全看不见。
    pub hit_fx_alpha: f32,
    /// 打击特效不透明度 · TAP：只压暗 TAP 的打击特效，其余键型不变。1 = 原样。
    pub hit_fx_alpha_tap: f32,
    /// 打击特效不透明度 · DRAG（1 = 原样）
    pub hit_fx_alpha_drag: f32,
    /// 打击特效不透明度 · HOLD（头、尾与持续粒子同一条透明度）
    pub hit_fx_alpha_hold: f32,
    /// 打击特效不透明度 · FLICK
    pub hit_fx_alpha_flick: f32,
    /// 打击特效染色 · TAP（`#RRGGBB`，留空 = 跟随资源包 / 「打击特效染色」）
    pub hit_fx_color_tap: String,
    /// 打击特效染色 · DRAG（留空 = 跟随资源包 / 「打击特效染色」）
    pub hit_fx_color_drag: String,
    /// 打击特效染色 · HOLD（留空 = 跟随资源包 / 「打击特效染色」）
    pub hit_fx_color_hold: String,
    /// 打击特效染色 · FLICK（留空 = 跟随资源包 / 「打击特效染色」）
    pub hit_fx_color_flick: String,
    /// 「正弦轨迹」：按键整体一直上下跳动（纯视觉，不影响判定），轨迹是正弦 `A · sin(ω t + φ)`
    pub note_bounce: bool,
    /// 「正弦轨迹」的 A：幅度，世界单位，1.0 = 屏幕半高
    pub note_bounce_amplitude: f32,
    /// 「正弦轨迹」的 ω：角频率（rad/s）
    pub note_bounce_omega: f32,
    /// 「正弦轨迹」的 φ：相位（弧度）
    pub note_bounce_phase: f32,
    /// 「正弦轨迹」的整体绝对值：打开后取 `|sin|`，只朝一个方向跳
    pub note_bounce_absolute: bool,
    /// 「卡顿变速」：全谱按固定周期「停一下、再窜一下」，改滚动速度曲线（不是纯视觉）
    pub stutter_speed: bool,
    /// 「卡顿变速」的周期（秒）：每段「冻结 + 冲刺」的总长，0.2 = 每秒 5 闪
    pub stutter_speed_interval: f32,
    /// 「卡顿变速」每周期里冻结的比例（0~0.99）：前 80% 停住，后 20% 冲刺
    pub stutter_speed_freeze: f32,
    /// 「谱面倒放」：整张谱面与音乐都从结尾往开头放，按键的落点不变（进度条倒转、分数改为扣分）
    pub reverse: bool,
    pub player_avatar: Option<String>,
    pub player_name: String,
    /// 结算界面画在玩家名下面的 RKS；`None`（界面留空）= 不显示那一行。
    pub player_rks: Option<f32>,
    pub sample_count: u32,
    pub fxaa: bool,
    pub res_pack_path: Option<String>,
    /// 按键描边：默认皮肤优先用 `appendant.outline`，关掉只认 `appendant.official` / 内置皮肤。
    pub note_outline: bool,
    pub speed: f32,
    pub volume_music: f32,
    pub volume_sfx: f32,
    /// 「声道设定」· 音乐：左/右声道增益（1 = 原样，0 = 该声道静音，可大于 1 放大）。
    pub music_left_gain: f32,
    pub music_right_gain: f32,
    /// 「声道设定」· 按键音：左/右声道增益（含义同上）。
    pub sfx_left_gain: f32,
    pub sfx_right_gain: f32,
    /// 「分离音轨」：音乐（含结尾曲）与按键音各输出一条音轨，不再混成一条。
    /// 成片里音轨 0 = 音乐、1 = 按键音；进水 / 受伤音效跟着按键音那条。
    pub separate_tracks: bool,
    /// 「立体按键」：按按键判定时的横向位置（-1..1）把打击音偏向对应声道。
    /// 居中时两侧增益都是 1（与关闭时一致），贴边时另一侧降到 0；只影响成片。
    pub stereo_hit: bool,
    pub force_limit: bool,
    pub limit_threshold: f32,
    pub loudness_equalization: bool,
    pub audio_mix_optimization: bool,
    pub watermark: String,
    pub notecolor: String,
    /// 「Rr」演出 · 打击特效调试：颜色覆盖（`#RRGGBB`），留空则用 `hitcolor` / 资源包颜色。
    pub rr_hit_fx_color: String,
    /// 「Rr」演出 · 打击特效调试：大小倍率，1.0 为资源包自带值。
    pub rr_hit_fx_scale: f32,
    /// 「Rr」演出 · 打击特效调试：动画速度倍率，1.0 为资源包自带时长。
    pub rr_hit_fx_speed: f32,
    pub hitcolor: String,
    pub linecolor: String,
    pub roman: bool,
    pub chinese: bool,
    pub combo: String,
    pub lvl: f32,
    pub diff: String,
    pub difficulty: String,
    pub judge_offset: f64,
    pub file_name_format: String,

    pub render_line: bool,
    pub render_line_extra: bool,
    pub hide_notes_on_negative_line_alpha: bool,
    pub render_note: bool,
    /// 「噪域按键」：按键本体改用噪域材质渲染（把每个按键的矩形交给噪域那一趟）。
    pub noise_note: bool,
    /// 「噪域按键」的染色：把按键那块噪域方块按按键类型上色（Tap 蓝 / Drag 黄 / Flick 红 /
    /// Hold 灰蓝），再乘上这颗按键自己的颜色。
    pub noise_note_tint: bool,
    /// 「噪域判定线」：判定线本体改用噪域材质渲染（把每条判定线的矩形交给噪域那一趟）。
    pub noise_line: bool,
    /// 「噪域判定线」的染色：把判定线那块噪域方块染成这条判定线自己的颜色。
    pub noise_line_tint: bool,
    pub render_double_hint: bool,
    /// 待判按键：把最近一个将要判定的按键染成 `pending_note_color` 再画一遍，画在噪域之上。
    pub render_pending_note: bool,
    /// 待判按键染色用的 rgb（0~1），默认红色
    #[serde(with = "crate::color_hex")]
    pub pending_note_color: [f32; 3],
    pub render_ui_pause: bool,
    pub render_ui_name: bool,
    pub render_ui_level: bool,
    pub render_ui_difficulty: bool,
    pub render_ui_score: bool,
    pub render_ui_combo: bool,
    pub render_ui_bar: bool,
    /// Milthm 界面：游玩界面换成 Milthm 的外观（HUD、圆形按键、判定线柔光、背景压暗、噪声命中特效）。
    pub render_ui_milthm: bool,
    /// Milthm 界面的打击特效大小倍率：命中圈直径与散射细条粗细一起乘，1 = 参考工程原大小。
    pub milthm_hit_fx_scale: f32,
    /// Milthm 界面的粒子散射范围倍率：细条飞出的距离与下沉量一起乘，1 = 参考工程原距离。
    pub milthm_hit_fx_range: f32,
    /// Milthm 界面的长条特效间隔（秒）：按住期间每隔这么久放一次散射粒子，参考工程是 0.01。
    pub milthm_hold_fx_interval: f32,
    /// Milthm 界面的散射粒子大小倍率：在「打击特效大小」之外再乘一次细条粗细，只影响细条。
    pub milthm_scatter_size: f32,
    /// 颠倒界面 · 谱面：谱面相对屏幕的水平中线镜像（判定线、按键、噪域、打击特效一起）
    pub flip_chart: bool,
    /// 颠倒界面 · 界面：分数 / 连击 / 曲名 / 难度等界面元素原地转 180°（位置不变）
    pub flip_ui: bool,
    /// 镜像角度：按给定角度（度，自动对 360 取余）镜像谱面；0 表示不镜像。
    /// 叠加在 `flip_chart` / `flip_x` 之后，判定线、按键、噪域、打击特效与触控判定一起镜像。
    pub mirror_angle: f32,
    /// 「报应SP」特殊演出：由输入谱面的文件名强制开启（见 `is_baoying_sp_chart`），
    /// 不是配置项 —— 前端不传，配置里写了也会在 `generate_resource` 里按文件名覆盖。
    /// 开启时界面上的分数、连击数、难度与曲名改用 `RetriSP` 资源包里的手绘贴图。
    pub baoying_sp: bool,
    /// 「报应SP」界面贴图的大小、偏移与间距：左上角 WOW!、左下角曲名、右上角分数、右下角难度
    pub baoying_sp_wow_height: f32,
    pub baoying_sp_wow_offset_x: f32,
    pub baoying_sp_wow_offset_y: f32,
    pub baoying_sp_title_height: f32,
    pub baoying_sp_title_offset_x: f32,
    pub baoying_sp_title_offset_y: f32,
    pub baoying_sp_score_offset_x: f32,
    pub baoying_sp_score_offset_y: f32,
    pub baoying_sp_score_height: f32,
    pub baoying_sp_score_gap: f32,
    pub baoying_sp_score_squeeze: f32,
    pub baoying_sp_combo_offset_x: f32,
    pub baoying_sp_combo_offset_y: f32,
    pub baoying_sp_combo_height: f32,
    pub baoying_sp_combo_gap: f32,
    pub baoying_sp_combo_squeeze: f32,
    pub baoying_sp_combo_label_height: f32,
    pub baoying_sp_combo_label_offset_x: f32,
    pub baoying_sp_combo_label_offset: f32,
    pub baoying_sp_diff_height: f32,
    pub baoying_sp_diff_gap_sp_lv: f32,
    pub baoying_sp_diff_gap_lv_question: f32,
    pub baoying_sp_diff_squeeze: f32,
    pub baoying_sp_diff_offset_x: f32,
    pub baoying_sp_diff_offset_y: f32,
    pub baoying_sp_digits_rtl: bool,
    /// 「报应SP」打击特效：贴图缩放（小于等于 0 表示沿用资源包里的值）、是否随判定线旋转、粒子数（0 表示不画粒子）
    pub baoying_sp_hit_fx_scale: f32,
    pub baoying_sp_hit_fx_rotate: bool,
    pub baoying_sp_particle_count: u32,
    /// 「痉挛SP」演出：由输入谱面的文件名强制开启（见 `is_jingluan_sp_chart`），不是配置项
    /// —— 前端不传，配置文件里写了也会在 `generate_resource` 里按文件名覆盖。
    /// `to_config()` 把它透传成 `dps::config::Config::jingluan_sp_mode`。
    pub jingluan_sp: bool,
    /// 「痉挛SP」演出：第一段（`SpasmodicChan`）插画高度占画面高度的比例
    pub jingluan_sp_chan_height: f32,
    /// 「痉挛SP」演出：第一段插画的上下偏移（正数向下，按画面高度计）
    pub jingluan_sp_chan_offset_y: f32,
    /// 「痉挛SP」演出：第一段插画淡入 / 淡出的秒数
    pub jingluan_sp_chan_fade_in: f32,
    pub jingluan_sp_chan_fade_out: f32,
    /// 「痉挛SP」演出：第二段（「光」）插画高度占画面高度的比例
    pub jingluan_sp_guang_height: f32,
    /// 「痉挛SP」演出：第二段插画的上下偏移（正数向下，按画面高度计）
    pub jingluan_sp_guang_offset_y: f32,
    /// 「痉挛SP」演出：第二段插画淡入 / 淡出的秒数
    pub jingluan_sp_guang_fade_in: f32,
    pub jingluan_sp_guang_fade_out: f32,
    /// 「痉挛SP」演出：第三段（「もぺもぺ」）插画高度占画面高度的比例
    pub jingluan_sp_mopemope_height: f32,
    /// 「痉挛SP」演出：第三段插画的上下偏移（正数向下，按画面高度计）
    pub jingluan_sp_mopemope_offset_y: f32,
    /// 「痉挛SP」演出：第三段插画淡入 / 淡出的秒数
    pub jingluan_sp_mopemope_fade_in: f32,
    pub jingluan_sp_mopemope_fade_out: f32,
    /// 「痉挛SP」演出：插画的压暗程度（0 = 不压暗，1 = 全黑；和背景压暗无关）
    pub jingluan_sp_dim: f32,
    /// 「QZKAGO」演出：由输入谱面的文件名强制开启（见 `is_qzkago_chart`），不是配置项。
    /// `to_config()` 把它透传成 `dps::config::Config::qzkago_sp`。
    pub qzkago_sp: bool,
    /// 「QZKAGO」演出：整段起点（秒）。
    pub qzkago_sp_start: f64,
    /// 「QZKAGO」演出：白屏渐入时长（秒）。
    pub qzkago_sp_white_in: f64,
    /// 「QZKAGO」演出：白屏渐出时长（秒）。
    pub qzkago_sp_white_out: f64,
    /// 「Clock Paradox」演出：由输入谱面的文件名强制开启（见 `is_clock_paradox_chart`），不是配置项。
    /// `to_config()` 把它透传成 `dps::config::Config::clock_paradox_sp`。
    pub clock_paradox_sp: bool,
    /// 「Clock Paradox」演出：表盘大小倍率（1 = 与参考录像一致）。
    pub clock_paradox_sp_scale: f32,
    /// 「Clock Paradox」演出：表盘圆心水平偏移（像素，按 1920×1080 计）。
    pub clock_paradox_sp_offset_x: f32,
    /// 「Clock Paradox」演出：表盘圆心垂直偏移（像素，正值向上）。
    pub clock_paradox_sp_offset_y: f32,
    /// 「Clock Paradox」演出：第 1~4 次出现的亮起时刻（秒）。
    pub clock_paradox_sp_flash1_on: f64,
    pub clock_paradox_sp_flash2_on: f64,
    pub clock_paradox_sp_flash3_on: f64,
    pub clock_paradox_sp_flash4_on: f64,
    /// 「Clock Paradox」演出：第 1~4 次出现的开始淡出时刻（秒）。
    pub clock_paradox_sp_flash1_fade: f64,
    pub clock_paradox_sp_flash2_fade: f64,
    pub clock_paradox_sp_flash3_fade: f64,
    pub clock_paradox_sp_flash4_fade: f64,
    /// 「もぺもぺSP」演出：由输入谱面的文件名强制开启（见 `is_mopemope_sp_chart`），不是配置项。
    /// `to_config()` 把它透传成 `dps::config::Config::mopemope_sp_mode`。
    pub mopemope_sp: bool,
    /// 「Rr」演出：由输入谱面的文件名强制开启（见 `is_rr_chart`），不是配置项。
    /// `to_config()` 把它透传成 `dps::config::Config::rr_sp`；那三项打击特效调试只在它开启时生效。
    pub rr_sp: bool,
    /// 「もぺもぺSP」演出：第一种红（闪）/ 第二种红（长段）的乘算系数 rgb（0~1），乘到背景上
    #[serde(with = "crate::color_hex")]
    pub mopemope_sp_color_a: [f32; 3],
    #[serde(with = "crate::color_hex")]
    pub mopemope_sp_color_b: [f32; 3],
    /// 「Message SP」演出：七趟整屏后处理（万花筒 → 暗角 → 故障 → 光带 → 镜头畸变 → 曝光 → 泛光）+ 方块粒子，
    /// 由输入谱面的文件名强制开启（见 `is_message_chart`），不是配置项。
    /// `to_config()` 把它透传成 `dps::config::Config::message_sp_mode`。
    pub message_sp: bool,
    /// 「Message SP」演出：贴图来自 `appendant/appendant.message.zip`（不随程序分发），缺包时
    /// 万花筒与粒子不画、故障退回程序内生成的噪点，其余几趟照旧。
    /// 「Message SP」随时间变化的量走参考时间轴（关掉就全部用下面的固定值）
    pub message_timeline: bool,
    /// 「Message SP」整体平移的秒数（正值 = 演出比音乐晚出现）
    pub message_time_offset: f64,
    /// 「Message SP」这个时刻之后连背景图一起藏掉（0 表示不藏）
    pub message_bg_hide_time: f64,
    /// 「Message SP」万花筒那一趟
    pub message_pass_kaleido: bool,
    /// 「Message SP」暗角那一趟
    pub message_pass_vignette: bool,
    /// 「Message SP」故障那一趟
    pub message_pass_glitch: bool,
    /// 「Message SP」光带那一趟
    pub message_pass_band: bool,
    /// 「Message SP」镜头畸变那一趟
    pub message_pass_lens: bool,
    /// 「Message SP」曝光 / 饱和度 / 对比度那一趟
    pub message_pass_esc: bool,
    /// 「Message SP」泛光那一趟
    pub message_pass_bloom: bool,
    /// 「Message SP」方块粒子那一层
    pub message_pass_particles: bool,
    /// 「Message SP」暗角：中心到边缘的过渡宽度
    pub message_vignette_smoothness: f32,
    /// 「Message SP」暗角：开始压暗的半径（负值 = 整屏压黑）
    pub message_vignette_radius: f32,
    /// 「Message SP」暗角：压暗强度
    pub message_vignette_darkness: f32,
    /// 「Message SP」暗角：噪点亮度
    pub message_vignette_noise: f32,
    /// 「Message SP」暗角：细横线亮度
    pub message_vignette_line: f32,
    /// 「Message SP」暗角：时间轴模式的整体倍率
    pub message_vignette_strength: f32,
    /// 「Message SP」镜头畸变：缩放半径（越大越弱）
    pub message_lens_size: f32,
    /// 「Message SP」镜头畸变：收敛量（负值向内缩）
    pub message_lens_convergence: f32,
    /// 「Message SP」镜头畸变：边缘羽化宽度
    pub message_lens_edge: f32,
    /// 「Message SP」镜头畸变：横向宽高比
    pub message_lens_aspect: f32,
    /// 「Message SP」故障：位移幅度
    pub message_glitch_range: f32,
    /// 「Message SP」故障：时间轴模式的整体倍率
    pub message_glitch_strength: f32,
    /// 「Message SP」光带：带宽（1 = 整屏反相）
    pub message_band_width: f32,
    /// 「Message SP」光带：带边羽化宽度
    pub message_band_smoothness: f32,
    /// 「Message SP」光带：亮度
    pub message_band_brightness: f32,
    /// 「Message SP」光带：true 时带是竖的
    pub message_band_vertical: bool,
    /// 「Message SP」万花筒：混合比例
    pub message_kaleido_mix: f32,
    /// 「Message SP」万花筒：时间轴模式的整体倍率
    pub message_kaleido_strength: f32,
    /// 「Message SP」万花筒：彩色贴图的对比度
    pub message_kaleido_contrast: f32,
    /// 「Message SP」万花筒：彩色贴图的饱和度
    pub message_kaleido_saturation: f32,
    /// 「Message SP」万花筒：色相偏移（0~1 是一整圈）
    pub message_kaleido_hue: f32,
    /// 「Message SP」万花筒：中心蒙板半径
    pub message_kaleido_center: f32,
    /// 「Message SP」万花筒：中心蒙板羽化宽度
    pub message_kaleido_smoothness: f32,
    /// 「Message SP」曝光：亮度
    pub message_exposure: f32,
    /// 「Message SP」曝光：饱和度
    pub message_saturation: f32,
    /// 「Message SP」曝光：对比度
    pub message_contrast: f32,
    /// 「Message SP」泛光：亮度（0 = 不跑这一趟）
    pub message_bloom_brightness: f32,
    /// 「Message SP」泛光：时间轴模式的整体倍率
    pub message_bloom_strength: f32,
    /// 「Message SP」泛光：合成强度
    pub message_bloom_intensity: f32,
    /// 「Message SP」泛光：亮部提取阈值
    pub message_bloom_threshold: f32,
    /// 「Message SP」泛光：采样半径
    pub message_bloom_radius: f32,
    /// 「Message SP」方块粒子：出场时刻（秒）
    pub message_particle_start: f64,
    /// 「Message SP」方块粒子：每个方块的存活秒数
    pub message_particle_lifetime: f64,
    /// 「Message SP」方块粒子：每层同时存在的个数
    pub message_particle_count: u32,
    /// 「Message SP」方块粒子：边长（按画面高度的一半计）
    pub message_particle_size: f32,
    /// 「Message SP」方块粒子：上飘速度（同上，每秒）
    pub message_particle_speed: f32,
    /// 「Message SP」方块粒子：这个高度以上的部分淡出（0 = 底边、1 = 顶边）
    pub message_particle_hide_y: f32,
    /// 「Message SP」方块粒子：淡出边界的羽化宽度
    pub message_particle_hide_smoothness: f32,
    /// 「Message SP」方块粒子：是否加一圈低透明光晕
    pub message_particle_glow: bool,
    /// 「Message SP」方块粒子：整体透明度
    pub message_particle_opacity: f32,
    /// 「雪降SP」特殊演出：由输入谱面的文件名强制开启（见 `is_xuejiang_sp_chart`），
    /// 不是配置项 —— 前端不传，配置文件里写了也会在 `generate_resource` 里按文件名覆盖。
    /// `to_config()` 把它透传成 `dps::config::Config::xuejiang_sp_mode`。
    pub xuejiang_sp: bool,
    /// 「雪降SP」特殊演出：伪装谱面的音符数（分数按 `combo / 这个数 × 总分` 算）
    pub xuejiang_sp_fake_notes: f64,
    /// 「雪降SP」特殊演出：伪装阶段进度条按音乐时间匀速走满所需的秒数（120 秒时 240 COMBO 处约 0.72）
    pub xuejiang_sp_fake_bar_seconds: f32,
    /// 「雪降SP」特殊演出：揭开伪装的 COMBO 数
    pub xuejiang_sp_burst_combo: u32,
    /// 「雪降SP」特殊演出：分数倒滚窗口的倍率（1 = 滚到下一个音符判定的那一刻）
    pub xuejiang_sp_roll_scale: f32,
    /// 「雪降SP」特殊演出：伪装阶段右下角的难度文本
    pub xuejiang_sp_diff_fake: String,
    /// 「雪降SP」特殊演出：揭开伪装后右下角的难度文本
    pub xuejiang_sp_diff_real: String,
    /// 「雪降SP」特殊演出：音量进度条的归一化分位（0~1）
    pub xuejiang_sp_volume_percentile: f32,
    /// 「雪降SP」特殊演出：音量进度条响应的指数（1 = 线性，2 = 平方）
    pub xuejiang_sp_volume_gamma: f32,
    /// 「雪降SP」特殊演出：音量进度条的平滑时间常数（秒）
    pub xuejiang_sp_volume_smooth: f32,
    /// 「雪降SP」特殊演出：连击数换成表情的第一次判定时刻（秒）
    pub xuejiang_sp_face_hit_start: f64,
    /// 「雪降SP」特殊演出：表情轮次的间隔（秒）
    pub xuejiang_sp_face_period: f64,
    /// 「雪降SP」特殊演出：表情一共几轮（0 = 不显示）
    pub xuejiang_sp_face_rounds: u32,
    /// 「雪降SP」特殊演出：每轮从「展示」到判定提前多少秒开始（3.5897）
    pub xuejiang_sp_face_lead_show: f64,
    /// 「雪降SP」特殊演出：每轮从「开始滚动」到判定提前多少秒开始（2.8205）
    pub xuejiang_sp_face_lead_roll: f64,
    /// 「雪降SP」特殊演出：音符刚出现时连击数位置的表情
    pub xuejiang_sp_face_text_show: String,
    /// 「雪降SP」特殊演出：音符开始滚动时连击数位置的表情
    pub xuejiang_sp_face_text_roll: String,
    /// 「雪降SP」特殊演出：音符被判定时连击数位置的表情
    pub xuejiang_sp_face_text_hit: String,
    pub render_bg: bool,
    pub render_bg_dim: bool,
    /// 「纯色背景」：给了颜色就不画谱面背景贴图，整屏直接铺这一个颜色（rgb，0~1）。
    /// `None`（默认）= 照旧画背景图；界面上留空即关。
    #[serde(default, skip_serializing_if = "Option::is_none", with = "crate::color_hex::option")]
    pub solid_bg: Option<[f32; 3]>,
    /// 「背景暗淡」：黑色遮罩的不透明度（0~1）。作为渲染参数时会**覆盖**谱面信息里的同名值。
    pub background_dim: f32,

    // ---------------------- 谱面侧渲染参数 ----------------------
    // 这些键与 `dps::info::ChartInfo` 同名；谱面信息自身的值存不下来（改一次就随谱面走），
    // 所以在这里单独存一份。现在它们是配置项：`ConfigView` 的 `buildConfig()` 会把它们发出去，`RenderView` 的
    // `buildParams()` 再把它们并进发给后端的 `info`（**配置值优先** ⇒ 导入谱面不再覆盖它们）。
    // 因此这里只负责**存下来**（预设 / config.toml / 渲染页工作配置），Rust 侧不再做覆盖。
    /// 「强制宽高比」：按 `aspect_ratio` 强制画面比例；关闭时只保证画面不超过该比例
    pub force_aspect_ratio: bool,
    /// 「折叠式入场」：按键的入场动画改成折叠式
    pub fold_animation: bool,
    /// 「透明背景」：不画背景图与底色，画面带透明通道（帧序列 / 单帧 PNG 有效）
    pub transparent_bg: bool,
    /// 「画面宽高比」：宽 ÷ 高（默认 16:9 ≈ 1.7777778）。
    /// `to_config()` 把它包成引擎的 `aspect_ratio: Some(..)`（覆盖谱面信息里的比例；`None` = 用谱面自己的）
    pub aspect_ratio: f32,
    /// 「音符统一缩放」
    pub note_uniform_scale: bool,
    /// 「长按部分遮挡」
    pub hold_partial_cover: bool,
    /// 「长按反向遮挡」（负长度长按）
    pub negative_length_hold: bool,
    /// 「长按打击特效间隔倍率」（默认 1）
    pub hold_particle_interval_ratio: f32,
    /// 「判定线长度」（默认 6）
    pub line_length: f32,
    /// 「判定线粗细倍率」：线段判定线的粗细倍数（1 = 原样）
    pub line_thickness_scale: f32,
    /// 「判定线不透明度」：判定线整体的 alpha 倍率（1 = 皮肤原样，0 = 不画）
    pub line_alpha: f32,
    /// 「总分」（默认 1000000）
    pub score_total: u32,
    /// 「预览开始时间」（秒，默认 0）
    pub preview_start: f64,
    /// 「预览结束时间」（秒，默认 0 = 到谱面结尾）
    pub preview_end: f64,
    /// 「谱面偏移」（**秒**，界面上按毫秒编辑，默认 0）；渲染时与谱面文件自身的偏移相加。
    /// 只走谱面信息（`ChartInfo.offset`）通道，`to_config()` 不写进引擎配置 —— 否则引擎会把两边相加
    pub offset: f64,

    pub render_block_area: bool,
    pub simplified_block_area: bool,
    /// 「噪域打击光晕」：按键被判中时在噪域上点亮一圈光晕（官方游玩时的触摸 hover 效果）
    pub block_area_hover: bool,
    /// 「噪域打击光晕半径」：光晕作用半径，基准与官方一致（0.5）
    pub block_area_hover_radius: f32,
    /// 「简化噪域文字」：简化噪域时把噪域编号印在每个方块正中心
    pub simplified_block_area_text: bool,
    /// 「噪域优化」：把几何与动画形状相同的噪域条目认成**同一个噪域的多次出现**，编号共享
    pub block_area_reuse: bool,
    /// 「强制定位」：忽略谱面自带的噪域，整屏铺一块噪域，并在每个按键周围挖掉一个矩形
    pub block_area_force_position: bool,
    /// 「强制定位」：按键矩形的高度 = 该值 × 屏幕高度（默认 0.2 = 20% 屏高）
    pub block_area_force_height: f32,
    /// 「强制定位」：按键矩形的半宽 = 该值 × (屏幕高度 / 10)，基准与判定范围一致
    pub block_area_force_width: f32,
    /// 「强制定位」：把矩形本身也着色画出来（默认只挖洞）
    pub block_area_force_show: bool,
    /// 「强制定位」：挖洞的时间窗（秒，默认 3）。只有判定时刻进入本值以内的按键才挖洞
    pub block_area_force_time: f32,
    /// 「强制定位」：判定之后的**延后视窗**（秒，默认 0.3）——判定完洞再停留这么久才被噪域盖回
    pub block_area_force_delay: f32,
    /// 「反向强制定位」：把强制定位的矩形本身当噪域画出来（矩形内也挡住触摸），其余地方不铺
    /// 噪域（默认关闭）
    pub block_area_force_invert: bool,
    /// 「保留原噪域」：强制定位不再忽略谱面自带的噪域，而是与整屏那块合成噪域叠着画
    ///（原版噪域在上层）；判定同样保留它。只开启强制定位时才有意义（默认关闭）
    pub block_area_force_keep_noise: bool,
    /// 「岩浆噪域」：把完整噪域的填充换成按屏幕平铺的 MC 贴图 —— 还没生效（appear..enable）
    /// 印 netherrock，生效中与生效结束后印 lava（16 帧、每帧 160ms 循环）。
    /// 只在**没打开**「简化噪域」时生效，且只贴谱面里真实的普通噪域；打开时会把
    /// 「噪声斑点 / 噪域扭曲 / 噪域火花」当成关闭（默认关闭）
    pub block_area_lava: bool,
    /// 「屏幕进水」总开关（高级 → 更多）：整屏盖一层 Minecraft 水的贴图（在噪域图层之后、压在判定线/音符/UI 之上），并启用「按键血量」系统。默认关闭。
    pub water_screen: bool,
    /// 水层的不透明度（0~1）。默认 `0.5`。
    pub water_opacity: f32,
    /// 水贴图向下流动的速度，单位「屏幕高 / 秒」；`0` 表示静止。默认 `0.15`。
    pub water_flow_speed: f32,
    /// 水贴图每格的尺寸：一格高 = 屏幕高 / 这个值（贴图是方形，格宽同格高）。默认 `16.`（1/16 屏高）。
    pub water_cell_scale: f32,
    /// 每个按键的血量（点）。按键只要被画在屏幕里，就会按下面的速度持续掉血，归零即「死亡」。默认 `1.`。
    pub water_hp: f32,
    pub water_drown_delay: f32,
    /// 每次扣血的血量（点）。默认 `1.`。
    pub water_damage: f32,
    /// 两次扣血之间的间隔（秒）。默认 `1.`。
    pub water_damage_interval: f32,
    /// 按键死亡后「常红 + 倾斜 + 淡出」持续多久（秒），之后彻底消失。默认 `0.5`。
    pub water_death_time: f32,
    /// 按键死亡瞬间喷出的白色粒子数量。默认 `8.`。
    pub water_death_particles: f32,
    /// 按键受伤 / 死亡音效的音量（0~1）。默认 `0.5`。
    pub water_sfx_volume: f32,
    /// 受伤 / 死亡音效的并发上限（1~512）。默认 `500.`。
    pub water_sfx_max: f32,
    /// 「谱面进岩浆」总开关（高级 → 更多）：打击按键时在谱面上方留下一块岩浆，岩浆往下蔓延
    /// 并下落，碰到岩浆的按键开始灼烧掉血。默认关闭。
    pub lava_fall: bool,
    /// 岩浆块的不透明度（0~1）。默认 `0.85`。
    pub lava_opacity: f32,
    /// 岩浆往下蔓延 / 下落的速度，单位「屏幕高 / 秒」。默认 `0.12`。
    pub lava_flow_speed: f32,
    /// 岩浆块的半宽（屏幕宽的一半 = `1.`）。默认 `0.12`。
    pub lava_blob_size: f32,
    /// 岩浆块长满之后的长度（屏幕高的几分之几）。默认 `0.35`。
    pub lava_length: f32,
    /// 每个按键的血量（点）。碰到岩浆后按下面的节奏持续掉血，归零即「烧死」。默认 `1.`。
    pub lava_hp: f32,
    /// 碰到岩浆之后要累计灼烧多久才开始掉血（秒）。默认 `1.`。
    pub lava_burn_delay: f32,
    /// 每次灼烧扣血的血量（点）。默认 `1.`。
    pub lava_damage: f32,
    /// 两次灼烧扣血之间的间隔（秒）。默认 `1.`。
    pub lava_damage_interval: f32,
    /// 按键烧死后「常红 + 倾斜 + 淡出」持续多久（秒），之后彻底消失。默认 `0.5`。
    pub lava_death_time: f32,
    /// 按键烧死瞬间喷出的白色粒子数量。默认 `8.`。
    pub lava_death_particles: f32,
    /// 灼烧 / 烧死音效的音量（0~1）。默认 `0.5`。
    pub lava_sfx_volume: f32,
    /// 灼烧音效的并发上限（1~512）。默认 `500.`。
    pub lava_sfx_max: f32,
    /// 「噪域颜色」：简化噪域的颜色，默认 `#E61A1A`
    #[serde(with = "crate::color_hex")]
    pub block_area_color: [f32; 3],
    /// 「噪域颜色」：普通（完整）噪域的颜色，只取它的**色相**去整体旋转官方配色
    ///（饱和度与明度保持官方值）；默认 `#E61A1A` ⇒ 旋转 0 ⇒ 与改动前逐位一致
    #[serde(with = "crate::color_hex")]
    pub block_area_normal_color: [f32; 3],
    #[serde(with = "crate::color_hex")]
    pub simplified_block_area_text_color: [f32; 3],
    #[serde(with = "crate::color_hex")]
    pub simplified_block_area_text_pale_color: [f32; 3],
    pub block_area_alpha: f32,
    pub block_area_reveal: bool,
    pub block_area_reveal_cutouts: bool,
    pub block_area_reveal_outline: bool,
    pub block_area_reveal_alpha: f32,
    /// 「激活性对调」：把噪域「已生效 / 未生效」两种画法互换。
    pub block_area_swap_activation: bool,
    pub block_area_draw_on_top: bool,
    pub block_area_ignore_skin: bool,
    pub block_area_density: f32,
    /// 「噪域火花」：完整噪域里那层火花点阵（默认开）
    pub block_area_spark: bool,
    pub block_area_noise_blotch: bool,
    pub block_area_displace_strength: f32,
    /// 「取色半径」：噪域从周围取色时把取色点再推开的倍数（默认 1.0 = 官方行为）
    pub block_area_color_radius: f32,
    /// 「背景混入」：填充里露出底下画面的比例（默认 0.667 = 官方行为，0 = 纯填充色）
    pub block_area_fill_strength: f32,
    pub block_area_pixel_scale: f32,
    pub block_area_displace_speed: f32,
    pub block_area_noise_radius: f32,
    pub block_area_noise_smoothness: f32,
    pub block_area_edge_noise: f32,
    /// 「边界不透明度」：噪域外圈描边的 alpha（默认 0.8 = 官方）
    pub block_area_edge_opacity: f32,
    /// 「边界颜色」：噪域描边的颜色；`None` = 官方描边色（跟着「噪域颜色」的色相走）
    #[serde(default, skip_serializing_if = "Option::is_none", with = "crate::color_hex::option")]
    pub block_area_edge_color: Option<[f32; 3]>,
    /// 「辉光强度」：描边外侧那圈辉光的强度（默认 0.8 = 官方）
    pub block_area_glow_intensity: f32,
    /// 「辉光颜色」：辉光的颜色；`None` = 官方辉光色
    #[serde(default, skip_serializing_if = "Option::is_none", with = "crate::color_hex::option")]
    pub block_area_glow_color: Option<[f32; 3]>,
    /// 「流光速度」：噪域表面那道光扫过的速度（默认 37.9 = 官方，0 = 关掉）
    pub block_area_shine_speed: f32,
    /// 「流光亮度」：流光叠在噪域上的亮度（默认 0.12 = 官方）
    pub block_area_shine_brightness: f32,
    /// 「未激活不透明度」：还没到生效时间的噪域块的 alpha（默认 0.4 = 官方）
    pub block_area_disabled_opacity: f32,
    /// 「取色模糊」：场景快照的模糊半径（单位快照纹素，默认 0 = 官方单点取色）
    pub block_area_color_blur: f32,
    /// 「噪点演化速度」：噪声图案本身的变化速度（默认 0.03 = 官方，0 = 静止）
    pub block_area_noise_evo_speed: f32,
    /// 「火花颜色」：火花点阵的颜色；`None` = 官方火花色
    #[serde(default, skip_serializing_if = "Option::is_none", with = "crate::color_hex::option")]
    pub block_area_spark_color: Option<[f32; 3]>,
    /// 「火花强度」：火花点阵的密度 / 亮度（默认 5.69 = 官方）
    pub block_area_spark_opacity: f32,
    /// 「火花抖动」：火花点阵沿噪声位移的幅度（默认 0.2 = 官方）
    pub block_area_spark_hue_shift: f32,
    /// 「火花位移」：火花采样噪声的缩放（默认 2.39 = 官方）
    pub block_area_spark_displace: f32,
    /// 「噪域色调」：噪域自身的染色；`None` = 官方红
    #[serde(default, skip_serializing_if = "Option::is_none", with = "crate::color_hex::option")]
    pub block_area_noise_tint: Option<[f32; 3]>,
    /// 「明暗对比」：填充里噪声阴影的浓度（默认 0.411 = 官方，0 = 纯色填充）
    pub block_area_displace_blend: f32,
    pub direct_block_hollow: bool,
    /// 「噪域扭曲」：关掉后噪域不扭曲（填充位移与边缘破碎归零），只剩纯色/场景快照 + 透明度
    pub block_area_distort: bool,
    pub render_judge_range: bool,
    /// Tap / Hold 判定范围半宽 = 该值 × (屏幕高度 / 10)
    pub judge_range_width: f32,
    /// Flick / Drag 判定范围半宽 = 该值 × (屏幕高度 / 10)，与 Tap / Hold 的
    /// `judge_range_width` 同一单位（默认 2.1，略宽于 1.9）
    pub judge_range_width_flick: f32,
    pub judge_range_length: f32,
    pub judge_range_time: f64,
    pub judge_range_fade_time: f64,
    pub judge_range_alpha: f32,
    #[serde(with = "crate::color_hex")]
    pub judge_range_color: [f32; 3],
    /// 判定范围与噪域重合的部分是否让给噪域（官方行为 = 开）
    pub judge_range_noise_occlusion: bool,
    /// 「拖影效果」：只保留最近几帧的残影（引擎侧见 `DPS` 的 `Resource::keep_target`）
    pub preserve_framebuffer: bool,
    /// 「鬼影效果」：每帧不清外层目标，旧帧残影一直累积；不画背景。
    pub ghost_effect: bool,
    pub render_extra: bool,
    /// 「纯配置谱面」：解析完谱面后把判定线拍平，只留下按键在屏幕上的横向位置
    /// （见 dps 的 `core::pure_config`）。谱面文件不受影响，默认关闭。
    pub pure_config_chart: bool,
    /// 「纯配置谱面」的判定线高度：`0` 是屏幕底边、`1` 是屏幕顶边、`0.5` 是正中
    pub pure_config_chart_line_y: f32,
    /// 「纯配置谱面」的按键流速：判定线高度与长按尾端都按它算
    pub pure_config_chart_speed: f64,
    /// 「纯配置谱面 · 竖判定线」：判定时刻的角度接近竖直的按键分到屏幕左右两条竖判定线上
    pub pure_config_chart_side_lines: bool,
    /// 「纯配置谱面」竖判定线距最近那条屏幕竖边的距离：`0.5` 是屏幕正中、`0.1` 是离边一成
    pub pure_config_chart_side_x: f32,
    /// 「纯配置谱面」竖直判定的角度阈值：与水平方向相差多少度以内仍算横向按键，默认 45
    pub pure_config_chart_angle: f32,
    /// 「纯配置谱面 · 按键噪域」：判定时刻落在噪域里的按键，渲染时在它周围长出一块噪域矩形，
    /// 判定时这块矩形也当噪域（挡住触摸）
    pub pure_config_chart_noise: bool,
    /// 「纯配置谱面 · 按键噪域」矩形高度：全高 = 该值 × 屏幕高度（默认 0.1 ⇒ 10% 屏高）
    pub pure_config_chart_noise_height: f32,
    /// 「纯配置谱面 · 按键噪域」矩形宽度：半宽 = 该值 × 屏幕高度 / 10（与判定范围同一套基准）
    pub pure_config_chart_noise_width: f32,
    /// 「纯配置谱面 · 按键噪域」时间窗（秒）：判定时刻进入本值以内的按键才长矩形（默认 0.13）
    pub pure_config_chart_noise_time: f32,
    /// 「纯配置谱面 · 按键噪域」延后视窗（秒）：判定完成后矩形再停留这么久才消失（默认 0）
    pub pure_config_chart_noise_delay: f32,
    /// 「定轨谱面」：把所有判定线拍平成一条横向基准线，按键按判定时刻吸附到固定轨道
    /// （见 dps 的 `core::fixed_lane`）。与「纯配置谱面」互不影响，谱面文件不受影响，默认关闭。
    pub fixed_lane_chart: bool,
    /// 「Rizline · Phi 样式」：Rizline 谱面的按键换成 Phigros 的 TAP / HOLD / DRAG 材质，
    /// 界面也换成 DPS 自己的；判定线、轨道、演出与镜头缩放照谱面原样（见 dps 的 `rizline` 模块）。
    /// 关闭时按键是 Rizline 的圆形材质、也不画 DPS 的 HUD。谱面文件不受影响，默认关闭。
    pub rizline_phi_style: bool,
    /// 「定轨谱面」相邻轨道间隔：屏宽的几成，`0.14` 就是屏宽的 14%
    pub fixed_lane_gap: f32,
    /// 「定轨谱面」按键流速：越大落得越快
    pub fixed_lane_speed: f64,
    /// 「定轨谱面」判定线高度：`0` 是屏幕底边、`1` 是屏幕顶边、`0.5` 是正中
    pub fixed_lane_line_y: f32,
    /// 「定轨谱面」同一轨道上两个按键之间至少留几秒（长按按尾巴算）
    pub fixed_lane_interval: f64,
    /// 「定轨谱面」是否按原谱面画长条（Hold）的长度：关掉只画头部，判定时长不受影响
    pub fixed_lane_hold_length: bool,
    /// 「定轨谱面」是否启用单侧第 3 条轨道：关掉时排不下的按键会叠在最近的轨道上
    pub fixed_lane_third: bool,
    /// 「旋转式谱面」：把所有按键钉在以屏幕中心为圆心的圆周上，一条穿过圆心的判定线以固定角速度扫过按键
    /// （见 dps 的 `core::rotary`）。与其它谱面修改互斥，谱面文件不受影响，默认关闭。
    pub rotary_chart: bool,
    /// 「旋转式谱面」扫描角速度（度/秒）：正数逆时针、负数顺时针
    pub rotary_chart_speed: f64,
    /// 「旋转式谱面」圆半径（世界单位，`1` 是半个屏宽）
    pub rotary_chart_radius: f32,
    /// 「旋转式谱面」是否让同一时刻的按键完全重叠：关掉时沿半径方向按层错开
    pub rotary_chart_overlap: bool,
    /// 「旋转式谱面」沿半径方向的层间距（世界单位）：判定时刻太近的按键靠它错开
    pub rotary_chart_offset: f32,
    /// 长按条身是否贴着圆周画成弧。
    pub rotary_chart_arc: bool,
    /// 「扫线式谱面」：按键留在原横坐标上，一条横贯屏幕的判定线沿纵向来回扫过它们，扫到某颗按键的纵坐标时
    /// 正好是它的判定时刻（见 dps 的 `core::sweep`）。与其它谱面修改互斥，默认关闭。
    pub sweep_chart: bool,
    /// 「扫线式谱面」扫动速度（屏幕高度/秒）：越大扫得越快、屏幕上同时看到的按键越少
    pub sweep_chart_speed: f32,
    /// 「扫线式谱面」安全区：折返处离上下屏幕边的距离（占屏幕高度的比例），两条界线半透明画出来
    pub sweep_chart_safe: f32,
    /// 「扫线式谱面」浮现结束（＝可见范围）：判定前多少趟完全显现，占一趟的比例（0.4 = 四成）
    pub sweep_chart_window: f32,
    /// 「扫线式谱面」浮现开始：判定前多少趟开始从全透明淡入（0.5 = 半趟前）
    pub sweep_chart_fade: f32,
    /// 「扫线式谱面」未轮到这一趟的按键（提前露出、属于另一个扫向的）的不透明度（1 = 不透明，0.5 = 半透明）
    pub sweep_chart_early_alpha: f32,
    /// 「扫线式谱面 · 双押提示方向」：按键皮肤是否跟着扫向走 —— 开启时从下往上扫的那一趟用单押版、
    /// 掉头往下扫的那一趟用多押版（把多押版皮肤当扫向提示）；关闭时与普通谱面一样，只看「多押提示」
    /// 与按键自己的 `multipleHint`。默认开启，保持加这个开关之前的样子。
    pub sweep_chart_hint_direction: bool,
    /// 「谱面修改 · 按键替换」：按下面四组映射把按键换成另一种键型，四种源键型各自独立，默认关闭
    pub chart_mod_replace: bool,
    /// 按键替换：`TAP` 换成哪种键型（`tap` / `drag` / `hold` / `flick`，换成它自己等于不动）
    pub chart_mod_replace_tap: String,
    /// 按键替换：`DRAG` 换成哪种键型
    pub chart_mod_replace_drag: String,
    /// 按键替换：`HOLD` 换成哪种键型
    pub chart_mod_replace_hold: String,
    /// 按键替换：`FLICK` 换成哪种键型
    pub chart_mod_replace_flick: String,
    /// 「谱面修改 · 随机按键」：每个按键在四种键型里随机挑一个，默认关闭
    pub chart_mod_random: bool,
    /// 「谱面修改 · 随机流速」：每个按键随机乘一个倍率（长按连尾端一起乘，判定时刻不变），默认关闭
    pub chart_mod_random_speed: bool,
    /// 随机流速的倍率下限（`1` 是不变）
    pub chart_mod_random_speed_min: f64,
    /// 随机流速的倍率上限
    pub chart_mod_random_speed_max: f64,
    /// 「谱面修改 · 固定流速」：整张谱面的流速钉成 `chart_mod_fixed_speed_value`，谱面自带的变速事件全部失效，默认关闭
    pub chart_mod_fixed_speed: bool,
    /// 固定流速的流速
    pub chart_mod_fixed_speed_value: f64,
    /// 「谱面修改 · 长条填充」：每个长按拆成一串按键，其余按键换成指定键型，默认关闭
    pub chart_mod_spread_hold: bool,
    /// 长条填充：拆出来的按键换成哪种键型（`tap` / `drag` / `hold` / `flick`）
    pub chart_mod_spread_hold_note_type: String,
    /// 长条填充的间隔，单位是 1/32 拍（谱面修改工具里的一「tick」）
    pub chart_mod_spread_hold_interval: f64,
    /// 「谱面修改 · 长条延长」：每个长按的尾端拖到音乐结束前留白这么久（判定线高度跟着接长），默认关闭
    pub chart_mod_extend_hold: bool,
    /// 长条延长在音乐结尾留的空白（秒）
    pub chart_mod_extend_hold_blank: f64,
    /// 「谱面修改 · 复制音符」：每个按键在同一时刻复制成多份叠在一起，默认关闭
    pub chart_mod_copy: bool,
    /// 复制音符：复制后一共几份（`1` 等于原样）
    pub chart_mod_copy_times: usize,
    /// 复制音符：这几份以原按键的中轴左右对称散开的总跨度（半个屏幕宽是 1；`0` = 全部叠在原位）
    pub chart_mod_copy_offset: f32,
    /// 「谱面修改 · 随机位置」：每个按键的横向位置随机落在 `±chart_mod_random_pos_range`，默认关闭
    pub chart_mod_random_pos: bool,
    /// 随机位置的横向幅度（半个屏幕宽是 1）
    pub chart_mod_random_pos_range: f32,
    /// 「谱面修改 · 陈列按键」：整张谱面的按键按时间收到一条基准线的四条站位上，默认关闭
    pub chart_mod_arrange: bool,
    /// 陈列按键：四条站位的横向间隔（半个屏幕宽是 1，站位移在 `±gap` 与 `±3 * gap`）
    pub chart_mod_arrange_gap: f32,
    /// 陈列按键：基准线钉在屏幕纵向的哪个高度（`0` 屏幕底边、`1` 屏幕顶边）
    pub chart_mod_arrange_line_y: f32,
    /// 陈列按键：基准线的按键流速
    pub chart_mod_arrange_speed: f64,
    /// 「谱面修改」的落地顺序：界面按用户勾选的先后写进来
    /// （`replace` / `random` / `fixed_speed` / `random_pos` / `spread` / `extend` / `copy`），
    /// dps 按这个顺序逐个落地。空表、或表里没提到的功能按界面行序排在后面。
    /// 纯配置谱面 / 定轨谱面 / 隐藏按键 / 陈列按键各自与这一类互斥，不在这张表里。
    pub chart_mod_order: Vec<String>,
    /// 「谱面修改 · 隐藏按键」：按键整颗不画出来，判定照常。与其余谱面修改互斥
    pub chart_mod_hide: bool,
    /// 「游玩分屏」：试玩时开两个窗口，主窗口放原谱面、副窗口放改过的谱面（仅对改谱面的功能生效，
    /// 见 [`RenderConfig::clear_chart_mods`]）。只影响试玩入口，不影响渲染成片。
    pub play_split_view: bool,
    pub bg_blurriness: f32,

    pub max_particles: usize,
    pub play_start_time: f64,
    pub play_end_time: Option<f64>,

    /// 「上隐窗口」：判定前**超过**这么多秒的按键不画（单位秒，`0` = 这一侧不裁剪）。
    /// 按键在窗口边缘自己淡出，只跟「还差多少秒判定」有关，与它离判定线多远无关；
    /// 长按条身跨过边界时按流速换算成局部纵坐标再截断。
    pub fade_above: f32,
    /// 「下隐窗口」：判定前**不到**这么多秒（判定后也算）的按键不画（单位秒，`0` = 这一侧不裁剪）。
    pub fade_below: f32,
    /// 旧版单值「上隐 / 下隐」（正 = 上隐、负 = 下隐）。只在读旧预设 / 旧任务时出现，
    /// 由 [`RenderConfig::migrate_fade`] 换算进上面两个窗口，新配置不再写这个键。
    /// 旧值按半屏距离存的，换算时数值原样搬成秒，观感以默认流速为准。
    ///
    /// 不写出去：预设与工作配置文件是 TOML，表示不了 `None`，而且新配置本来就不该再带它。
    #[serde(skip_serializing_if = "Option::is_none")]
    pub fade: Option<f32>,
    pub alpha_tint: bool,
}

impl RenderConfig {
    /// 关掉「谱面修改」这一类里的全部功能：纯配置谱面、定轨谱面、陈列按键、隐藏按键与六个按键功能
    /// （它们走 dps 里同一个入口，见 `Chart::apply_chart_mods`）。
    ///
    /// 游玩分屏的副窗口要原样留着，主窗口则要还原成原谱面 —— 判断「哪些配置算改谱面」只在这里
    /// 写一遍，以后再加同类功能就只要往这里补一行。
    pub fn clear_chart_mods(&mut self) {
        self.pure_config_chart = false;
        self.fixed_lane_chart = false;
        self.rotary_chart = false;
        self.rotary_chart_arc = true;
        self.sweep_chart = false;
        self.chart_mod_replace = false;
        self.chart_mod_random = false;
        self.chart_mod_fixed_speed = false;
        self.chart_mod_spread_hold = false;
        self.chart_mod_extend_hold = false;
        self.chart_mod_copy = false;
        self.chart_mod_random_pos = false;
        self.chart_mod_arrange = false;
        self.chart_mod_hide = false;
        self.chart_mod_order.clear();
    }

    /// `RenderConfig` 与引擎 `Config` 同名字段直接对拷，只有这几处键名不同。
    const CONFIG_ALIASES: [(&str, &str); 6] = [
        ("renderLoading", "enterAnimation"),
        ("baoyingSp", "baoyingSpMode"),
        ("jingluanSp", "jingluanSpMode"),
        ("mopemopeSp", "mopemopeSpMode"),
        ("messageSp", "messageSpMode"),
        ("xuejiangSp", "xuejiangSpMode"),
    ];

    /// 只走**谱面信息**（`ChartInfo`）通道、不写进引擎配置的键。
    ///
    /// `offset` 在 dps 里是 `ChartInfo.offset`：`RenderView` / `BatchView` 的 `buildParams()` 会把它
    /// 从配置覆盖进 `info`（见 `src/config/chartSide.ts`），而引擎的播放时间戳算的是
    /// `chart.offset + info.offset + config.offset` —— 这里再写一份就会**叠加两次**。
    const CONFIG_INFO_ONLY: [&str; 1] = ["offset"];

    /// 从旧版单值「上隐 / 下隐」换算成两个窗口；两个窗口已设过任何一侧时不换算。
    ///
    /// 旧版下隐的裁切点是 `0.8 * |fade|`（它的渐隐带是 `[0.8|fade|, |fade|]`），所以旧值 `-f`
    /// 对应「下隐窗口 = 0.8f、上隐窗口 = 0」，旧值 `+f` 对应「上隐窗口 = f、下隐窗口 = 0」。
    /// 旧值是按半屏距离存的，换算后数值原样当成秒用（默认流速下两者大致相当）。
    /// 换完把旧值清掉，同一份配置不会再换一次。
    pub fn migrate_fade(&mut self) {
        let Some(fade) = self.fade.take() else {
            return;
        };
        if self.fade_above > 0. || self.fade_below > 0. {
            return;
        }
        if fade > 0. {
            self.fade_above = fade;
        } else if fade < 0. {
            self.fade_below = -fade * 0.8;
        }
    }

    pub fn to_config(&self) -> Config {
        // 「上隐 / 下隐」的旧值在这里换算一次：这是配置进引擎的唯一入口，前端、旧预设、
        // 旧任务与 CLI 配置都从这儿过，所以迁移只写这一处。
        let mut this = self.clone();
        this.migrate_fade();
        let mut value = serde_json::to_value(this).expect("渲染配置序列化");
        let map = value.as_object_mut().expect("渲染配置是对象");
        for (from, to) in Self::CONFIG_ALIASES {
            if let Some(it) = map.remove(from) {
                map.insert(to.to_string(), it);
            }
        }
        for key in Self::CONFIG_INFO_ONLY {
            map.remove(key);
        }
        // 引擎的 `player_avatar` 是 `String`，界面这边头像没选时是 `None`（序列化成 `null`），
        // 直接交给引擎会报 `invalid type: null, expected a string` 整个预览起不来。
        // 头像只给 DPR 的 `render::build_player` 用，引擎那份填空串即可。
        if map.get("playerAvatar").is_some_and(serde_json::Value::is_null) {
            map.insert("playerAvatar".to_string(), serde_json::Value::String(String::new()));
        }
        // 同理，引擎的 `player_rks` 是 `f32`（只给 DPSimulator 用，DPR 自己走 `BasicPlayer`），
        // 界面上留空时是 `null`，直接交给引擎会报 `invalid type: null, expected f32`。
        if map.get("playerRks").is_some_and(serde_json::Value::is_null) {
            map.insert("playerRks".to_string(), serde_json::Value::from(0.0));
        }
        // 颜色在 `RenderConfig` 里序列化成 `#RRGGBB`，引擎要的是 `[r, g, b]`；直接取内存里的
        // 三分量，别绕十六进制（8 位量化会把默认值的小数改掉）
        for (key, rgb) in [
            ("pendingNoteColor", self.pending_note_color),
            ("mopemopeSpColorA", self.mopemope_sp_color_a),
            ("mopemopeSpColorB", self.mopemope_sp_color_b),
            ("blockAreaColor", self.block_area_color),
            ("blockAreaNormalColor", self.block_area_normal_color),
            ("simplifiedBlockAreaTextColor", self.simplified_block_area_text_color),
            (
                "simplifiedBlockAreaTextPaleColor",
                self.simplified_block_area_text_pale_color,
            ),
            ("judgeRangeColor", self.judge_range_color),
        ] {
            map.insert(key.to_string(), serde_json::to_value(rgb).expect("颜色序列化"));
        }
        map.insert(
            "solidBg".to_string(),
            serde_json::to_value(self.solid_bg).expect("颜色序列化"),
        );
        // 这四个是可空的噪域颜色：`None` 要原样传成 `null`（引擎拿它当「没设过」）
        for (key, rgb) in [
            ("blockAreaEdgeColor", self.block_area_edge_color),
            ("blockAreaGlowColor", self.block_area_glow_color),
            ("blockAreaSparkColor", self.block_area_spark_color),
            ("blockAreaNoiseTint", self.block_area_noise_tint),
        ] {
            map.insert(key.to_string(), serde_json::to_value(rgb).expect("颜色序列化"));
        }
        // 同名字段类型一致；引擎侧的 `#[serde(default)]` 负责补上它独有的键
        serde_json::from_value(value).expect("渲染配置转引擎配置")
    }

}
