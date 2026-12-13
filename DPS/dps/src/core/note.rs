use super::{chart::ChartSettings, BpmList, CtrlObject, JudgeLine, Matrix, Object, Point, Resource, Vector};
use crate::{
    core::{Anim, HEIGHT_RATIO, NOTE_WIDTH_RATIO_BASE},
    ext::{parse_alpha, WHITE_TEXTURE},
    judge::JudgeStatus,
    parse::{RPE_HEIGHT, RPE_WIDTH},
    ui::Ui,
};

pub use crate::judge::HitSound;
use macroquad::prelude::*;

const FADEOUT_TIME: f64 = 0.16;
const BAD_TIME: f64 = 0.5;

/// 「按键分片抗拉伸」的三片划分：左右端帽固定，中间那片吸收横向拉伸（按键 / 长按通用）。
///
/// 偶数下标的片固定、奇数下标的片可拉伸（见 [`draw_tex_split`]），所以 `[1/3; 3]` 就是
/// 「左端帽 / 中间 / 右端帽」。端帽都落在最外侧三分之一里：内置皮肤的端帽只占百分之几宽，
/// 「报应SP」那种手绘贴图的端帽在百分之十几，都装得下。
const NOTE_SPLIT_3: [f32; 3] = [1. / 3.; 3];

/// 同上，五片：FLICK 的左右端帽与正中图标各固定一片，两侧箭杆拉伸。
///
/// 依据是几种 FLICK 贴图的构图：内置皮肤正中是菱形、`appendant.retri` 正中是白色闪电、
/// `official` / `old` 正中是上下两个小三角 —— 它们都在源贴图中间那一片（40%~60%）里，
/// 拉伸时图标不会跟着变宽。
const NOTE_SPLIT_5: [f32; 5] = [1. / 5.; 5];

#[derive(Clone, Debug)]
pub enum NoteKind {
    Click,
    Hold {
        end_time: f64,
        end_height: f64,
        end_speed: Option<f64>,
    },
    Flick,
    Drag,
}

impl NoteKind {
    pub fn order(&self) -> i8 {
        match self {
            Self::Hold { .. } => 0,
            Self::Drag => 1,
            Self::Click => 2,
            Self::Flick => 3,
        }
    }

    /// 「界面调试」按键数量里各键型计数用的下标：TAP / HOLD / FLICK / DRAG。
    pub fn kind_index(&self) -> usize {
        match self {
            Self::Click => 0,
            Self::Hold { .. } => 1,
            Self::Flick => 2,
            Self::Drag => 3,
        }
    }
}

#[derive(Clone)]
pub struct Note {
    pub object: Object,
    pub kind: NoteKind,
    pub hitsound: HitSound,
    pub time: f64,
    pub height: f64,
    pub speed: f64,

    pub above: bool,
    pub multiple_hint: bool,
    pub fake: bool,
    pub judge: JudgeStatus,
    pub judge_scale: f64,
    pub color: Anim<Color>,
    pub hit_fx_color: Anim<Color>,
    pub protected: bool,
    /// 「纯配置谱面」：这个按键在**判定时刻**的屏幕位置落在谱面的噪域里，于是在它周围画一块噪域矩形
    /// （「反向强制定位」那个观感）。标记在转换时算好（`core::pure_config`），之后不再变；只用于渲染，
    /// 不进二进制谱面。
    pub pure_config_noise: bool,
    /// 「隐藏按键」：这颗按键整颗不画出来（判定照常按判定时刻走，长条照旧按住到头）。
    /// 只影响渲染，标记由 `core::chart_mod` 在转换最后一步打上，不进二进制谱面。
    pub hidden: bool,
    /// 「屏幕进水」：这个按键的水下状态（血量 / 泡水时长 / 受伤闪红 / 死亡动画 …）。
    /// 状态定义与更新逻辑都在 `core::water`（`WaterState` / `water::update`）。
    pub water: crate::core::water::WaterState,
    /// 「谱面进岩浆」：这个按键的灼烧状态（血量 / 是否点燃 / 受伤闪红 / 死亡动画 …）。
    /// 状态定义与更新逻辑都在 `core::lava`（`LavaState` / `lava::update`）。
    pub lava: crate::core::lava::LavaState,
    /// 「旋转式谱面」：这个长按的条身沿圆周扫过的角度（度，带符号，正 = 逆时针）。
    ///
    /// `None` 是普通长按——条身从按键笔直伸向判定线方向。有值时 `Note::render` 不用
    /// `height` / `end_height` 量条身，而是沿圆周把条身拆成多段贴着弧画：长按跨过的角度
    /// 再大也只是一段弧，不会变成一条穿过圆心的弦。标记由 `core::rotary` 转换时写死，
    /// 不进二进制谱面（二进制里读回来一律 `None`）。
    pub rotary_arc: Option<f32>,
    /// 「曲线长条」：这个长按的条身沿一条折线铺开时的路径，存 `(进度, 谱面横坐标)` 采样。
    ///
    /// 进度 `0` 是按键头（判定时刻那一端）、`1` 是尾端；横坐标与 `object.translation.x` 同一口径。
    /// 纵向不在这里给 —— 条身高度照旧由 `height` / `end_height` 算出来，进度就是沿这段高度走的比例。
    /// Malody Slide 转出来的滑动长条（PEC 的 `~` 扩展行）用它，普通长按是 `None`；不进二进制谱面。
    pub hold_path: Option<Box<[Vec2]>>,
}

unsafe impl Sync for Note {}
unsafe impl Send for Note {}

impl Note {
    /// 沿时间轴翻转：判定时刻、长条尾端、以及这颗按键的所有动画都镜像到 `total - t`。
    ///
    /// 长按是「按下」到「松开」的一段：翻过来以后先到的那一端（原尾端）才是判定时刻，
    /// 所以头和尾的时间、高低要对调，按键的落点（判定线）不变，变的只是条身伸向哪边。
    pub fn reverse(&mut self, total: f64) {
        let head = self.time;
        self.time = total - head;
        if let NoteKind::Hold {
            end_time,
            end_height,
            ..
        } = &mut self.kind
        {
            let tail = *end_time;
            *end_time = total - head;
            self.time = total - tail;
            std::mem::swap(&mut self.height, end_height);
        }
        self.object.reverse(total);
        self.color.reverse(total);
        self.hit_fx_color.reverse(total);
    }

    /// 这一刻之后这颗按键不会再有任何变化（判定时刻与长条尾端取晚的，再带上动画关键帧）。
    pub fn max_time(&self) -> f64 {
        let end = match &self.kind {
            NoteKind::Hold { end_time, .. } => self.time.max(*end_time),
            _ => self.time,
        };
        end.max(self.object.max_time())
            .max(self.color.max_time())
            .max(self.hit_fx_color.max_time())
    }
}

pub struct RenderConfig<'a> {
    pub settings: &'a ChartSettings,
    pub ctrl_obj: &'a mut CtrlObject,
    pub line_height: f64,
    pub appear_before: f64,
    pub invisible_time: f64,
    pub draw_below: bool,
    /// 「上隐窗口」与「下隐窗口」（单位秒，`0` = 这一侧不裁剪），从引擎配置抄一份过来；
    /// 透明度只看「还差多少秒判定」，见 [`FadeWindow`]。
    pub fade_above: f32,
    pub fade_below: f32,
    pub incline_sin: f32,
    /// 判定线在这一帧的旋转角（度），只给按键调试文本用。
    pub line_angle: f32,
}

/// 「实时 BPM 染色」的取色：同一个 BPM 永远同一个颜色，且都是浅色系（在深色背景与按键原色上都看得清）。
///
/// 用 BPM 的千分位整数做散列而不是按出现顺序编号：散列只依赖 BPM 本身，于是同一张谱面里
/// 不同判定线、不同段落、甚至预览与渲染两次启动之间，同一个 BPM 都会落到同一个颜色。
fn bpm_debug_color(bpm: f64) -> [f32; 3] {
    // 把 BPM 的千分位整数散列成一个 0~1 的色相：同一个 BPM 永远同一个色相，不同 BPM 色相不同
    //（比固定调色板循环取色更不容易撞色）。饱和度略压低、明度抬高，落在浅色系里，
    // 最后再朝白色混 20%，和背景、按键原色的反差更明显。
    let key = (bpm * 1000.).round() as u64;
    let hue = ((key.wrapping_mul(0x9E37_79B9_7F4A_7C15) >> 40) as u32 as f32) / (1u32 << 24) as f32;
    let (s, v) = (0.55, 0.68);
    let h = hue * 6.;
    let f = h - h.floor();
    let p = v * (1. - s);
    let q = v * (1. - s * f);
    let t = v * (1. - s * (1. - f));
    let rgb = match h as i32 % 6 {
        0 => [v, t, p],
        1 => [q, v, p],
        2 => [p, v, t],
        3 => [p, q, v],
        4 => [t, p, v],
        _ => [v, p, q],
    };
    rgb.map(|c| c * 0.8 + 0.2)
}

/// 「实时 BPM 染色」标在按键下方的 BPM 文本：照谱面里写的精度显示，末尾多余的 0 去掉。
fn bpm_debug_text(bpm: f64) -> String {
    super::format_bpm(bpm)
}

impl Note {
    /// 「实时 BPM 染色」的判定与取色：按键本体、本体下方文本与打击特效共用这一份结果。
    ///
    /// 只对「BPM 与全谱主流 BPM 不同」的非 fake 按键返回 `Some((bpm, rgb))`；`rgb` 已经朝白色
    /// 混过一档（浅色系），三处直接用即可，不要各自再提亮。
    pub(crate) fn bpm_debug_tint(&self, res: &Resource, bpm_list: &mut BpmList, line_id: usize) -> Option<(f64, [f32; 3])> {
        if !res.config.chart_debug_ui || !res.config.chart_debug_ui_bpm_color || self.fake {
            return None;
        }
        let bpm = bpm_list.bpm_at(self.time, line_id);
        let main = res.chart_debug_main_bpm.get();
        if main.is_nan() || (bpm - main).abs() <= 1e-3 {
            return None;
        }
        Some((bpm, bpm_debug_color(bpm)))
    }
}

/// 「按键调试」（`chart_debug_note > 0`）画在按键旁边的那段文本。
///
/// 内容由 `chart_debug_note_fields` 决定：逗号分隔的名单，大小写不敏感、未知项忽略。可选
/// `line`（判定线序号）、`time`（判定时刻，长按再带尾端时刻）、`height`（判定线高度，长按带
/// 尾端高度）、`base`（离判定线的高度差）、`angle`（判定线这一帧的旋转角，单位度）、`speed`、
/// `above`、`fake`。第一行是数值，第二行只放 `speed` / `above` / `below` / `fake` 这些标记，
/// 没有标记就不留空行。名单为空时只剩纯空白串，调用方仍按原样画（等于不显示文本）。
fn debug_note_text(res: &Resource, note: &Note, line_id: usize, base: f64, angle: f32) -> String {
    let fields = res.config.chart_debug_note_fields.as_str();
    let on = |name: &str| fields.split(',').any(|it| it.trim().eq_ignore_ascii_case(name));
    let (end_time, end_height, end_speed) = match &note.kind {
        NoteKind::Hold {
            end_time,
            end_height,
            end_speed,
        } => (Some(*end_time), Some(*end_height), *end_speed),
        _ => (None, None, None),
    };
    let mut text = String::new();
    if on("line") {
        text.push_str(&format!("[{}] ", line_id));
    }
    if on("time") {
        match end_time {
            Some(end) => text.push_str(&format!("t:{:.2}({:.2}) ", note.time, end)),
            None => text.push_str(&format!("t:{:.2} ", note.time)),
        }
    }
    if on("height") {
        match end_height {
            Some(end) => text.push_str(&format!("h:{:.2}({:.2}) ", note.height, end)),
            None => text.push_str(&format!("h:{:.2} ", note.height)),
        }
    }
    if on("base") {
        text.push_str(&format!("[{:.2}] ", base));
    }
    if on("angle") {
        text.push_str(&format!("angle:{:.1} ", angle));
    }
    let mut marks = String::new();
    // 速度和原来一样只在「不是默认值」时出现：长按连尾端速度一起显示。
    let hide_speed = note.speed == 1.0 && end_speed.is_none();
    if on("speed") && !hide_speed {
        marks.push_str(&format!(" v: {}", note.speed));
        if let Some(end) = end_speed {
            marks.push_str(&format!("({})", end));
        }
    }
    if on("above") {
        marks.push_str(if note.above { " above" } else { " below" });
    }
    if on("fake") && note.fake {
        marks.push_str(" fake");
    }
    if !marks.is_empty() {
        text.push('\n');
        text.push_str(&marks);
    }
    text
}

/// 「上隐窗口 / 下隐窗口」：按键只在 `[below, above]` 这段时间里可见。
///
/// 两个边界都是**秒**，`dt = 判定时刻 - 当前时刻`（正 = 还没判定）：`dt > above` 或
/// `dt < below` 的按键整颗不画，`0` 表示这一侧不设边界。透明度只看 `dt`，与按键离判定线
/// 多远、判定线在屏幕的哪个位置都无关 —— 判定线在动、流速在变，淡入淡出的时刻都不变。
/// 两个边界各带一段渐隐带：`above` 往窗口内 20%（`dt` 从 `above` 到 `0.8*above` 由 0 淡到 1），
/// `below` 往窗口外 25%（`dt` 从 `below` 到 `below/0.8` 由 1 淡到 0）—— 这两个比例沿用旧版
/// 单值「上隐 / 下隐」的算法（`over = |fade| * 0.8`）。
///
/// 普通长按的条身是一段连续的时间，跨过边界时只把越界的那一段裁掉；裁剪要落到局部纵坐标上，
/// 所以 [`FadeWindow::bounds`] 会按这颗按键的流速把秒换成距离，但「整根是否可见」仍由 `alpha` 决定。
#[derive(Clone, Copy)]
struct FadeWindow {
    above: f32,
    below: f32,
}

impl FadeWindow {
    fn from_bounds(fade_above: f32, fade_below: f32) -> Self {
        Self { above: fade_above, below: fade_below }
    }

    /// 两侧都没设（默认）。这种情况直接走原来的绘制路径，一点额外开销都没有。
    fn is_off(&self) -> bool {
        self.above <= 0. && self.below <= 0.
    }

    /// 单颗按键：时间落在窗口外就整颗不画（`None`），落在渐隐带里按比例淡出。
    fn alpha(&self, dt: f64) -> Option<f32> {
        let mut alpha = self.alpha_above(dt)? as f64;
        let below = self.below as f64;
        if below > 0. && dt < below {
            return None;
        }
        if below > 0. && dt < below / 0.8 {
            alpha *= (dt - below) / (below / 0.8 - below);
        }
        Some(alpha.clamp(0., 1.) as f32)
    }

    /// 只看上隐那一侧（判定还早的淡入）。普通长按的条身用它：下隐那一侧由条身的几何截断
    /// 负责，否则头部快到时整条会先消失、判定一开始又冒出来。
    fn alpha_above(&self, dt: f64) -> Option<f32> {
        let above = self.above as f64;
        if above > 0. && dt > above {
            return None;
        }
        let mut alpha = 1.;
        if above > 0. && dt > above * 0.8 {
            alpha *= (above - dt) / (above * 0.2);
        }
        Some(alpha.clamp(0., 1.) as f32)
    }

    /// 长按条身截断用的局部纵坐标边界 `(lo, hi)`：把两个时间边界按这颗按键的流速换成距离。
    ///
    /// 流速为 0（判定线停住、按键已经贴在判定线上）时换不出来，这时不裁几何 —— 整根是否
    /// 可见交给 `alpha`，不会因为除法而整条消失。
    fn bounds(&self, rate: f64) -> (f32, f32) {
        if rate <= 0. {
            return (f32::NEG_INFINITY, f32::INFINITY);
        }
        (
            if self.below > 0. { (self.below as f64 * rate) as f32 } else { f32::NEG_INFINITY },
            if self.above > 0. { (self.above as f64 * rate) as f32 } else { f32::INFINITY },
        )
    }
}

fn draw_tex(res: &Resource, texture: Texture2D, order: i8, x: f32, y: f32, color: Color, mut params: DrawTextureParams, clip: bool) {
    let Vec2 { x: w, y: h } = params.dest_size.unwrap();
    if h < 0. {
        return;
    }
    let mut p = [Point::new(x, y), Point::new(x + w, y), Point::new(x + w, y + h), Point::new(x, y + h)];
    if clip {
        if y + h <= 0. {
            return;
        }
        if y <= 0. {
            let r = -y / (y + h);
            p[0].y = 0.;
            p[1].y = 0.;
            let mut source = params.source.unwrap_or_else(|| Rect::new(0., 0., 1., 1.));
            source.y += source.h * r;
            params.source = Some(source);
        }
    }
    params.flip_y ^= true;
    draw_tex_pts(res, texture, order, p, color, params);
}
fn draw_tex_pts(res: &Resource, texture: Texture2D, order: i8, p: [Point; 4], color: Color, params: DrawTextureParams) {
    let mut p = p.map(|it| res.world_to_screen(it));
    if p[0].x.min(p[1].x.min(p[2].x.min(p[3].x))) > 1. / res.config.chart_ratio
        || p[0].x.max(p[1].x.max(p[2].x.max(p[3].x))) < -1. / res.config.chart_ratio
        || p[0].y.min(p[1].y.min(p[2].y.min(p[3].y))) > 1. / res.config.chart_ratio
        || p[0].y.max(p[1].y.max(p[2].y.max(p[3].y))) < -1. / res.config.chart_ratio
    {
        return;
    }
    let Rect { x: sx, y: sy, w: sw, h: sh } = params.source.unwrap_or(Rect { x: 0., y: 0., w: 1., h: 1. });

    if params.flip_x {
        p.swap(0, 1);
        p.swap(2, 3);
    }
    if params.flip_y {
        p.swap(0, 3);
        p.swap(1, 2);
    }

    #[rustfmt::skip]
    let vertices = [
        Vertex::new(p[0].x, p[0].y, 0., sx     , sy     , color),
        Vertex::new(p[1].x, p[1].y, 0., sx + sw, sy     , color),
        Vertex::new(p[2].x, p[2].y, 0., sx + sw, sy + sh, color),
        Vertex::new(p[3].x, p[3].y, 0., sx     , sy + sh, color),
    ];
    res.note_buffer
        .borrow_mut()
        .push((order, texture.raw_miniquad_texture_handle().gl_internal_id()), vertices);
}

/// 把一段贴图裁到上隐 / 下隐窗口换算出的局部纵坐标区间 `[lo, hi]` 里再画；整段都在区间外就什么都不画。
///
/// `y` / `h` 是这段在局部纵坐标里的两端（`h` 可以为负：负长度长条那一支会整段朝反方向铺），
/// `flip_v` 与 [`draw_tex`] 的 `flip_y` 同义（`true` = 贴图顶端贴在 `y` 这一端）。
fn draw_tex_window(
    res: &Resource,
    lo: f32,
    hi: f32,
    texture: Texture2D,
    order: i8,
    x: f32,
    w: f32,
    y: f32,
    h: f32,
    color: Color,
    source: Rect,
    flip_v: bool,
) {
    let Some((y, h, source)) = clip_tex_y(lo, hi, y, h, source, flip_v) else {
        return;
    };
    draw_tex(
        res,
        texture,
        order,
        x,
        y,
        color,
        DrawTextureParams {
            source: Some(source),
            dest_size: Some(vec2(w, h)),
            flip_y: flip_v,
            ..Default::default()
        },
        false,
    );
}

/// 把一段贴图在局部纵坐标里跨的区间 `[y, y + h]` 裁到 `[lo, hi]`，返回剩下的那一段
/// 与对应的纹理矩形。
///
/// 纹理矩形要按同样的比例截短：[`draw_tex`] 自带的 `clip` 只挪 `source.y`、不缩 `source.h`，
/// 那是「贴着判定线把整段压扁」的用法，用在窗口边界上会把长条贴图拉花。
fn clip_tex_y(lo: f32, hi: f32, y: f32, h: f32, source: Rect, flip_v: bool) -> Option<(f32, f32, Rect)> {
    if h <= 0. {
        return None;
    }
    if lo == f32::NEG_INFINITY && hi == f32::INFINITY {
        return Some((y, h, source));
    }
    let lo = y.max(lo);
    let hi = (y + h).min(hi);
    if hi <= lo {
        return None;
    }
    let (t0, t1) = ((lo - y) / h, (hi - y) / h);
    let mut source = source;
    source.y += source.h * if flip_v { t0 } else { 1. - t1 };
    source.h *= t1 - t0;
    Some((lo, hi - lo, source))
}

/// 「旋转式谱面」的弧线长按：把条身沿圆周拆成多段，每段贴着弧画一个四边形。
///
/// 普通长按是从按键笔直伸出去的一条，弧长一长就只能画成弦——会横穿圆心、也不贴圆周。
/// 这里按世界坐标采样：音符的局部空间就是世界单位（`Object::now_translation` 把 y 除以
/// 宽高比之后，1 个单位在横竖两个方向都是半个屏宽），所以「半径 R 的圆」在局部空间里也是
/// 正圆，直接按角度取点即可。
///
/// `sweep_deg` 是这条长按扫过的角度（度，带符号，正 = 逆时针）；`translation` 是按键
/// 在谱面坐标里的落点（圆心恒在原点），`rotation` 是按键自身的旋转（度）。
/// 旋转式谱面：长按在 `progress`（0 = 头、1 = 尾）处的局部坐标。
///
/// 判定线扫过之后头端就不在按键原本的位置上了，粒子这类「长在头上的东西」要贴到
/// 弧上现在的位置，所以按和绘制同一套公式再算一遍。
fn rotary_local_point(note: &Note, res: &Resource, progress: f32) -> Option<Vec2> {
    let sweep = note.rotary_arc?;
    let tr = note.object.translation.now();
    let p0 = vec2(tr.x, tr.y / res.aspect_ratio);
    let radius = p0.length();
    if radius <= f32::EPSILON {
        return None;
    }
    let (sin, cos) = (-note.object.rotation.now().to_radians()).sin_cos();
    let theta = p0.y.atan2(p0.x) + sweep.to_radians() * progress;
    let dx = radius * theta.cos() - p0.x;
    let dy = radius * theta.sin() - p0.y;
    Some(vec2(dx * cos - dy * sin, dx * sin + dy * cos))
}

/// 折线长条（`hold_path`）在 `progress`（0 = 头、1 = 尾）处的**谱面横坐标**。
///
/// 顶点是 `(进度, 谱面横坐标)`，按进度线性插值；`progress` 超出首尾时取端点。
fn hold_path_x(path: &[Vec2], progress: f32) -> Option<f32> {
    let first = path.first()?;
    let mut x = first.y;
    for pair in path.windows(2) {
        let (a, b) = (pair[0], pair[1]);
        if progress <= b.x {
            let t = if b.x - a.x > 1e-6 { ((progress - a.x) / (b.x - a.x)).clamp(0., 1.) } else { 0. };
            return Some(a.y + (b.y - a.y) * t);
        }
        x = b.y;
    }
    Some(x)
}

/// 滑动长条（`hold_path`）在判定线处的**局部横坐标偏移**（0 = 按键原来的位置）。
///
/// 按住期间条身沿折线刚性下移，判定线切在折线的哪个进度上只看两头的高度：头在
/// `self.height - line_height`、整条跨度 `end_height - self.height`（流速 / 宽高比在
/// 同一颗按键里是同一个倍数，约掉之后与 `Note::render` 里算出来的是同一个进度）。
/// 打击特效这类「长在条身下沿的东西」要贴到那个进度对应的横坐标上，才跟着滑动走。
fn slide_local_x(note: &Note, ctrl_obj: &CtrlObject, line_height: f64, path: &[Vec2]) -> Option<f32> {
    let NoteKind::Hold { end_height, .. } = note.kind else {
        return None;
    };
    let span = end_height - note.height;
    if span.abs() <= 1e-6 {
        return None;
    }
    let progress = ((line_height - note.height) / span).clamp(0., 1.) as f32;
    let x = hold_path_x(path, progress)?;
    // 粒子的模型不带按键自己的横向缩放（`now_transform(.., false, false)`），只有
    // `ctrl_obj.size` 这一层，所以局部偏移要按它折回去
    let size = ctrl_obj.size.now_opt().unwrap_or(1.0);
    let head_x = note.object.translation.now().x;
    Some((x - head_x) / size)
}

fn draw_rotary_arc(
    res: &Resource,
    style: &crate::core::resource::NoteStyle,
    order: i8,
    scale: f32,
    color: Color,
    translation: Vector,
    rotation: f32,
    sweep_deg: f32,
    // 判定线已经扫过去的角度（度，与 `sweep_deg` 同号）：条身只画还没被扫到的那一段。
    cut_deg: f32,
    show_head: bool,
) {
    if sweep_deg == 0. || scale <= 0. {
        return;
    }
    // 反解按键落在圆上的哪个位置：圆心在世界原点，所以起角就是落点自己的极角。
    let p0 = vec2(translation.x, translation.y / res.aspect_ratio);
    let radius = p0.length();
    if radius <= f32::EPSILON {
        return;
    }
    let (sin, cos) = (-rotation.to_radians()).sin_cos();
    let turn = |v: Vec2| vec2(v.x * cos - v.y * sin, v.x * sin + v.y * cos);
    // `point` 取的是「从按键自己的位置出发、沿圆周扫过 angle 弧度」的那个点，所以要加上
    // 落点本身所在的极角；只用 `angle` 会从 +x 轴开始画，整条弧就跑到别的角度上去了。
    let start_angle = p0.y.atan2(p0.x);
    let point = |angle: f32| {
        let theta = start_angle + angle;
        turn(vec2(radius * theta.cos(), radius * theta.sin()) - p0)
    };
    let radial = |angle: f32| {
        let theta = start_angle + angle;
        turn(vec2(theta.cos(), theta.sin()))
    };
    let sweep = sweep_deg.to_radians();
    // 每 4 度一段：再细看不出接缝，再粗内侧会出现明显的折角。
    let repeat = res.res_pack.info.hold_repeat;
    let texture = *style.hold;
    let body_texture = if repeat {
        **style.hold_body.as_ref().unwrap()
    } else {
        *style.hold
    };
    // 判定线扫过去的比例：0 = 还没扫到，1 = 整条都被扫过去
    let cut = (cut_deg / sweep_deg).clamp(0., 1.);
    if cut >= 1. {
        return;
    }
    let ratio = style.hold_ratio();
    let arc_len = (sweep.abs() * radius).max(f32::EPSILON);
    let head_rect = style.hold_head_rect();
    let tail_rect = style.hold_tail_rect();
    // 端帽按贴图自己的尺寸换算成弧长：头尾两端都不参与压缩
    let f_head = (head_rect.h / head_rect.w * scale * ratio * 2. / arc_len).min(1.);
    let f_tail = (tail_rect.h / tail_rect.w * scale * ratio * 2. / arc_len).min(1.);
    // 尾端占最后一截，判定线扫到哪儿都不动，条身再短也先让位给尾
    let tail_start = (1. - f_tail).max(cut);

    let draw_slice = |from: f32, to: f32, texture: Texture2D, src: Rect, v_from: f32, v_to: f32| {
        if to <= from {
            return;
        }
        let a = point(from * sweep);
        let b = point(to * sweep);
        let ra = radial(from * sweep) * scale;
        let rb = radial(to * sweep) * scale;
        let p = [
            Point::new(a.x - ra.x, a.y - ra.y),
            Point::new(a.x + ra.x, a.y + ra.y),
            Point::new(b.x + rb.x, b.y + rb.y),
            Point::new(b.x - rb.x, b.y - rb.y),
        ];
        // v 从大往小铺时每段 UV 会上下颠倒，不开 flip_y 就会出现一圈圈色阶
        draw_tex_pts(
            res,
            texture,
            order,
            p,
            color,
            DrawTextureParams {
                source: Some(Rect::new(src.x, v_from.min(v_to), src.w, (v_to - v_from).abs())),
                flip_y: v_to < v_from,
                ..Default::default()
            },
        );
    };

    // 条身：从判定线铺到尾端端帽，贴图整段拉伸——被压缩的只有这一段
    if repeat {
        let body = style.hold_body.as_ref().unwrap();
        let src = Rect::new(
            0.,
            0.,
            1.,
            (arc_len * (tail_start - cut)) / scale / 2. * body.width() / body.height(),
        );
        draw_slice(cut, tail_start, body_texture, src, src.y + src.h, src.y);
    } else {
        let src = style.hold_body_rect();
        let span = (tail_start - cut).max(f32::EPSILON);
        let body_count = ((span * sweep_deg.abs() / 4.).ceil() as usize).clamp(1, 96);
        for index in 0..body_count {
            let f0 = cut + span * (index as f32 / body_count as f32);
            let f1 = cut + span * ((index + 1) as f32 / body_count as f32);
            let t0 = (f0 - cut) / span;
            let t1 = (f1 - cut) / span;
            let v_head = src.y + src.h;
            let v_tail = src.y;
            draw_slice(
                f0,
                f1,
                body_texture,
                src,
                v_head + (v_tail - v_head) * t0,
                v_head + (v_tail - v_head) * t1,
            );
        }
    }

    // 头：和普通长按一样，只在没被打中之前画，贴在条身起点外侧
    if show_head && f_head > 0. {
        draw_slice(
            -f_head,
            0.,
            texture,
            head_rect,
            head_rect.y + head_rect.h,
            head_rect.y,
        );
    }
    // 尾：固定在远端，原尺寸，不压缩
    draw_slice(
        tail_start,
        1.,
        texture,
        tail_rect,
        tail_rect.y + tail_rect.h,
        tail_rect.y,
    );
}

/// Malody Slide 转出来的滑动长条的条身画法（只有 `Note::hold_path` 用它）。
///
/// `points` 是音符局部空间里的折线，`(横坐标, 局部 y)`，首点是按键头、末点是尾端。
/// 每一段的两个端面都是**水平的**（平行于判定线）：换向处因此是一截横切面，而不是
/// 把每段斜着撑开——这是 Slide 的条身该有的样子，与「旋转式谱面」的弧各自一套画法。
///
/// 和普通长按一样分头 / 身 / 尾三段：头、尾按贴图自己的尺寸贴，**只有条身在压缩**
/// （按住之后从头那端一路缩短，折线本身不变形）；判定线以下露不出来的部分不画。
/// `cut_y` 是判定线的局部 y，`show_head` 决定头还画不画（打中之后就不画了）。
fn draw_slide_hold(
    res: &Resource,
    style: &crate::core::resource::NoteStyle,
    order: i8,
    scale: f32,
    color: Color,
    points: &[Vec2],
    cut_y: f32,
    show_head: bool,
) {
    if scale <= 0. || points.len() < 2 {
        return;
    }
    // 每段的长度；累计长度决定贴图 v 怎么铺
    let mut lengths = Vec::with_capacity(points.len() - 1);
    let mut total = 0.;
    for pair in points.windows(2) {
        let len = (pair[1] - pair[0]).length();
        lengths.push(len);
        total += len;
    }
    if total <= f32::EPSILON {
        return;
    }

    // 折线上某个累计长度处的点
    let point_at = |len: f32| -> Vec2 {
        let mut walked = 0.;
        for index in 0..points.len() - 1 {
            let len_of = lengths[index];
            if walked + len_of >= len {
                let t = ((len - walked) / len_of.max(f32::EPSILON)).clamp(0., 1.);
                return points[index].lerp(points[index + 1], t);
            }
            walked += len_of;
        }
        *points.last().unwrap()
    };

    let ratio = style.hold_ratio();
    let head_rect = style.hold_head_rect();
    let tail_rect = style.hold_tail_rect();
    let head_len = head_rect.h / head_rect.w * scale * ratio * 2.;
    let tail_len = tail_rect.h / tail_rect.w * scale * ratio * 2.;

    // 判定线切掉多少：从路径头开始累积到第一次越过判定线为止
    let mut start = 0.;
    if points[0].y < cut_y {
        let mut walked = 0.;
        let mut found = false;
        for index in 0..points.len() - 1 {
            let a = points[index];
            let b = points[index + 1];
            if b.y >= cut_y {
                let t = ((cut_y - a.y) / (b.y - a.y)).clamp(0., 1.);
                start = walked + lengths[index] * t;
                found = true;
                break;
            }
            walked += lengths[index];
        }
        if !found {
            return;
        }
    }
    // 条身：判定线 → 尾端端帽；尾端那截固定不动，条身再短也先让位给尾
    let body_start = start;
    let body_end = (total - tail_len).max(body_start);
    let body_span = (body_end - body_start).max(f32::EPSILON);

    let repeat = res.res_pack.info.hold_repeat;
    let texture = *style.hold;
    let body_texture = if repeat {
        **style.hold_body.as_ref().unwrap()
    } else {
        *style.hold
    };
    let body_source = if repeat {
        let body = style.hold_body.as_ref().unwrap();
        Rect::new(
            0.,
            0.,
            1.,
            body_span / scale / 2. * body.width() / body.height(),
        )
    } else {
        style.hold_body_rect()
    };
    // 头在贴图下沿、尾在上沿（见 `NoteStyle` 的 `hold_*_rect`）
    let body_v_head = body_source.y + body_source.h;
    let body_v_tail = body_source.y;

    // 一段横截面水平的条带；v 从大往小铺时必须开 flip_y，否则每段 UV 上下颠倒
    let draw_bar = |a: Vec2, b: Vec2, tex: Texture2D, src: Rect, v_from: f32, v_to: f32| {
        if a == b {
            return;
        }
        draw_tex_pts(
            res,
            tex,
            order,
            [
                Point::new(a.x - scale, a.y),
                Point::new(a.x + scale, a.y),
                Point::new(b.x + scale, b.y),
                Point::new(b.x - scale, b.y),
            ],
            color,
            DrawTextureParams {
                source: Some(Rect::new(src.x, v_from.min(v_to), src.w, (v_to - v_from).abs())),
                flip_y: v_to < v_from,
                ..Default::default()
            },
        );
    };

    // 条身：body 贴图整段拉伸铺满「判定线 → 尾端端帽」，压缩只发生在这里
    let mut walked = 0.;
    for index in 0..points.len() - 1 {
        let len = lengths[index];
        let seg_start = walked;
        walked += len;
        let s0 = seg_start.max(body_start);
        let s1 = walked.min(body_end);
        if s1 <= s0 {
            continue;
        }
        let t0 = ((s0 - body_start) / body_span).clamp(0., 1.);
        let t1 = ((s1 - body_start) / body_span).clamp(0., 1.);
        draw_bar(
            point_at(s0),
            point_at(s1),
            body_texture,
            body_source,
            body_v_head + (body_v_tail - body_v_head) * t0,
            body_v_head + (body_v_tail - body_v_head) * t1,
        );
    }

    // 头：和普通长按一样，打中之前才画，贴在路径头外侧；「长条头常驻」时头已经沉到
    // 判定线以下，端帽改钉在判定线上（`start` 处），不跟着往下走
    if show_head && head_len > 0. {
        let head = if points[0].y < cut_y {
            point_at(start)
        } else {
            points[0]
        };
        draw_bar(
            vec2(head.x, head.y - head_len),
            head,
            texture,
            head_rect,
            head_rect.y + head_rect.h,
            head_rect.y,
        );
    }
    // 尾：固定在远端，原尺寸，不压缩
    if tail_len > 0. && total > body_start {
        draw_bar(
            point_at(body_end.max(body_start)),
            point_at(total),
            texture,
            tail_rect,
            tail_rect.y + tail_rect.h,
            tail_rect.y,
        );
    }
}


/// 「扫线式谱面」的长条画法（只在 `res.config.sweep_chart` 时用它）。
///
/// `points` 是音符局部空间里的折线，首点是按键头、末点是尾端；条身是竖直的，判定线折返 / 传送处就是
/// 折点。每一段的两个端面都是水平的（平行于判定线），所以换向处是一截横切面。
///
/// `start` 是判定线已经扫过的路径长度（0 = 还没判定、整条都在；`>= total` = 整条已经扫完）。
///
/// 与 [`draw_slide_hold`] 只差端帽方向：那条折线是从头往上铺的，这里可上可下，端帽得朝**背离条身**
/// 的那一侧贴 —— 否则条身朝下时端帽会翻过来压在条身上。
fn draw_sweep_hold(
    res: &Resource,
    style: &crate::core::resource::NoteStyle,
    order: i8,
    scale: f32,
    color: Color,
    points: &[Vec2],
    start: f32,
    show_head: bool,
) {
    if scale <= 0. || points.len() < 2 {
        return;
    }
    // 每段的长度；累计长度决定贴图 v 怎么铺
    let mut lengths = Vec::with_capacity(points.len() - 1);
    let mut total = 0.;
    for pair in points.windows(2) {
        let len = (pair[1] - pair[0]).length();
        lengths.push(len);
        total += len;
    }
    if total <= f32::EPSILON {
        return;
    }

    // 折线上某个累计长度处的点
    let point_at = |len: f32| -> Vec2 {
        let mut walked = 0.;
        for index in 0..points.len() - 1 {
            let len_of = lengths[index];
            if walked + len_of >= len {
                let t = ((len - walked) / len_of.max(f32::EPSILON)).clamp(0., 1.);
                return points[index].lerp(points[index + 1], t);
            }
            walked += len_of;
        }
        *points.last().unwrap()
    };

    let ratio = style.hold_ratio();
    let head_rect = style.hold_head_rect();
    let tail_rect = style.hold_tail_rect();
    let head_len = head_rect.h / head_rect.w * scale * ratio * 2.;
    let tail_len = tail_rect.h / tail_rect.w * scale * ratio * 2.;

    // 判定线已经把这截条身扫过去了：只剩尾端端帽时就不必再画条身
    let start = start.clamp(0., total);

    // 条身：判定线 → 尾端端帽；尾端那截固定不动，条身再短也先让位给尾
    let body_start = start;
    let body_end = (total - tail_len).max(body_start);
    let body_span = (body_end - body_start).max(f32::EPSILON);

    let repeat = res.res_pack.info.hold_repeat;
    let texture = *style.hold;
    let body_texture = if repeat {
        **style.hold_body.as_ref().unwrap()
    } else {
        *style.hold
    };
    let body_source = if repeat {
        let body = style.hold_body.as_ref().unwrap();
        Rect::new(
            0.,
            0.,
            1.,
            body_span / scale / 2. * body.width() / body.height(),
        )
    } else {
        style.hold_body_rect()
    };
    // 头在贴图下沿、尾在上沿（见 `NoteStyle` 的 `hold_*_rect`）
    let body_v_head = body_source.y + body_source.h;
    let body_v_tail = body_source.y;

    // 一段横截面水平的条带；v 从大往小铺时必须开 flip_y，否则每段 UV 上下颠倒
    let draw_bar = |a: Vec2, b: Vec2, tex: Texture2D, src: Rect, v_from: f32, v_to: f32| {
        if a == b {
            return;
        }
        draw_tex_pts(
            res,
            tex,
            order,
            [
                Point::new(a.x - scale, a.y),
                Point::new(a.x + scale, a.y),
                Point::new(b.x + scale, b.y),
                Point::new(b.x - scale, b.y),
            ],
            color,
            DrawTextureParams {
                source: Some(Rect::new(src.x, v_from.min(v_to), src.w, (v_to - v_from).abs())),
                flip_y: v_to < v_from,
                ..Default::default()
            },
        );
    };

    // 条身：body 贴图整段拉伸铺满「判定线 → 尾端端帽」，压缩只发生在这里
    let mut walked = 0.;
    for index in 0..points.len() - 1 {
        let len = lengths[index];
        let seg_start = walked;
        walked += len;
        let s0 = seg_start.max(body_start);
        let s1 = walked.min(body_end);
        if s1 <= s0 {
            continue;
        }
        let t0 = ((s0 - body_start) / body_span).clamp(0., 1.);
        let t1 = ((s1 - body_start) / body_span).clamp(0., 1.);
        draw_bar(
            point_at(s0),
            point_at(s1),
            body_texture,
            body_source,
            body_v_head + (body_v_tail - body_v_head) * t0,
            body_v_head + (body_v_tail - body_v_head) * t1,
        );
    }

    // 头：端帽朝条身的反方向（条身朝上 → 帽朝下）；「长条头常驻」时钉在判定线上
    if show_head && head_len > 0. {
        let head = point_at(start);
        let dir = if points[1].y < points[0].y { -1. } else { 1. };
        draw_bar(
            vec2(head.x, head.y - dir * head_len),
            head,
            texture,
            head_rect,
            head_rect.y + head_rect.h,
            head_rect.y,
        );
    }
    // 尾：固定在远端，原尺寸，不压缩
    if tail_len > 0. && total > body_start {
        draw_bar(
            point_at(body_end.max(body_start)),
            point_at(total),
            texture,
            tail_rect,
            tail_rect.y + tail_rect.h,
            tail_rect.y,
        );
    }
}

/// 折线上「时刻 `now` 之前」那段路径的长度（`times` 与 `points` 等长、时间递增）。
///
/// 扫线式谱面的长按靠它决定条身缩到哪：折返回来重走的那一截也算在「已经扫过」里，所以判定线往回扫时
/// 条身是接着往外缩的，不会重新长出来。
fn consumed_len(points: &[Vec2], times: &[f64], now: f64) -> f32 {
    let mut walked = 0.;
    for index in 0..points.len() - 1 {
        let (t0, t1) = (times[index], times[index + 1]);
        let seg = (points[index + 1] - points[index]).length();
        if now >= t1 {
            walked += seg;
            continue;
        }
        if now > t0 {
            let t = ((now - t0) / (t1 - t0).max(1e-9)).clamp(0., 1.) as f32;
            walked += seg * t;
        }
        break;
    }
    walked
}


fn draw_center(res: &Resource, tex: Texture2D, order: i8, scale: f32, color: Color) {
    let hf = vec2(scale, tex.height() * scale / tex.width());
    draw_tex(
        res,
        tex,
        order,
        -hf.x,
        -hf.y,
        color,
        DrawTextureParams {
            dest_size: Some(hf * 2.),
            ..Default::default()
        },
        false,
    );
}

/// [`draw_center`] 的分片版：`stretch` 是横向拉伸倍率，`fractions` 见 [`NOTE_SPLIT_3`] / [`NOTE_SPLIT_5`]。
fn draw_center_split(res: &Resource, tex: Texture2D, order: i8, scale: f32, color: Color, stretch: f32, fractions: &[f32]) {
    let hf = vec2(scale, tex.height() * scale / tex.width());
    draw_tex_split(
        res,
        tex,
        order,
        -hf.x,
        hf.x * 2.,
        -hf.y,
        hf.y * 2.,
        color,
        Rect::new(0., 0., 1., 1.),
        false,
        None,
        stretch,
        fractions,
    );
}

/// 「按键分片抗拉伸」：把一段贴图沿横向拆成几片再画 —— 固定片保持原比例，只有拉伸片变宽。
///
/// `fractions` 是各片在源贴图里的宽度占比，偶数下标是固定片（两端端帽、FLICK 中间的图标），
/// 奇数下标是拉伸片。`stretch` 是模型矩阵把这段横向放大得比纵向多出的倍率（见
/// [`Note::stretch_ratio`]）。各片在局部坐标里的总宽度仍然是 `w`（模型缩放照旧作用其上），
/// 分片只是把这份宽度重新分配：固定片只占「按纵向那份像素密度该占的宽」—— 模型再横向放大
/// `stretch` 倍后正好回到端帽本来该有的宽度，省下来的宽度全给拉伸片，于是端帽与图标不会被
/// 拉宽。`<= 1`（没拉伸 / 被压扁）时与整段画一遍完全一样，退回原来的行为。
///
/// `clip` 是上隐 / 下隐窗口的局部纵坐标区间（`None` = 不裁），逐片各裁一次；纵向裁剪与
/// 横向分片互不影响，所以每片都能拿到同一段 `[lo, hi]` 换算出的高度。
fn draw_tex_split(
    res: &Resource,
    texture: Texture2D,
    order: i8,
    x: f32,
    w: f32,
    y: f32,
    h: f32,
    color: Color,
    source: Rect,
    flip_v: bool,
    clip: Option<(f32, f32)>,
    stretch: f32,
    fractions: &[f32],
) {
    // 单片画法：窗口裁剪走 `draw_tex_window`，否则与 `draw_tex` 的整段调用逐字段一致。
    let single = |x: f32, w: f32, source: Rect| {
        if let Some((lo, hi)) = clip {
            draw_tex_window(res, lo, hi, texture, order, x, w, y, h, color, source, flip_v);
        } else {
            draw_tex(
                res,
                texture,
                order,
                x,
                y,
                color,
                DrawTextureParams {
                    source: Some(source),
                    dest_size: Some(vec2(w, h)),
                    flip_y: flip_v,
                    ..Default::default()
                },
                false,
            );
        }
    };
    let fixed: f32 = fractions.iter().step_by(2).sum();
    let stretchable: f32 = fractions.iter().skip(1).step_by(2).sum();
    // `fixed >= stretch` 时固定片就占满了整段宽度、拉伸片拿不到宽度（只会出现在传错表的
    // 情况下），这时整段画一遍，别把贴图挤成反向的。
    if !(stretch > 1. + 1e-3) || fractions.len() < 3 || fractions.len() % 2 == 0 || fixed >= stretch || !(stretchable > 0.) || !(w > 0.) || !(source.w > 0.) {
        single(x, w, source);
        return;
    }
    let mut left = x;
    let mut frac = 0.;
    for (i, f) in fractions.iter().enumerate() {
        let piece_w = if i % 2 == 0 {
            w * f / stretch
        } else {
            w * (stretch - fixed) * f / stretchable / stretch
        };
        single(left, piece_w, Rect::new(source.x + source.w * frac, source.y, source.w * f, source.h));
        left += piece_w;
        frac += f;
    }
}

/// 「长按条本体透明度」：只压暗条身，头尾端帽保持原样。
fn hold_body_color(color: Color, alpha: f32) -> Color {
    Color::new(color.r, color.g, color.b, color.a * alpha.clamp(0., 1.))
}

/// 「噪域按键」：把按键本体那块矩形（音符局部坐标）过一遍模型栈，交给噪域那一层当方块画。
///
/// 局部坐标与 `draw_tex` 那套一致（横向 ±`half_w`、纵向 `bottom..top`），
/// `world_to_screen` 用的是当前模型栈，所以位置 / 旋转 / 判定线变换 / 正弦轨迹的跳动
/// 全都和按键本体严格一致。`color` 就是这颗按键本来要画的颜色（含淡入淡出的 alpha）：
/// 染色开关打开时噪域方块用它乘上 `note_kind_tint`（类型色），于是每颗按键那块噪域
/// 与按键同色；关掉时这一项被丢掉，方块保持噪域原本的颜色。
fn push_note_noise_quad(res: &Resource, half_w: f32, bottom: f32, top: f32, color: Color, kind: &NoteKind) {
    if !(half_w > 0.) || !(top >= bottom) {
        return;
    }
    let tint = note_kind_tint(kind);
    let p = [
        Point::new(-half_w, bottom),
        Point::new(half_w, bottom),
        Point::new(half_w, top),
        Point::new(-half_w, top),
    ];
    let p = p.map(|it| res.world_to_screen(it));
    res.note_noise_quads.borrow_mut().push((
        [[p[0].x, p[0].y], [p[1].x, p[1].y], [p[2].x, p[2].y], [p[3].x, p[3].y]],
        color.a.clamp(0., 1.),
        [tint[0] * color.r, tint[1] * color.g, tint[2] * color.b],
    ));
}

/// 各类按键贴图的代表色，给「噪域按键」染色当底色用。
///
/// 按键贴图本身是带颜色的（默认皮肤 Tap 浅蓝 / Drag 浅黄 / Flick 粉红 / Hold 蓝），
/// 而先画的 `Color` 默认是白色 —— 只跟 `Color` 走的话噪域方块会变成白色噪域。
/// 这里取各类贴图的主色当作按键颜色，再乘上 `Color`，与「贴图 × Color」的渲染语义一致。
fn note_kind_tint(kind: &NoteKind) -> [f32; 3] {
    match kind {
        NoteKind::Click => [10. / 255., 195. / 255., 1.], // TAP #0AC3FF
        NoteKind::Drag => [240. / 255., 237. / 255., 105. / 255.], // DRAG #F0ED69
        NoteKind::Flick => [254. / 255., 67. / 255., 101. / 255.], // FLICK #FE4365
        NoteKind::Hold { .. } => [168. / 255., 194. / 255., 199. / 255.], // HOLD #A8C2C7
    }
}

/// 判定范围：以音符中心为中心的半透明矩形。
///
/// - Tap / Hold：半宽 = `judge_range_width` × 屏幕高度 / 10（默认 1.9）。
/// - Flick / Drag：半宽 = `judge_range_width_flick` × 屏幕高度 / 10 —— **和 Tap / Hold 同一
///   单位**（默认 2.1，比 Tap / Hold 略宽一点），只是两类音符分开配。
/// - 长度一律 = `judge_range_length` × 屏幕宽度（世界坐标里屏幕宽度恒为 2.0，默认 5.0
///   即「5 倍屏幕宽」）。颜色 / 透明度 / 显现时间 / 总开关全部读配置。
///
/// 顶点顺序是 左下 → 右下 → 右上 → 左上，对应 NoteBuffer::push 里的索引 [0,1,2, 0,2,3]。
/// 它必须和音符共用同一套模型变换：调用点都写在音符的 with_model 作用域内，所以这里跟
/// draw_tex_pts 一样用 res.world_to_screen 把局部坐标过一遍当前模型栈（音符的位置 / 旋转 /
/// 判定线变换全都已经包含在里面了）。矩形中心取音符局部坐标 (x, y)：`y` 是长条下沿，`x`
/// 是条身与判定线交点的局部横坐标（普通按键两项都是 0）。
///
/// `stretch` 是谱面写的横向拉伸倍率（见 [`Note::judge_stretch`]）：模型矩阵会把这个宽度也
/// 乘一次 `scale_x`，而判定宽度只该按 `Ranges::half` 那样变宽（蓝键 / 长条只多出条身那一段、
/// 黄红键整段跟着拉伸）⇒ 局部半宽先按拉伸补上、再除回 `scale_x`（见下面的注释）。
///
/// order = -1 让它排在所有音符（0..=3）之前；判定线是立即绘制、不进缓冲区的，
/// 因此图层顺序为「判定线 < 判定范围 < 音符」。
fn draw_judge_range(res: &Resource, kind: &NoteKind, x: f32, y: f32, alpha: f32, stretch: f64, scale_x: f32) {
    // 屏幕尺寸（世界坐标单位）：相机 zoom = vec2(1., -config.aspect_ratio)（core/resource.rs:698），
    // 世界坐标要过 ±1/zoom 才进裁剪空间，所以可见横向恒为 ±1 ——宽度就是 2.0，与宽高比无关；
    // 纵向是 ±1/aspect_ratio，即高度 2/aspect_ratio。
    // 注意 res.aspect_ratio 是「宽/高」（core/resource.rs:877 取 min(配置, vp.宽/vp.高)），
    // 所以宽度**不能**写成 2. * res.aspect_ratio，那会把可见宽度高估 aspect_ratio 倍。
    let screen_height = 2. / res.aspect_ratio;
    let screen_width = 2.;
    let is_slide = matches!(kind, NoteKind::Flick | NoteKind::Drag);
    let mut hw = if is_slide {
        // Flick / Drag 与 Tap / Hold 同一单位：半宽 = 配置值 × 屏幕高度 / 10。
        res.config.judge_range_width_flick * screen_height / 10.
    } else {
        res.config.judge_range_width * screen_height / 10.
    };
    // 横向拉伸的按键：判定侧（judge.rs 的 `Ranges::half`）加的是同一段宽度 —— 蓝键 / 长条
    // 只多出「条身变宽的那一段」（`NOTE_WIDTH_RATIO_BASE * (stretch - 1)`，与谱面 x 坐标同单位；
    // `hw` 的数值也正好等于谱面 x 单位下的判定半宽），黄红键整段跟着拉伸。
    // 模型矩阵还会把整个矩形乘一次 `scale_x`，所以先除回去。
    if stretch > 1. {
        let target = if is_slide { hw as f64 * stretch } else { hw as f64 + NOTE_WIDTH_RATIO_BASE * (stretch - 1.) };
        hw = target as f32 / scale_x.max(1e-4);
    }
    let hh = res.config.judge_range_length * screen_width / 2.;
    let p = [
        Point::new(x - hw, y - hh),
        Point::new(x + hw, y - hh),
        Point::new(x + hw, y + hh),
        Point::new(x - hw, y + hh),
    ];
    let p = p.map(|it| res.world_to_screen(it));
    let c = res.config.judge_range_color;
    let color = Color::new(c[0], c[1], c[2], alpha);
    #[rustfmt::skip]
    let vertices = [
        Vertex::new(p[0].x, p[0].y, 0., 0., 0., color),
        Vertex::new(p[1].x, p[1].y, 0., 1., 0., color),
        Vertex::new(p[2].x, p[2].y, 0., 1., 1., color),
        Vertex::new(p[3].x, p[3].y, 0., 0., 1., color),
    ];
    let tex = WHITE_TEXTURE.raw_miniquad_texture_handle().gl_internal_id();

    // 让位给噪域：噪域那份掩码的 R 通道 = 方块覆盖度（1 = 这里被噪域盖住），材质据此把自己
    // 的 alpha 削到 0（见 core/shaders/judge_range.glsl），也就是「噪域把判定范围的重叠部分
    // 抹去」。`u_view` 是掩码画布在帧缓冲里的矩形，掩码按视口烘、分辨率与帧缓冲不同。
    //
    // 画布是**上一帧**烘出来的（`Chart::render_block_area` 每帧重铺一次），因为判定范围在
    // `Chart::render` 里、噪域管线之前绘制，同帧的覆盖度还拿不到；播放中差一帧（1/60 s）
    // 肉眼看不出来，暂停 / 单帧导出时前后两帧的 placements 完全一样、画布已经收敛，
    // 所以导出结果与「同帧」等价。
    //
    // 拿不到画布时（噪域没开、或管线没建起来）照旧进 NoteBuffer，与音符一起批量绘制。
    // `judge_range_noise_occlusion` 关掉时整个跳过这条通路：判定范围照常叠在噪域之上。
    if res.config.judge_range_noise_occlusion {
        if let (Some(mat), Some(paint)) = (res.judge_range_mat, res.block_area_paint) {
            mat.set_texture("u_paint", paint);
            mat.set_uniform("u_view", crate::core::block_area::judge_paint_view());
            gl_use_material(mat);
            unsafe {
                let gl = get_internal_gl();
                gl.quad_gl.texture(None);
                gl.quad_gl.draw_mode(DrawMode::Triangles);
                gl.quad_gl.geometry(&vertices, &[0u16, 1, 2, 0, 2, 3]);
                get_internal_gl().flush();
            }
            gl_use_default_material();
            return;
        }
    }

    res.note_buffer.borrow_mut().push((-1, tex), vertices);
}

/// 「强制定位」：每个按键周围那个长方形。以音符局部坐标 `(0, y)` 为中心，
/// 半宽 = `block_area_force_width × 屏幕高度 / 10`（基准与判定范围一致，默认 1.9 ⇒ 和默认的
/// 判定范围一样宽），全高 = `block_area_force_height × 屏幕高度`（默认 0.2 ⇒ 20% 屏高）。
///
/// 它有两个作用：
/// - **恒**把四个角点（chart 世界坐标，`world_to_screen` 只过模型栈、和 `draw_judge_range`
///   同一套）推入 `Resource::force_position_quads`，噪域那层据此在掩码里把这块**完全挖掉**
///   （覆盖度 1.0，不像判定范围那样按 alpha 打折）；
/// - 打开「矩形着色」(`block_area_force_show`) 时，再用「判定范围颜色」把矩形本身半透明画
///   出来 —— 噪域压在最高层、矩形画在音符层，所以只有在被挖掉的那个洞里才看得见它，
///   正好用来核对洞的位置与大小。默认关闭 ⇒ 只挖洞、不着色。
///
/// `tint` 再决定这一段要不要着色：判定之后「延后视窗」里的洞是**在音符本身已经不再绘制**
/// 时补出去的（见 `Note::render` 开头那段），那时再着色会凭空多出一个方块，所以传 `false`。
///
/// `noise` 表明这个按键是「纯配置谱面」里被噪域盖住的那一类：矩形的大小改由
/// `pure_config_chart_noise_width` / `_height` 决定 —— 那一层只画在这些按键上，与「强制定位」
/// 满屏铺噪域的场合需要各自独立的大小。
fn draw_force_position_hole(res: &Resource, y: f32, tint: bool, noise: bool) {
    let screen_height = 2. / res.aspect_ratio;
    let (width, height) = if noise {
        (res.config.pure_config_chart_noise_width, res.config.pure_config_chart_noise_height)
    } else {
        (res.config.block_area_force_width, res.config.block_area_force_height)
    };
    let hw = width * screen_height / 10.;
    let hh = height * screen_height * 0.5;
    if hw <= 0. || hh <= 0. {
        return;
    }
    let p = [
        Point::new(-hw, y - hh),
        Point::new(hw, y - hh),
        Point::new(hw, y + hh),
        Point::new(-hw, y + hh),
    ];
    let p = p.map(|it| res.world_to_screen(it));
    res.force_position_quads
        .borrow_mut()
        .push(([[p[0].x, p[0].y], [p[1].x, p[1].y], [p[2].x, p[2].y], [p[3].x, p[3].y]], 1.));
    if !tint || !res.config.block_area_force_show {
        return;
    }
    let c = res.config.judge_range_color;
    let color = Color::new(c[0], c[1], c[2], res.config.judge_range_alpha);
    #[rustfmt::skip]
    let vertices = [
        Vertex::new(p[0].x, p[0].y, 0., 0., 0., color),
        Vertex::new(p[1].x, p[1].y, 0., 1., 0., color),
        Vertex::new(p[2].x, p[2].y, 0., 1., 1., color),
        Vertex::new(p[3].x, p[3].y, 0., 0., 1., color),
    ];
    let tex = WHITE_TEXTURE.raw_miniquad_texture_handle().gl_internal_id();
    res.note_buffer.borrow_mut().push((-1, tex), vertices);
}

impl Note {
    /// 打击特效的颜色：「Rr」演出覆盖优先，其次是统一覆盖的「打击特效染色」，
    /// 再是按键类型各自的颜色，都没有才用资源包里 `colorPerfectFx` / `colorGoodFx` 的颜色。
    pub(crate) fn hit_fx_color(res: &crate::core::resource::Resource, perfect: bool, kind: &NoteKind) -> Color {
        let fallback = if perfect { res.res_pack.info.fx_perfect() } else { res.res_pack.info.fx_good() };
        let mut color = if res.config.rr_sp && !res.config.rr_hit_fx_color.is_empty() {
            Self::hex_to_color(&res.config.rr_hit_fx_color, fallback)
        } else if !res.config.hitcolor.is_empty() {
            Self::hex_to_color(&res.config.hitcolor, fallback)
        } else {
            let kind_hex = match kind {
                NoteKind::Click => &res.config.hit_fx_color_tap,
                NoteKind::Drag => &res.config.hit_fx_color_drag,
                NoteKind::Flick => &res.config.hit_fx_color_flick,
                NoteKind::Hold { .. } => &res.config.hit_fx_color_hold,
            };
            if kind_hex.is_empty() {
                fallback
            } else {
                Self::hex_to_color(kind_hex, fallback)
            }
        };
        // 「各键型打击特效透明度」：只压对应键型的特效颜色，判定与粒子的出现时机不受影响。
        color.a *= match kind {
            NoteKind::Click => res.config.hit_fx_alpha_tap,
            NoteKind::Drag => res.config.hit_fx_alpha_drag,
            NoteKind::Flick => res.config.hit_fx_alpha_flick,
            NoteKind::Hold { .. } => res.config.hit_fx_alpha_hold,
        }
        .clamp(0., 1.);
        color
    }

    fn hex_to_color(hex: &str, fallback: Color) -> Color {
        let hex = hex.strip_prefix('#').unwrap_or(hex);
        if hex.len() != 6 {
            return fallback;
        }
        match u8::from_str_radix(&hex[0..2], 16) {
            Ok(r) => {
                let g = u8::from_str_radix(&hex[2..4], 16).unwrap_or(fallback.g as u8 * 255);
                let b = u8::from_str_radix(&hex[4..6], 16).unwrap_or(fallback.b as u8 * 255);
                Color::new(r as f32 / 255., g as f32 / 255., b as f32 / 255., 1.0)
            }
            Err(_) => fallback,
        }
    }

    pub fn rotation(&self, line: &JudgeLine) -> f32 {
        line.object.rotation.now() + if self.above { 0. } else { 180. }
    }

    /// 判定范围这一帧该用的透明度；返回 None 表示不绘制。
    /// 只在判定前 `judge_range_time`（显现时间，配置项）秒内显示，其余时刻完全不画
    ///（也就是「只有按键判定前若干秒才开始画」）。
    /// 判定前 judge_range_time → judge_range_fade_time 之间做过渡：
    /// dt = judge_range_time 时全透明(alpha 0)，到 dt = judge_range_fade_time 时升到
    /// judge_range_alpha，之后一直保持 judge_range_alpha。
    /// `min_dt` 是允许的最早时间差（相对判定时刻）：普通按键传 0.，判定后就不再画；
    /// Hold 传 f64::NEG_INFINITY，长条在按住期间一直显示，直到 hold 结束。
    fn judge_range_alpha(&self, res: &Resource, min_dt: f64) -> Option<f32> {
        // 总开关：少了这个判断，判定范围会「始终启用」，界面上的开关形同虚设。
        if !res.config.render_judge_range {
            return None;
        }
        let dt = self.time - res.time;
        let show = res.config.judge_range_time;
        let fade = res.config.judge_range_fade_time;
        if dt > show || dt < min_dt {
            return None;
        }
        let base = res.config.judge_range_alpha;
        let alpha = if fade < show && dt > fade {
            let t = ((show - dt) / (show - fade)) as f32;
            base * t
        } else {
            base
        };
        Some(alpha)
    }

    pub fn update(
        &mut self,
        res: &mut Resource,
        parent_rot: f32,
        parent_tr: &Matrix,
        ctrl_obj: &mut CtrlObject,
        line_height: f64,
        bpm_list: &mut BpmList,
        index: usize,
    ) {
        crate::core::water::update(self, res, parent_tr, ctrl_obj, line_height);
        crate::core::lava::update(self, res, parent_tr, ctrl_obj, line_height);
        if self.time < res.config.play_start_time || res.disable_hit_fx {
            return;
        }
        // 颜色顺序：按键自带 → 调试覆盖 → 全局「打击特效染色」→ 资源包里的 AP 色
        self.object.set_time(res.time);
        let color = if let JudgeStatus::Hold(perfect, ref mut at, ..) = self.judge {
            if res.time >= *at {
                //HOLD_PARTICLE_INTERVAL
                *at = res.time
                    + if res.config.render_ui_milthm {
                        // Milthm 的长条粒子按固定间隔放（参考工程 0.01 秒），不跟 BPM 走。
                        res.config.milthm_hold_fx_interval.max(1e-4) as f64
                    } else {
                        let beat = 30. / bpm_list.now_bpm(if bpm_list.per_line_bpm_storage { index as f64 } else { self.time });
                        beat * res.info.hold_particle_interval_ratio as f64 / res.config.speed as f64
                    };
                Some(if let Some(color) = self.hit_fx_color.now_opt() {
                    color
                } else {
                    Self::hit_fx_color(res, perfect && !res.config.all_good && !res.config.all_bad, &self.kind)
                })
            } else {
                None
            }
        } else {
            None
        };

        if let Some(color) = color {
            self.init_ctrl_obj(ctrl_obj, line_height);
            let rotation = if self.above { 0. } else { 180. };
            let mut model = parent_tr * self.now_transform(res, ctrl_obj, 0., 0., false, false);
            // 旋转式谱面：按住期间判定线已经扫过去了，粒子要落在弧上现在的位置
            // （头端贴着判定线），不能一直挂在按键原本的位置上。
            let progress = match self.kind {
                NoteKind::Hold { end_time, .. } => {
                    let span = (end_time.max(self.time) - self.time).max(1e-6);
                    ((res.time - self.time) / span).clamp(0., 1.) as f32
                }
                _ => 0.,
            };
            if let Some(point) = rotary_local_point(self, res, progress) {
                model *= Matrix::new_translation(&Vector::new(point.x, point.y));
            } else if let Some(path) = &self.hold_path {
                // 滑动长条：判定线切在折线的哪一点，持续粒子就跟到哪一点（跟着滑动走）
                if let Some(dx) = slide_local_x(self, ctrl_obj, line_height, path) {
                    model *= Matrix::new_translation(&Vector::new(dx, 0.));
                }
            } else if res.config.sweep_chart {
                // 扫线式谱面：按住期间判定线在动，粒子要落在条身被切到的那一点（跟着线走），
                // 不能一直挂在按键原先的高度上。
                let sweep = crate::core::sweep::Sweep {
                    speed: res.config.sweep_chart_speed,
                    safe: res.config.sweep_chart_safe,
                    window: res.config.sweep_chart_window,
                    fade: res.config.sweep_chart_fade,
                    early_alpha: res.config.sweep_chart_early_alpha,
                };
                let aspect = res.aspect_ratio as f32;
                let dy = (crate::core::sweep::position(aspect, &sweep, res.time)
                    - crate::core::sweep::position(aspect, &sweep, self.time))
                    / res.aspect_ratio as f32;
                model *= Matrix::new_translation(&Vector::new(0., dy));
            }
            // Hold 按住期间每几拍发一颗，整条长条应当保持同一个朝向 ⇒ 这一路的粒子不参与
            // 「打击特效随机反转」（Tap / Drag / Flick 的判定特效才翻）。
            res.with_model(model, |res| {
                res.emit_at_origin_with_flip(parent_rot + rotation, color, false)
            });
        }
    }

    pub fn dead(&self) -> bool {
        let (death, death_total) = self.danger_death();
        if death > 0. {
            // 「屏幕进水」/「谱面进岩浆」：死亡动画播完之前不许消失
            return false;
        }
        if death_total > 0. {
            // 溺水 / 烧死的动画播完就**直接消失** —— 不然会接着走原版「判定后长条
            // 淡化」那条路，在屏幕上继续画一根发白的半透明长条（要去掉长条死亡后的
            // 淡色效果）。`death_total` 只在死亡触发时置好，之后不再清零 ⇒ 它 > 0 且
            // `death == 0` 就表示「动画已播完」。
            return true;
        }
        (!matches!(self.kind, NoteKind::Hold { .. }) || matches!(self.judge, JudgeStatus::Judged)) && self.object.dead()
        // && self.ctrl_obj.dead()
    }

    /// 正在播（或已经播完）的那套「按键死亡」动画：`(剩余时长, 总时长)`。
    ///
    /// 两类死亡（`core::water` 的溺水、`core::lava` 的烧死）共用同一套渲染规则，哪个在播
    /// 就用哪个；都还没死过就是 `(0., 0.)`。同一颗按键一般只会被其中一类弄死，真撞上了
    /// 就取剩余时间更长的那套。
    pub fn danger_death(&self) -> (f32, f32) {
        if self.lava.death > self.water.death {
            (self.lava.death, self.lava.death_total)
        } else if self.water.death > 0. {
            (self.water.death, self.water.death_total)
        } else if self.lava.death_total > 0. {
            (0., self.lava.death_total)
        } else {
            (0., self.water.death_total)
        }
    }

    pub(crate) fn init_ctrl_obj(&self, ctrl_obj: &mut CtrlObject, line_height: f64) {
        // 流速 0 的按键由判定线带着走，纵向位移按流速折算这一步对它没有意义；不挡掉就是除以 0
        // ⇒ 控制对象的伪时间成了 NaN，之后 `speed * ctrl.y` 一乘（流速 0 也救不回来）整个变换都变 NaN。
        let shift = if self.speed == 0. { 0. } else { self.object.translation.1.now() as f64 / self.speed };
        ctrl_obj.set_height((self.height - line_height + shift) * RPE_HEIGHT as f64 / 2.);
    }

    /// 按键本体在模型矩阵里的缩放 `(x, y)`：对象自身的缩放 × 控制物件的大小，再按
    /// `can_scale_*` 与「音符等比缩放」取舍。
    ///
    /// [`Note::now_transform_shifted`] 与 [`Note::stretch_ratio`] 共用这一套：两边算出来的倍率
    /// 必须一致，否则分片的位置与模型栈对不上，端帽会被拉宽或者片与片之间留下缝。
    fn body_scale(&self, res: &Resource, ctrl_obj: &CtrlObject, can_scale_x: bool, can_scale_y: bool) -> Vector {
        let mut scale = self.object.scale.now_with_def(1.0, 1.0);
        if !can_scale_x {
            scale.x = 1.0;
        }
        scale.x *= ctrl_obj.size.now_opt().unwrap_or(1.0);
        if !res.info.note_uniform_scale || !can_scale_y {
            scale.y = 1.0;
        }
        scale.y *= ctrl_obj.size.now_opt().unwrap_or(1.0);
        scale
    }

    /// 「按键分片抗拉伸」的横向拉伸倍率：模型矩阵把按键横向放大得比纵向多多少（1 = 不变形）。
    ///
    /// 开关关着、纵向缩放到 0、或者算出来的值不是有限数时一律返回 1：这些情况下按原样整段
    /// 画，与没有这个功能时完全一致。「长按条宽度」不算在内 —— 它是整条等比加宽，端帽本来
    /// 就跟着一起变宽。
    fn stretch_ratio(&self, res: &Resource, ctrl_obj: &CtrlObject, can_scale_x: bool, can_scale_y: bool) -> f32 {
        if !res.config.note_split_stretch {
            return 1.;
        }
        let scale = self.body_scale(res, ctrl_obj, can_scale_x, can_scale_y);
        if scale.y.abs() <= 1e-6 {
            return 1.;
        }
        let ratio = (scale.x / scale.y).abs();
        if ratio <= 0. || !ratio.is_finite() {
            1.
        } else {
            ratio
        }
    }

    /// 谱面给这颗按键写的**横向拉伸倍率**（1 = 没有拉伸）。
    ///
    /// 只认固定不变的横向缩放：PEC 的 `& <size>` 就是它（解析时只写 `object.scale.0`，见
    /// `parse/pec.rs`）。RPE 的 `size` 同时写 x / y（等比放大），`ctrl_obj.size`（全局按键
    /// 大小）与皮肤贴图都不进 `object.scale`，所以它们不会改变判定宽度。
    pub fn judge_stretch(&self) -> f64 {
        // 带关键帧 / 后续段的横向缩放是做动画用的，不当作「拉伸参数」
        if self.object.scale.0.keyframes.len() > 1 || self.object.scale.0.next.is_some() {
            return 1.;
        }
        let x = self.object.scale.0.now_opt().unwrap_or(1.) as f64;
        let y = self.object.scale.1.now_opt().unwrap_or(1.) as f64;
        // 变窄（`& 0.5`）与等比放大都不放大判定：只取「x 比 1 大、且比 y 大」的那部分
        if x > 1. && x > y {
            x
        } else {
            1.
        }
    }

    /// 长条条身与判定线的交点相对按键头的**谱面横坐标偏移**（普通长条恒为 0）。
    ///
    /// 弧线长条沿圆周扫、折线长条沿折线滑，按住期间条身会离开按键头；判定点要跟着条身走，
    /// 否则跟着条身移动的手指会被误判断连。公式与渲染时贴持续粒子同源
    /// （`rotary_local_point` / `slide_local_x`），判定点与粒子落在同一处。
    pub fn judge_body_offset(&self, res: &Resource, ctrl_obj: &CtrlObject, line_height: f64) -> f32 {
        let NoteKind::Hold { end_time, .. } = self.kind else {
            return 0.;
        };
        if self.rotary_arc.is_some() {
            // 判定线扫过的比例就是按住时长的比例（与绘制时同一个进度）
            let span = (end_time.max(self.time) - self.time).max(1e-6);
            let progress = ((res.time - self.time) / span).clamp(0., 1.) as f32;
            return rotary_local_point(self, res, progress).map_or(0., |it| it.x);
        }
        if let Some(path) = &self.hold_path {
            // `slide_local_x` 已经把偏移按 `ctrl_obj.size` 折成了局部值，乘回去才是谱面横坐标
            if let Some(dx) = slide_local_x(self, ctrl_obj, line_height, path) {
                return dx * ctrl_obj.size.now_opt().unwrap_or(1.0);
            }
        }
        0.
    }

    pub fn now_transform(&self, res: &Resource, ctrl_obj: &CtrlObject, base: f32, incline_sin: f32, can_scale_x: bool, can_scale_y: bool) -> Matrix {
        self.now_transform_shifted(res, ctrl_obj, base, 0., incline_sin, can_scale_x, can_scale_y)
    }

    /// 同上，但纵向平移上再多加一个 `bounce`（「正弦轨迹」的视觉偏移）。
    ///
    /// 只有按键**本体**的绘制走带偏移的那条路（见 [`Note::now_transform_bounce`]）：判定范围、
    /// 强制定位挖洞、BPM 文本这些辅助图形一律用 `now_transform`（`bounce = 0`），
    /// 于是它们待在原地，屏上看到的是按键自己在抖。
    fn now_transform_shifted(&self, res: &Resource, ctrl_obj: &CtrlObject, base: f32, bounce: f32, incline_sin: f32, can_scale_x: bool, can_scale_y: bool) -> Matrix {
        let incline_val = 1. - incline_sin * (base * res.aspect_ratio + self.object.translation.1.now()) * RPE_HEIGHT / 2. / 360.;
        let mut tr = self.object.now_translation(res);
        tr.x *= incline_val * ctrl_obj.pos.now_opt().unwrap_or(1.);
        tr.y += base + bounce;
        let scale = self.body_scale(res, ctrl_obj, can_scale_x, can_scale_y);
        let mut rot = self.object.now_rotation();
        let (death, death_total) = self.danger_death();
        if death > 0. {
            // 「屏幕进水」/「谱面进岩浆」死亡：随进度倾斜
            let total = death_total.max(1e-3);
            let progress = 1. - (death / total).clamp(0., 1.);
            let tilt = if self.lava.death > 0. {
                crate::core::lava::LAVA_DEATH_TILT
            } else {
                crate::core::water::WATER_DEATH_TILT
            };
            rot = rot * Matrix::new_rotation(tilt * progress);
        }
        let mut mat = rot.append_nonuniform_scaling(&scale);
        // rpe-next 的斜切：角度 = 音符的 RPE x 坐标 × `skewControl` 的值，Hold 不切。
        // 剪切作用在音符自身的局部坐标上（宽高同单位），所以插在缩放之后、平移之前。
        if !matches!(self.kind, NoteKind::Hold { .. }) {
            let rpe_x = self.object.translation.0.now() * (RPE_WIDTH / 2.);
            let deg = rpe_x * ctrl_obj.skew.now_opt().unwrap_or(0.);
            if deg.abs() > 1e-4 {
                let slope = deg.to_radians().tan();
                // nalgebra 按行构造：x' = x + slope * y，y' = y。
                mat = mat * Matrix::new(1., slope, 0., 0., 1., 0., 0., 0., 1.);
            }
        }
        mat.append_translation(&tr)
    }

    /// 「正弦轨迹」：把 [`Note::bounce_offset`] 叠进纵向平移的 `now_transform`（按键本体专用）。
    fn now_transform_bounce(&self, res: &Resource, ctrl_obj: &CtrlObject, base: f32, incline_sin: f32, can_scale_x: bool, can_scale_y: bool) -> Matrix {
        self.now_transform_shifted(res, ctrl_obj, base, self.bounce_offset(res), incline_sin, can_scale_x, can_scale_y)
    }

    /// 「正弦轨迹」在**这一帧**的纵向视觉偏移（正数朝谱面上方）。
    ///
    /// 轨迹就是 `y = A · sin(ω t + φ)`，t 取谱面时间（秒）；勾了「整体绝对值」则取 `A · |sin(ω t + φ)|`，
    /// 只朝一个方向跳（像球落地反弹）。A / ω / φ 都在齿轮里配，所有按键共用同一个相位。
    ///
    /// 幅度是「世界单位」（1.0 = 屏幕半高），而模型矩阵里纵向平移的 1.0 不是半屏：
    /// 世界坐标里屏幕宽度恒为 2.0（见 `draw_judge_range` 的注释），屏幕半高于是 `1 / aspect_ratio`，
    /// 所以按 `aspect_ratio` 把幅度折成本地单位。
    fn bounce_offset(&self, res: &Resource) -> f32 {
        let config = &res.config;
        if !config.note_bounce || config.note_bounce_amplitude == 0. || config.note_bounce_omega == 0. {
            return 0.;
        }
        // 判定时刻（`self.time`）起偏移**严格为 0**：判定用的是判定线与判定范围框那套固定坐标，
        // 画出来的按键在「打中的那一刻」必须落在同一个位置，否则按键与判定范围 / 打击特效对不上。
        // 最后 `BOUNCE_SETTLE` 秒内用 smoothstep 收回去，免得临门一脚硬切一下。
        // Hold 的判定时刻取头部：按住期间整条也就跟着不再上下动。
        const BOUNCE_SETTLE: f64 = 0.12;
        let weight = ((self.time - res.time) / BOUNCE_SETTLE).clamp(0., 1.) as f32;
        if weight <= 0. {
            return 0.;
        }
        let weight = weight * weight * (3. - 2. * weight);
        let mut sin = (config.note_bounce_omega * res.time as f32 + config.note_bounce_phase).sin();
        if config.note_bounce_absolute {
            sin = sin.abs();
        }
        sin * (config.note_bounce_amplitude / res.aspect_ratio) * weight
    }

    /// 「强制定位」的**延后视窗**（`block_area_force_delay`，默认 0.3 秒）：判定完的按键周围
    /// 那个洞还要再留一段时间才被噪域重新盖住。
    ///
    /// 为什么单独开一个方法：判定掉的按键（非 Hold）在 `Line::render` 的循环里会被
    /// `continue` 跳过 —— `Note::render` 根本不会被调用，写在里面的推洞逻辑自然也不会跑，
    /// 洞会跟着音符一起立刻消失（实测过：延后视窗完全无效）。所以那个循环在 `continue`
    /// 之前显式调用本方法，只把洞推出去、**不着色**（音符本身已经没了，着色会凭空多出一个
    /// 方块）；洞的几何与 `render` 里那段完全一致。
    ///
    /// Hold 的判定到长条尾端才结束：按住期间 `end_time > res.time`、差值为负 ⇒ 这里不触发，
    /// 正被按住的 Hold 由 `render` 里那段负责（Hold 不会被那个 `continue` 跳过）。
    /// 这一帧要不要围绕这个按键推出「强制定位」的四边形。
    ///
    /// 「纯配置谱面」下同一个四边形换了个用途：它是按键噪域的几何，只有被 [`Note::pure_config_noise`]
    /// 标中的按键才推，此时**不看** `block_area_force_position`。强制定位要铺一整层全屏噪域再由按键挖洞，
    /// 而纯配置模式把那一层关掉了、只把四边形本身当噪域画（见 `Chart::render_block_area`），两个开关叠在
    /// 一起就会让每个按键周围都糊上一块噪域。
    pub(crate) fn force_position_drawn(&self, res: &Resource) -> bool {
        // 「定轨谱面」「旋转式谱面」「扫线式谱面」不画噪域，四边形也跟着不推
        //（`Chart::render_block_area` 会把已经攒下的清掉）。
        if res.config.fixed_lane_chart || res.config.rotary_chart || res.config.sweep_chart {
            return false;
        }
        if res.config.pure_config_chart {
            self.pure_config_noise
        } else {
            res.config.block_area_force_position
        }
    }

    pub fn render_force_linger(&self, res: &mut Resource, config: &mut RenderConfig) {
        // 「纯配置谱面」里被标了噪域的按键也走这条通路 —— 那些按键周围要单独长出噪域矩形，而全屏噪域
        // 那一层是关着的（见 `Chart::render_block_area`）。隐藏按键不画任何东西，连这个洞也不挖。
        if !self.force_position_drawn(res) || self.fake || self.hidden {
            return;
        }
        let delay = if self.pure_config_noise {
            res.config.pure_config_chart_noise_delay
        } else {
            res.config.block_area_force_delay
        } as f64;
        if delay <= 0. {
            return;
        }
        let force_end = match self.kind {
            NoteKind::Hold { end_time, .. } => end_time,
            _ => self.time,
        };
        let after = res.time - force_end;
        if !(after > 0. && after <= delay) {
            return;
        }
        let aspect_ratio = res.aspect_ratio as f64;
        let ctrl_obj = &mut config.ctrl_obj;
        self.init_ctrl_obj(ctrl_obj, config.line_height);
        let spd = self.speed * ctrl_obj.y.now_opt().unwrap_or(1.) as f64;
        let line_height = config.line_height / aspect_ratio * spd;
        let height = self.height / aspect_ratio * spd;
        let base = height - line_height;
        match self.kind {
            NoteKind::Hold { .. } => {
                let h = if self.time <= res.time { line_height } else { height };
                let bottom = (h - line_height) as f32;
                res.with_model(self.now_transform(res, ctrl_obj, 0., 0., true, false), |res| {
                    draw_force_position_hole(res, bottom, false, self.pure_config_noise)
                });
            }
            _ => {
                res.with_model(self.now_transform(res, ctrl_obj, base as f32, config.incline_sin, true, true), |res| {
                    draw_force_position_hole(res, 0., false, self.pure_config_noise)
                });
            }
        }
    }

    /// 这颗按键该用「多押版」皮肤吗。
    ///
    /// 平时只看 `multiple_hint`（并且要开着「多押提示」）；「扫线式谱面」里可以改成按扫向提示
    /// （`sweep_chart_hint_direction`，默认开启）：判定线扫到它时从下往上扫的那一趟用单押版，
    /// 掉头往下扫的那一趟用多押版。关掉那个开关就退回普通谱面的判据。
    fn use_multi_style(&self, res: &Resource) -> bool {
        if res.config.sweep_chart && res.config.sweep_chart_hint_direction {
            let sweep = crate::core::sweep::Sweep {
                speed: res.config.sweep_chart_speed,
                safe: res.config.sweep_chart_safe,
                window: res.config.sweep_chart_window,
                fade: res.config.sweep_chart_fade,
                early_alpha: res.config.sweep_chart_early_alpha,
            };
            return !crate::core::sweep::is_upward(res.aspect_ratio as f32, &sweep, self.time);
        }
        res.config.render_double_hint && self.multiple_hint
    }

    pub fn render(
        &self,
        ui: &mut Ui,
        res: &mut Resource,
        config: &mut RenderConfig,
        bpm_list: &mut BpmList,
        line_set_debug_alpha: bool,
        line_id: usize,
        height_above: f64,
        height_below: f64,
    ) {
        let ctrl_obj = &mut config.ctrl_obj;

        // 「隐藏按键」：整颗按键不画 —— 连判定范围、待判染色、强制定位挖洞一起跳过，判定照常
        // （判定只看判定时刻与判定线，不看这颗按键画没画）。
        if self.hidden {
            return;
        }

        self.init_ctrl_obj(ctrl_obj, config.line_height);

        // 「待判按键」染色那一趟（`Chart::render_pending_tint`）：整趟只画判定时刻最靠前的
        // 那个按键，别的一个都不画；而且会把判定范围 / 强制定位挖洞这些**副作用**全部跳过
        //（本体那一趟已经做过一遍了，再做一遍就会重复）。
        let tint = res.pending_tint.get();
        if tint && (self.fake || self.time != res.pending_note_time.get()) {
            return;
        }

        // 「待判按键」：记下**判定时刻最靠前**的那个还没判定的按键（每个按键顺手收敛一次最小值，
        // 比在 `Chart` 里再遍历一遍全谱便宜，也早于本函数所有提前返回，不会漏掉最近的那个）。
        // 真正染色的是 `Game::render` 里噪域之后那一趟 —— 于是染色压在噪域之上；
        // 而且那一趟是让按键用**自己的**绘制代码再画一遍，
        // 旋转 / 移动时间 / 长条头尾 / 双押贴图全都天然一致。
        if !tint && res.config.render_pending_note && !self.fake && self.time >= res.time && self.time < res.pending_note_time.get() {
            res.pending_note_time.set(self.time);
        }

        let aspect_ratio = res.aspect_ratio as f64;
        let spd = self.speed * ctrl_obj.y.now_opt().unwrap_or(1.) as f64;
        let line_height = config.line_height / aspect_ratio * spd;
        let height = self.height / aspect_ratio * spd;
        let base = height - line_height;

        // 判定范围只看判定时刻，不吃音符自身的出现 / 淡出规则：appear_before 往往不到 1 秒，
        // 跟着音符一起画的话 judgeRangeTime → judgeRangeFadeTime 的淡入根本看不到。
        // 所以这里画在下面所有提前返回之前（fake 音符本来就不判定，不给它画）。
        if !self.fake && !tint {
            let stretch = self.judge_stretch();
            let scale_x = self.body_scale(res, ctrl_obj, true, false).x;
            match self.kind {
                NoteKind::Hold { .. } => {
                    if let Some(alpha) = self.judge_range_alpha(res, f64::NEG_INFINITY) {
                        let h = if self.time <= res.time { line_height } else { height };
                        let bottom = (h - line_height) as f32; //StartY
                        // 弧线 / 折线长条的判定区跟着条身与判定线的交点走。折线条身在局部坐标里
                        // 已经按「按键宽度」折回去过（`draw_slide_hold` 的 `sx`），弧线没有 ⇒
                        // 只有折线这一支要再除一次模型 x 缩放。
                        let offset = self.judge_body_offset(res, ctrl_obj, line_height);
                        let x = if self.hold_path.is_some() { offset / scale_x.max(1e-4) } else { offset };
                        res.with_model(self.now_transform(res, ctrl_obj, 0., 0., true, false), |res| {
                            draw_judge_range(res, &self.kind, x, bottom, alpha, stretch, scale_x)
                        });
                    }
                }
                _ => {
                    if let Some(alpha) = self.judge_range_alpha(res, 0.) {
                        res.with_model(self.now_transform(res, ctrl_obj, base as f32, config.incline_sin, true, true), |res| {
                            draw_judge_range(res, &self.kind, 0., 0., alpha, stretch, scale_x)
                        });
                    }
                }
            }
        }

        if config.appear_before.is_finite() && self.danger_death().0 <= 0. {
            //if config.appear_before.is_finite() && !matches!(self.kind, NoteKind::Hold { .. }) {
            let beat = bpm_list.beat(self.time);
            let time = bpm_list.time_beats(beat - config.appear_before);
            if time > res.time {
                return;
            }
        }

        let hex_str = &res.config.notecolor;
        let global_default_color = Self::hex_to_color(hex_str, WHITE);
        let mut color = self.color.now_opt().unwrap_or(global_default_color);

        let alpha = self.object.now_alpha().max(0.);
        color.a = parse_alpha(color.a * alpha, 1.0, 0.2, res.config.chart_debug_note > 0.);

        // 「按键透明度」：乘在淡入淡出之后的 alpha 上，所以 0 = 整颗按键（含长按条、贴图、文字）
        // 都看不见，1 = 原样；扫线提前显现、不可见时间那些再往下继续乘。
        color.a *= res.config.note_alpha.clamp(0., 1.);

        // 「各键型透明度」：只压按键自己的贴图，判定范围、特效与其他键型都按各自的不透明度画。
        color.a *= match self.kind {
            NoteKind::Click => res.config.tap_alpha,
            NoteKind::Hold { .. } => res.config.hold_alpha,
            NoteKind::Flick => res.config.flick_alpha,
            NoteKind::Drag => res.config.drag_alpha,
        }
        .clamp(0., 1.);

        // 「扫线式谱面」：可见范围里提前露出来的、属于**另一趟**（另一个扫向）的按键先按配置的不透明度
        // 变淡 —— 它们是下一趟才轮到判定的，判定线掉头扫回来之后才恢复正常。同一趟的按键不受影响。
        if res.config.sweep_chart {
            let sweep = crate::core::sweep::Sweep {
                speed: res.config.sweep_chart_speed,
                safe: res.config.sweep_chart_safe,
                window: res.config.sweep_chart_window,
                fade: res.config.sweep_chart_fade,
                early_alpha: res.config.sweep_chart_early_alpha,
            };
            let aspect = res.aspect_ratio as f32;
            if crate::core::sweep::is_upward(aspect, &sweep, res.time)
                != crate::core::sweep::is_upward(aspect, &sweep, self.time)
            {
                color.a *= sweep.early_alpha.clamp(0., 1.);
            }
        }

        // 「实时 BPM 染色」：BPM 与全谱主流 BPM（拥有按键最多的那个）不同的按键，换成按 BPM
        // 区分的浅色；alpha 照旧走下面的淡入淡出，与普通按键完全一致。
        let bpm_debug = if tint {
            None
        } else {
            self.bpm_debug_tint(res, bpm_list, line_id)
        };
        if let Some((_, rgb)) = bpm_debug {
            color.r = rgb[0];
            color.g = rgb[1];
            color.b = rgb[2];
        }

        if config.invisible_time.is_finite() && self.time - config.invisible_time < res.time && self.danger_death().0 <= 0. {
            if res.config.chart_debug_note > 0. {
                color.a *= 0.2;
            } else {
                return;
            }
        }

        // 「待判按键」染色那一趟：只把颜色换成配置里的染色颜色，alpha 照旧走上面的淡入淡出，
        // 于是「淡出 / 溺水 / fade」这些规则和本体完全一致，旋转和移动时间也一模一样。
        if tint {
            let c = res.config.pending_note_color;
            color.r = c[0];
            color.g = c[1];
            color.b = c[2];
        }

        let cover_base = if !res.info.hold_partial_cover {
            height + self.object.translation.1.now() as f64 / aspect_ratio - line_height
        } else {
            match self.kind {
                NoteKind::Hold {
                    end_time: _,
                    end_height,
                    end_speed: _,
                } => {
                    let end_height = end_height / aspect_ratio;
                    end_height + self.object.translation.1.now() as f64 / aspect_ratio - line_height
                }
                _ => height + self.object.translation.1.now() as f64 / aspect_ratio - line_height,
            }
        };

        if res.config.alpha_tint {
            if color.a <= 0.5 {
                color.r *= 0.6;
                color.g *= 0.8;
                color.b *= 1.0;
            } else if color.a < 1.0 {
                color.r *= 1.0;
                color.g *= 0.7;
                color.b *= 0.9;
            }
            color.a = res.alpha;
        } else {
            color.a *= parse_alpha(ctrl_obj.alpha.now_opt().unwrap_or(1.), res.alpha, 0.2, res.config.chart_debug_note > 0.);
        }

        // 「屏幕进水」/「谱面进岩浆」：受伤闪红 / 死亡常红 + 淡出。**必须放在最后**：上面那些
        // 透明度（`object.now_alpha`、`res.alpha`、`ctrl_obj.alpha`）在判定之后会被算成 0，
        // 先染色再被乘掉的话，长条死亡就只剩一团看不见的东西。
        let (death, death_total) = self.danger_death();
        if death > 0. {
            let total = death_total.max(1e-3);
            color.r = color.r * 0.15 + 1. * 0.85;
            color.g *= 0.15;
            color.b *= 0.15;
            color.a = (death / total).clamp(0., 1.);
        } else if res.config.lava_fall && self.lava.flash > 0. {
            // 灼烧闪红：往橙红里推（水是往白里推）
            let k = (self.lava.flash / crate::core::lava::LAVA_FLASH_TIME).clamp(0., 1.) * 0.8;
            color.r = color.r * (1. - k) + 1. * k;
            color.g = color.g * (1. - k) + 0.45 * k;
            color.b *= 1. - k;
            color.a = color.a.max(0.75);
        } else if res.config.water_screen && self.water.flash > 0. {
            let k = (self.water.flash / crate::core::water::WATER_FLASH_TIME).clamp(0., 1.) * 0.8;
            color.r = color.r * (1. - k) + 1. * k;
            color.g *= 1. - k;
            color.b *= 1. - k;
            color.a = color.a.max(0.75);
        }

        let is_covered = cover_base <= -0.001;
        // && ((res.time - FADEOUT_TIME >= self.time) || (self.fake && res.time >= self.time) || (self.time > res.time && base <= -1e-5))
        if !config.draw_below && self.danger_death().0 <= 0.
            && ((res.time - FADEOUT_TIME >= self.time && !matches!(self.kind, NoteKind::Hold { .. })) || (self.time > res.time && is_covered))
        // && self.speed != 0.
        {
            if res.config.chart_debug_note > 0. {
                color.a *= 0.2;
            } else {
                return;
            }
        }
        if line_set_debug_alpha {
            color.a *= 0.4;
        }
        // 上隐 / 下隐窗口：按键只在 `[fade_below, fade_above]` 这段时间里可见，淡入淡出只看
        // `dt = 判定时刻 - 当前时刻`，与它离判定线多远无关（见 `FadeWindow`）。
        //
        // 普通长按的条身是一根竖直的矩形，它跨过边界时只该截断（见下面 `draw_tex_window` 那几处），
        // 所以不在这里整根隐掉；扫线式 / 旋转式 / 曲线长条（`hold_path`）的条身不是一根矩形，
        // 截断无从下手，它们仍然按单颗按键处理 —— 整个条身越界就不画。
        //
        // `rate` 是这颗按键的瞬时流速（半屏/秒），只给长按条身的几何截断用：把两个时间边界
        // 换成局部纵坐标。流速为 0 时 `bounds` 不裁几何，整根是否可见交给 `alpha`。
        let dt = self.time - res.time;
        // 判定那一刻 `base` 与 `dt` 一起趋近 0：`base / dt` 会退化成 0，而 0 会让
        // `bounds` 返回 `±∞`（不裁几何），整根长条在那一帧按全长画出来、下一帧又恢复 ——
        // 成片里每个长条判定时闪一下就是这个。长条的流速不必经过这个比值：条身长度除以
        // 时长就是它自己的纵向速度，判定时刻也稳定。
        let rate = if dt.abs() > 1e-6 {
            base / dt
        } else if let NoteKind::Hold { end_time, end_height, .. } = self.kind {
            let span = end_time.max(self.time) - self.time;
            let body = (end_height - self.height) * spd / aspect_ratio;
            if span.abs() > 1e-6 { body / span } else { 0. }
        } else {
            0.
        };
        let window = FadeWindow::from_bounds(config.fade_above, config.fade_below);
        let (lo, hi) = window.bounds(rate);
        let plain_hold = matches!(self.kind, NoteKind::Hold { .. })
            && !res.config.sweep_chart
            && self.rotary_arc.is_none()
            && self.hold_path.is_none();
        // 按住期间（头已判定、尾还没到）不拿头部的 `dt` 去做整根淡出：那会把正在按的长条
        // 整条变透明。这一段是否可见由条身的几何截断决定，尾部到点后照常淡出。
        let holding = match self.kind {
            NoteKind::Hold { end_time, .. } => plain_hold && res.time >= self.time && res.time <= end_time,
            _ => false,
        };
        if !window.is_off() && self.danger_death().0 <= 0. && !holding {
            // 普通长按只做上隐那一侧的淡入；下隐那一侧交给条身的几何截断。
            let alpha = if plain_hold { window.alpha_above(dt) } else { window.alpha(dt) };
            match alpha {
                Some(alpha) => color.a *= alpha,
                None => return,
            }
        }
        // 普通长按整条都在窗口外时也提前返回：条身虽然按窗口截断着画，但一根都没画出来就不该
        // 继续往下走 —— 否则「强制定位」会在没有按键的地方空出一个洞。用头部与尾部的静态端点比：
        // 有 `end_speed` 时画出来的条身只会比这更短，不会漏判。
        if !window.is_off() && plain_hold {
            if let NoteKind::Hold { end_height, .. } = self.kind {
                let end = end_height / aspect_ratio * spd - line_height;
                let (low, high) = (base.min(end), base.max(end));
                if high < lo as f64 || low > hi as f64 {
                    return;
                }
            }
        }

        // 「强制定位」：这个按键周围的长方形（挖洞 + 可选着色）。
        //
        // 位置选在「淡出 / 遮挡」这些提前返回**之后**：只有真的会画出来的按键才配一个洞，
        // 否则噪域里会在没有按键的地方空出一块背景，与「除了按键，哪里都是噪域」不符。
        // fake 音符不是按键（和判定范围一样不给它挖洞）。几何与判定范围完全同一套：
        // 局部 `(0, y)`、同一个模型栈、同样的屏幕尺寸基准；取点也照抄判定范围
        //（长条取头部那一端，普通按键取音符中心）。
        //
        // 必须写在下面 `&res.res_pack...`（`style`）之前：`with_model` 要 `&mut res`，
        // 而 `style` 借的是 `res`。
        //
        // 时间窗（`block_area_force_time`）：只有「判定时刻已经进入本值以内」的按键才挖洞
        //（`dt = self.time - res.time <= 本值`）。判定还早得很的按键不再挖洞，远端于是被
        // 噪域盖住。
        //
        // 延后视窗（`block_area_force_delay`，默认 0.3 秒）：判定**完成之后**洞还会再停留
        // 本值这么长时间，然后被噪域重新盖住（`res.time - 判定时刻 <= 本值`）。Hold 的判定
        // 到长条尾端才结束，所以那里取 `end_time` —— 整条按住期间差值恒为负，洞一直在；
        // 松手（尾端过去）之后再留 `block_area_force_delay` 秒。
        //
        // 「纯配置谱面」下同一个矩形换了个用途：被 `Note::pure_config_noise` 标中的按键，这里推出去的
        // 四边形会被 `block_area::native` 当成**噪域本体**（上游传空方块列表），于是按键周围自己长出一块
        // 噪域，而屏幕上别处没有 —— 时间窗与延后视窗改由这一层自己的
        // `pure_config_chart_noise_time` / `_delay` 决定，与「强制定位」那两项互不影响。
        let (force_time, force_delay) = if self.pure_config_noise {
            (res.config.pure_config_chart_noise_time, res.config.pure_config_chart_noise_delay)
        } else {
            (res.config.block_area_force_time, res.config.block_area_force_delay)
        };
        let force_dt = self.time - res.time;
        let force_end = match self.kind {
            NoteKind::Hold { end_time, .. } => end_time,
            _ => self.time,
        };
        let force_after = res.time - force_end;
        if !tint
            && self.force_position_drawn(res)
            && !self.fake
            && force_dt <= force_time as f64
            && force_after <= force_delay as f64
        {
            match self.kind {
                NoteKind::Hold { .. } => {
                    let h = if self.time <= res.time { line_height } else { height };
                    let bottom = (h - line_height) as f32;
                    res.with_model(self.now_transform(res, ctrl_obj, 0., 0., true, false), |res| {
                        draw_force_position_hole(res, bottom, true, self.pure_config_noise)
                    });
                }
                _ => {
                    res.with_model(self.now_transform(res, ctrl_obj, base as f32, config.incline_sin, true, true), |res| {
                        draw_force_position_hole(res, 0., true, self.pure_config_noise)
                    });
                }
            }
        }
        // 「Milthm UI」：贴图与宽度换成 Milthm 那套（圆 / 水滴）。多押提示照旧生效，
        // 只是换成包里那套 `*_mh.png`（更小的环 + 一圈辉光）；整组贴图缺失时 `milthm_draw`
        // 为假，照旧画皮肤。
        let milthm_draw = res.config.render_ui_milthm && res.milthm_note_style.is_some();
        let multi_style = self.use_multi_style(res);
        let milthm_multi = milthm_draw && multi_style && res.milthm_note_style_mh.is_some();
        let scale = if milthm_draw {
            if milthm_multi {
                res.milthm_note_width * res.milthm_note_style_mh.as_ref().unwrap().click.width()
                    / res.milthm_note_style.as_ref().unwrap().click.width()
            } else {
                res.milthm_note_width
            }
        } else {
            (if multi_style {
                res.res_pack.note_style_mh.click.width() / res.res_pack.note_style.click.width()
            } else {
                1.0
            }) * res.note_width
        };
        let order = self.kind.order();
        let style = if milthm_draw {
            if milthm_multi {
                res.milthm_note_style_mh.as_ref().unwrap()
            } else {
                res.milthm_note_style.as_ref().unwrap()
            }
        } else if multi_style {
            &res.res_pack.note_style_mh
        } else {
            &res.res_pack.note_style
        };
        let draw = |res: &mut Resource, tex: Texture2D, fractions: &[f32]| {
            let mut color = color;
            if !config.draw_below && self.danger_death().0 <= 0. {
                color.a *= ((self.time - res.time).min(0.) / FADEOUT_TIME + 1.) as f32;
            }
            // 「屏幕进水」/「谱面进岩浆」：死亡的按键不看自身的透明度（判定过的按键早就透明了、
            // 对象动画也可能把 alpha 收到 0），一律按死亡进度淡出，否则普通按键的死亡动画根本
            // 看不见。
            let (death, death_total) = self.danger_death();
            if death > 0. {
                color.a = (death / death_total.max(1e-3)).clamp(0., 1.);
            }
            // 「按键分片抗拉伸」：本体在模型栈里的横向拉伸倍率，1 = 不变形（整段原样画）。
            // 「Milthm UI」的按键整段拉伸铺满，不分片 —— 它的贴图是圆环 / 水滴，分片看不出好处。
            let stretch = if res.config.render_ui_milthm {
                1.
            } else {
                self.stretch_ratio(res, ctrl_obj, true, true)
            };
            res.with_model(self.now_transform_bounce(res, ctrl_obj, base as f32, config.incline_sin, true, true), |res| {
                // 「激进谱面」去重只在普通那一趟生效：染色那一趟再数一次的话，待判按键那个位置的
                // 计数会被多算一份，附近的按键会被提前剔掉。
                if res.config.aggressive_note && !tint {
                    let pt = res.world_to_screen(Point::default());
                    if pt.x.abs() > 1.15 * res.config.chart_ratio || pt.y.abs() * res.config.chart_ratio * res.aspect_ratio > 1.01 {
                        return;
                    }
                    let roughly_pos = ((pt.x * 200.0).round() as i32, (pt.y * 200.0).round() as i32);
                    let count = res.note_pos_map.entry(roughly_pos).or_insert(0);
                    if *count < 2 {
                        *count += 1;
                    } else {
                        return;
                    }
                }
                // 「噪域按键」：本体改由噪域那一趟画，这里不再画贴图。染色那一趟（`tint`）
                // 只是同一个按键换个颜色再画一遍，推两次会让同一块叠成两层，所以跳过。
                // 「Milthm UI」下这个开关在 `Resource::new` 入口就被压掉了，走不到这里。
                if res.config.noise_note && !tint {
                    let hf = tex.height() * scale / tex.width();
                    push_note_noise_quad(res, scale, -hf, hf, color, &self.kind);
                    return;
                }
                draw_center_split(res, tex, order, scale, color, stretch, fractions);
            });
        };
        match self.kind {
            NoteKind::Click => {
                if self.fake && res.time >= self.time {
                    return;
                };
                draw(res, *style.click, &NOTE_SPLIT_3);
            }
            NoteKind::Hold {
                end_time,
                end_height,
                end_speed,
            } => {
                if self.fake && res.time >= end_time {
                    return;
                };
                // 「长按条宽度」：整条（条身、头尾与噪域方块）一起加宽。
                let scale = scale * res.config.hold_width_scale.max(0.);
                // 「按键分片抗拉伸」：长按不纵向缩放（`can_scale_y = false`），拉伸倍率只看
                // 对象自身的横向缩放；「长按条宽度」不算拉伸（见 `Note::stretch_ratio`）。
                // 「Milthm UI」的按键整段拉伸铺满，不分片。
                let stretch = if res.config.render_ui_milthm {
                    1.
                } else {
                    self.stretch_ratio(res, ctrl_obj, true, false)
                };
                // 「屏幕进水」：溺水死亡的长条仍然画长条本体的红色死亡动画（整条变红 + 倾斜 +
                // 淡出），只是不再被判定后的 0.5 倍透明度压暗（见下面 `Judged` 的守卫）。
                res.with_model(self.now_transform_bounce(res, ctrl_obj, 0., 0., true, false), |res| {
                    if matches!(self.judge, JudgeStatus::Judged) && self.danger_death().0 <= 0. {
                        // miss
                        color.a *= 0.5;
                    }
                    if res.time >= end_time {
                        return;
                    }

                    let end_height = end_height / aspect_ratio * spd;
                    let time = if res.time >= self.time { res.time } else { self.time };

                    let h = if self.time <= res.time { line_height } else { height };
                    let bottom = h - line_height; //StartY
                    let top = if let Some(end_spd) = end_speed {
                        let end_spd = end_spd * ctrl_obj.y.now_opt().unwrap_or(1.) as f64;
                        if end_spd == 0. {
                            if res.config.chart_debug_note > 0. {
                                color.a *= 0.2;
                            } else {
                                return;
                            }
                        }

                        let hold_height = end_height - height;
                        let hold_line_height = (time - self.time) * end_spd / aspect_ratio / HEIGHT_RATIO;
                        bottom + hold_height - hold_line_height
                    } else {
                        end_height - line_height
                    };

                    let style = if milthm_draw {
                        if milthm_multi {
                            res.milthm_note_style_mh.as_ref().unwrap()
                        } else {
                            res.milthm_note_style.as_ref().unwrap()
                        }
                    } else if multi_style {
                        &res.res_pack.note_style_mh
                    } else {
                        &res.res_pack.note_style
                    };

                    // 「扫线式谱面」：条身沿判定线在按住期间走过的竖直折线铺开（折返处是折点），判定线
                    // 扫过去的那一截按**时间**切掉 —— 条身只往尾端缩，端帽跟着方向转（见 `draw_sweep_hold`）。
                    if res.config.sweep_chart {
                        let sweep = crate::core::sweep::Sweep {
                            speed: res.config.sweep_chart_speed,
                            safe: res.config.sweep_chart_safe,
                            window: res.config.sweep_chart_window,
                            fade: res.config.sweep_chart_fade,
                            early_alpha: res.config.sweep_chart_early_alpha,
                        };
                        let aspect = res.aspect_ratio as f32;
                        let head = crate::core::sweep::position(aspect, &sweep, self.time);
                        // 谱面坐标 → 局部坐标：局部空间里纵向已是「谱面 y / aspect」，横向不动。
                        let to_local = |y: f32| (y - head) / aspect_ratio as f32;
                        let show_head =
                            (res.time < self.time || res.res_pack.info.hold_keep_head) && !res.info.berry_hold;
                        let path = crate::core::sweep::hold_path(aspect, &sweep, self.time, end_time);
                        if path.len() >= 2 {
                            let points: Vec<Vec2> = path.iter().map(|(_, y)| vec2(0., to_local(*y))).collect();
                            let times: Vec<f64> = path.iter().map(|(t, _)| *t).collect();
                            // 判定线走到哪了：按时间算「已扫过」的路径长度。
                            let start = if res.time <= times[0] {
                                0.
                            } else {
                                consumed_len(&points, &times, res.time)
                            };
                            draw_sweep_hold(
                                res,
                                style,
                                order,
                                scale,
                                hold_body_color(color, res.config.hold_body_alpha),
                                &points,
                                start,
                                show_head,
                            );
                        }
                        return;
                    }

                    // 「旋转式谱面」的弧线长按：条身沿圆周铺开，扫过的角度由 `core::rotary`
                    // 写死，所以这里不再用 `height` / `end_height` 量长度。
                    if let Some(sweep) = self.rotary_arc {
                        // 判定线扫到哪了：条身跟着缩短，已经扫过去的那截不画。判定线的角速度与
                        // 按键排布同源（都是 `START_ANGLE + speed * t`），所以扫过的比例就是
                        // 「已经过去的时长 / 整条时长」。
                        let passed = match self.kind {
                            NoteKind::Hold { end_time, .. } => {
                                let span = (end_time.max(self.time) - self.time).max(1e-6);
                                ((res.time - self.time) / span).clamp(0., 1.) as f32 * sweep
                            }
                            _ => 0.,
                        };
                        draw_rotary_arc(
                            res,
                            style,
                            order,
                            scale,
                            hold_body_color(color, res.config.hold_body_alpha),
                            self.object.translation.now(),
                            self.object.rotation.now(),
                            sweep,
                            passed,
                            (res.time < self.time || res.res_pack.info.hold_keep_head) && !res.info.berry_hold,
                        );
                        return;
                    }

                    // 「曲线长条」：条身沿 `hold_path` 那条折线铺开（画法见 `draw_slide_hold`）。
                    // 纵向从头（`height`）铺到尾（`top`），折线上的进度就是沿这段高度走的比例；
                    // 被打之后头会压到判定线以下，只画线上露出来的那截。
                    if let Some(path) = &self.hold_path {
                        let head_x = self.object.translation.now().x as f32;
                        // 局部 x 在模型矩阵里还会被「按键宽度」（对象 x 缩放）乘一次，
                        // 先把谱面横坐标折回局部，转出来的宽横条才不会被横向拉伸。
                        let sx = (self.object.scale.now_with_def(1.0, 1.0).x
                            * ctrl_obj.size.now_opt().unwrap_or(1.0)) as f32;
                        let sx = if sx.abs() > 1e-4 { sx } else { 1. };
                        // 折线按「每个顶点自己的时刻」定位：头在 `height`、尾在 `end_height`，
                        // 两者都减掉当前的 `line_height`，于是整条折线随判定线**刚性**匀速下移，
                        // 弯点不随按住时间挪位置。⚠️ 不能把头钉在判定线上（`bottom` 归零）再把
                        // 整条按比例塞进「线 → 尾」那段：那样折线会越按越扁，弯点被拖到线上。
                        // 按住之后头落到线以下，靠 `cut_y` 把线下面那截裁掉。
                        let head_y = (height - line_height) as f32;
                        let tail_y = top as f32;
                        let span = tail_y - head_y;
                        let points: Vec<Vec2> = path
                            .iter()
                            .map(|it| vec2((it.y - head_x) / sx, head_y + span * it.x))
                            .collect();
                        draw_slide_hold(
                            res,
                            style,
                            order,
                            scale,
                            hold_body_color(color, res.config.hold_body_alpha),
                            &points,
                            if head_y < 0. { 0. } else { f32::NEG_INFINITY },
                            (res.time < self.time || res.res_pack.info.hold_keep_head) && !res.info.berry_hold,
                        );
                        return;
                    }

                    let tex = &style.hold;
                    let ratio = style.hold_ratio();
                    let is_negative_length = top - bottom < 0.;
                    let flip_y = res.info.negative_length_hold && (config.draw_below || !is_covered) && is_negative_length;
                    let real_h = if flip_y { bottom - top } else { top - bottom } as f32;
                    // 「定轨谱面」关掉「长条长度」时只留一小截身体：高度按头部（hold 的头那一片）
                    // 自身的显示高度来算，看上去就是个点按，判定时长不变。
                    let short = res.config.fixed_lane_chart && !res.config.fixed_lane_hold_length;
                    let head = style.hold_head_rect();
                    let head_h = head.h / head.w * scale * ratio * 2.;
                    let body_h = if short { real_h.min(head_h) } else { real_h };
                    let body_y = if flip_y { bottom as f32 - body_h } else { bottom as f32 };
                    // 「噪域按键」：整条长按画成一块噪域方块（曲线长条 / 旋转式弧线在上面已经
                    // 各自 return，它们的条身不是矩形）。头尾端帽一并并进这块矩形里。
                    // 「Milthm UI」下这个开关在 `Resource::new` 入口就被压掉了，走不到这里。
                    if res.config.noise_note {
                        // 「负长度长条」`body_h` 会是负的（整条朝反方向铺），取 min/max 才不会漏画。
                        let (y0, y1) = (body_y.min(body_y + body_h), body_y.max(body_y + body_h));
                        // 噪域方块同样只在窗口里那一段可见。
                        let (y0, y1) = (y0.max(lo), y1.min(hi));
                        if y1 > y0 {
                            push_note_noise_quad(res, scale, y0, y1, color, &self.kind);
                        }
                        return;
                    }
                    // body：溺水死亡的动画期间叠 4 遍 —— 条身贴图本身带半透明（单画一遍时红色
                    // 看着发灰、像半透明），叠 4 遍后不透明度约 97%，是一条实心的红条；活着时只画一遍。
                    let body_color = hold_body_color(color, res.config.hold_body_alpha);
                    for _ in 0..(if self.danger_death().0 > 0. { 4 } else { 1 }) {
                        let (texture, source) = if res.res_pack.info.hold_repeat {
                            let hold_body = style.hold_body.as_ref().unwrap();
                            let width = hold_body.width();
                            let height = hold_body.height();
                            (**hold_body, Rect::new(0., 0., 1., body_h / scale / 2. * width / height))
                        } else {
                            (**tex, style.hold_body_rect())
                        };
                        // 条身跨过窗口边界时只画剩下的那一段（负长度那支会把 `body_h` 取负往
                        // 反方向铺，`clip_tex_y` 按 `flip_y` 换算贴图源矩形）。
                        draw_tex_split(
                            res,
                            texture,
                            order,
                            -scale,
                            scale * 2.,
                            body_y,
                            body_h,
                            body_color,
                            source,
                            flip_y,
                            Some((lo, hi)),
                            stretch,
                            &NOTE_SPLIT_3,
                        );
                    }

                    // head
                    if (res.time < self.time || res.res_pack.info.hold_keep_head) && !res.info.berry_hold {
                        let r = style.hold_head_rect();
                        let hf = vec2(scale, r.h / r.w * scale * ratio);
                        let head_y = if flip_y { bottom as f32 + hf.y * 2. } else { bottom as f32 };
                        draw_tex_split(
                            res,
                            **tex,
                            order,
                            -scale,
                            hf.x * 2.,
                            head_y - if res.res_pack.info.hold_compact { hf.y } else { hf.y * 2. },
                            hf.y * 2.,
                            color,
                            r,
                            flip_y,
                            Some((lo, hi)),
                            stretch,
                            &NOTE_SPLIT_3,
                        );
                    }
                    // tail
                    if short || (!flip_y && is_negative_length) {
                        // only render a short body
                        return;
                    }
                    let r = style.hold_tail_rect();
                    let hf = vec2(scale, r.h / r.w * scale * ratio);
                    let tail_y = if flip_y { top as f32 - hf.y * 2. } else { top as f32 };
                    draw_tex_split(
                        res,
                        **tex,
                        order,
                        -scale,
                        hf.x * 2.,
                        tail_y - if res.res_pack.info.hold_compact { hf.y } else { 0. },
                        hf.y * 2.,
                        color,
                        r,
                        flip_y,
                        Some((lo, hi)),
                        stretch,
                        &NOTE_SPLIT_3,
                    );
                });
            }
            NoteKind::Flick => {
                if self.fake && res.time >= self.time {
                    return;
                };
                // 先把贴图拷出来：`style` 借的是 `res`，下面要可变借用 `res` 画辉光。
                let flick_tex = *style.flick;
                draw(res, flick_tex, &NOTE_SPLIT_5);
                // 「Milthm UI」双押：包里的 `flick_mh.png` 只比普通多一圈淡辉光，光换贴图
                // 几乎看不出来，再叠一层放大的半透明本体，双押才有份量。
                if milthm_multi {
                    let mut halo = color;
                    halo.a *= 0.35;
                    res.with_model(self.now_transform_bounce(res, ctrl_obj, base as f32, config.incline_sin, true, true), |res| {
                        let stretch = if res.config.render_ui_milthm {
                            1.
                        } else {
                            self.stretch_ratio(res, ctrl_obj, true, true)
                        };
                        draw_center_split(res, flick_tex, order, scale * 1.5, halo, stretch, &NOTE_SPLIT_5);
                    });
                }
            }
            NoteKind::Drag => {
                if self.fake && res.time >= self.time {
                    return;
                };
                draw(res, *style.drag, &NOTE_SPLIT_3);
            }
        }
        // 「实时 BPM 染色」的数值：标在按键（长条标在头部）下方，用同一色调里稍亮的一档，
        // 浅色按键上也看得清。模型栈照抄下面的按键调试文本：先落到按键所在位置，再按
        // `above` 决定要不要翻 y，这样旋转 / 缩放 / 移动时间与按键本体保持一致。
        if let Some((bpm, rgb)) = bpm_debug {
            let y = match self.kind {
                NoteKind::Hold { .. } => {
                    if self.time <= res.time {
                        0.
                    } else {
                        height - line_height
                    }
                }
                _ => base,
            };
            let text_offset = res.config.chart_debug_ui_bpm_text_offset;
            let text_size = res.config.chart_debug_ui_bpm_text_size.max(0.);
            res.with_model(self.now_transform(res, ctrl_obj, y as f32, config.incline_sin, false, false), |res: &mut Resource| {
                res.with_model(
                    Matrix::new_nonuniform_scaling(&Vector::new(1., if self.above { -1. } else { 1. })),
                    |res: &mut Resource| {
                        res.apply_model(|_res| {
                            let mut label = Color::new((rgb[0] * 1.2).min(1.), (rgb[1] * 1.2).min(1.), (rgb[2] * 1.2).min(1.), color.a);
                            label.a = label.a.max(0.65);
                            ui.text(bpm_debug_text(bpm))
                                .pos(0., text_offset)
                                .anchor(0.5, 0.0)
                                .size(text_size)
                                .color(label)
                                .draw();
                        });
                    },
                );
            });
        }
        if res.config.chart_debug_note > 0. {
            match self.kind {
                NoteKind::Hold { end_time, .. } => {
                    if cover_base > height_above || res.time >= end_time {
                        return;
                    }
                    let bottom = if self.time <= res.time { 0. } else { height - line_height };
                    let debug_text = debug_note_text(res, self, line_id, base, config.line_angle);
                    res.with_model(self.now_transform(res, ctrl_obj, bottom as f32, config.incline_sin, false, false), |res: &mut Resource| {
                        res.with_model(
                            Matrix::new_nonuniform_scaling(&Vector::new(1.0, if self.above { -1.0 } else { 1.0 })),
                            |res: &mut Resource| {
                                res.apply_model(|res| {
                                    ui.text(debug_text)
                                    .pos(
                                        0.,
                                        if self.above {
                                            res.config.chart_debug_note * 0.2
                                        } else {
                                            -res.config.chart_debug_note * 0.2
                                        },
                                    )
                                    .anchor(0.0, 0.)
                                    .size(res.config.chart_debug_note)
                                    .color(Color::new(1., 1., 1., color.a))
                                    .centered_multiline()
                                    .draw();
                                });
                            },
                        );
                    });
                }
                _ => {
                    if cover_base > height_above || cover_base < height_below || res.time >= self.time {
                        return;
                    }
                    let debug_text = debug_note_text(res, self, line_id, base, config.line_angle);
                    res.with_model(self.now_transform(res, ctrl_obj, base as f32, config.incline_sin, false, false), |res: &mut Resource| {
                        res.with_model(
                            Matrix::new_nonuniform_scaling(&Vector::new(1.0, if self.above { -1.0 } else { 1.0 })),
                            |res: &mut Resource| {
                                res.apply_model(|res| {
                                    ui.text(debug_text)
                                    .pos(0., res.config.chart_debug_note * 0.15)
                                    .anchor(0.0, 0.)
                                    .size(res.config.chart_debug_note)
                                    .color(Color::new(1., 1., 1., color.a))
                                    .centered_multiline()
                                    .draw();
                                });
                            },
                        );
                    });
                }
            }
        }
    }
}

pub struct BadNote {
    pub time: f64,
    pub kind: NoteKind,
    pub matrix: Matrix,
}

impl BadNote {
    pub fn render(&self, res: &mut Resource) -> bool {
        if res.time > self.time + BAD_TIME {
            return false;
        }
        res.with_model(self.matrix, |res| {
            // 残影跟正键同款：Milthm 模式下用 Milthm 的键型图与键宽
            let milthm = res.config.render_ui_milthm && res.milthm_note_style.is_some();
            let style = if milthm {
                res.milthm_note_style.as_ref().unwrap()
            } else {
                &res.res_pack.note_style
            };
            let width = if milthm { res.milthm_note_width } else { res.note_width };
            draw_center(
                res,
                match &self.kind {
                    NoteKind::Click => *style.click,
                    NoteKind::Drag => *style.drag,
                    NoteKind::Flick => *style.flick,
                    _ => unreachable!(),
                },
                self.kind.order(),
                width,
                Color::new(0.423529, 0.262745, 0.262745, ((self.time - res.time).max(-1.) / BAD_TIME + 1.) as f32),
            );
        });
        true
    }
}
