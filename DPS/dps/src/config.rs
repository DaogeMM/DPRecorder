use std::fmt;

use bitflags::bitflags;
use serde::{Deserialize, Deserializer, Serialize};

// 只有 `play` 构建里才有 `health_mode` 这个字段（见下面的 `Config`）。
#[cfg(feature = "play")]
use crate::health::HealthConfig;

bitflags! {
    #[derive(Clone, Copy, Default, Deserialize, Serialize, PartialEq, Eq, Debug)]
    #[serde(transparent)]
    pub struct Mods: i32 {
        const AUTOPLAY = 1;
        const FLIP_X = 2;
        const FADE_OUT = 4;
        const FULL_SCREEN_JUDGE = 8;
        const STRICT_JUDGE = 16;
        const CUSTOM_JUDGE = 32;
        const SWEEP_JUDGE = 64;
    }
}

/// 自定义判定窗口。每项单位是毫秒，提前为负、延后为正，表示各档位的外边界。
///
/// TAP / HOLD 依次是 `[BAD-, GOOD-, PERFECT-, PERFECT+, GOOD+, BAD+]`；
/// FLICK / DRAG 依次是 `[PERFECT-, PERFECT+]`。超出边界不匹配，之后按漏键补 Miss。
#[derive(Clone, Copy, Deserialize, Serialize, PartialEq, Debug)]
#[serde(default, rename_all = "camelCase")]
pub struct CustomJudgeWindows {
    #[serde(deserialize_with = "deserialize_bounds6")]
    pub tap: [f32; 6],
    #[serde(deserialize_with = "deserialize_bounds6")]
    pub hold: [f32; 6],
    #[serde(deserialize_with = "deserialize_bounds2")]
    pub flick: [f32; 2],
    #[serde(deserialize_with = "deserialize_bounds2")]
    pub drag: [f32; 2],
}

impl Default for CustomJudgeWindows {
    fn default() -> Self {
        Self {
            tap: [-220., -180., -80., 80., 180., 220.],
            hold: [-220., -180., -80., 80., 180., 220.],
            flick: [-140., 140.],
            drag: [-100., 100.],
        }
    }
}

impl CustomJudgeWindows {
    /// 严判预设的界面初值（不含低帧率补偿，仅用于自定义模式的起点）。
    pub fn strict() -> Self {
        Self {
            tap: [-140., -90., -40., 40., 90., 140.],
            hold: [-140., -90., -40., 40., 90., 140.],
            flick: [-70., 70.],
            drag: [-100., 100.],
        }
    }

    /// 边界必须有限、两侧各自单调，且提前为负 / 延后为正。
    pub fn is_valid(&self) -> bool {
        let finite = self
            .tap
            .iter()
            .chain(self.hold.iter())
            .chain(self.flick.iter())
            .chain(self.drag.iter())
            .all(|v| v.is_finite());
        finite
            && ordered_bounds6(&self.tap)
            && ordered_bounds6(&self.hold)
            && ordered_bounds2(&self.flick)
            && ordered_bounds2(&self.drag)
    }

    /// 把手工改坏或乱序的边界修成合法值，避免判定窗口出现空区间或反向匹配。
    pub fn sanitized(&self) -> Self {
        Self {
            tap: sanitize_bounds6(&self.tap),
            hold: sanitize_bounds6(&self.hold),
            flick: sanitize_bounds2(&self.flick),
            drag: sanitize_bounds2(&self.drag),
        }
    }
}

fn deserialize_bounds6<'de, D>(deserializer: D) -> Result<[f32; 6], D::Error>
where
    D: Deserializer<'de>,
{
    let values = Vec::<f32>::deserialize(deserializer)?;
    // 旧配置多存了最外侧的 MISS 边界，读入时丢掉它们。
    let inner: &[f32] = match values.len() {
        6 => &values,
        8 => &values[1..7],
        len => return Err(serde::de::Error::invalid_length(len, &"6 个边界")),
    };
    Ok([inner[0], inner[1], inner[2], inner[3], inner[4], inner[5]])
}

fn deserialize_bounds2<'de, D>(deserializer: D) -> Result<[f32; 2], D::Error>
where
    D: Deserializer<'de>,
{
    let values = Vec::<f32>::deserialize(deserializer)?;
    let inner: &[f32] = match values.len() {
        2 => &values,
        4 => &values[1..3],
        len => return Err(serde::de::Error::invalid_length(len, &"2 个边界")),
    };
    Ok([inner[0], inner[1]])
}

fn ordered_bounds6(v: &[f32; 6]) -> bool {
    v.windows(2).all(|w| w[0] <= w[1]) && v[2] <= 0.0 && 0.0 <= v[3]
}

fn ordered_bounds2(v: &[f32; 2]) -> bool {
    v[0] <= 0.0 && 0.0 <= v[1]
}

fn sanitize_bounds6(v: &[f32; 6]) -> [f32; 6] {
    let clean = |x: f32| if x.is_finite() { x } else { 0.0 };
    let mut early = [
        clean(v[0]).min(0.0),
        clean(v[1]).min(0.0),
        clean(v[2]).min(0.0),
    ];
    let mut late = [
        clean(v[3]).max(0.0),
        clean(v[4]).max(0.0),
        clean(v[5]).max(0.0),
    ];
    early.sort_by(f32::total_cmp);
    late.sort_by(f32::total_cmp);
    [early[0], early[1], early[2], late[0], late[1], late[2]]
}

fn sanitize_bounds2(v: &[f32; 2]) -> [f32; 2] {
    let clean = |x: f32| if x.is_finite() { x } else { 0.0 };
    [clean(v[0]).min(0.0), clean(v[1]).max(0.0)]
}

#[derive(Clone, Deserialize, Serialize, Default, Debug)]
#[serde(rename_all = "camelCase")]
pub enum ChallengeModeColor {
    White,
    Green,
    Blue,
    Red,
    Golden,
    #[default] 
    Rainbow,
}

impl fmt::Display for ChallengeModeColor {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let s = match self {
            ChallengeModeColor::White   => "white",
            ChallengeModeColor::Green   => "green",
            ChallengeModeColor::Blue    => "blue",
            ChallengeModeColor::Red     => "red",
            ChallengeModeColor::Golden  => "golden",
            ChallengeModeColor::Rainbow => "rainbow",
        };
        write!(f, "{}", s)
    }
}

/// 颜色默认值：代码里按十六进制写（`hex_color("#E61A1A")`），字段本身仍是 0~1 的三分量数组。
///
/// 编译期就换算好，运行时与原来直接写 `[0.9, 0.1, 0.1]` 完全一样；写 HEX 是因为界面
/// 与配置文件里颜色都以 `#RRGGBB` 出现，对颜色只能靠读数字猜。
pub const fn hex_color(hex: &str) -> [f32; 3] {
    let bytes = hex.as_bytes();
    let mut rgb = [0u8; 3];
    let mut index = 0;
    let mut cursor = if !bytes.is_empty() && bytes[0] == b'#' { 1 } else { 0 };
    while index < 3 && cursor + 1 < bytes.len() {
        rgb[index] = hex_nibble(bytes[cursor]) * 16 + hex_nibble(bytes[cursor + 1]);
        index += 1;
        cursor += 2;
    }
    [
        rgb[0] as f32 / 255.0,
        rgb[1] as f32 / 255.0,
        rgb[2] as f32 / 255.0,
    ]
}

const fn hex_nibble(byte: u8) -> u8 {
    match byte {
        b'0'..=b'9' => byte - b'0',
        b'a'..=b'f' => byte - b'a' + 10,
        b'A'..=b'F' => byte - b'A' + 10,
        _ => 0,
    }
}

#[derive(Clone, Deserialize, Serialize)]
#[serde(default)]
#[serde(rename_all = "camelCase")]
pub struct Config {
    #[serde(rename = "adjust_time_new")]
    pub auto_tweak_offset: bool,
    pub aggressive_chart: bool,
    pub aggressive_note: bool,
    pub aggressive_particle: bool,
    pub aspect_ratio: Option<f32>,
    pub audio_buffer_size: Option<u32>,
    #[cfg(target_os = "android")]
    pub audio_compatibility: bool,
    pub challenge_color: ChallengeModeColor,
    pub challenge_rank: u32,
    pub chart_debug_line: f32,
    /// 判定线调试文本里显示哪些项：逗号分隔的名单，取值见 `core::line` 里拼那段文本的地方。
    pub chart_debug_line_fields: String,
    pub chart_debug_note: f32,
    /// 按键调试文本里显示哪些项：逗号分隔的名单，取值见 `core::note::debug_note_text`。
    pub chart_debug_note_fields: String,
    /// 「界面调试」：在界面上叠一行调试文本（目前只有「按键数量」）。
    pub chart_debug_ui: bool,
    /// 界面调试文本的中心锚点：X 以画面半宽为单位、Y 以画面半高为单位，0 为画面中心，1 为边缘，Y 向上为正。
    pub chart_debug_ui_anchor_x: f32,
    pub chart_debug_ui_anchor_y: f32,
    /// 界面调试文本的字号，与 `Ui::text` 的 size 同单位（1 约等于画面半高）。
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
    pub double_click_to_pause: bool,
    pub fxaa: bool,
    pub interactive: bool,
    pub note_scale: f32,
    /// 「统一缩放」：各键型贴图按同一比例缩放，关掉时按各自宽高比拉伸
    pub note_uniform_scale: bool,
    /// 「长按局部遮挡」：长按条身被头尾端帽遮住的那一段按端帽裁掉
    pub hold_partial_cover: bool,
    /// 「负长度长按」：允许长按条长度为负（头尾互换），画出来是反向的条
    pub negative_length_hold: bool,
    /// 长按条粒子的间隔倍率：1.0 = 资源包默认，越小粒子越密
    pub hold_particle_interval_ratio: f32,
    /// 判定线长度（屏宽 / 10），默认 6.0
    pub line_length: f32,
    /// 背景黑色遮罩的不透明度（0~1），0 = 不压暗
    pub background_dim: f32,
    /// 玩家头像：结算界面用的图片路径，留空表示不画
    pub player_avatar: String,
    pub mods: Mods,
    /// 自定义判定边界；`mods` 里 `CUSTOM_JUDGE` 打开时使用，`None` 时界面以当前预设初始化
    pub judge_custom_windows: Option<CustomJudgeWindows>,
    pub mp_enabled: bool,
    pub mp_address: String,
    pub offline_mode: bool,
    #[cfg(any(target_os = "windows", target_os = "linux"))]
    pub fullscreen_mode: bool,
    pub offset: f64,
    pub particle: bool,
    pub particle_square: bool,
    /// 打击特效随机反转：按概率把打击特效贴图做中心对称翻转（同时左右 + 上下，等价于把贴图转 180°）。
    /// 只作用于 Tap / Drag / Flick 的判定特效（一次判定发一颗，于是每颗 note 翻一次）；
    /// Hold 按住期间的持续粒子不参与
    pub hit_fx_random_flip: bool,
    /// 打击特效随机反转的概率（0~1）：每颗打击特效粒子各自按它决定翻不翻，0 = 永不翻转
    pub hit_fx_random_flip_chance: f32,
    /// 打击特效跟随按键旋转：开启时打击特效贴图跟着按键的判定线旋转角一起转；
    /// 关闭时沿用资源包 `info.yml` 里的 `hitFxRotate`
    pub hit_fx_follow_rotation: bool,
    /// 「正弦轨迹」：按键整体一直上下跳动。纯视觉 —— 只动模型矩阵，判定用的时刻 / 高度一个字节都不动。
    /// 轨迹是正弦 `y = A · sin(ω t + φ)`（勾了「整体绝对值」就是 `A · |sin(ω t + φ)|`），t 是谱面时间
    pub note_bounce: bool,
    /// 「正弦轨迹」的 A：幅度，世界单位，1.0 = 屏幕半高（默认 0.05，即半高的 5%）。
    /// 幅度按屏幕高度算而不是按谱面高度算，换分辨率 / 换画幅时看到的跳动比例一致
    pub note_bounce_amplitude: f32,
    /// 「正弦轨迹」的 ω：角频率（rad/s，默认 12.566 = 每秒 2 个周期）
    pub note_bounce_omega: f32,
    /// 「正弦轨迹」的 φ：相位（弧度，默认 0），整体时间上的平移
    pub note_bounce_phase: f32,
    /// 「正弦轨迹」的整体绝对值：打开后取 `|sin|`，只朝一个方向跳（像球落地反弹），关掉则上下对称
    pub note_bounce_absolute: bool,
    /// 「卡顿变速」：全谱按固定周期「停一下、再窜一下」，像原谱里那种一闪一闪的变速。
    /// 改的是谱面的滚动速度曲线，不是纯视觉：按键高度按新曲线重新烘焙，判定时刻仍落在判定线上
    pub stutter_speed: bool,
    /// 「卡顿变速」的周期（秒，默认 0.2）：每段「冻结 + 冲刺」的总长，0.2 = 每秒 5 闪
    pub stutter_speed_interval: f32,
    /// 「卡顿变速」每周期里冻结的比例（0~0.99，默认 0.8）：前 80% 停住，后 20% 按 5 倍速冲过去
    pub stutter_speed_freeze: f32,
    /// 「谱面倒放」：整张谱面与音乐都从结尾往开头放，按键的落点不变（进度条倒转、分数显示改为扣分）
    pub reverse: bool,
    pub player_name: String,
    pub player_rks: f32,
    pub res_pack_path: Option<String>,
    pub sample_count: u32,
    pub low_resolution_mode: bool,
    /// 渲染分辨率倍率（0.25~1.0，1 = 按窗口原尺寸渲染）：小于 1 时谱面画进一张更小的缓冲
    /// 再放大到窗口，省性能 / 出颗粒感；与「低分辨率模式」互斥时以低分辨率模式（×0.5）为准
    pub render_scale: f32,
    pub show_acc: bool,
    pub speed: f32,
    pub touch_debug: bool,
    pub volume_music: f32,
    pub volume_sfx: f32,
    pub volume_bgm: f32,
    pub watermark: String,
    pub notecolor: String,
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
    /// 长按条本体不透明度：只压暗条身，头尾端帽仍按「按键透明度」画。曲线 / 扫线 / 旋转式的
    /// 条身与端帽是同一笔画出来的，那几条路径整条一起变
    pub hold_body_alpha: f32,
    /// 长按条宽度倍率（1 = 皮肤原样）：条身与头尾端帽的横向尺寸一起放大 / 缩小
    pub hold_width_scale: f32,
    /// 拉伸按键优化：按键被横向拉伸（对象横向缩放大于纵向）时，把贴图拆成固定片与拉伸片
    /// 分别画，端帽与 FLICK 中间的图标保持原比例。关闭或没有拉伸时整段原样画
    pub note_split_stretch: bool,
    /// 「Rr」演出：由输入谱面文件名强制开启，不暴露成配置项；排版的这几项调试只在这一模式下生效。
    pub rr_sp: bool,
    /// 「Rr」演出 · 打击特效调试：颜色覆盖（`#RRGGBB`）。留空则用全局的 `hitcolor`，再没有就用资源包里的 AP 色。
    pub rr_hit_fx_color: String,
    /// 「Rr」演出 · 打击特效调试：大小倍率，乘在资源包自带的 `hitFxScale` 上（1.0 为原值）。
    pub rr_hit_fx_scale: f32,
    /// 「Rr」演出 · 打击特效调试：动画速度倍率，1.0 为资源包自带的时长，2.0 则整段动画快一倍。
    pub rr_hit_fx_speed: f32,
    pub hitcolor: String,
    /// 打击特效大小倍率（1 = 资源包原值）：乘在资源包自带的 `hitFxScale` 上
    pub hit_fx_scale: f32,
    /// 打击特效不透明度（1 = 原样，0 = 完全看不见）
    pub hit_fx_alpha: f32,
    /// 打击特效不透明度 · TAP：只压暗 TAP 的打击特效，其余键型不变（1 = 原样）
    pub hit_fx_alpha_tap: f32,
    /// 打击特效不透明度 · Drag（1 = 原样）
    pub hit_fx_alpha_drag: f32,
    /// 打击特效不透明度 · Hold（头、尾与持续粒子同一条透明度）
    pub hit_fx_alpha_hold: f32,
    /// 打击特效不透明度 · Flick
    pub hit_fx_alpha_flick: f32,
    /// 打击特效染色 · TAP（`#RRGGBB`，留空则沿用「打击特效染色」/ 资源包 AP 色）
    pub hit_fx_color_tap: String,
    /// 打击特效染色 · Drag（留空则沿用「打击特效染色」/ 资源包 AP 色）
    pub hit_fx_color_drag: String,
    /// 打击特效染色 · Hold（头、尾与持续粒子同色）
    pub hit_fx_color_hold: String,
    /// 打击特效染色 · Flick
    pub hit_fx_color_flick: String,
    pub linecolor: String,
    pub roman: bool,
    pub chinese: bool,
    /// 按键描边：默认皮肤使用描边版还是官方原版皮肤
    pub note_outline: bool,
    pub combo: String,
    pub lvl: f32,
    pub difficulty: String,
    pub diff: String,
    pub enter_animation: bool,

    // for compatibility
    pub autoplay: Option<bool>,

    pub judge_offset: f64,

    pub render_line: bool,
    pub render_line_extra: bool,
    /// 「判定线粗细倍率」：线段判定线（`render_line` 的普通判定线）的粗细乘上这个值。
    /// 1.0 = 皮肤原样，0.5 = 一半粗，2.0 = 两倍粗；贴图 / gif / 文字 / 画笔判定线不受影响。
    pub line_thickness_scale: f32,
    /// 「判定线不透明度」：判定线整体的 alpha 倍率（1 = 皮肤原样，0 = 整条不画）。
    /// 只乘在判定线自己的 alpha 上，按键、判定范围与其它元素不受影响
    pub line_alpha: f32,
    pub hide_notes_on_negative_line_alpha: bool,
    pub render_note: bool,
    /// 「噪域按键」：按键不再画皮肤贴图，而是把每个按键的矩形交给噪域那一层，用噪域材质画出来。
    ///
    /// 几何与位置和按键本体完全一致（同一套模型变换），只是换了渲染通路：`Note::render`
    /// 把四边形推进 `Resource::note_noise_quads`，`block_area::native::render_all` 再把它们
    /// 当成真方块并进噪域那一趟 —— 所以噪域材质、颜色、密度、扭曲全都跟着噪域配置走。
    /// 曲线长条 / 旋转式弧线仍按原样画：它们的条身不是一块矩形，塞不进噪域方块。
    pub noise_note: bool,
    /// 「噪域按键」的染色：把按键那块噪域方块按**按键类型**上色 —— 取皮肤里那类按键贴图的
    /// 代表色（Tap 蓝 / Drag 黄 / Flick 红 / Hold 灰蓝），再乘上这颗按键本来要画的颜色：
    /// 没单独指定颜色时就是类型色，谱面或「按键染色」给了颜色时再跟着那个颜色偏。
    ///
    /// 只在 `noise_note` 打开时有效；关掉时噪域方块保持噪域原本的颜色。
    pub noise_note_tint: bool,
    /// 「噪域判定线」：判定线本体不再画直线，而是把每条判定线的矩形交给噪域那一层。
    ///
    /// 与「噪域按键」同一条通路：`JudgeLine::render` 把矩形推进 `Resource::line_noise_quads`，
    /// `block_area::native::render_all` 再把它们当成真方块并进噪域那一趟 —— 所以噪域材质、
    /// 颜色、密度、扭曲全都跟着噪域配置走。只对普通（线段）判定线生效：贴图 / gif / 文字 /
    /// 画笔判定线不是一块矩形，仍按原样画。
    pub noise_line: bool,
    /// 「噪域判定线」的染色：把判定线那块噪域方块染成**这条判定线自己的颜色**。
    ///
    /// 只在 `noise_line` 打开时有效；关掉时噪域方块保持噪域原本的颜色。
    pub noise_line_tint: bool,
    pub render_double_hint: bool,
    /// 「待判按键」：把**最近一个将要判定**的按键染成 `pending_note_color` 再画一遍。
    ///
    /// 判定时刻最靠前的那个按键每帧被记进 `Resource::pending_note_time`，噪域那一趟之后
    /// 由 `Chart::render_pending_tint` 让按键用**自己的**绘制代码再画一遍（只换颜色）——
    /// 所以旋转 / 移动时间 / 长条头尾 / 双押贴图全都和本体一致；染色压在噪域之上、不会被
    /// 噪域糊住。
    pub render_pending_note: bool,
    /// 「待判按键」染色用的 rgb（0~1），默认红色
    pub pending_note_color: [f32; 3],
    pub render_ui_pause: bool,
    pub render_ui_name: bool,
    pub render_ui_level: bool,
    pub render_ui_difficulty: bool,
    pub render_ui_score: bool,
    pub render_ui_combo: bool,
    pub render_ui_bar: bool,
    /// 「Milthm 界面」：游玩界面换成 Milthm 的外观（HUD 布局与字体、圆形按键、判定线柔光、
    /// 背景压暗糊化、噪声命中圈与散射粒子）。贴图与字体取自附带包 `appendant.milthm`。
    pub render_ui_milthm: bool,
    /// 「Milthm 界面」的打击特效大小倍率：命中圈直径与散射细条粗细一起乘，1 = 参考工程原大小。
    pub milthm_hit_fx_scale: f32,
    /// 「Milthm 界面」的粒子散射范围倍率：细条飞出的距离与下沉量一起乘，1 = 参考工程原距离。
    pub milthm_hit_fx_range: f32,
    /// 「Milthm 界面」的长条特效间隔（秒）：按住期间每隔这么久补一次散射粒子。
    pub milthm_hold_fx_interval: f32,
    /// 「Milthm 界面」的散射粒子大小倍率：在「打击特效大小」之外再乘一次细条粗细，只影响细条。
    pub milthm_scatter_size: f32,
    /// 「颠倒界面」的谱面开关：谱面相对屏幕的水平中线（中心 X 轴）镜像。
    ///
    /// 靠 `Chart::render` 的模型矩阵把 y 比例取反实现（与 `flip_x` 的 x 比例取反对称），
    /// 噪域、判定线文字、打击特效与坏键标记都跟着模型走。与 `flip_x` 可以同时开启；
    /// 与 `flip_ui`（界面颠倒）各自独立。
    pub flip_chart: bool,
    /// 「颠倒界面」的界面开关：分数 / 连击 / 曲名 / 难度等界面元素原地转 180°（位置不变）。
    ///
    /// 游戏内 UI 由 `Ui::flip_ui` 逐个元素绕自身包围盒中心旋转；谱面本身不受它影响，
    /// 见 `flip_chart`。
    pub flip_ui: bool,
    /// 「镜像角度」：谱面按给定角度做镜像（度，自动对 360 取余）。
    ///
    /// 0（含 360 的整数倍）表示不镜像；其余值是镜线与屏幕水平线的夹角，顺时针为正。
    /// 它独立叠加在 `flip_x` / `flip_chart` 之后 —— 先按那两个开关摆好谱面，再整体镜像；
    /// 判定线、按键、噪域、打击特效与触控判定都跟着一起镜像。
    pub mirror_angle: f32,
    /// 「雪降SP」特殊演出：由输入谱面的文件名强制开启，**不暴露成配置项**（配置文件里留空即可）。
    ///
    /// 打开后右下角难度文本与分数改成伪装值、240 COMBO 处把分数滚回真实值、
    /// 之后的进度条改按音乐响度伸缩。下面 `xuejiang_sp_*` 那组是它的调试参数，
    /// 只影响这个演出的观感，正常出片不用动。
    pub xuejiang_sp_mode: bool,
    /// 「雪降SP」特殊演出：伪装谱面的音符数。分数按 `combo / 这个数 × score_total` 算，
    /// 240 COMBO 时正好是 240/305 的伪装分。
    pub xuejiang_sp_fake_notes: f64,
    /// 「雪降SP」特殊演出：伪装阶段进度条按音乐时间匀速走满所需的秒数。
    /// 伪装成一张这么长的谱面，与判定了几个键无关；120 秒时 240 COMBO 处约在 0.72。
    pub xuejiang_sp_fake_bar_seconds: f32,
    /// 「雪降SP」特殊演出：揭开伪装的 COMBO 数（谱面上这一处是两个 FLICK）
    pub xuejiang_sp_burst_combo: u32,
    /// 「雪降SP」特殊演出：分数倒滚窗口的倍率。1 = 滚到下一个音符判定的那一刻，
    /// 0.5 = 提前一半结束，0 = 立刻跳到真实分数。
    pub xuejiang_sp_roll_scale: f32,
    /// 「雪降SP」特殊演出：伪装阶段右下角的难度文本
    pub xuejiang_sp_diff_fake: String,
    /// 「雪降SP」特殊演出：揭开伪装后右下角的难度文本
    pub xuejiang_sp_diff_real: String,
    /// 「雪降SP」特殊演出：音量进度条的归一化分位（0~1）。
    /// 取整首音乐各窗口响度的这个分位当满条，太高会让条一直很细、太低会长期贴满。
    pub xuejiang_sp_volume_percentile: f32,
    /// 「雪降SP」特殊演出：音量进度条响应的指数。1 = 线性（条长期在 0.8 以上），2 = 平方。
    pub xuejiang_sp_volume_gamma: f32,
    /// 「雪降SP」特殊演出：音量进度条的平滑时间常数（秒），越小越跟手、越大越抖不动
    pub xuejiang_sp_volume_smooth: f32,
    /// 「雪降SP」特殊演出：连击数换成表情的第一次判定时刻（秒）。这一处是第 1888 个音符，
    /// 四轮之间间隔 4.1026 秒（234 BPM 的 16 拍）。
    pub xuejiang_sp_face_hit_start: f64,
    /// 「雪降SP」特殊演出：表情轮次的间隔（秒）
    pub xuejiang_sp_face_period: f64,
    /// 「雪降SP」特殊演出：表情一共几轮，0 表示不显示表情
    pub xuejiang_sp_face_rounds: u32,
    /// 「雪降SP」特殊演出：每轮从「展示」到判定要提前多少秒开始（3.5897 秒）
    pub xuejiang_sp_face_lead_show: f64,
    /// 「雪降SP」特殊演出：每轮从「开始滚动」到判定要提前多少秒开始（2.8205 秒）
    pub xuejiang_sp_face_lead_roll: f64,
    /// 「雪降SP」特殊演出：音符刚出现时连击数位置的表情
    pub xuejiang_sp_face_text_show: String,
    /// 「雪降SP」特殊演出：音符开始滚动时连击数位置的表情
    pub xuejiang_sp_face_text_roll: String,
    /// 「雪降SP」特殊演出：音符被判定时连击数位置的表情
    pub xuejiang_sp_face_text_hit: String,
    /// 「报应SP」界面：分数、连击数、难度、曲名改用资源包里的手绘贴图。
    /// 由输入谱面文件名强制开启，不暴露成配置项。
    pub baoying_sp_mode: bool,
    /// 「报应SP」界面：左上角 WOW! 贴图的高度（界面单位，会再乘界面缩放）
    pub baoying_sp_wow_height: f32,
    /// 「报应SP」界面：WOW! 贴图向右的偏移（正值右移）
    pub baoying_sp_wow_offset_x: f32,
    /// 「报应SP」界面：WOW! 贴图向下的偏移（正值下移）
    pub baoying_sp_wow_offset_y: f32,
    /// 「报应SP」界面：左下角曲名贴图的高度
    pub baoying_sp_title_height: f32,
    /// 「报应SP」界面：曲名贴图向右的偏移（正值右移）
    pub baoying_sp_title_offset_x: f32,
    /// 「报应SP」界面：曲名贴图向下的偏移（正值下移）
    pub baoying_sp_title_offset_y: f32,
    /// 「报应SP」界面：右上角分数向右的偏移（正值右移）
    pub baoying_sp_score_offset_x: f32,
    /// 「报应SP」界面：右上角分数向下的偏移（正值下移）
    pub baoying_sp_score_offset_y: f32,
    /// 「报应SP」界面：右上角分数单个数字的高度
    pub baoying_sp_score_height: f32,
    /// 「报应SP」界面：右上角分数相邻数字之间的间距
    pub baoying_sp_score_gap: f32,
    /// 「报应SP」界面：分数数字的横向挤压倍率（1 为原始比例，小于 1 变窄）
    pub baoying_sp_score_squeeze: f32,
    /// 「报应SP」界面：中上连击数向右的偏移（正值右移）
    pub baoying_sp_combo_offset_x: f32,
    /// 「报应SP」界面：中上连击数向下的偏移（正值下移）
    pub baoying_sp_combo_offset_y: f32,
    /// 「报应SP」界面：中上连击数单个数字的高度
    pub baoying_sp_combo_height: f32,
    /// 「报应SP」界面：中上连击数相邻数字之间的间距
    pub baoying_sp_combo_gap: f32,
    /// 「报应SP」界面：连击数字的横向挤压倍率
    pub baoying_sp_combo_squeeze: f32,
    /// 「报应SP」界面：连击数下方 `COMBO` 贴图的高度
    pub baoying_sp_combo_label_height: f32,
    /// 「报应SP」界面：`COMBO` 贴图向右的偏移（正值右移）
    pub baoying_sp_combo_label_offset_x: f32,
    /// 「报应SP」界面：`COMBO` 贴图与连击数字之间的间距
    pub baoying_sp_combo_label_offset: f32,
    /// 「报应SP」界面：右下角 `SP LV.?` 贴图的高度
    pub baoying_sp_diff_height: f32,
    /// 「报应SP」界面：`SP` 与 `LV.` 之间的间距
    pub baoying_sp_diff_gap_sp_lv: f32,
    /// 「报应SP」界面：`LV.` 与 `?` 之间的间距
    pub baoying_sp_diff_gap_lv_question: f32,
    /// 「报应SP」界面：难度贴图的横向挤压倍率
    pub baoying_sp_diff_squeeze: f32,
    /// 「报应SP」界面：难度贴图向右的偏移（正值右移）
    pub baoying_sp_diff_offset_x: f32,
    /// 「报应SP」界面：难度贴图向下的偏移（正值下移）
    pub baoying_sp_diff_offset_y: f32,
    /// 「报应SP」界面：分数与连击数从右往左排（实机上这串数字是倒着写的）
    pub baoying_sp_digits_rtl: bool,
    /// 「报应SP」打击特效：贴图缩放的覆盖值（小于等于 0 表示沿用资源包里的设置）
    pub baoying_sp_hit_fx_scale: f32,
    /// 「报应SP」打击特效：贴图是否随判定线旋转（默认关闭，实机上是固定朝向）
    pub baoying_sp_hit_fx_rotate: bool,
    /// 「报应SP」打击特效：粒子数（0 表示不画粒子）
    pub baoying_sp_particle_count: u32,
    /// 「痉挛SP」演出：正中判定线的位置按时间段换成插画。
    /// 由输入谱面文件名强制开启，不暴露成配置项。
    ///
    /// 插画由 `appendant/appendant.spas.zip` 提供（不随程序分发），缺包时这段演出静默不画。
    pub jingluan_sp_mode: bool,
    /// 「痉挛SP」演出：第一段（`SpasmodicChan`）插画高度占画面高度的比例
    pub jingluan_sp_chan_height: f32,
    /// 「痉挛SP」演出：第一段插画的上下偏移（正数向下，按画面高度计）
    pub jingluan_sp_chan_offset_y: f32,
    /// 「痉挛SP」演出：第一段插画淡入所需的秒数（0 表示直接出现）
    pub jingluan_sp_chan_fade_in: f32,
    /// 「痉挛SP」演出：第一段插画淡出所需的秒数（0 表示到点直接消失）
    pub jingluan_sp_chan_fade_out: f32,
    /// 「痉挛SP」演出：第二段（「光」）插画高度占画面高度的比例
    pub jingluan_sp_guang_height: f32,
    /// 「痉挛SP」演出：第二段插画的上下偏移（正数向下，按画面高度计）
    pub jingluan_sp_guang_offset_y: f32,
    /// 「痉挛SP」演出：第二段插画淡入所需的秒数
    pub jingluan_sp_guang_fade_in: f32,
    /// 「痉挛SP」演出：第二段插画淡出所需的秒数
    pub jingluan_sp_guang_fade_out: f32,
    /// 「痉挛SP」演出：第三段（「もぺもぺ」）插画高度占画面高度的比例
    pub jingluan_sp_mopemope_height: f32,
    /// 「痉挛SP」演出：第三段插画的上下偏移（正数向下，按画面高度计）
    pub jingluan_sp_mopemope_offset_y: f32,
    /// 「痉挛SP」演出：第三段插画淡入所需的秒数
    pub jingluan_sp_mopemope_fade_in: f32,
    /// 「痉挛SP」演出：第三段插画淡出所需的秒数
    pub jingluan_sp_mopemope_fade_out: f32,
    /// 「痉挛SP」演出：插画的压暗程度（0 = 不压暗，1 = 全黑；和背景的压暗无关，单独设置）
    pub jingluan_sp_dim: f32,
    /// 「QZKAGO」演出：77.07 秒起整屏换成 7 张静图来回硬切，共 7.10 秒，最后一张淡出。
    /// 由输入谱面文件名强制开启，不暴露成配置项。
    pub qzkago_sp: bool,
    /// 「QZKAGO」演出：整段的起点（秒，`Resource::time`）。
    pub qzkago_sp_start: f64,
    /// 「QZKAGO」演出：白屏渐入时长（秒）；0 就是硬切。
    pub qzkago_sp_white_in: f64,
    /// 「QZKAGO」演出：白屏渐出时长（秒）；整段总长跟着它走。
    pub qzkago_sp_white_out: f64,
    /// 「Clock Paradox」演出：画面正中那只白线大表盘在四个时刻硬切出现、停留、再淡出。
    /// 由输入谱面文件名强制开启，不暴露成配置项。
    pub clock_paradox_sp: bool,
    /// 「Clock Paradox」演出：表盘大小倍率（1 = 与参考录像一致）。
    pub clock_paradox_sp_scale: f32,
    /// 「Clock Paradox」演出：表盘圆心水平偏移（像素，按 1920×1080 计）。
    pub clock_paradox_sp_offset_x: f32,
    /// 「Clock Paradox」演出：表盘圆心垂直偏移（像素，正值向上）。
    pub clock_paradox_sp_offset_y: f32,
    /// 「Clock Paradox」演出：第 1~4 次出现的亮起时刻（秒，`Resource::time`）。
    /// 每次都是硬切进入，再从对应的「开始淡出」时刻线性退掉。
    pub clock_paradox_sp_flash1_on: f64,
    pub clock_paradox_sp_flash2_on: f64,
    pub clock_paradox_sp_flash3_on: f64,
    pub clock_paradox_sp_flash4_on: f64,
    /// 「Clock Paradox」演出：第 1~4 次出现的开始淡出时刻（秒）。
    pub clock_paradox_sp_flash1_fade: f64,
    pub clock_paradox_sp_flash2_fade: f64,
    pub clock_paradox_sp_flash3_fade: f64,
    pub clock_paradox_sp_flash4_fade: f64,
    /// 「もぺもぺSP」演出：整屏乘一层红（`背景 × 红`），只压背景（判定线、按键、粒子与界面都在它上面）。
    /// 由输入谱面文件名强制开启，不暴露成配置项。
    pub mopemope_sp_mode: bool,
    /// 「もぺもぺSP」演出：第一种红的乘算系数 rgb（0~1），用在那一串「闪」上（每段只有几帧，
    /// 出现在长段红色区间的开头 / 结尾，以及 62~65.5 秒的频闪里）。
    /// 蒙板按 `背景 × 这个颜色` 乘上去，通道值越小压得越狠，白色等于没有蒙板；默认 `#694D24`
    pub mopemope_sp_color_a: [f32; 3],
    /// 「もぺもぺSP」演出：第二种红的乘算系数 rgb（0~1），用在三段长镜头上，
    /// 比 A 更暗更纯（绿蓝压得更狠），默认 `#573B0F`
    pub mopemope_sp_color_b: [f32; 3],
    /// 「Message SP」演出：七趟整屏后处理（万花筒 → 暗角 → 故障 → 光带 → 镜头畸变 → 曝光 → 泛光）
    /// 加一层方块粒子。由输入谱面文件名强制开启，不暴露成配置项。
    ///
    /// 贴图由 `appendant/appendant.message.zip` 提供（不随程序分发）。缺包时退化：万花筒与粒子不画，
    /// 故障那一趟改用程序内生成的噪点，其余几趟不受影响。
    pub message_sp_mode: bool,
    /// 「Message SP」演出：随时间变化的量走参考时间轴。
    /// 关掉就全部改用下面各项的固定值，方便单趟调参。
    pub message_timeline: bool,
    /// 「Message SP」演出：整体平移的秒数（正值 = 演出比音乐晚出现）
    pub message_time_offset: f64,
    /// 「Message SP」演出：这个时刻之后连背景图一起藏掉（0 表示不藏，整段一直画背景）
    pub message_bg_hide_time: f64,
    /// 「Message SP」演出：各趟后处理的总开关，关掉就整趟不跑（省一次全屏 pass，也便于逐趟对照）
    pub message_pass_kaleido: bool,
    pub message_pass_vignette: bool,
    pub message_pass_glitch: bool,
    pub message_pass_band: bool,
    pub message_pass_lens: bool,
    pub message_pass_esc: bool,
    pub message_pass_bloom: bool,
    pub message_pass_particles: bool,
    /// 「Message SP」暗角：中心到边缘的过渡宽度
    pub message_vignette_smoothness: f32,
    /// 「Message SP」暗角：开始压暗的半径（负值 = 整屏压黑，`darkness` 大于 1 时反相）
    pub message_vignette_radius: f32,
    /// 「Message SP」暗角：压暗强度，同时乘在时间轴求出的值上（调 0 可关掉暗角本身）
    pub message_vignette_darkness: f32,
    /// 「Message SP」暗角：叠在画面上的噪点亮度
    pub message_vignette_noise: f32,
    /// 「Message SP」暗角：那层细横线的亮度
    pub message_vignette_line: f32,
    /// 「Message SP」暗角：时间轴模式的整体倍率
    pub message_vignette_strength: f32,
    /// 「Message SP」镜头畸变：缩放半径（数值越大畸变越弱，参考值 125）
    pub message_lens_size: f32,
    /// 「Message SP」镜头畸变：收敛量（负值向内缩，参考值 -8 ~ -16）
    pub message_lens_convergence: f32,
    /// 「Message SP」镜头畸变：边缘羽化的宽度
    pub message_lens_edge: f32,
    /// 「Message SP」镜头畸变：横向宽高比
    pub message_lens_aspect: f32,
    /// 「Message SP」故障：抽样位移的幅度
    pub message_glitch_range: f32,
    /// 「Message SP」故障：时间轴模式的整体倍率
    pub message_glitch_strength: f32,
    /// 「Message SP」光带：带宽（1 = 整屏都落在带内，于是整屏反相）
    pub message_band_width: f32,
    /// 「Message SP」光带：带边羽化宽度
    pub message_band_smoothness: f32,
    /// 「Message SP」光带：亮度
    pub message_band_brightness: f32,
    /// 「Message SP」光带：true 时带是竖着的（参考里是横带，即 false）
    pub message_band_vertical: bool,
    /// 「Message SP」万花筒：混合比例（0 = 全用原画面）
    pub message_kaleido_mix: f32,
    /// 「Message SP」万花筒：时间轴模式的整体倍率
    pub message_kaleido_strength: f32,
    /// 「Message SP」万花筒：彩色贴图的对比度
    pub message_kaleido_contrast: f32,
    /// 「Message SP」万花筒：彩色贴图的饱和度
    pub message_kaleido_saturation: f32,
    /// 「Message SP」万花筒：色相偏移（0~1 是一整圈）
    pub message_kaleido_hue: f32,
    /// 「Message SP」万花筒：中心蒙板半径（中心保留原画面）
    pub message_kaleido_center: f32,
    /// 「Message SP」万花筒：中心蒙板的羽化宽度
    pub message_kaleido_smoothness: f32,
    /// 「Message SP」曝光：亮度倍率
    pub message_exposure: f32,
    /// 「Message SP」曝光：饱和度倍率（同时乘在时间轴求出的值上）
    pub message_saturation: f32,
    /// 「Message SP」曝光：对比度倍率
    pub message_contrast: f32,
    /// 「Message SP」泛光：亮度（0 = 不跑这一趟）
    pub message_bloom_brightness: f32,
    /// 「Message SP」泛光：时间轴模式的整体倍率
    pub message_bloom_strength: f32,
    /// 「Message SP」泛光：合成强度（大于 1 时亮部会更糊）
    pub message_bloom_intensity: f32,
    /// 「Message SP」泛光：亮部提取的阈值
    pub message_bloom_threshold: f32,
    /// 「Message SP」泛光：采样半径
    pub message_bloom_radius: f32,
    /// 「Message SP」方块粒子：出场时刻（秒）
    pub message_particle_start: f64,
    /// 「Message SP」方块粒子：每个方块的存活秒数
    pub message_particle_lifetime: f64,
    /// 「Message SP」方块粒子：每层同时存在的个数（上下各一层）
    pub message_particle_count: u32,
    /// 「Message SP」方块粒子：方块边长（按画面高度的一半计）
    pub message_particle_size: f32,
    /// 「Message SP」方块粒子：往上飘的速度（同上，按画面高度的一半每秒计）
    pub message_particle_speed: f32,
    /// 「Message SP」方块粒子：屏幕这个高度（0 = 底边、1 = 顶边，按画面上半点归一化后）以上的部分淡出
    pub message_particle_hide_y: f32,
    /// 「Message SP」方块粒子：上面那条淡出边界的羽化宽度
    pub message_particle_hide_smoothness: f32,
    /// 「Message SP」方块粒子：是否在方块外再画一层低透明光晕
    pub message_particle_glow: bool,
    /// 「Message SP」方块粒子：整体透明度
    pub message_particle_opacity: f32,
    pub render_bg: bool,
    pub render_bg_dim: bool,
    /// 「透明背景」：不铺谱面背景（图 / 纯色都跳过），整帧清成透明黑，
    /// 渲染目标带 alpha 通道，用于导出透明 PNG 序列或单帧。
    pub transparent_bg: bool,
    /// 「鬼影效果」：每帧不清外层目标，旧帧残影一直累积；不画背景。
    pub ghost_effect: bool,
    /// 「纯色背景」：`Some(rgb)`（0~1）时不画谱面背景贴图，整屏直接铺这一个颜色；
    /// `None`（默认）= 照旧画背景图。由渲染页「界面」里的「纯色背景」填，留空即关。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub solid_bg: Option<[f32; 3]>,
    /// Phigros 4.0 `blockAreaList` 剧情遮挡区域（默认开启）
    pub render_block_area: bool,
    /// 「噪域打击效果」：按键命中时，在噪域上亮起一圈官方的触摸光晕
    /// （`TouchHover` 的 SDF + 微光 + 位移），位置取命中那一帧的按键位置。
    /// 关掉就完全不喂触摸点，噪域只按谱面本身显隐。默认开启。
    pub block_area_hover: bool,
    /// 「噪域打击光晕半径」：上面那圈光晕的半径倍率（官方 `_TouchPosRadius`，默认 0.5）。
    /// 只在 `block_area_hover` 打开时有意义。
    pub block_area_hover_radius: f32,
    /// 简化噪域：只把方块自己的矩形铺成纯色，不含噪点 / 描边 / 火花
    /// （`enable` 前淡红、`enable` 后红），默认关闭
    pub simplified_block_area: bool,
    /// 「简化噪域文字」：简化噪域时在每个方块正中间印上它的噪域编号（从 1 开始），
    /// `disable` 相位取下面的淡色、`enable` 相位取下面的文字色。只在 `simplified_block_area` 打开时有意义，默认关闭。
    pub simplified_block_area_text: bool,
    /// 「噪域文字颜色」：简化噪域编号在 `enable` **之后**的颜色 rgb（0~1），默认 #FF6094（粉红）
    pub simplified_block_area_text_color: [f32; 3],
    /// 「噪域文字淡色」：简化噪域编号在 `enable` **之前**的颜色 rgb（0~1），默认白
    pub simplified_block_area_text_pale_color: [f32; 3],
    /// 「噪域复用」：让噪域编号可以**复用**。一条噪域 `disappearTime` 一过就再也不会被用到，
    /// 它的编号于是立刻可以交给下一条用；只要「同一时刻存在的两条不同号」，编号总数就只等于
    /// 同时存在的峰值，而不是条目数（`example/pez/ハテ…AT.pez`：14355 条 → 2649 个噪域 → 432 个号）。
    /// 几何与相对动画相同的条目还会优先沿用同一个号，让「同一个噪域又出现一次」看起来仍是它。
    ///
    /// 画面**逐像素不变**：每个窗口照旧按自己的 4 个时间独立显隐、各自算掩码；变的只有
    /// 「简化噪域文字」印出来的号——由「谱面里的第几条」变成「复用号」，默认关闭。
    pub block_area_reuse: bool,
    /// 「强制定位」：**忽略谱面自带的 `blockAreaList`**（谱面一条噪域都没有也照样生效），
    /// 整屏铺一块噪域，并在每个按键周围挖掉一个矩形 —— 效果是「除了按键，哪里都是噪域」。
    ///
    /// 全屏那块噪域是**合成**出来的：几何 `(0,0)-(1,1)`、四个时间取 `-∞ / -∞ / +∞ / +∞`
    ///（于是永远落在 Active 相位、alpha 恒为 1），挖洞复用「判定范围让位」那条覆盖度通路
    ///（`native\mask.rs` 的 `judge_cover`），洞的位置由 `Note::render` 按每个按键当前的
    /// 变换推入 —— 所以洞会跟着判定线与音符一起动。默认关闭。
    pub block_area_force_position: bool,
    /// 「强制定位」：按键矩形的高度 = 该值 × 屏幕高度（默认 0.2 = 20% 屏高）
    pub block_area_force_height: f32,
    /// 「强制定位」：按键矩形的半宽 = 该值 × (屏幕高度 / 10)。
    /// 基准与判定范围完全一致，默认 1.9 即「和默认的判定范围一样宽」
    pub block_area_force_width: f32,
    /// 「强制定位」：把按键矩形本身也**着色画出来**（默认关闭 ⇒ 只挖洞、不画矩形）。
    /// 打开时矩形用「判定范围颜色」`judge_range_color` 与 `judge_range_alpha` 半透明填色，
    /// 用来肉眼确认矩形的位置与大小是否合适。
    pub block_area_force_show: bool,
    /// 「强制定位」：**挖洞的时间窗**（秒，默认 3）。
    ///
    /// 只有「判定时刻已经进入本值以内」的按键才挖洞：`note.time - res.time <= 本值`。
    /// 判定还早得很的按键（差值大于本值）不再挖洞，于是远端的按键会被噪域盖住 ——
    /// 「除了按键，哪里都是噪域」于是变成「除了**快要判定的**按键，哪里都是噪域」。
    /// 已经判定过、还在淡出或正在长按中的音符照旧保留洞（它们本来就在屏幕上，
    /// Hold 的长条也还在被按着）。设成 0 即「只在判定那一瞬间挖」。
    pub block_area_force_time: f32,
    /// 「强制定位」：**判定之后的延后视窗**（秒，默认 0.3）。
    ///
    /// 按键判定完以后，噪域里挖出来的那个洞还会**再停留**本值这么长时间，然后才被噪域重新
    /// 盖住。判据是 `res.time - 判定时刻 <= 本值`；Hold 的判定时刻取长条的**尾端** `end_time`
    ///（整条按住期间都算「还没判完」，洞一直留着），其它音符取 `time`。设成 0 即
    ///「判定完立刻盖回去」。
    pub block_area_force_delay: f32,
    /// 「反向强制定位」：把强制定位的那圈矩形**本身当作噪域画出来**（矩形里也挡触摸），其余
    /// 地方不再铺噪域（默认关闭）。只在 `block_area_force_position` 打开时有意义：此时不再生成
    /// 那块全屏合成噪域，屏幕上只有每个按键周围的长方形是噪域 —— 与「除了按键，哪里都是噪域」
    /// 正好相反。矩形上不印噪域编号。
    pub block_area_force_invert: bool,
    /// 「保留原噪域」：强制定位不再**丢掉**谱面自带的 `blockAreaList`，而是把它与全屏那块
    /// 合成噪域**叠在一起画**（原版噪域排在合成块之后 ⇒ 画在它上层，编号/贴图/简化文字都
    /// 照旧）—— 默认关闭，即原来的行为「整层换成合成全屏噪域」。判定也保留它：原谱方块照样挡。
    ///
    /// 只在 `block_area_force_position` 打开时有意义。与「反向强制定位」同时打开时，谱面
    /// 自带的噪域照常保留，按键周围那圈矩形也照常是噪域。早退判据不受影响：开着强制定位
    /// 本就不会因为谱面没噪域而提前返回。
    pub block_area_force_keep_noise: bool,
    /// 「岩浆噪域」：把**完整噪域**的填充换成一张按屏幕平铺的 Minecraft 贴图 ——
    /// 还没生效（`appearTime..enableTime`）印下界岩 netherrock，生效中以及生效结束之后
    /// 印岩浆 lava（`lava.gif` 的 16 帧、每帧 160ms、全场共用同一个时钟循环播放）。
    ///
    /// 只在**没打开**「简化噪域」时生效；只贴**谱面里真实的普通噪域**（`is_subtract` 的挖洞块、
    /// 强制定位/反向强制定位合成的方块、判定范围让位的覆盖块都保持纯色）。
    /// 打开它时，「噪声斑点 `block_area_noise_blotch`」「噪域扭曲 `block_area_distort`」
    /// 「噪域火花 `block_area_spark`」会被**强制当成关闭**（只改有效值，不写回配置）——
    /// 噪声斑点会糊在贴图上、填充位移会把矩形边缘撕出锯齿、火花点阵也是多余的一层。
    /// 贴图锚定屏幕、每 1/16 屏高一格（720p 下 45px）、点采样，于是噪域移动/缩放时
    /// 贴图从它下面滑过，不会跟着变形；`block_area_alpha` 照旧控制不透明度。
    /// 素材在 `appendant/appendant.lava.zip`（`netherrock.png` 与 `lava.gif`），用户自己下载后放进
    /// 程序目录下的 `appendant/`；缺包时这个选项不生效。
    /// 默认关闭。
    pub block_area_lava: bool,

    /// 「噪域颜色」：简化噪域的填充颜色 rgb（0~1），默认 `#E61A1A`（红）；
    /// `enable` **之前**用它的淡色（向白色混 60%），减算块两种颜色都取反
    pub block_area_color: [f32; 3],
    /// 「噪域颜色」：**完整（非简化）噪域**的颜色 rgb（0~1），默认 `#E61A1A`（红）。
    ///
    /// 实现是**色相映射**：官方那套配色（填充 / 描边 / 辉光 / 未启用填充）色相全是 0（纯红），
    /// 所以只取这个颜色的色相去整体旋转它们，饱和度与明度保持官方值 ⇒ 换任何颜色都保住原版
    /// 的明暗层次。选灰阶（或保持默认红）时旋转量为 0，与改动前逐位一致
    pub block_area_normal_color: [f32; 3],
    /// 「噪域不透明度」：简化噪域填充的 alpha（0~1，默认 0.25）。< 1 时会另外补一圈合并后的
    /// 最外框，那一圈恒为 alpha = 1，不受这个值影响
    pub block_area_alpha: f32,
    pub block_area_reveal: bool,
    pub block_area_reveal_cutouts: bool,
    pub block_area_reveal_outline: bool,
    pub block_area_reveal_alpha: f32,
    /// 「激活性对调」：把噪域「已生效」与「未生效」两种画法互换 —— 原本实心那段改用未生效
    /// 的画法，`enable` 之前与 `disable` 之后反而按实心画。默认 `false`。
    ///
    /// 只换画法与遮挡，不换噪域的出现 / 消失时刻（`appear` / `disappear`）。也只作用于原生
    /// （百分比）噪域：rpe-next 那套的生效期是一串区间而不是一对时刻，没有可对调的东西。
    pub block_area_swap_activation: bool,
    pub block_area_draw_on_top: bool,
    pub block_area_ignore_skin: bool,
    /// 「噪域密度」：噪域边缘那圈像素颗粒的疏密，默认 2.5（= 1 时是上游硬编码的 `width / 8` 栅格）。
    /// 越大 ⇒ 颗粒格子越小、边缘越细越密、越贴近方块轮廓；越小 ⇒ 格子越大越粗。
    /// 落点是掩码栅格化的格边长（`native\mask.rs` 的 `Masks::cell`，`8 / density` 后夹到 2~32），
    /// 不是 shader uniform —— 上游那些 `_SDFCellSize` / `_Noise*` 在本仓库是死代码
    ///（`hoverSample()` 被特化成 0）。它同时决定描边宽度（1 格）与辉光半径（约 5 格），
    /// 完整噪域与简化噪域两种模式都生效；CPU 开销 ∝ `1 / cell²`。
    pub block_area_density: f32,
    /// 「噪域火花」：完整噪域里那层随噪声流动的火花点阵（默认开）。
    /// 关掉只归零火花那一项（active 的 `_SparkMapOpacity` / 未启用的 `uDisabledSparkOpacity`），
    /// 填充、描边、辉光与场景快照都不受影响
    pub block_area_spark: bool,
    /// 「噪声斑点」：往填充色里混的那层噪声斑点（`_DisplaceBlendIntensity`，默认开）。
    /// 关掉填充变成纯净色，填充 / 描边 / 辉光与场景快照的其余部分不受影响
    pub block_area_noise_blotch: bool,
    /// 「扭曲强度」：噪声把采样坐标推开的幅度（`_DisplaceStrength`，官方 0.15）。
    /// 0 = 完全不扭曲，越大噪域里那层插画被揉得越厉害
    pub block_area_displace_strength: f32,
    /// 「取色半径」：噪域从周围取色时把取色点再推开的倍数（`_ColorRadius`，默认 1.0 = 官方行为）。
    ///
    /// 噪域填的其实是「被噪声推开一段距离处的场景」：偏移 = 扭曲强度 × 本值 × 噪声位移向量，
    /// 所以本值放大的是同一套噪声位移，不改变它的形状。0 = 只取原位颜色
    ///（噪域与它盖住的那块画面同色），越大混进来的周围颜色越远。只在「噪域扭曲」开着时有意义。
    pub block_area_color_radius: f32,
    /// 「背景混入」：填充里露出底下画面的比例（`_FillStrength`，官方 0.667）。
    ///
    /// 噪域填充是「方块自己的颜色」与「该处的屏幕快照」混出来的：本值就是快照的权重。
    /// 1 = 填充几乎全是背后的画面（只剩调色与火花），0 = 纯填充色 —— 噪域不再粘上背景的颜色，
    /// 火花点阵也一并消失（它是跟着快照一起混进填充的那一层）。「岩浆噪域」开着时强制为 0。
    /// 注意它不影响「取色半径」：那个只决定快照取哪个像素，本值决定这个像素的颜色占多少。
    pub block_area_fill_strength: f32,
    /// 「颗粒大小」：场景快照的像素颗粒尺度（`_BackgroundPixelScale`，官方 6.0，代码里夹了下限 1.0）。
    /// 越大颗粒越粗，1 = 不像素化
    pub block_area_pixel_scale: f32,
    /// 「流动速度」：噪声在噪域里流动的速度（`_DisplaceSpeed`，官方 1.5）。
    /// 越大画面越躁，0 = 完全静止
    pub block_area_displace_speed: f32,
    /// 「噪声半径」：噪声纹理的采样半径（`_NoiseRadius`，官方 0.48）
    pub block_area_noise_radius: f32,
    /// 「噪声平滑度」：噪声纹理的平滑程度（`_NoiseSmoothness`，官方 1.0），越小颗粒越硬
    pub block_area_noise_smoothness: f32,
    /// 「边缘破碎」：噪域边缘那圈锯齿的强度。合成掩码时每个纹素会按 `BlockNoise1` 噪声
    /// 把采样坐标推开，幅度是 `0.1 × 本值`（0.1 是上游硬编码），这个位移就是边缘锯齿的
    /// 唯一来源 —— 置 0 边缘会变成干净的直边矩形。默认 1.0（= 官方观感）
    pub block_area_edge_noise: f32,
    /// 「边界不透明度」：噪域外圈那道描边的 alpha（`_EdgeOpacity`，官方 0.8）。
    /// 置 0 只去掉描边，辉光与填充不受影响
    pub block_area_edge_opacity: f32,
    /// 「边界颜色」：噪域外圈描边的颜色。默认就是官方描边色；填的仍是官方色时
    /// 跟着 `block_area_normal_color` 的色相旋转，换成别的颜色就固定用它
    pub block_area_edge_color: Option<[f32; 3]>,
    /// 「辉光强度」：描边外侧那圈辉光的强度（`_GlowIntensity`，官方 0.8），0 = 无辉光
    pub block_area_glow_intensity: f32,
    /// 「辉光颜色」：辉光的颜色。默认就是官方辉光色（同样跟着 `block_area_normal_color`
    /// 的色相旋转）；换成别的颜色就固定用它
    pub block_area_glow_color: Option<[f32; 3]>,
    /// 「流光速度」：噪域表面那道光扫过的速度（`_ShineSpeed`，官方 37.9）。0 = 关掉流光
    pub block_area_shine_speed: f32,
    /// 「流光亮度」：流光叠在噪域上的亮度（`_ShineBrightness`，官方 0.12）
    pub block_area_shine_brightness: f32,
    /// 「未激活不透明度」：还没到生效时间的噪域块的 alpha（`uDisabledFillOpacity`，
    /// 官方 0.4）。铺满全屏的谱面里调低它能让灰块退到背景里
    pub block_area_disabled_opacity: f32,
    /// 「取色模糊」：场景快照的模糊半径（`_ColorBlur`，单位是快照纹素，官方 0 = 不模糊）。
    ///
    /// 快照本来是每个像素单点取色，所以背景混入一开就能看出一块块像素；本值 > 0 时改成
    /// 中心 + 上下左右 5 点平均（`1` 约等于 3×3 的观感），再大只是把采样点推得更开。
    /// 只在「背景混入」大于 0 时有意义
    pub block_area_color_blur: f32,
    /// 「噪点演化速度」：噪域噪声图案本身的变化速度（`_NoiseEvoSpeed`，官方 0.03）。
    /// 0 = 噪点完全静止，出片时画面不再自己抖动
    pub block_area_noise_evo_speed: f32,
    /// 「火花颜色」：火花点阵的颜色。默认就是官方火花色
    pub block_area_spark_color: Option<[f32; 3]>,
    /// 「火花强度」：火花点阵的密度 / 亮度（`_SparkMapOpacity`，官方 5.69）。
    /// 「噪域火花」关掉时这一项不生效
    pub block_area_spark_opacity: f32,
    /// 「火花色相抖动」：火花点阵色相的随机偏移幅度（`_SparkHueShiftAmount`，官方 0.2）。
    /// 0 = 每颗火花同色，1 以上变化更乱
    pub block_area_spark_hue_shift: f32,
    /// 「火花位移」：火花点阵取样点的偏移幅度（`_SparkDisplaceIntensity`，官方 2.39）。
    /// 越大火花越散、越碎
    pub block_area_spark_displace: f32,
    /// 「噪域色调」：噪域亮部那层着色（`_NoiseTint`）。默认就是官方色
    pub block_area_noise_tint: Option<[f32; 3]>,
    /// 「填充明暗对比」：噪点把填充压暗的幅度（`_DisplaceBlendIntensity`，官方 0.411）。
    /// 越大噪点越明显、填充越「脏」，0 = 填充是平的
    pub block_area_displace_blend: f32,
    /// 「直接镂空」：简化噪域里不显示挖孔噪域（减算块），而是直接把它盖住的那片区域
    /// 还原成下面的画面，并照常生成合并最外框（默认关闭）
    pub direct_block_hollow: bool,
    /// 「噪域扭曲」：关掉后噪域不再扭曲 —— 填充位移（`_DisplaceStrength`）与边缘破碎
    /// （合成掩码的 `edge_noise`，每纹素 `0.1 × 值` 的噪声位移）一并归零，噪域只剩
    /// 「纯色 / 场景快照 × 透明度」，形状是干净的直边矩形。默认开启（= 官方观感，
    /// 打开时逐像素与改动前一致）。颗粒（`_BackgroundPixelScale`）、火花、斑点、
    /// 描边/辉光都各有开关，不受本项影响
    pub block_area_distort: bool,
    /// 判定范围：按键下方那条垂直于判定线的长条
    /// （引擎默认开启；记录器 `RenderConfig` 默认关闭，以界面 / TOML 的值为准）
    pub render_judge_range: bool,
    /// 判定范围半宽 = 该值 × (屏幕高度 / 10)（只作用于 Tap / Hold；Flick / Drag 走
    /// `judge_range_width_flick`）
    pub judge_range_width: f32,
    /// Flick / Drag 判定范围半宽 = 该值 × (屏幕高度 / 10) —— **与 `judge_range_width`
    /// 同一单位**（默认 2.1，比 Tap / Hold 的 1.9 略宽），只是两类音符分开配。
    pub judge_range_width_flick: f32,
    /// 判定范围长度 = 该值 × 屏幕宽度（世界坐标里屏幕宽度恒为 2.0，默认 5.0 即 5 倍屏宽）
    pub judge_range_length: f32,
    /// 判定前多少秒内才显示判定范围；其余时刻完全不绘制
    pub judge_range_time: f64,
    /// 判定前多少秒时淡入结束：judge_range_time → 该值 之间透明度 100% → (100 - alpha×100)%
    pub judge_range_fade_time: f64,
    /// 判定范围显示时的不透明度 alpha（0~1，1 = 完全不透明，0.1 = 很淡很透）
    pub judge_range_alpha: f32,
    /// 判定范围颜色 rgb（0~1），默认纯白
    pub judge_range_color: [f32; 3],
    /// 判定范围被噪域遮蔽：开启时判定范围与噪域重合的部分淡出、让给噪域
    /// （官方 `judge_range.glsl` 的语义 `alpha *= 1 - 噪域覆盖度`）；关闭时判定范围照常
    /// 叠在噪域之上。噪域本身没开时本项无效果。
    pub judge_range_noise_occlusion: bool,
    /// 记住每张谱面的速度：开启后进入谱面时套用上次游玩该谱面时的速度，
    /// 游戏内调速结束时会写回该谱面。关闭时永远用「谱面速度」的全局值。
    pub remember_chart_speed: bool,
    /// 「拖影效果」：只保留最近几帧的残影。
    ///
    /// 谱面与界面画在一张专用累积缓冲上：每帧先把上一帧整屏铺回来，再整体压暗一点
    /// （`TRAIL_FADE`），于是旧帧逐帧淡出、只剩最近 8~10 帧。与「背景」互斥 ——
    /// 背景是整屏不透明图，会把残影整个盖掉。
    pub preserve_framebuffer: bool,
    pub render_extra: bool,
    /// 「纯配置谱面」：解析完谱面后把判定线拍平 —— 移动 / 旋转 / 消失 / 速度全部变成常量，
    /// 按键则保留自己在屏幕上的横向位置（见 `core::pure_config`）。谱面文件不受影响，默认关闭。
    pub pure_config_chart: bool,
    /// 「纯配置谱面」的判定线高度：`0` 是屏幕底边、`1` 是屏幕顶边、`0.5` 是正中。
    pub pure_config_chart_line_y: f32,
    /// 「纯配置谱面」的按键流速：判定线高度与长按尾端都按它算，点按 / 拖动 / 滑动固定 1。
    pub pure_config_chart_speed: f64,
    /// 「纯配置谱面 · 竖判定线」：判定时刻的角度接近竖直的按键分到屏幕左右两条竖判定线上，
    /// 横判定线只留横向的按键（见 `core::pure_config`）。默认打开。
    pub pure_config_chart_side_lines: bool,
    /// 「Rizline · Phi 样式」：Rizline 谱面的按键换成 Phigros 的 TAP / HOLD / DRAG 材质，
    /// 界面（连击、分数、曲名）也换成 DPS 自己的。判定线、轨道、演出与镜头缩放照谱面原样
    /// （见 `crate::rizline`）。关闭时按键是 Rizline 的圆形材质、也不画 DPS 的 HUD。默认关闭。
    pub rizline_phi_style: bool,
    /// 「纯配置谱面」竖判定线距**最近那条屏幕竖边**的距离：`0.5` 是屏幕正中、`0.1` 是离边一成。
    pub pure_config_chart_side_x: f32,
    /// 「纯配置谱面」竖直判定的角度阈值：判定时刻的角度与水平方向相差多少度以内仍算横向按键。
    /// 默认 45，也就是 -45~45 与 135~225 留在横判定线上。
    pub pure_config_chart_angle: f32,
    /// 「纯配置谱面 · 按键噪域」：判定时刻落在谱面噪域里的按键，渲染时在它周围长出一块噪域矩形
    /// （与「反向强制定位」同一个观感，但只画在被盖住的按键上），判定时这块矩形也挡触摸。
    /// 默认打开。
    pub pure_config_chart_noise: bool,
    /// 「纯配置谱面 · 按键噪域」矩形高度：全高 = 该值 × 屏幕高度（默认 0.1 ⇒ 10% 屏高）。
    /// 与「强制定位」那一组分开，是因为这一层只画在被噪域盖住的按键上，大小常要另调。
    pub pure_config_chart_noise_height: f32,
    /// 「纯配置谱面 · 按键噪域」矩形宽度：半宽 = 该值 × 屏幕高度 / 10（与判定范围同一套基准）。
    pub pure_config_chart_noise_width: f32,
    /// 「纯配置谱面 · 按键噪域」时间窗（秒）：只有判定时刻进入本值以内的按键才长矩形。
    pub pure_config_chart_noise_time: f32,
    /// 「纯配置谱面 · 按键噪域」延后视窗（秒）：判定完成之后矩形再停留这么久才消失。
    pub pure_config_chart_noise_delay: f32,
    /// 「定轨谱面」：把所有判定线拍平成一条横向基准线，按键按判定时刻吸附到固定的轨道上
    /// （见 `core::fixed_lane`）。与「纯配置谱面」互不影响，谱面文件不受影响，默认关闭。
    pub fixed_lane_chart: bool,
    /// 「定轨谱面」相邻轨道的间隔，屏宽的几成：`0.14` 就是相邻两条相距屏幕宽度的 14%。
    pub fixed_lane_gap: f32,
    /// 「定轨谱面」按键流速：越大落得越快（判定线高度积分与长按尾端都按它算）。
    pub fixed_lane_speed: f64,
    /// 「定轨谱面」判定线高度：`0` 是屏幕底边、`1` 是屏幕顶边、`0.5` 是正中。
    pub fixed_lane_line_y: f32,
    /// 「定轨谱面」同一轨道上两个按键之间至少留几秒（长按按尾巴算）。
    pub fixed_lane_interval: f64,
    /// 「定轨谱面」是否按原谱面画长条（Hold）的长度：关掉只画头部，判定时长不受影响。
    pub fixed_lane_hold_length: bool,
    /// 「定轨谱面」是否启用单侧第 3 条轨道：关掉时常规 4 条排不下的按键会叠在最近的轨道上。
    pub fixed_lane_third: bool,
    /// 「旋转式谱面」：把所有按键钉在以屏幕中心为圆心、半径为 `rotary_chart_radius` 的圆周上，
    /// 按键角度由判定时刻决定，一条穿过圆心的长判定线以 `rotary_chart_speed` 扫过按键
    /// （见 `core::rotary`）。与其它谱面修改互斥，谱面文件不受影响，默认关闭。
    pub rotary_chart: bool,
    /// 「旋转式谱面」扫描角速度（度/秒）：正数逆时针、负数顺时针；判定线每转一圈是一轮按键。
    pub rotary_chart_speed: f64,
    /// 「旋转式谱面」圆半径（世界单位，`1` 是半个屏宽）。
    pub rotary_chart_radius: f32,
    /// 「旋转式谱面」是否让同一时刻的按键完全重叠：关掉时它们沿半径方向按层错开。
    pub rotary_chart_overlap: bool,
    /// 「旋转式谱面」沿半径方向的层间距（世界单位）：判定时刻太近的按键靠它错开。
    pub rotary_chart_offset: f32,
    /// 「旋转式谱面」的长按条身是否贴着圆周画成弧：关掉时是一条朝圆心方向伸出的直条。
    pub rotary_chart_arc: bool,
    /// 「扫线式谱面」：一条横贯屏幕的判定线沿纵向来回扫过按键 —— 判定线扫到某颗按键的纵坐标时正好是
    /// 它的判定时刻；按键的横坐标取判定那一刻它落在屏幕上的位置（见 `core::sweep`）。与其它谱面修改互斥，
    /// 谱面文件不受影响，默认关闭。
    pub sweep_chart: bool,
    /// 「扫线式谱面 · 双押提示方向」：按键皮肤是否跟着扫向走（往上扫的那一趟用单押版、掉头往下扫的
    /// 那一趟用多押版，等于把「多押版皮肤」当扫向提示用）。关掉后与普通谱面一样，只看
    /// `render_double_hint` 与按键自己的 `multiple_hint`。默认开启，保持开启前的样子。
    pub sweep_chart_hint_direction: bool,
    /// 「扫线式谱面」扫动速度（屏幕高度/秒）：越大扫得越快、屏幕上同时看到的按键越少；
    /// `0` 等于判定线不动（所有按键都堆在起点上）。
    pub sweep_chart_speed: f32,
    /// 「扫线式谱面」安全区：折返处离上下屏幕边的距离（占屏幕高度的比例，`0.28` = 各留 28%）。
    /// 两条界线会以半透明判定线的形式画在屏幕上。
    pub sweep_chart_safe: f32,
    /// 「扫线式谱面」浮现结束（＝可见范围）：判定前多少趟完全显现，占一趟扫动（判定线扫过整屏一次）的比例。
    /// `0.4` = 一趟的四成（默认），`1` = 整整一趟，越小屏幕上同时看到的实心按键越少。
    pub sweep_chart_window: f32,
    /// 「扫线式谱面」浮现开始：判定前多少趟开始从全透明淡入（`0.5` = 半趟前；与上面那个值之差就是浮现时长）。
    pub sweep_chart_fade: f32,
    /// 「扫线式谱面」未轮到这一趟的按键（提前露出、属于另一个扫向的）的不透明度：
    /// `1` = 与同一趟的按键一样（默认），`0.5` = 半透明，`0` = 完全看不见。
    pub sweep_chart_early_alpha: f32,
    /// 「谱面修改 · 按键替换」：按 `chart_mod_replace_*` 四组映射把按键换成另一种键型，四种源键型
    /// 各自独立（换成长按时补一小截，见 `core::chart_mod`）。默认关闭。
    pub chart_mod_replace: bool,
    /// 按键替换：`tap` 换成哪种键型（`tap` / `drag` / `hold` / `flick`，换成它自己等于不动）。
    pub chart_mod_replace_tap: String,
    /// 按键替换：`drag` 换成哪种键型。
    pub chart_mod_replace_drag: String,
    /// 按键替换：`hold` 换成哪种键型。
    pub chart_mod_replace_hold: String,
    /// 按键替换：`flick` 换成哪种键型。
    pub chart_mod_replace_flick: String,
    /// 「谱面修改 · 随机按键」：每个按键在四种键型里随机挑一个（长按换成别的键型时流速回到 1，
    /// 与按键替换一致）。默认关闭。
    pub chart_mod_random: bool,
    /// 「谱面修改 · 随机流速」：每个按键随机乘一个流速倍率（长按连尾端一起乘，判定时刻不变）。
    /// 默认关闭。
    pub chart_mod_random_speed: bool,
    /// 随机流速的倍率下限（`1` 是不变，默认 `0.2` 倍）。
    pub chart_mod_random_speed_min: f64,
    /// 随机流速的倍率上限（默认 `2` 倍）。
    pub chart_mod_random_speed_max: f64,
    /// 「谱面修改 · 固定流速」：整张谱面的流速钉成 `chart_mod_fixed_speed_value`，谱面自带的变速事件
    /// 全部失效（判定线高度换成一条常量速度的积分，按键与长按尾端按同一条积分重算）。默认关闭。
    pub chart_mod_fixed_speed: bool,
    /// 固定流速的流速（默认 `2.8`，与纯配置谱面 / 陈列按键同一个口径）。
    pub chart_mod_fixed_speed_value: f64,
    /// 「谱面修改 · 长条填充」：每个长按按 `chart_mod_spread_hold_interval` 拆成一串按键，其余按键
    /// 换成 `chart_mod_spread_hold_note_type` 这一种键型。默认关闭。
    pub chart_mod_spread_hold: bool,
    /// 长条填充：拆出来的按键换成哪种键型（`tap` / `drag` / `hold` / `flick`），非长按的按键也换成它。
    pub chart_mod_spread_hold_note_type: String,
    /// 长条填充的间隔，单位是 1/32 拍（谱面修改工具里的一「tick」，默认 4）。
    pub chart_mod_spread_hold_interval: f64,
    /// 「谱面修改 · 长条延长」：每个长按的尾端拖到音乐结束前 `chart_mod_extend_hold_blank` 秒
    /// （判定线高度曲线跟着接长，尾端才等得到线）。默认关闭。
    pub chart_mod_extend_hold: bool,
    /// 长条延长在音乐结尾留的空白（秒，默认 1）。
    pub chart_mod_extend_hold_blank: f64,
    /// 「谱面修改 · 复制音符」：每个按键在同一时刻复制成 `chart_mod_copy_times` 份，叠在一起就是
    /// 「加厚」（判定上也会各自判一次）。默认关闭。
    pub chart_mod_copy: bool,
    /// 复制音符：复制后一共几份（`1` 等于原样，默认 2）。
    pub chart_mod_copy_times: usize,
    /// 复制音符：这几份以原按键的中轴左右对称散开的总跨度（世界单位，半个屏幕宽是 1；
    /// `0` 等于全部叠在原位，默认 `0`）。比如 2 份 + `0.05` 就是原位左右各一份、各偏 `0.025`。
    pub chart_mod_copy_offset: f32,
    /// 「谱面修改 · 随机位置」：每个按键的横向位置随机落在 `±chart_mod_random_pos_range`
    /// （世界单位，半个屏幕宽是 1）。默认关闭。
    pub chart_mod_random_pos: bool,
    /// 随机位置的横向幅度（半个屏幕宽是 1；默认 `0.84`，铺满整屏）。
    pub chart_mod_random_pos_range: f32,
    /// 「谱面修改 · 陈列按键」：把整张谱面的按键按时间收到一条基准线的四个站位上 —— 点按 / 长按 /
    /// 拖动 / 滑动各占一条（见 `core::chart_mod`）。单独一类，与其余谱面修改互斥。默认关闭。
    pub chart_mod_arrange: bool,
    /// 陈列按键：四条站位的横向间隔（半个屏幕宽是 1，站位移在 `±gap` 与 `±3 * gap`，默认 `0.169`）。
    pub chart_mod_arrange_gap: f32,
    /// 陈列按键：基准线钉在屏幕纵向的哪个高度（`0` 屏幕底边、`1` 屏幕顶边，默认 `0.1`）。
    pub chart_mod_arrange_line_y: f32,
    /// 陈列按键：基准线的按键流速（默认 `2.8`）。
    pub chart_mod_arrange_speed: f64,
    /// 「谱面修改」的落地顺序：界面按用户勾选的先后把功能名写进来，取值是
    /// `replace` / `random` / `fixed_speed` / `random_pos` / `spread` / `extend` / `copy`，
    /// 转换时按这个顺序逐个落地 —— 顺序不同结果就不同（例如先复制再长条填充，与先填充再复制不一样）。
    /// 空表、或表里没提到的功能，按界面行序排在后面，所以老的 config.toml 不用改也能照常跑。
    /// 纯配置谱面 / 定轨谱面 / 隐藏按键 / 陈列按键各自与这一类互斥，不在这张表里。
    pub chart_mod_order: Vec<String>,
    /// 「谱面修改 · 隐藏按键」：按键整颗不画出来（连判定范围、待判染色、强制定位挖洞一起跳过），
    /// 判定照常按时间那条链路走。与纯配置谱面 / 定轨谱面 / 陈列按键 / 按键那一类互斥。默认关闭。
    pub chart_mod_hide: bool,
    pub bg_blurriness: f32,

    pub max_particles: usize,

    /// 「上隐窗口」：判定前超过这么多**秒**的按键不画（`0` = 这一侧不裁剪）。
    ///
    /// 距离算在判定线的「来向一侧」：`above == false` 的判定线与它的按键会整体翻转，
    /// 所以同一个窗口对上下两侧的判定线含义一致。透明度只看「还差多少秒判定」：按键在
    /// 窗口边缘自己淡入淡出，与它离判定线多远、判定线在屏幕上哪个位置都无关；判定线在动、
    /// 流速在变，淡化的时刻也不变。边界往里 20% 是渐隐带；长按条身跨过边界时按流速把秒
    /// 换成局部纵坐标再截断。
    pub fade_above: f32,
    /// 「下隐窗口」：判定前不到这么多**秒**的按键不画（单位同 [`Config::fade_above`]；
    /// `0` = 这一侧不裁剪）。判定之后算作比 0 秒还近，所以同样会被裁掉。
    ///
    /// 下隐裁的是「靠近判定线与越过判定线」的那一半，所以它和 `fade_above` 一起构成一条
    /// 只在这个时间区间里可见的窗口；长按的条身跨过任一侧边界时只画剩下的那一段。
    /// 边界往外 25% 是渐隐带（`0.8` 这个比例沿用旧版单值上/下隐的算法，见 `core::note::FadeWindow`）。
    pub fade_below: f32,
    pub alpha_tint: bool, // note.alpha <=0.5 blue, note.alpha >0.5 red

    pub rotation_mode: bool,

    pub play_start_time: f64,
    pub play_end_time: Option<f64>,
    #[cfg(feature = "play")]
    pub shake_play_mode: bool,
    #[cfg(feature = "play")]
    pub health_mode: Option<HealthConfig>,
}

impl Default for Config {
    fn default() -> Self {
        // 八套演出的可调参数取自 assets/chart-animation.toml，改默认值改那个文件即可
        let a = crate::chart_animation::defaults();
        Self {
            #[cfg(not(feature = "play"))]
            auto_tweak_offset: false,
            #[cfg(feature = "play")]
            auto_tweak_offset: true,
            #[cfg(not(feature = "play"))]
            aggressive_chart: false,
            #[cfg(feature = "play")]
            aggressive_chart: true,
            aggressive_note: false,
            aggressive_particle: false,
            aspect_ratio: None,
            audio_buffer_size: None,
            #[cfg(target_os = "android")]
            audio_compatibility: false,
            challenge_color: ChallengeModeColor::Rainbow,
            challenge_rank: 3,
            chart_debug_line: 0.0,
            chart_debug_line_fields: "id,parent,height,ulp,z,aui,anchor,kind".to_owned(),
            chart_debug_note: 0.0,
            chart_debug_note_fields: "line,time,height,base,speed,above,fake,angle".to_owned(),
            chart_debug_ui: false,
            chart_debug_ui_anchor_x: 0.0,
            chart_debug_ui_anchor_y: -0.75,
            chart_debug_ui_size: 0.9,
            chart_debug_ui_alpha: 1.0,
            chart_debug_ui_note_count: true,
            chart_debug_ui_tap: false,
            chart_debug_ui_hold: false,
            chart_debug_ui_flick: false,
            chart_debug_ui_drag: false,
            chart_debug_ui_bpm: false,
            chart_debug_ui_bpm_color: false,
            chart_debug_ui_bpm_text_offset: 0.04,
            chart_debug_ui_bpm_text_size: 0.4,
            chart_ratio: 1.0,
            effect_chart_input: false,
            all_good: false,
            all_bad: false,
            double_click_to_pause: true,
            fxaa: false,
            interactive: true,
            mods: Mods::default(),
            judge_custom_windows: None,
            mp_address: "mp2.phira.cn:12345".to_owned(),
            mp_enabled: false,
            note_scale: 1.0,
            note_uniform_scale: false,
            hold_partial_cover: false,
            negative_length_hold: false,
            hold_particle_interval_ratio: 1.0,
            line_length: 6.0,
            background_dim: 0.1,
            player_avatar: String::new(),
            offline_mode: false,
            #[cfg(any(target_os = "windows", target_os = "linux"))]
            fullscreen_mode: false,
            offset: 0.0,
            particle: true,
            particle_square: true,
            hit_fx_random_flip: false,
            hit_fx_random_flip_chance: 0.5,
            hit_fx_follow_rotation: false,
            note_bounce: false,
            note_bounce_amplitude: 0.05,
            note_bounce_omega: 12.566,
            note_bounce_phase: 0.,
            note_bounce_absolute: false,
            stutter_speed: false,
            stutter_speed_interval: 0.2,
            stutter_speed_freeze: 0.8,
            reverse: false,
            player_name: "Guest".to_string(),
            player_rks: 15.,
            res_pack_path: None,
            sample_count: 1,
            low_resolution_mode: false,
            render_scale: 1.0,
            show_acc: false,
            speed: 1.0,
            touch_debug: false,
            volume_music: 1.0,
            volume_sfx: 0.0,
            volume_bgm: 1.0,
            watermark: "".to_string(),
            notecolor: "".to_string(),
            note_alpha: 1.0,
            tap_alpha: 1.0,
            hold_alpha: 1.0,
            flick_alpha: 1.0,
            drag_alpha: 1.0,
            hold_body_alpha: 1.0,
            hold_width_scale: 1.0,
            note_split_stretch: true,
            rr_sp: false,
            rr_hit_fx_color: a.rr.hit_fx_color.clone(),
            rr_hit_fx_scale: a.rr.hit_fx_scale,
            rr_hit_fx_speed: a.rr.hit_fx_speed,
            hitcolor: "".to_string(),
            hit_fx_scale: 1.0,
            hit_fx_alpha: 1.0,
            hit_fx_alpha_tap: 1.0,
            hit_fx_alpha_drag: 1.0,
            hit_fx_alpha_hold: 1.0,
            hit_fx_alpha_flick: 1.0,
            hit_fx_color_tap: "".to_string(),
            hit_fx_color_drag: "".to_string(),
            hit_fx_color_hold: "".to_string(),
            hit_fx_color_flick: "".to_string(),
            linecolor: "".to_string(),
            roman: false,
            chinese: false,
            note_outline: false,
            combo: "COMBO".to_string(),
            lvl: 1.,
            difficulty: "".to_string(),
            diff: "".to_string(),
            enter_animation: true,

            autoplay: None,

            judge_offset: 0.,

            render_line: true,
            render_line_extra: true,
            line_thickness_scale: 1.0,
    line_alpha: 1.0,
            hide_notes_on_negative_line_alpha: true,
            render_note: true,
            noise_note: false,
            noise_note_tint: false,
            noise_line: false,
            noise_line_tint: false,
            render_double_hint: true,
            render_pending_note: false,
            pending_note_color: [1., 0.18, 0.18],
            render_ui_pause: true,
            render_ui_name: true,
            render_ui_level: true,
            render_ui_difficulty: true,
            render_ui_score: true,
            render_ui_combo: true,
            render_ui_bar: true,
            render_ui_milthm: false,
            milthm_hit_fx_scale: 0.7,
            milthm_hit_fx_range: 0.5,
            milthm_hold_fx_interval: 0.04,
            milthm_scatter_size: 1.4,
            flip_chart: false,
            flip_ui: false,
            mirror_angle: 0.,
            xuejiang_sp_mode: false,
            xuejiang_sp_fake_notes: a.xuejiang.fake_notes,
            xuejiang_sp_fake_bar_seconds: a.xuejiang.fake_bar_seconds,
            xuejiang_sp_burst_combo: a.xuejiang.burst_combo,
            xuejiang_sp_roll_scale: a.xuejiang.roll_scale,
            xuejiang_sp_diff_fake: a.xuejiang.diff_fake.clone(),
            xuejiang_sp_diff_real: a.xuejiang.diff_real.clone(),
            xuejiang_sp_volume_percentile: a.xuejiang.volume_percentile,
            xuejiang_sp_volume_gamma: a.xuejiang.volume_gamma,
            xuejiang_sp_volume_smooth: a.xuejiang.volume_smooth,
            xuejiang_sp_face_hit_start: a.xuejiang.face_hit_start,
            xuejiang_sp_face_period: a.xuejiang.face_period,
            xuejiang_sp_face_rounds: a.xuejiang.face_rounds,
            xuejiang_sp_face_lead_show: a.xuejiang.face_lead_show,
            xuejiang_sp_face_lead_roll: a.xuejiang.face_lead_roll,
            xuejiang_sp_face_text_show: a.xuejiang.face_text_show.clone(),
            xuejiang_sp_face_text_roll: a.xuejiang.face_text_roll.clone(),
            xuejiang_sp_face_text_hit: a.xuejiang.face_text_hit.clone(),
            baoying_sp_mode: false,
            baoying_sp_wow_height: a.baoying.wow_height,
            baoying_sp_wow_offset_x: a.baoying.wow_offset_x,
            baoying_sp_wow_offset_y: a.baoying.wow_offset_y,
            baoying_sp_title_height: a.baoying.title_height,
            baoying_sp_title_offset_x: a.baoying.title_offset_x,
            baoying_sp_title_offset_y: a.baoying.title_offset_y,
            baoying_sp_score_offset_x: a.baoying.score_offset_x,
            baoying_sp_score_offset_y: a.baoying.score_offset_y,
            baoying_sp_score_height: a.baoying.score_height,
            baoying_sp_score_gap: a.baoying.score_gap,
            baoying_sp_score_squeeze: a.baoying.score_squeeze,
            baoying_sp_combo_offset_x: a.baoying.combo_offset_x,
            baoying_sp_combo_offset_y: a.baoying.combo_offset_y,
            baoying_sp_combo_height: a.baoying.combo_height,
            baoying_sp_combo_gap: a.baoying.combo_gap,
            baoying_sp_combo_squeeze: a.baoying.combo_squeeze,
            baoying_sp_combo_label_height: a.baoying.combo_label_height,
            baoying_sp_combo_label_offset_x: a.baoying.combo_label_offset_x,
            baoying_sp_combo_label_offset: a.baoying.combo_label_offset,
            baoying_sp_diff_height: a.baoying.diff_height,
            baoying_sp_diff_gap_sp_lv: a.baoying.diff_gap_sp_lv,
            baoying_sp_diff_gap_lv_question: a.baoying.diff_gap_lv_question,
            baoying_sp_diff_squeeze: a.baoying.diff_squeeze,
            baoying_sp_diff_offset_x: a.baoying.diff_offset_x,
            baoying_sp_diff_offset_y: a.baoying.diff_offset_y,
            baoying_sp_digits_rtl: a.baoying.digits_rtl,
            baoying_sp_hit_fx_scale: a.baoying.hit_fx_scale,
            baoying_sp_hit_fx_rotate: a.baoying.hit_fx_rotate,
            baoying_sp_particle_count: a.baoying.particle_count,
            jingluan_sp_mode: false,
            jingluan_sp_chan_height: a.jingluan.chan_height,
            jingluan_sp_chan_offset_y: a.jingluan.chan_offset_y,
            jingluan_sp_chan_fade_in: a.jingluan.chan_fade_in,
            jingluan_sp_chan_fade_out: a.jingluan.chan_fade_out,
            jingluan_sp_guang_height: a.jingluan.guang_height,
            jingluan_sp_guang_offset_y: a.jingluan.guang_offset_y,
            jingluan_sp_guang_fade_in: a.jingluan.guang_fade_in,
            jingluan_sp_guang_fade_out: a.jingluan.guang_fade_out,
            jingluan_sp_mopemope_height: a.jingluan.mopemope_height,
            jingluan_sp_mopemope_offset_y: a.jingluan.mopemope_offset_y,
            jingluan_sp_mopemope_fade_in: a.jingluan.mopemope_fade_in,
            jingluan_sp_mopemope_fade_out: a.jingluan.mopemope_fade_out,
            jingluan_sp_dim: a.jingluan.dim,
            qzkago_sp: false,
            qzkago_sp_start: a.qzkago.start,
            qzkago_sp_white_in: a.qzkago.white_in,
            qzkago_sp_white_out: a.qzkago.white_out,
            clock_paradox_sp: false,
            clock_paradox_sp_scale: a.clock_paradox.scale,
            clock_paradox_sp_offset_x: a.clock_paradox.offset_x,
            clock_paradox_sp_offset_y: a.clock_paradox.offset_y,
            clock_paradox_sp_flash1_on: a.clock_paradox.flash1_on,
            clock_paradox_sp_flash2_on: a.clock_paradox.flash2_on,
            clock_paradox_sp_flash3_on: a.clock_paradox.flash3_on,
            clock_paradox_sp_flash4_on: a.clock_paradox.flash4_on,
            clock_paradox_sp_flash1_fade: a.clock_paradox.flash1_fade,
            clock_paradox_sp_flash2_fade: a.clock_paradox.flash2_fade,
            clock_paradox_sp_flash3_fade: a.clock_paradox.flash3_fade,
            clock_paradox_sp_flash4_fade: a.clock_paradox.flash4_fade,
            mopemope_sp_mode: false,
            mopemope_sp_color_a: a.mopemope.color_a,
            mopemope_sp_color_b: a.mopemope.color_b,
            message_sp_mode: false,
            message_timeline: a.message.timeline,
            message_time_offset: a.message.time_offset,
            message_bg_hide_time: a.message.bg_hide_time,
            message_pass_kaleido: a.message.pass_kaleido,
            message_pass_vignette: a.message.pass_vignette,
            message_pass_glitch: a.message.pass_glitch,
            message_pass_band: a.message.pass_band,
            message_pass_lens: a.message.pass_lens,
            message_pass_esc: a.message.pass_esc,
            message_pass_bloom: a.message.pass_bloom,
            message_pass_particles: a.message.pass_particles,
            message_vignette_smoothness: a.message.vignette_smoothness,
            message_vignette_radius: a.message.vignette_radius,
            message_vignette_darkness: a.message.vignette_darkness,
            message_vignette_noise: a.message.vignette_noise,
            message_vignette_line: a.message.vignette_line,
            message_vignette_strength: a.message.vignette_strength,
            message_lens_size: a.message.lens_size,
            message_lens_convergence: a.message.lens_convergence,
            message_lens_edge: a.message.lens_edge,
            message_lens_aspect: a.message.lens_aspect,
            message_glitch_range: a.message.glitch_range,
            message_glitch_strength: a.message.glitch_strength,
            message_band_width: a.message.band_width,
            message_band_smoothness: a.message.band_smoothness,
            message_band_brightness: a.message.band_brightness,
            message_band_vertical: a.message.band_vertical,
            message_kaleido_mix: a.message.kaleido_mix,
            message_kaleido_strength: a.message.kaleido_strength,
            message_kaleido_contrast: a.message.kaleido_contrast,
            message_kaleido_saturation: a.message.kaleido_saturation,
            message_kaleido_hue: a.message.kaleido_hue,
            message_kaleido_center: a.message.kaleido_center,
            message_kaleido_smoothness: a.message.kaleido_smoothness,
            message_exposure: a.message.exposure,
            message_saturation: a.message.saturation,
            message_contrast: a.message.contrast,
            message_bloom_brightness: a.message.bloom_brightness,
            message_bloom_strength: a.message.bloom_strength,
            message_bloom_intensity: a.message.bloom_intensity,
            message_bloom_threshold: a.message.bloom_threshold,
            message_bloom_radius: a.message.bloom_radius,
            message_particle_start: a.message.particle_start,
            message_particle_lifetime: a.message.particle_lifetime,
            message_particle_count: a.message.particle_count,
            message_particle_size: a.message.particle_size,
            message_particle_speed: a.message.particle_speed,
            message_particle_hide_y: a.message.particle_hide_y,
            message_particle_hide_smoothness: a.message.particle_hide_smoothness,
            message_particle_glow: a.message.particle_glow,
            message_particle_opacity: a.message.particle_opacity,
            render_bg: true,
            render_bg_dim: true,
            transparent_bg: false,
            ghost_effect: false,
            solid_bg: None,
            render_block_area: true,
            block_area_hover: true,
            block_area_hover_radius: 0.5,
            simplified_block_area: false,
            simplified_block_area_text: false,
            simplified_block_area_text_color: hex_color("#FF6094"),
            simplified_block_area_text_pale_color: hex_color("#FFFFFF"),
            block_area_reuse: false,
            block_area_force_position: false,
            block_area_force_height: 0.2,
            block_area_force_width: 1.9,
            block_area_force_show: false,
            block_area_force_time: 3.0,
            block_area_force_delay: 0.3,
            block_area_force_invert: false,
            block_area_force_keep_noise: false,
            block_area_lava: false,
            block_area_color: hex_color("#E61A1A"),
            block_area_normal_color: hex_color("#E61A1A"),
            block_area_alpha: 0.25,
            block_area_reveal: false,
            block_area_reveal_cutouts: true,
            block_area_reveal_outline: true,
            block_area_reveal_alpha: 0.5,
            block_area_swap_activation: false,
            block_area_draw_on_top: false,
            block_area_ignore_skin: false,
            block_area_density: 2.5,
            block_area_spark: true,
            block_area_noise_blotch: true,
            block_area_displace_strength: 0.15,
            block_area_color_radius: 1.0,
            block_area_fill_strength: 0.667,
            block_area_pixel_scale: 6.0,
    block_area_displace_speed: 1.5,
    block_area_noise_radius: 0.48,
    block_area_noise_smoothness: 1.0,
    block_area_edge_noise: 1.0,
            block_area_edge_opacity: 0.8,
            block_area_edge_color: Some([1., 0.33018857, 0.33018857]),
            block_area_glow_intensity: 0.8,
            block_area_glow_color: Some([1., 0.17924517, 0.17924517]),
            block_area_shine_speed: 37.9,
            block_area_shine_brightness: 0.12,
            block_area_disabled_opacity: 0.4,
            block_area_color_blur: 0.0,
            block_area_noise_evo_speed: 0.03,
            block_area_spark_color: Some([1., 0.28490567, 0.28490567]),
            block_area_spark_opacity: 5.69,
            block_area_spark_hue_shift: 0.2,
            block_area_spark_displace: 2.39,
            block_area_noise_tint: Some([1., 0., 0.]),
            block_area_displace_blend: 0.411,
            direct_block_hollow: false,
            block_area_distort: true,
            render_judge_range: false,
            judge_range_width: 1.9,
            judge_range_width_flick: 2.1,
            judge_range_length: 5.,
            judge_range_time: 3.,
            judge_range_fade_time: 1.8,
            judge_range_alpha: 0.1,
            judge_range_color: [1., 1., 1.],
            judge_range_noise_occlusion: true,
            remember_chart_speed: false,
            preserve_framebuffer: false,
            render_extra: true,
            pure_config_chart: false,
            pure_config_chart_line_y: 0.1,
            pure_config_chart_speed: 2.8,
            pure_config_chart_side_lines: true,
            rizline_phi_style: false,
            pure_config_chart_side_x: 0.05,
            pure_config_chart_angle: 45.,
            pure_config_chart_noise: true,
            pure_config_chart_noise_height: 0.1,
            pure_config_chart_noise_width: 1.1,
            pure_config_chart_noise_time: 0.13,
            pure_config_chart_noise_delay: 0.,
            fixed_lane_chart: false,
            fixed_lane_gap: 0.14,
            fixed_lane_speed: 2.8,
            fixed_lane_line_y: 0.1,
            fixed_lane_interval: 0.2,
            fixed_lane_hold_length: true,
            fixed_lane_third: false,
            rotary_chart: false,
            rotary_chart_speed: 150.,
            rotary_chart_radius: 0.35,
            rotary_chart_overlap: true,
            rotary_chart_offset: 0.06,
            rotary_chart_arc: true,
            sweep_chart: false,
            sweep_chart_hint_direction: true,
            sweep_chart_speed: 0.55,
            sweep_chart_safe: 0.28,
            sweep_chart_window: 0.4,
            sweep_chart_fade: 0.5,
            sweep_chart_early_alpha: 1.0,
            chart_mod_replace: false,
            chart_mod_replace_tap: "tap".to_owned(),
            chart_mod_replace_drag: "drag".to_owned(),
            chart_mod_replace_hold: "hold".to_owned(),
            chart_mod_replace_flick: "flick".to_owned(),
            chart_mod_random: false,
            chart_mod_random_speed: false,
            chart_mod_random_speed_min: 0.2,
            chart_mod_random_speed_max: 2.,
            chart_mod_fixed_speed: false,
            chart_mod_fixed_speed_value: 2.8,
            chart_mod_spread_hold: false,
            chart_mod_spread_hold_note_type: "hold".to_owned(),
            chart_mod_spread_hold_interval: 4.,
            chart_mod_extend_hold: false,
            chart_mod_extend_hold_blank: 1.,
            chart_mod_copy: false,
            chart_mod_copy_times: 2,
            chart_mod_copy_offset: 0.,
            chart_mod_random_pos: false,
            chart_mod_random_pos_range: 0.84,
            chart_mod_arrange: false,
            chart_mod_arrange_gap: 0.169,
            chart_mod_arrange_line_y: 0.1,
            chart_mod_arrange_speed: 2.8,
            chart_mod_order: Vec::new(),
            chart_mod_hide: false,
            bg_blurriness: 80.,

            max_particles: 5000,

            fade_above: 0.,
            fade_below: 0.,
            alpha_tint: false,

            rotation_mode: false,

            play_start_time: 0.,
            play_end_time: None,
            #[cfg(feature = "play")]
            shake_play_mode: false,
            #[cfg(feature = "play")]
            health_mode: None,
        }
    }
}

impl Config {
    pub fn init(&mut self) {
        if let Some(flag) = self.autoplay {
            self.mods.set(Mods::AUTOPLAY, flag);
        }
    }

    #[inline]
    pub fn has_mod(&self, m: Mods) -> bool {
        self.mods.contains(m)
    }

    #[inline]
    pub fn autoplay(&self) -> bool {
        self.has_mod(Mods::AUTOPLAY)
    }

    #[inline]
    pub fn flip_x(&self) -> bool {
        self.has_mod(Mods::FLIP_X)
    }

    #[inline]
    pub fn full_scrrn_judge(&self) -> bool {
        self.has_mod(Mods::FULL_SCREEN_JUDGE)
    }

    /// 扫键允许：按住的手指向侧面滑过 TAP / HOLD 的判定范围时也触发判定。
    #[inline]
    pub fn sweep_judge(&self) -> bool {
        self.has_mod(Mods::SWEEP_JUDGE)
    }

    /// 严判（课题模式）：时间范围收成 `0.04 / 0.09 / 0.14` 再加半个帧时间。
    #[inline]
    pub fn strict_judge(&self) -> bool {
        self.has_mod(Mods::STRICT_JUDGE)
    }

    #[inline]
    pub fn custom_judge(&self) -> bool {
        self.has_mod(Mods::CUSTOM_JUDGE)
    }

    /// 当前实际生效的自定义边界（非法值会被修正成合法值）。
    #[inline]
    pub fn custom_judge_windows(&self) -> CustomJudgeWindows {
        self.judge_custom_windows
            .unwrap_or_default()
            .sanitized()
    }

    /// 渲染分辨率倍率：低分辨率模式固定 0.5，否则取 `render_scale`（0.25~1.0，1 = 原样）。
    #[inline]
    pub fn render_scale_factor(&self) -> f32 {
        if self.low_resolution_mode {
            0.5
        } else {
            self.render_scale.clamp(0.25, 1.0)
        }
    }
}
