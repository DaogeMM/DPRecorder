crate::tl_file!("parser" ptl);

use super::{
    process_lines,
    trajectory::{self, Trajectory},
    RPE_TWEEN_MAP,
};
use crate::{
    core::{
        Anim, AnimFloat, AnimFloatF64, AnimVector, BezierTween, BpmList, Chart, ChartExtra, ChartSettings, ClampedTween, CtrlObject, CurveTween, EPS, GeneralIntegralTween, GifFrames, HEIGHT_RATIO, HitSoundMap, IntegralClampedTween, IntegralStaticTween, JudgeLine, JudgeLineCache, JudgeLineKind, Keyframe, Note, NoteKind, Object, SpeedIntegralTween, StaticTween, TextData, Triple, TweenFunction, Tweenable, UIElement, Vector
    },
    ext::{NotNanExt, SafeTexture},
    fs::FileSystem,
    judge::{HitSound, JudgeStatus},
    ui::{FontArc, TextPainter},
};
use anyhow::{Context, Result};
use image::{codecs::gif, AnimationDecoder, DynamicImage};
#[cfg(not(target_arch = "wasm32"))]
use image::ImageError;
use macroquad::prelude::{Color, WHITE};
use rustc_hash::FxHashMap;
use sasa::AudioClip;
use serde::{Deserialize, Serialize};
use std::{cell::RefCell, collections::HashMap, rc::Rc, str::FromStr, time::Duration};
#[cfg(not(target_arch = "wasm32"))]
use std::future::IntoFuture;
use tracing::debug;

pub const RPE_WIDTH: f32 = 1350.;
pub const RPE_HEIGHT: f32 = 900.;
const SPEED_RATIO: f64 = 10. / 45. / HEIGHT_RATIO;

#[derive(Clone, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct RPEBpmItem {
    bpm: f64,
    start_time: Triple,
}

// serde is weird...
fn f32_zero() -> f32 {
    0.
}

fn f32_one() -> f32 {
    1.
}

fn f64_one() -> f64 {
    1.
}

fn i32_one() -> i32 {
    1
}

/// `inst` 在 RPE 谱面里可能写成 `true` / `false`，也可能写成 `1` / `0`，两种都认。
fn bool_like<'de, D>(deserializer: D) -> Result<bool, D::Error>
where
    D: serde::Deserializer<'de>,
{
    #[derive(Deserialize)]
    #[serde(untagged)]
    enum Raw {
        Bool(bool),
        Int(i64),
        Float(f32),
    }
    Ok(match Option::<Raw>::deserialize(deserializer)? {
        None => false,
        Some(Raw::Bool(value)) => value,
        Some(Raw::Int(value)) => value != 0,
        Some(Raw::Float(value)) => value != 0.,
    })
}

type BezierMap = FxHashMap<(u16, i16, i16), Rc<dyn TweenFunction>>;

impl RPECustomEasing {
    /// 把曲线烘成采样表。定义不合法（版本、节点数、首尾不是 (0,0)/(1,1)）时返回 None，
    /// 调用方退回 `easingType` —— rpe-next 遇到同样情况是拒绝加载，这里宁可放过。
    fn compile(&self) -> Option<CurveTween> {
        let ns = &self.curve.nodes;
        let (first, last) = (ns.first()?, ns.last()?);
        if self.curve.version != 1 || ns.len() < 2 || ns.len() > 256 {
            return None;
        }
        if (first.x).abs() > 1e-6 || (first.y).abs() > 1e-6 || (last.x - 1.).abs() > 1e-6 || (last.y - 1.).abs() > 1e-6 {
            return None;
        }
        let segs: Vec<[f32; 8]> = (0..ns.len() - 1).map(|i| curve_segment(ns, i)).collect();
        let curve = move |x: f32| {
            let x = x.clamp(0., 1.);
            if x <= 0. {
                return 0.;
            }
            if x >= 1. {
                return 1.;
            }
            let s = segs.iter().find(|s| x <= s[3]).unwrap_or(&segs[segs.len() - 1]);
            if (x - s[0]).abs() < 1e-9 {
                return s[4];
            }
            cubic_eval(&s[4..8], curve_parameter(&s[0..4], x))
        };
        let domain = self.domain.unwrap_or([0., 1.]);
        Some(CurveTween::bake(curve, (domain[0], domain[1])))
    }
}

fn cubic_eval(ys: &[f32], t: f32) -> f32 {
    let u = 1. - t;
    u * u * u * ys[0] + 3. * u * u * t * ys[1] + 3. * u * t * t * ys[2] + t * t * t * ys[3]
}

/// 段内 x 单调（控制柄的 x 按定义被夹在节点之间），二分反解参数 t。
fn curve_parameter(xs: &[f32], x: f32) -> f32 {
    let (mut a, mut b) = (0., 1.);
    for _ in 0..32 {
        let m = (a + b) / 2.;
        if cubic_eval(xs, m) < x {
            a = m;
        } else {
            b = m;
        }
    }
    (a + b) / 2.
}

/// 一段曲线的四个控制点，前半是 x、后半是 y。
fn curve_segment(ns: &[RPEAnimationNode], i: usize) -> [f32; 8] {
    let (a, b) = (&ns[i], &ns[i + 1]);
    let dx = b.x - a.x;
    let mode = a.mode.as_deref().unwrap_or("corner");
    if mode == "hold" {
        return [a.x, a.x, b.x, b.x, a.y, a.y, a.y, a.y];
    }
    if mode == "linear" {
        return [
            a.x,
            a.x + dx / 3.,
            b.x - dx / 3.,
            b.x,
            a.y,
            a.y + (b.y - a.y) / 3.,
            b.y - (b.y - a.y) / 3.,
            b.y,
        ];
    }
    let h1 = curve_handle(ns, i, true, dx);
    let h2 = curve_handle(ns, i + 1, false, dx);
    [a.x, h1.0, h2.0, b.x, a.y, h1.1, h2.1, b.y]
}

/// `out` 是节点右侧的控制柄、`in` 是左侧的。写了控制柄且 mode 不是 auto 时用写的，
/// 否则按前后节点的连线斜率算自动控制柄。
fn curve_handle(ns: &[RPEAnimationNode], i: usize, out: bool, dx: f32) -> (f32, f32) {
    let n = &ns[i];
    let explicit = if out { n.out_handle } else { n.in_handle };
    if n.mode.as_deref().unwrap_or("corner") != "auto" {
        if let Some(h) = explicit {
            return (h[0], h[1]);
        }
    }
    let before = &ns[i.saturating_sub(1)];
    let after = &ns[(i + 1).min(ns.len() - 1)];
    let span = after.x - before.x;
    let slope = if span.abs() < 1e-9 { 0. } else { (after.y - before.y) / span };
    let delta = if out { dx / 3. } else { -dx / 3. };
    (n.x + delta, n.y + delta * slope)
}

/// rpe-next 的动画曲线（`customEasing`，RPEVersion 250 起）。
#[derive(Deserialize, Serialize, Clone)]
#[serde(rename_all = "camelCase")]
struct RPECustomEasing {
    /// 把事件进度映射进曲线坐标的区间，缺省 [0, 1]。
    #[serde(default)]
    domain: Option<[f32; 2]>,
    curve: RPEAnimationCurve,
}

#[derive(Deserialize, Serialize, Clone)]
#[serde(rename_all = "camelCase")]
struct RPEAnimationCurve {
    #[serde(default)]
    #[allow(dead_code)]
    name: Option<String>,
    #[serde(default = "i32_one")]
    version: i32,
    nodes: Vec<RPEAnimationNode>,
}

#[derive(Deserialize, Serialize, Clone)]
#[serde(rename_all = "camelCase")]
struct RPEAnimationNode {
    x: f32,
    y: f32,
    /// `auto` / `smooth` / `corner` / `linear` / `hold`，缺省按 `corner`。
    #[serde(default)]
    mode: Option<String>,
    /// 控制柄是绝对坐标，不是相对偏移。
    #[serde(default, rename = "in")]
    in_handle: Option<[f32; 2]>,
    #[serde(default)]
    out_handle: Option<[f32; 2]>,
}

#[derive(Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct RPEEvent<T = f32> {
    #[serde(default)]
    custom_easing: Option<RPECustomEasing>,
    /// 曲线事件真正的首尾值（`sourceStart` / `sourceEnd`），缺省等于 `start` / `end`。
    #[serde(default)]
    source_start: Option<T>,
    #[serde(default)]
    source_end: Option<T>,
    /// rpe-next 的曲线轨迹，只会出现在 `moveXEvents` 上（见 [`Trajectory`]）。
    #[serde(default)]
    trajectory: Option<Trajectory>,
    /// 瞬时事件：轨迹取 `domain` 起点那一个值，不随时间推进。
    #[serde(default, deserialize_with = "bool_like")]
    inst: bool,
    #[serde(default = "f32_zero")]
    easing_left: f32,
    #[serde(default = "f32_one")]
    easing_right: f32,
    #[serde(default)]
    bezier: u8,
    #[serde(default)]
    bezier_points: [f32; 4],
    #[serde(default = "i32_one")]
    easing_type: i32,
    start: T,
    end: T,
    start_time: Triple,
    end_time: Triple,
}

impl<T> RPEEvent<T> {
    fn bezier_key(&self) -> (u16, i16, i16) {
        let p = &self.bezier_points;
        let int = |p: f32| (p * 100.).round() as i16;
        ((int(p[0]) * 100 + int(p[1])) as u16, int(p[2]), int(p[3]))
    }

    /// 曲线事件真正用的首值：rpe-next 把端值写在 `sourceStart`，`start` 只是裁剪后的端点。
    fn start_value(&self) -> &T {
        self.source_start.as_ref().unwrap_or(&self.start)
    }

    fn end_value(&self) -> &T {
        self.source_end.as_ref().unwrap_or(&self.end)
    }

    pub fn tween(&self, bezier_map: &BezierMap) -> Rc<dyn TweenFunction> {
        if let Some(t) = self.custom_easing.as_ref().and_then(|c| c.compile()) {
            return Rc::new(t);
        }
        let tween = RPE_TWEEN_MAP.get(self.easing_type.max(1) as usize).copied().unwrap_or(RPE_TWEEN_MAP[0]);
        let left = self.easing_left.clamp(0., 1.);
        let right = self.easing_right.clamp(0., 1.);
        if self.bezier != 0 {
            Rc::clone(&bezier_map[&self.bezier_key()])
        } else if tween <= 2 || (left.abs() < EPS as f32 && (right - 1.0).abs() < EPS as f32) || left >= right {
            StaticTween::get_rc(tween)
        } else {
            Rc::new(ClampedTween::new(tween, left..right))
        }
    }
}

#[derive(Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct RPETextEvent {
    #[serde(default = "f32_zero")]
    easing_left: f32,
    #[serde(default = "f32_one")]
    easing_right: f32,
    #[serde(default)]
    bezier: u8,
    #[serde(default)]
    bezier_points: [f32; 4],
    #[serde(default = "i32_one")]
    easing_type: i32,
    start: String,
    end: String,
    start_time: Triple,
    end_time: Triple,
    #[serde(default)]
    font: Option<String>,
}

impl RPETextEvent {
    fn bezier_key(&self) -> (u16, i16, i16) {
        let p = &self.bezier_points;
        let int = |p: f32| (p * 100.).round() as i16;
        ((int(p[0]) * 100 + int(p[1])) as u16, int(p[2]), int(p[3]))
    }

    pub fn tween(&self, bezier_map: &BezierMap) -> Rc<dyn TweenFunction> {
        let tween = RPE_TWEEN_MAP.get(self.easing_type.max(1) as usize).copied().unwrap_or(RPE_TWEEN_MAP[0]);
        let left = self.easing_left.clamp(0., 1.);
        let right = self.easing_right.clamp(0., 1.);
        if self.bezier != 0 {
            Rc::clone(&bezier_map[&self.bezier_key()])
        } else if tween <= 2 || (left.abs() < EPS as f32 && (right - 1.0).abs() < EPS as f32) || left >= right {
            StaticTween::get_rc(tween)
        } else {
            Rc::new(ClampedTween::new(tween, left..right))
        }
    }
}

#[derive(Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct RPECtrlEvent {
    easing: u8,
    x: f64,
    #[serde(flatten)]
    value: HashMap<String, f32>,
}

#[derive(Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct RPEEventLayer {
    alpha_events: Option<Vec<RPEEvent>>,
    move_x_events: Option<Vec<RPEEvent>>,
    move_y_events: Option<Vec<RPEEvent>>,
    rotate_events: Option<Vec<RPEEvent>>,
    speed_events: Option<Vec<RPEEvent<f64>>>,
}

#[derive(Clone, Copy, Deserialize, Serialize)]
pub struct RGBColor(u8, u8, u8);

impl Default for RGBColor {
    fn default() -> Self {
        Self(255, 255, 255)
    }
}

impl From<RGBColor> for Color {
    fn from(RGBColor(r, g, b): RGBColor) -> Self {
        Self::from_rgba(r, g, b, 255)
    }
}

#[derive(Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct RPEExtendedEvents {
    color_events: Option<Vec<RPEEvent<RGBColor>>>,
    text_events: Option<Vec<RPETextEvent>>,
    scale_x_events: Option<Vec<RPEEvent>>,
    scale_y_events: Option<Vec<RPEEvent>>,
    incline_events: Option<Vec<RPEEvent>>,
    paint_events: Option<Vec<RPEEvent>>,
    gif_events: Option<Vec<RPEEvent>>,
}

#[derive(Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct RPENote {
    // TODO above == 0? what does that even mean?
    #[serde(rename = "type")]
    kind: u8,
    above: u8,
    start_time: Triple,
    end_time: Triple,
    position_x: f32,
    y_offset: f32,
    alpha: u16,               // some alpha has 256...
    hitsound: Option<String>, // TODO implement this feature
    size: f32,
    speed: f64,
    is_fake: u8,
    visible_time: f64,
    /// 音符颜色。`tint` 是现在这套键名，老谱面写的是 `color`；rpe-next 读的是
    /// `note.tint ?? note.color`，这里保持同样优先级。
    #[serde(default, rename = "tint")]
    tint: Option<RGBColor>,
    #[serde(default, rename = "color")]
    legacy_tint: Option<RGBColor>,
    #[serde(rename = "tintHitEffects")]
    hit_fx_color: Option<RGBColor>,
    #[serde(default="f64_one", rename = "judgeArea")]
    judge_scale: f64,
    #[serde(default, rename = "zIndex")]
    z_index: Option<f32>,
}

impl RPENote {
    fn tint(&self) -> Color {
        Color::from(self.tint.or(self.legacy_tint).unwrap_or_default())
    }
}

#[derive(Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct RPEJudgeLine {
    // TODO group
    #[serde(rename = "Name")]
    name: String,
    #[serde(rename = "Texture")]
    texture: String,
    #[serde(rename = "father")]
    parent: Option<isize>,
    /// 是否跟随父判定线旋转。RPE 163 起才有这个字段：缺省时 rpe-next 按
    /// 「`RPEVersion >= 163` 就是 true」处理，手写或更早版本导出的谱面才缺省。
    #[serde(default, rename = "rotateWithFather")]
    rotate_with_parent: Option<bool>,
    anchor: Option<[f32; 2]>,
    #[serde(default="f64_one", rename = "bpmfactor")]
    bpm_factor: f64,
    event_layers: Vec<Option<RPEEventLayer>>,
    extended: Option<RPEExtendedEvents>,
    notes: Option<Vec<RPENote>>,
    is_cover: u8,
    #[serde(default)]
    z_order: i32,
    #[serde(default, rename = "zIndex")]
    z_index: Option<f32>,
    #[serde(rename = "attachUI")]
    attach_ui: Option<UIElement>,

    #[serde(default)]
    pos_control: Vec<RPECtrlEvent>,
    #[serde(default)]
    size_control: Vec<RPECtrlEvent>,
    #[serde(default)]
    alpha_control: Vec<RPECtrlEvent>,
    #[serde(default)]
    y_control: Vec<RPECtrlEvent>,
    /// rpe-next 扩展的斜切控件轨；RPE 原生格式里没有这个字段。
    #[serde(default)]
    skew_control: Vec<RPECtrlEvent>,
}

#[derive(Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct RPEMetadata {
    #[serde(rename = "RPEVersion")]
    rpe_version: i32,
    offset: i32,
}

#[derive(Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct RPEChart {
    #[serde(rename = "META")]
    meta: RPEMetadata,
    #[serde(rename = "BPMList")]
    bpm_list: Vec<RPEBpmItem>,
    judge_line_list: Vec<RPEJudgeLine>,
    /// rpe-next v220 的噪域表。与官方格式的 `blockAreaList` 同名但字段不同：这一份里
    /// `bottomLeft` / `topRight` 是 next 条目、`bottomLeftPercentage` / `topRightPercentage`
    /// 是原生条目，两类可能混在同一个数组里，解析时逐条判别。
    #[serde(default, alias = "BlockAreaList")]
    block_area_list: Option<Vec<serde_json::Value>>,
    /// rpe-next v230 的噪域层（`noiseAreaLayers`）：每条噪域按 `layerId` 归到其中一层。
    /// 没有这个字段的谱面只有一层 `default`。
    #[serde(default)]
    noise_area_layers: Option<Vec<serde_json::Value>>,
    /// rpe-next 的噪域选项，目前只认 `ignoreTripleInversion`（见 `next_single_inversion`）。
    #[serde(default)]
    noise_area_options: Option<serde_json::Value>,
}

fn parse_events<T: Tweenable, V: Clone + Into<T>>(
    r: &mut BpmList,
    rpe: &[RPEEvent<V>],
    default: Option<T>,
    bezier_map: &BezierMap,
) -> Result<Anim<T>> {
    let mut kfs = Vec::with_capacity(rpe.len() * 2 + 1);
    if let Some(default) = default {
        if !rpe.is_empty() && rpe[0].start_time.beats() > 0.0 {
            kfs.push(Keyframe::new(0.0, default, 0));
        }
    }
    for e in rpe {
        kfs.push(Keyframe {
            time: r.time(&e.start_time),
            value: e.start_value().clone().into(),
            tween: e.tween(&bezier_map),
        });
        kfs.push(Keyframe::new(r.time(&e.end_time), e.end_value().clone().into(), 0));
    }
    Ok(Anim::new(kfs))
}

fn parse_text_events(
    r: &mut BpmList,
    rpe: &[RPETextEvent],
    default: Option<TextData>,
    bezier_map: &BezierMap,
    font_cache: &HashMap<String, usize>,
) -> Result<Anim<TextData>> {
    let mut kfs = Vec::with_capacity(rpe.len() * 2 + 1);
    if let Some(default) = default {
        if !rpe.is_empty() && rpe[0].start_time.beats() > 0.0 {
            kfs.push(Keyframe::new(0.0, default, 0));
        }
    }
    for e in rpe {
        let font_id = e.font.as_ref().and_then(|path| font_cache.get(path)).copied();
        kfs.push(Keyframe {
            time: r.time(&e.start_time),
            value: TextData { text: e.start.clone(), font_id },
            tween: e.tween(&bezier_map),
        });
        kfs.push(Keyframe::new(r.time(&e.end_time), TextData { text: e.end.clone(), font_id }, 0));
    }
    Ok(Anim::new(kfs))
}

fn speed_linear_tween(start_speed: f64, end_speed: f64) -> Rc<dyn TweenFunction> {
    if (start_speed - end_speed).abs() < EPS {
        StaticTween::get_rc(2)
    } else if start_speed.abs() > end_speed.abs() {
        Rc::new(ClampedTween::new(7 /*quadOut*/, 0.0..(1. - end_speed / start_speed) as f32))
    } else {
        Rc::new(ClampedTween::new(6 /*quadIn*/, (start_speed / end_speed) as f32..1.))
    }
}

fn speed_segment_tween(start_speed: f64, end_speed: f64, tween: Rc<dyn TweenFunction>) -> (Rc<dyn TweenFunction>, f64) {
    let (tween, total) = {
        let int_tween: Rc<dyn TweenFunction> = if let Some(s) = tween.as_any().downcast_ref::<StaticTween>() {
            IntegralStaticTween::get_rc(s.0)
        } else if let Some(s) = tween.as_any().downcast_ref::<ClampedTween>() {
            Rc::new(IntegralClampedTween::new(s.0, s.1.clone()))
        } else {
            Rc::new(GeneralIntegralTween::new(tween))
        };
        SpeedIntegralTween::try_create(int_tween, end_speed - start_speed, start_speed)
    }
    .unwrap_or_else(|| (speed_linear_tween(start_speed, end_speed), (start_speed + end_speed) / 2.));
    (tween, total)
}

fn parse_speed_events(r: &mut BpmList, rpe: &[RPEEventLayer], bezier_map: &BezierMap, max_time: f64) -> Result<AnimFloatF64> {
    let layers: Vec<_> = rpe.iter().filter_map(|it| it.speed_events.as_ref()).collect();
    if layers.is_empty() {
        return Ok(AnimFloatF64::default());
    }
    let mut anis = Vec::new();
    for layer in layers {
        if layer.is_empty() {
            continue;
        }
        let mut events = layer.iter().collect::<Vec<_>>();
        events.sort_by_key(|it| it.start_time.beats().not_nan());

        let mut kfs = vec![Keyframe::new(0.0, 0.0, 2)];
        let mut height = 0f64;
        let mut push_kf = |start_time: f64, end_time: f64, tween: Rc<dyn TweenFunction>, factor: f64| {
            if end_time - start_time <= EPS {
                return;
            }
            if let Some(last) = kfs.last_mut() {
                if (last.time - start_time).abs() < EPS {
                    last.value = height;
                    last.tween = tween;
                } else {
                    kfs.push(Keyframe {
                        time: start_time,
                        value: height,
                        tween,
                    });
                }
            }
            height += factor * (end_time - start_time);
        };

        let mut cursor = 0.0;
        let mut last_speed = 0.0;
        for event in events {
            let start_time = r.time(&event.start_time).max(cursor);
            let end_time = r.time(&event.end_time).max(start_time);
            let start_speed = event.start * SPEED_RATIO;
            let end_speed = event.end * SPEED_RATIO;

            push_kf(cursor, start_time, StaticTween::get_rc(2), last_speed);
            if end_time > start_time + EPS {
                if event.easing_type == 0 {
                    push_kf(start_time, end_time, StaticTween::get_rc(2), start_speed);
                } else if event.easing_type <= 1 {
                    if start_speed * end_speed < 0. {
                        let x = start_speed / (start_speed - end_speed);
                        let mid = f64::tween(&start_time, &end_time, x as f32);
                        for (start_time, end_time, start, end) in [(start_time, mid, start_speed, 0.), (mid, end_time, 0., end_speed)] {
                            let factor = start.midpoint(end);
                            let tween = speed_linear_tween(start, end);
                            push_kf(start_time, end_time, tween, factor);
                        }
                    } else {
                        let factor = start_speed.midpoint(end_speed);
                        let tween = speed_linear_tween(start_speed, end_speed);
                        push_kf(start_time, end_time, tween, factor);
                    }
                } else {
                    let (tween, factor) = speed_segment_tween(start_speed, end_speed, event.tween(bezier_map));
                    push_kf(start_time, end_time, tween, factor);
                }
            }
            cursor = end_time;
            last_speed = end_speed;
        }

        push_kf(cursor, max_time, StaticTween::get_rc(2), last_speed);
        if let Some(last) = kfs.last() {
            if (last.time - max_time).abs() > EPS {
                kfs.push(Keyframe::new(max_time, height, 0));
            }
        }
        anis.push(AnimFloatF64::new(kfs));
    }
    if anis.is_empty() {
        return Ok(AnimFloatF64::default());
    }
    Ok(AnimFloatF64::chain(anis))
}

fn parse_gif_events<V: Clone + Into<f32>>(r: &mut BpmList, rpe: &[RPEEvent<V>], bezier_map: &BezierMap, gif: &GifFrames) -> Result<AnimFloat> {
    let mut kfs = Vec::with_capacity(rpe.len() * 3);
    kfs.push(Keyframe::new(0.0, 0.0, 2));
    let mut next_rep_time: u128 = 0;
    for e in rpe {
        while r.time(&e.start_time) as f32 > next_rep_time as f32 / 1000. {
            kfs.push(Keyframe::new(next_rep_time as f64 / 1000., 1.0, 0));
            kfs.push(Keyframe::new(next_rep_time as f64 / 1000., 0.0, 2));
            next_rep_time += gif.total_time();
        }
        let stop_prog = 1. - (next_rep_time as f32 - r.time(&e.start_time) as f32 * 1000.) / gif.total_time() as f32;
        kfs.push(Keyframe::new(r.time(&e.start_time), stop_prog, 0));
        kfs.push(Keyframe {
            time: r.time(&e.start_time),
            value: e.start.clone().into(),
            tween: e.tween(&bezier_map),
        });
        kfs.push(Keyframe::new(r.time(&e.end_time), e.end.clone().into(), 2));
        next_rep_time = (r.time(&e.end_time) as f32 * 1000. + gif.total_time() as f32 * (1. - e.end.clone().into())).round() as u128;
    }

    // TODO maybe a better approach?
    const GIF_MAX_TIME: f32 = 2000.;
    while GIF_MAX_TIME > next_rep_time as f32 / 1000. {
        kfs.push(Keyframe::new(next_rep_time as f64 / 1000., 1.0, 0));
        kfs.push(Keyframe::new(next_rep_time as f64 / 1000., 0.0, 2));
        next_rep_time += gif.total_time();
    }
    Ok(Anim::new(kfs))
}

async fn parse_notes(
    r: &mut BpmList,
    rpe: Vec<RPENote>,
    fs: &mut dyn FileSystem,
    height: &mut AnimFloatF64,
    hitsounds: &mut HitSoundMap,
) -> Result<Vec<Note>> {
    let mut notes = Vec::with_capacity(rpe.len());
    for note in rpe {
        let time: f64 = r.time(&note.start_time);
        let tint = note.tint();
        height.set_time(time);
        let note_height = height.now();
        let y_offset = note.y_offset * 2. / RPE_HEIGHT * note.speed as f32;
        let kind = match note.kind {
            1 => NoteKind::Click,
            2 => {
                let end_time = r.time(&note.end_time);
                height.set_time(end_time);
                NoteKind::Hold {
                    end_time,
                    end_height: height.now(),
                    end_speed: None,
                }
            }
            3 => NoteKind::Flick,
            4 => NoteKind::Drag,
            _ => ptl!(bail "unknown-note-type", "type" => note.kind),
        };
        let hitsound = match note.hitsound {
            Some(s) => {
                match s.trim() {
                    "tap.mp3" | "tap.ogg" => HitSound::Click,
                    "drag.mp3" | "drag.ogg" => HitSound::Drag,
                    "flick.mp3" | "flick.ogg" => HitSound::Flick,
                    _ => {
                        if hitsounds.get(&s).is_none() {
                            if let Ok(data) = fs.load_file(&s).await {
                                hitsounds.insert(s.clone(), AudioClip::new(data)?);
                            } else {
                                ptl!(bail "hitsound-missing", "name" => s);
                            }
                        }
                        HitSound::Custom(String::from_str(&s)?)
                    }
                }
            }
            None => HitSound::default_from_kind(&kind),
        };
        let depth = note.z_index.unwrap_or_else(|| kind.depth());
        notes.push(Note {
            object: Object {
                alpha: if note.visible_time >= time {
                    if note.alpha >= 255 {
                        AnimFloat::default()
                    } else {
                        AnimFloat::fixed(note.alpha as f32 / 255.)
                    }
                } else {
                    let alpha = note.alpha.min(255) as f32 / 255.;
                    AnimFloat::new(vec![Keyframe::new(0.0, 0.0, 0), Keyframe::new(time - note.visible_time, alpha, 0)])
                },
                translation: AnimVector(AnimFloat::fixed(note.position_x / (RPE_WIDTH / 2.)), AnimFloat::fixed(y_offset)),
                scale: if note.size == 1.0 {
                    AnimVector::default()
                } else {
                    AnimVector(AnimFloat::fixed(note.size), AnimFloat::fixed(note.size))
                },
                rotation: AnimFloat::default(),
            },
            kind,
            hitsound,
            time,
            height: note_height,
            speed: note.speed,
            depth,

            above: note.above == 1,
            multiple_hint: false,
            fake: note.is_fake != 0,
            judge: JudgeStatus::NotJudged,
            judge_scale: note.judge_scale,
            color: {
                if matches!(tint, WHITE) {
                    Anim::default()
                } else {
                    Anim::fixed(tint)
                }
            },
            hit_fx_color: {
                if let Some(color) = note.hit_fx_color {
                    Anim::fixed(Color::from(color))
                } else {
                    Anim::default()
                }
            },
            protected: false,
            hidden: false,
            pure_config_noise: false,
            rotary_arc: None,
            hold_path: None,
        })
    }
    Ok(notes)
}

fn parse_ctrl_events(rpe: &[RPECtrlEvent], key: &str) -> AnimFloat {
    let vals: Vec<_> = rpe.iter().map(|it| it.value[key]).collect();
    if rpe.is_empty() || (rpe.len() == 2 && rpe[0].easing == 1 && (vals[0] - 1.).abs() < 1e-4) {
        return AnimFloat::default();
    }
    AnimFloat::new(
        rpe.iter()
            .zip(vals.into_iter())
            .map(|(it, val)| Keyframe::new(it.x, val, RPE_TWEEN_MAP.get(it.easing.max(1) as usize).copied().unwrap_or(RPE_TWEEN_MAP[0])))
            .collect(),
    )
}

/// 位移/旋转事件展开时取的轴。`trajectory` 挂在 `moveXEvents` 上，却同时决定 x、y 与旋转，
/// 所以这三个轴都要从同一批轨迹事件里采样。
#[derive(Clone, Copy, PartialEq)]
enum MoveAxis {
    X,
    Y,
    Rotation,
}

impl MoveAxis {
    fn factor(self) -> f32 {
        match self {
            Self::X => 2. / RPE_WIDTH,
            Self::Y => 2. / RPE_HEIGHT,
            Self::Rotation => -1.,
        }
    }

    fn desc(self) -> &'static str {
        match self {
            Self::X => "move X",
            Self::Y => "move Y",
            Self::Rotation => "rotate",
        }
    }

    fn value(self, point: &trajectory::Point) -> f32 {
        match self {
            Self::X => point.x,
            Self::Y => point.y,
            Self::Rotation => point.rotation,
        }
    }
}

/// 一层的位移事件展开成关键帧：带 `trajectory` 的段换成采样点，其余照常走 [`parse_events`]。
fn layer_axis_events(r: &mut BpmList, layer: &RPEEventLayer, events: &[RPEEvent], axis: MoveAxis, bezier_map: &BezierMap) -> Result<AnimFloat> {
    const SAMPLES: usize = 128;
    let anim = parse_events(r, events, None, bezier_map)?;
    let mut samples = Vec::new();
    let mut spans = Vec::new();
    // 轨迹只能挂在 `moveXEvents` 上，但它同时决定 x、y 与旋转，所以各轴都从这里取采样点。
    for event in layer.move_x_events.iter().flatten() {
        let Some(trajectory) = event.trajectory.as_ref().and_then(|it| it.compile()) else {
            continue;
        };
        // 轨迹不带旋转时，`rotateEvents` 那份不该被它接管。
        if axis == MoveAxis::Rotation && !trajectory.has_rotation() {
            continue;
        }
        let start = r.time(&event.start_time);
        let end = r.time(&event.end_time);
        spans.push((start, end));
        // 瞬时事件只有一个值（取 `domain` 起点），落在事件开始的那一刻。
        let (samples_count, fixed) = if event.inst || end <= start { (0, true) } else { (SAMPLES, false) };
        for index in 0..=samples_count {
            let progress = index as f32 / samples_count.max(1) as f32;
            let Some(point) = trajectory.value(progress) else {
                continue;
            };
            let time = if fixed { start } else { start + (end - start) * progress as f64 };
            // 2 号缓动是线性：采样点之间直接连线，等于把曲线折线化。
            samples.push(Keyframe::new(time, axis.value(&point), 2));
        }
    }
    if spans.is_empty() {
        return Ok(anim);
    }
    // 轨迹覆盖的那一段用采样点，原来的首尾关键帧去掉，避免两套值打架。
    let mut keyframes: Vec<_> = anim
        .keyframes
        .iter()
        .filter(|it| !spans.iter().any(|(start, end)| it.time >= *start && it.time <= *end))
        .cloned()
        .collect();
    keyframes.extend(samples);
    keyframes.sort_by(|a, b| a.time.total_cmp(&b.time));
    Ok(AnimFloat::new(keyframes))
}

/// 一个轴上的动画。`trajectory` 挂在 `moveXEvents` 上却决定三个轴，所以要按层一起算。
fn parse_axis_events(r: &mut BpmList, event_layers: &[RPEEventLayer], axis: MoveAxis, bezier_map: &BezierMap) -> Result<AnimFloat> {
    let anis: Vec<_> = event_layers
        .iter()
        .filter(|layer| {
            // 自己这一轴有事件，或者 `moveXEvents` 里挂了轨迹（轨迹同时决定三个轴）。
            let own = match axis {
                MoveAxis::X => &layer.move_x_events,
                MoveAxis::Y => &layer.move_y_events,
                MoveAxis::Rotation => &layer.rotate_events,
            };
            own.is_some() || layer.move_x_events.iter().flatten().any(|event| event.trajectory.is_some())
        })
        .map(|layer| {
            let events: &[RPEEvent] = match axis {
                MoveAxis::X => layer.move_x_events.as_deref(),
                MoveAxis::Y => layer.move_y_events.as_deref(),
                MoveAxis::Rotation => layer.rotate_events.as_deref(),
            }
            .unwrap_or_default();
            layer_axis_events(r, layer, events, axis, bezier_map)
        })
        .collect::<Result<Vec<_>>>()
        .with_context(|| ptl!("type-events-parse-failed", "type" => axis.desc()))?;
    let mut res = AnimFloat::chain(anis);
    if res.is_default() {
        return Ok(AnimFloat::fixed(0.0));
    }
    let factor = axis.factor();
    res.map_value(|v| v * factor);
    Ok(res)
}

async fn parse_judge_line(
    bpm_list: Vec<RPEBpmItem>,
    rpe: RPEJudgeLine,
    max_time: f64,
    fs: &mut dyn FileSystem,
    bezier_map: &BezierMap,
    hitsounds: &mut HitSoundMap,
    font_cache: &mut HashMap<String, usize>,
    fonts: &mut Vec<RefCell<TextPainter>>,
    rpe_version: i32,
    depth: f32,
) -> Result<JudgeLine> {
    let mut line_texture_map: FxHashMap<String, SafeTexture> = FxHashMap::default();
    let event_layers: Vec<_> = rpe.event_layers.into_iter().flatten().collect();
    let r = &mut BpmList::new(bpm_list.into_iter().map(|it| (it.start_time.beats(), it.bpm / rpe.bpm_factor)).collect());

    if let Some(extended) = &rpe.extended {
        if let Some(text_events) = &extended.text_events {
            for event in text_events {
                if let Some(font_path) = event.font.as_ref().filter(|path| !path.trim().is_empty() && !path.starts_with("cmdysj")) {
                    if !font_cache.contains_key(font_path) {
                        let font_data = fs.load_file(font_path).await.with_context(|| format!("failed to load font: {font_path}"))?;
                        let font_arc = FontArc::try_from_vec(font_data).map_err(|err| anyhow::anyhow!("failed to parse font: {err}"))?;
                        let painter = TextPainter::new(font_arc);
                        let id = fonts.len();
                        fonts.push(RefCell::new(painter));
                        font_cache.insert(font_path.clone(), id);
                    }
                }
            }
        }
    }

    fn events_with_factor(
        r: &mut BpmList,
        event_layers: &[RPEEventLayer],
        get: impl Fn(&RPEEventLayer) -> &Option<Vec<RPEEvent>>,
        factor: f32,
        desc: &str,
        bezier_map: &BezierMap,
    ) -> Result<AnimFloat> {
        let anis: Vec<_> = event_layers
            .iter()
            .filter_map(|it| get(it).as_ref().map(|es| parse_events(r, es, None, bezier_map)))
            .collect::<Result<_>>()
            .with_context(|| ptl!("type-events-parse-failed", "type" => desc))?;
        let mut res = AnimFloat::chain(anis);
        if res.is_default() {
            return Ok(AnimFloat::fixed(0.0));
        }
        res.map_value(|v| v * factor);
        Ok(res)
    }

    let mut height = parse_speed_events(r, &event_layers, bezier_map, max_time)?;
    let mut notes = parse_notes(r, rpe.notes.unwrap_or_default(), fs, &mut height, hitsounds).await?;
    let cache = JudgeLineCache::new(&mut notes);
    Ok(JudgeLine {
        object: Object {
            alpha: events_with_factor(r, &event_layers, |it| &it.alpha_events, 1. / 255., "alpha", bezier_map)?,
            rotation: parse_axis_events(r, &event_layers, MoveAxis::Rotation, bezier_map)?,
            translation: AnimVector(
                parse_axis_events(r, &event_layers, MoveAxis::X, bezier_map)?,
                parse_axis_events(r, &event_layers, MoveAxis::Y, bezier_map)?,
            ),
            scale: {
                fn parse(r: &mut BpmList, opt: &Option<Vec<RPEEvent>>, factor: f32, bezier_map: &BezierMap) -> Result<AnimFloat> {
                    let mut res = opt
                        .as_ref()
                        .map(|it| parse_events(r, it, None, bezier_map))
                        .transpose()?
                        .unwrap_or(
                            if factor == 1. {
                                Anim::default()
                            } else {
                                Anim::fixed(1.0)
                            }
                        );
                    res.map_value(|v| v * factor);
                    Ok(res)
                }
                let image_factor = if rpe.texture == "line.png" { 1. } else { 2. / RPE_WIDTH };
                rpe.extended
                    .as_ref()
                    .map(|e| -> Result<_> {
                        Ok(AnimVector(
                            parse(
                                r,
                                &e.scale_x_events,
                                image_factor,
                                bezier_map,
                            )?,
                            parse(r, &e.scale_y_events, image_factor, bezier_map)?,
                        ))
                    })
                    .transpose()?
                    .unwrap_or(AnimVector::fixed(Vector::new(image_factor, image_factor)))
            },
        },
        color: if let Some(events) = rpe.extended.as_ref().and_then(|e| e.color_events.as_ref()) {
            parse_events(r, events, Some(WHITE), bezier_map).with_context(|| ptl!("color-events-parse-failed"))?
        } else {
            Anim::default()
        },
        ctrl_obj: RefCell::new(CtrlObject {
            alpha: parse_ctrl_events(&rpe.alpha_control, "alpha"),
            size: parse_ctrl_events(&rpe.size_control, "size"),
            pos: parse_ctrl_events(&rpe.pos_control, "pos"),
            y: parse_ctrl_events(&rpe.y_control, "y"),
            skew: parse_ctrl_events(&rpe.skew_control, "skew"),
        }),
        height,
        incline: if let Some(events) = rpe.extended.as_ref().and_then(|e| e.incline_events.as_ref()) {
            parse_events(r, events, Some(0.), bezier_map).with_context(|| ptl!("incline-events-parse-failed"))?
        } else {
            AnimFloat::default()
        },
        notes,
        kind: if rpe.texture == "line.png" {
            if let Some(events) = rpe.extended.as_ref().and_then(|e| e.paint_events.as_ref()) {
                JudgeLineKind::Paint(
                    parse_events(r, events, Some(-1.), bezier_map).with_context(|| ptl!("paint-events-parse-failed"))?,
                    RefCell::default(),
                )
            } else if let Some(extended) = rpe.extended.as_ref() {
                if let Some(events) = extended.text_events.as_ref() {
                    JudgeLineKind::Text(parse_text_events(r, events, Some(TextData::default()), bezier_map, font_cache).with_context(|| ptl!("text-events-parse-failed"))?)
                } else {
                    JudgeLineKind::Normal
                }
            } else {
                JudgeLineKind::Normal
            }
        } else if let Some(extended) = rpe.extended.as_ref() {
            if let Some(events) = extended.gif_events.as_ref() {
                let data = fs
                    .load_file(&rpe.texture)
                    .await
                    .with_context(|| ptl!("gif-load-failed", "path" => rpe.texture.clone()))?;
                // wasm 里没有 tokio 运行时，GIF 就地解；桌面端放到后台线程，别卡住主线程
                #[cfg(target_arch = "wasm32")]
                let collected: std::vec::Vec<_> = {
                    let decoder = gif::GifDecoder::new(&data[..])?;
                    decoder.into_frames().collect()
                };
                #[cfg(not(target_arch = "wasm32"))]
                let collected: std::vec::Vec<_> = tokio::spawn(async move {
                    let decoder = gif::GifDecoder::new(&data[..])?;
                    debug!("decoding gif");
                    Ok::<std::vec::Vec<_>, ImageError>(decoder.into_frames().collect())
                })
                .into_future()
                .await??;
                let frames = GifFrames::new(
                    collected
                        .into_iter()
                    .map(|frame| -> (u128, SafeTexture) {
                        let frame = frame.unwrap();
                        let delay: Duration = frame.delay().into();
                        (delay.as_millis(), SafeTexture::from(DynamicImage::ImageRgba8(frame.into_buffer())))
                    })
                    .collect(),
                );
                debug!("gif decoded");
                let events = parse_gif_events(r, events, bezier_map, &frames).with_context(|| ptl!("gif-events-parse-failed"))?;
                JudgeLineKind::TextureGif(events, frames, rpe.texture.clone())
            } else {
                if let Some(texture) = line_texture_map.get(&rpe.texture) {
                    JudgeLineKind::Texture(texture.clone(), rpe.texture.clone())
                } else {
                    let texture = SafeTexture::from(image::load_from_memory(
                        &fs.load_file(&rpe.texture)
                            .await
                            .with_context(|| ptl!("illustration-load-failed", "path" => rpe.texture.clone()))?,
                    )?)
                    .with_mipmap();
                    line_texture_map.insert(rpe.texture.clone(), texture.clone());
                    JudgeLineKind::Texture(
                        texture,
                        rpe.texture.clone(),
                    )
                }
            }
        } else {
            if let Some(texture) = line_texture_map.get(&rpe.texture) {
                JudgeLineKind::Texture(texture.clone(), rpe.texture.clone())
            } else {
                let texture = SafeTexture::from(image::load_from_memory(
                    &fs.load_file(&rpe.texture)
                        .await
                        .with_context(|| ptl!("illustration-load-failed", "path" => rpe.texture.clone()))?,
                )?)
                .with_mipmap();
                line_texture_map.insert(rpe.texture.clone(), texture.clone());
                JudgeLineKind::Texture(
                    texture,
                    rpe.texture.clone(),
                )
            }
    },
        parent: {
            let parent = rpe.parent.unwrap_or(-1);
            if parent == -1 {
                None
            } else {
                Some(parent as usize)
            }
        },
        rotate_with_parent: rpe.rotate_with_parent.unwrap_or(rpe_version >= 163),
        anchor: rpe.anchor.unwrap_or([0.5, 0.5]),
        z_index: rpe.z_order,
        depth,
        show_below: rpe.is_cover != 1,
        length: None,
        attach_ui: rpe.attach_ui,

        cache,
    })
}

fn add_bezier<T>(map: &mut BezierMap, event: &RPEEvent<T>) {
    if event.bezier != 0 {
        let p = &event.bezier_points;
        let int = |p: f32| (p * 100.).round() as i16;
        map.entry(((int(p[0]) * 100 + int(p[1])) as u16, int(p[2]), int(p[3])))
            .or_insert_with(|| Rc::new(BezierTween::new((p[0], p[1]), (p[2], p[3]))));
    }
}

fn add_text_bezier(map: &mut BezierMap, event: &RPETextEvent) {
    if event.bezier != 0 {
        let p = &event.bezier_points;
        let int = |p: f32| (p * 100.).round() as i16;
        map.entry(((int(p[0]) * 100 + int(p[1])) as u16, int(p[2]), int(p[3])))
            .or_insert_with(|| Rc::new(BezierTween::new((p[0], p[1]), (p[2], p[3]))));
    }
}

macro_rules! process_bezier {
    ($event_layer:expr, $map:expr, $($field:ident),*) => {
        $(
            for event in $event_layer.$field.iter().flatten() {
                add_bezier($map, event);
            }
        )*
    };
}

fn get_bezier_map(rpe: &RPEChart) -> BezierMap {
    let mut map = FxHashMap::default();
    for line in &rpe.judge_line_list {
        for event_layer in line.event_layers.iter().flatten() {
            process_bezier!(event_layer, &mut map, alpha_events, move_x_events, move_y_events, rotate_events);
        }
        if let Some(ext_layer) = &line.extended {
            process_bezier!(ext_layer, &mut map, paint_events, scale_x_events, scale_y_events, gif_events, incline_events, color_events);
            for event in ext_layer.text_events.iter().flatten() {
                add_text_bezier(&mut map, event);
            }
        }
    }
    map
}

pub async fn parse_rpe(source: &str, fs: &mut dyn FileSystem, extra: ChartExtra) -> Result<Chart> {
    let rpe: RPEChart = serde_json::from_str(source).with_context(|| ptl!("json-parse-failed"))?;
    let bezier_map = get_bezier_map(&rpe);
    let block_area_list = rpe.block_area_list;
    // 层表要先于噪域解析：噪域只记 `layerId`，归到第几层由这张表决定。
    let noise_layers = crate::core::NoiseLayers::parse(rpe.noise_area_layers.as_deref());
    let ignore_triple_inversion = rpe
        .noise_area_options
        .as_ref()
        .and_then(|options| options.get("ignoreTripleInversion"))
        .and_then(|value| value.as_bool())
        .unwrap_or(false);
    let bpm_list = rpe.bpm_list;
    let mut r = BpmList::new(bpm_list.clone().into_iter().map(|it| (it.start_time.beats(), it.bpm)).collect());
    fn vec<T>(v: &Option<Vec<T>>) -> impl Iterator<Item = &T> {
        v.iter().flat_map(|it| it.iter())
    }
    let mut hitsounds = FxHashMap::default();
    #[rustfmt::skip]
    let max_time = *rpe
        .judge_line_list
        .iter()
        .map(|line| {
            line.notes.as_ref().map(|notes| {
                notes
                    .iter()
                    .map(|note| r.time(&note.end_time).not_nan())
                    .max()
                    .unwrap_or_default()
            }).unwrap_or_default().max(
                line.event_layers.iter().filter_map(|it| it.as_ref().map(|layer| {
                    vec(&layer.alpha_events)
                        .chain(vec(&layer.move_x_events))
                        .chain(vec(&layer.move_y_events))
                        .chain(vec(&layer.rotate_events))
                        .map(|it| r.time(&it.end_time).not_nan())
                        .max().unwrap_or_default()
                })).max().unwrap_or_default()
            ).max(
                line.extended.as_ref().map(|e| {
                    vec(&e.scale_x_events)
                        .chain(vec(&e.scale_y_events))
                        .map(|it| r.time(&it.end_time).not_nan())
                        .max().unwrap_or_default()
                        .max(vec(&e.text_events).map(|it| r.time(&it.end_time).not_nan()).max().unwrap_or_default())
                }).unwrap_or_default()
            )
        })
        .max().unwrap_or_default() + 1.;
    // don't want to add a whole crate for a mere join_all...
    let mut lines = Vec::with_capacity(rpe.judge_line_list.len());
    let mut font_cache: HashMap<String, usize> = HashMap::new();
    let mut fonts: Vec<RefCell<TextPainter>> = Vec::new();
    let rpe_version = rpe.meta.rpe_version;
    let mut z_orders: Vec<i32> = rpe.judge_line_list.iter().map(|line| line.z_order).collect();
    z_orders.sort_unstable();
    z_orders.dedup();
    let z_count = z_orders.len().max(1) as f32;
    for (id, line) in rpe.judge_line_list.into_iter().enumerate() {
        let name = line.name.clone();
        let precedence = z_orders.iter().position(|&z| z == line.z_order).unwrap_or(0) as f32 / z_count;
        let depth = line.z_index.unwrap_or(2. + precedence);
        lines.push(
            parse_judge_line(bpm_list.clone(), line, max_time, fs, &bezier_map, &mut hitsounds, &mut font_cache, &mut fonts, rpe_version, depth)
                .await
                .with_context(move || ptl!("judge-line-location-name", "jlid" => id, "name" => name))?,
        );
    }
    process_lines(&mut lines);
    let mut chart = Chart::new(rpe.meta.offset as f64 / 1000.0, lines, r, ChartSettings::default(), extra, hitsounds, fonts);
    // 噪域：`blockAreaList` 里可能混着两套字段的条目 —— rpe-next v220（`bottomLeft` /
    // `topRight`，时间单位是全局 beat、坐标是 RPE 画布单位）与本仓库原生的百分比块
    //（`bottomLeftPercentage` / `topRightPercentage`，时间单位是秒）。逐条判别后分别解析。
    if let Some(list) = block_area_list {
        let mut native = Vec::new();
        let mut next = Vec::new();
        for value in list {
            let is_next = crate::core::is_next_block_area(&value);
            let is_native = crate::core::is_native_block_area(&value);
            match (is_next, is_native) {
                // 两套坐标字段都带说明这条数据本身有问题，两边都不收。
                (true, true) => tracing::warn!("blockAreaList: 噪域条目同时带了原生与 rpe-next 两套字段，已忽略"),
                (true, false) => next.push(value),
                // 认不出的条目照样交给原生解析器，它解析不出来就自己跳过（与改造前一致）。
                (false, _) => native.push(value),
            }
        }
        let mut block_areas = crate::core::parse_block_areas(Some(&serde_json::Value::Array(native)));
        chart.block_groups = crate::core::group_block_areas(&mut block_areas);
        chart.block_areas = block_areas;
        if !next.is_empty() {
            // 这条换算要**原始 bpm**：判定线自己的 BPM 是除过 `bpmFactor` 的，噪域不能用那份。
            match crate::core::NextTempo::new(bpm_list.iter().map(|it| (it.start_time.beats(), it.bpm))) {
                Ok(tempo) => {
                    let mut areas = crate::core::parse_next_block_areas(&next, &tempo);
                    crate::core::assign_next_layers(&mut areas, &noise_layers);
                    chart.next_block_areas = areas;
                }
                Err(error) => tracing::warn!("blockAreaList: BPMList 无法用于 rpe-next 噪域，已忽略：{error:#}"),
            }
        }
    }
    chart.next_noise_layers = noise_layers.into_layers();
    if !chart.next_block_areas.is_empty() {
        for layer in &chart.next_noise_layers {
            let skin = match crate::core::block_area::skin::Skin::load(layer, fs).await {
                Ok(Some(skin)) => {
                    tracing::info!(layer = %layer.id, skin = ?layer.skin, "Loaded RPEN noise skin");
                    Some(skin)
                }
                Ok(None) => None,
                Err(error) => {
                    tracing::warn!(layer = %layer.id, %error, "RPEN noise skin could not load; using the native material");
                    None
                }
            };
            chart.noise_skins.push(skin.map(|mut skin| {
                skin.time_offset = chart.offset;
                skin
            }));
        }
    }
    // v230 的层模型与 `noiseAreaOptions.ignoreTripleInversion` 都改成「恰好一次反转才算减掉覆盖」，
    // 三次反转不再翻回去（参考实现的 `rpen::features`）。旧谱面保持奇偶规则。
    chart.next_single_inversion = ignore_triple_inversion
        || (rpe.meta.rpe_version >= 230 && !chart.next_block_areas.is_empty())
        || rpe.noise_area_layers.as_ref().is_some_and(|layers| !layers.is_empty());
    Ok(chart)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// rpe-next 的 UI 列表里没有 `dif`，右下角那一格叫 `level`。这一条解析不了就会让整张谱面
    /// 报 `unknown variant 'level'`（枚举见 [`UIElement`]）。
    #[test]
    fn attach_ui_accepts_level() {
        let json = r#"{
            "META": {"RPEVersion": 230, "offset": 0},
            "BPMList": [{"startTime": [0, 0, 1], "bpm": 120.0}],
            "judgeLineList": [{"Name": "ui", "Texture": "line.png", "eventLayers": [], "isCover": 0, "attachUI": "level"}]
        }"#;
        let chart: RPEChart = serde_json::from_str(json).unwrap();
        assert!(matches!(chart.judge_line_list[0].attach_ui, Some(UIElement::Level)));
    }

    /// `noiseAreaLayers` / `noiseAreaOptions` 要原样收进解析器（不做校验，交给 `NoiseLayers::parse`）。
    #[test]
    fn noise_layer_fields_are_kept() {
        let json = r#"{
            "META": {"RPEVersion": 230, "offset": 0},
            "BPMList": [{"startTime": [0, 0, 1], "bpm": 120.0}],
            "judgeLineList": [],
            "noiseAreaLayers": [{"id": "main", "name": "默认层", "skin": "shader/NoiseField-builtin", "channel": "normal"}],
            "noiseAreaOptions": {"ignoreTripleInversion": true}
        }"#;
        let chart: RPEChart = serde_json::from_str(json).unwrap();
        let layers = chart.noise_area_layers.as_deref().unwrap();
        assert_eq!(layers.len(), 1);
        assert_eq!(layers[0]["id"], "main");
        assert_eq!(chart.noise_area_options.unwrap()["ignoreTripleInversion"], true);
    }

    /// 带 `trajectory` 的位移事件要变成采样关键帧（而不是首尾两点），两个轴都从轨迹取。
    #[test]
    fn trajectory_events_become_sampled_keyframes() {
        let mut bpm = BpmList::new(vec![(0., 120.)]);
        let layer: RPEEventLayer = serde_json::from_str(
            r#"{"moveXEvents": [{
                "startTime": [0, 0, 1], "endTime": [2, 0, 1], "start": 0, "end": 0,
                "trajectory": {"version": 1, "options": {"xExpression": "100*t", "yExpression": "-100*t"}}
            }]}"#,
        )
        .unwrap();
        let bezier_map = BezierMap::default();
        let x = layer_axis_events(&mut bpm, &layer, layer.move_x_events.as_deref().unwrap(), MoveAxis::X, &bezier_map).unwrap();
        // y 轴没有自己的事件，但轨迹照样决定它。
        let y = layer_axis_events(&mut bpm, &layer, &[], MoveAxis::Y, &bezier_map).unwrap();
        assert!(x.keyframes.len() > 100, "{}", x.keyframes.len());
        let mut x = x;
        let mut y = y;
        x.set_time(0.5);
        y.set_time(0.5);
        // 120 BPM 下两个拍是 1 秒，中点是 t = 0.5。
        assert!((x.now() - 50.).abs() < 0.5, "x = {}", x.now());
        assert!((y.now() + 50.).abs() < 0.5, "y = {}", y.now());
    }

    /// `inst` 在谱面里写成 0/1（RPE 导出的就是这个），解析时不能当布尔失败；
    /// 写成 1 时轨迹只出一个值，落在事件开始的那一刻。
    #[test]
    fn inst_is_a_number_and_freezes_the_trajectory() {
        let mut bpm = BpmList::new(vec![(0., 120.)]);
        let layer: RPEEventLayer = serde_json::from_str(
            r#"{"moveXEvents": [{
                "startTime": [0, 0, 1], "endTime": [2, 0, 1], "start": 0, "end": 0, "inst": 1,
                "trajectory": {"version": 1, "options": {"xExpression": "100*t", "yExpression": "0"}}
            }]}"#,
        )
        .unwrap();
        let bezier_map = BezierMap::default();
        let x = layer_axis_events(&mut bpm, &layer, layer.move_x_events.as_deref().unwrap(), MoveAxis::X, &bezier_map).unwrap();
        assert_eq!(x.keyframes.len(), 1, "{:?}", x.keyframes.first().map(|it| it.time));
        let mut x = x;
        x.set_time(1.);
        // 瞬时事件固定在 `domain` 起点，所以时间推进到中间也还是起点的值。
        assert!(x.now().abs() < 1e-3, "x = {}", x.now());
    }

    /// 切线旋转的轨迹同时驱动旋转轴；不带旋转的轨迹不碰 `rotateEvents`。
    #[test]
    fn trajectory_rotation_reaches_the_rotation_axis() {
        let mut bpm = BpmList::new(vec![(0., 120.)]);
        let layer: RPEEventLayer = serde_json::from_str(
            r#"{"moveXEvents": [{
                "startTime": [0, 0, 1], "endTime": [2, 0, 1], "start": 0, "end": 0,
                "trajectory": {"version": 1, "options": {
                    "xExpression": "200*cos(2*pi*t)", "yExpression": "200*sin(2*pi*t)", "tangentRotation": true
                }}
            }]}"#,
        )
        .unwrap();
        let bezier_map = BezierMap::default();
        let rotation = parse_axis_events(&mut bpm, std::slice::from_ref(&layer), MoveAxis::Rotation, &bezier_map).unwrap();
        assert!(rotation.keyframes.len() > 100, "{}", rotation.keyframes.len());
        let mut rotation = rotation;
        rotation.set_time(0.);
        // 逆时针走圆，起点切线朝 -y（轨迹给 -90°），再乘上 RPE 旋转的 -1 系数。
        assert!((rotation.now() - 90.).abs() < 1., "{}", rotation.now());
    }
}
