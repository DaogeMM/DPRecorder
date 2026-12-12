//! Rizline 谱面（`chart.json`）的解析：把 Rizline 的数据构造成 DPS 的 [`Chart`]。
//!
//! # 两套画面
//!
//! - **Phi 样式**（`chart.lines`，本文件产出的唯一一套）：一根固定在屏幕下方 75% 处的判定线，
//!   按键按谱面自己的横向坐标等比摊到整屏，纵向按 Phigros 纯配置谱面那套常数流速落下来，
//!   键型照旧是 TAP（`Click`）/ HOLD（`Hold`）/ DRAG（`Drag`）。不画 Rizline 的演出线、
//!   不做 Riztime —— 判定线之外的画面全交给 DPS 自己（HUD、背景、判定特效）。
//!   渲染配置的 `rizline_phi_style` 打开时走这一套。
//! - **Rizline 原生**（[`crate::rizline`]）：原始 `chart.json` 一并挂到 `chart.rizline` 上，
//!   由移植的管线把判定线、按键与演出全部自己画出来，这时 `chart.lines` 不参与绘制，
//!   只留判定与进度条用。
//!
//! # 坐标
//!
//! Rizline 的 `xPosition` 以半屏宽为 1，每条线还各自挂在某块画布上（`canvasMoves` 的
//! `xPositionKeyPoints` 是画布的横向位移）。这里把 `xPosition + canvasX` 当作按键的横向原始
//! 值，收齐全谱按键之后按最小 / 最大值**统一**缩放（等比，相对间距不变）摊到
//! `[-PHI_FILL, PHI_FILL]` —— 不管谱面自己用多宽的坐标，按键都铺满横屏。
//!
//! 纵向用 Phigros 纯配置谱面那一份积分：`height(t) = t * speed / HEIGHT_RATIO`
//! （见 [`crate::core::pure_config`]）。判定线用同一个积分，所以判定时刻按键正好落在线上。
//!
//! Rizline 的 `tick` 就是拍，秒数由 BPM 与 `bpmShifts` 换（[`Clock`]）；`floorPosition`
//! 与相机的缩放 / 位移在 Phi 样式里都不参与几何 —— 那一套只对原生画面有意义。

use crate::{
    core::{
        Anim, AnimFloat, AnimFloatF64, AnimVector, BpmList, Chart, ChartExtra, ChartSettings, JudgeLine, JudgeLineCache,
        JudgeLineKind, Note, NoteKind, Object,
        pure_config::{height_at, speed_curve},
    },
    judge::{HitSound, JudgeStatus},
    parse::process_lines,
};
use anyhow::{Context, Result};
use rustc_hash::FxHashMap;
use serde::Deserialize;
use std::cell::RefCell;
use tracing::warn;

/// 判定线在屏幕上往下 75% 处（与 Rizline 自己的判定线同一高度）。DPS 的世界坐标里
/// `y = -1` 是屏幕底边、`y = +1` 是顶边，所以这里是 `-0.5`。
const JUDGE_Y: f64 = -0.5;
/// Phi 样式的流速（倍）。与纯配置谱面的默认流速一致，谱面选项里的 `speed` 再乘上去。
const PHI_SPEED: f64 = 2.8;
/// 按键横向摊开到的半宽：`0.92` 差不多顶到屏幕两边，还留一点缝。
const PHI_FILL: f64 = 0.92;

// ---------------------------------------------------------------------------
// 曲线
// ---------------------------------------------------------------------------

/// 一条「时间 → 数值」的曲线：`ease` 是 Rizline 的缓动编号，挂在区间左端点上。
#[derive(Clone, Default)]
struct Curve {
    kfs: Vec<(f64, f64, u8)>,
}

impl Curve {
    fn new(mut kfs: Vec<(f64, f64, u8)>) -> Self {
        kfs.sort_by(|a, b| a.0.total_cmp(&b.0));
        kfs.dedup_by(|a, b| a.0 == b.0);
        Self { kfs }
    }

    /// 曲线在 `time` 处的值；区间两侧取端点值。
    fn at(&self, time: f64) -> f64 {
        let Some(first) = self.kfs.first() else { return 0. };
        if time <= first.0 {
            return first.1;
        }
        let index = match self.kfs.binary_search_by(|it| it.0.total_cmp(&time)) {
            Ok(index) => return self.kfs[index].1,
            Err(index) => index - 1,
        };
        let prev = &self.kfs[index];
        let Some(next) = self.kfs.get(index + 1) else {
            return prev.1;
        };
        let span = next.0 - prev.0;
        if span <= 1e-9 {
            return next.1;
        }
        prev.1 + (next.1 - prev.1) * ease(prev.2, (time - prev.0) / span)
    }
}

/// Rizline 的缓动编号：0 = 线性，1~12 依次是 Quad / Cubic / Quart / Quint 的 In / Out / InOut，
/// 13 是「保持到点」、14 是「立刻跳到末值」，15/16 是 Circ 的 In / Out，17/18 是 Sine 的 In / Out。
fn ease(kind: u8, t: f64) -> f64 {
    let t = t.clamp(0., 1.);
    match kind {
        1 => t * t,
        2 => 1. - (1. - t) * (1. - t),
        3 => {
            if t < 0.5 {
                2. * t * t
            } else {
                1. - (-2. * t + 2.).powi(2) / 2.
            }
        }
        4 => t.powi(3),
        5 => 1. - (1. - t).powi(3),
        6 => {
            if t < 0.5 {
                4. * t.powi(3)
            } else {
                1. - (-2. * t + 2.).powi(3) / 2.
            }
        }
        7 => t.powi(4),
        8 => 1. - (1. - t).powi(4),
        9 => {
            if t < 0.5 {
                8. * t.powi(4)
            } else {
                1. - (-2. * t + 2.).powi(4) / 2.
            }
        }
        10 => t.powi(5),
        11 => 1. - (1. - t).powi(5),
        12 => {
            if t < 0.5 {
                16. * t.powi(5)
            } else {
                1. - (-2. * t + 2.).powi(5) / 2.
            }
        }
        13 => 0.,
        14 => 1.,
        15 => 1. - (1. - t * t).sqrt(),
        16 => (1. - (1. - t).powi(2)).sqrt(),
        17 => (t * std::f64::consts::FRAC_PI_2).sin(),
        18 => 1. - (t * std::f64::consts::FRAC_PI_2).cos(),
        _ => t,
    }
}

// ---------------------------------------------------------------------------
// 拍号
// ---------------------------------------------------------------------------

/// Rizline 的拍号表：tick（拍）→ 秒。
#[derive(Clone)]
struct Clock {
    bpm: f64,
    /// `(tick, 倍率)`：倍率乘在 `bpm` 上，按时间升序。
    shifts: Vec<(f64, f64)>,
}

impl Clock {
    fn new(bpm: f64, mut shifts: Vec<(f64, f64)>) -> Self {
        let bpm = if bpm.is_finite() && bpm > 0. {
            bpm
        } else {
            warn!("Rizline: 非法 BPM {bpm}，按 120 处理");
            120.
        };
        shifts.sort_by(|a, b| a.0.total_cmp(&b.0));
        for shift in &mut shifts {
            if !(shift.1.is_finite() && shift.1 > 0.) {
                shift.1 = 1.;
            }
        }
        if shifts.first().is_none_or(|it| it.0 > 0.) {
            shifts.insert(0, (0., 1.));
        }
        Self { bpm, shifts }
    }

    fn multiplier_at(&self, tick: f64) -> f64 {
        let index = match self.shifts.binary_search_by(|it| it.0.total_cmp(&tick)) {
            Ok(index) => index,
            Err(index) => index.saturating_sub(1),
        };
        self.shifts.get(index).map_or(1., |it| it.1)
    }

    /// 每拍多少秒。
    fn seconds_per_tick(&self, tick: f64) -> f64 {
        60. / (self.bpm * self.multiplier_at(tick))
    }

    fn seconds_at(&self, tick: f64) -> f64 {
        let mut seconds = 0.;
        let mut cursor = 0.;
        for &(start, _) in self.shifts.iter().skip(1) {
            if tick <= start {
                break;
            }
            seconds += (start - cursor) * self.seconds_per_tick(cursor);
            cursor = start;
        }
        seconds + (tick - cursor) * self.seconds_per_tick(cursor)
    }
}

// ---------------------------------------------------------------------------
// chart.json
// ---------------------------------------------------------------------------

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct RzlPoint {
    time: f64,
    #[serde(default)]
    x_position: f64,
    #[serde(default)]
    ease_type: u8,
    #[serde(default)]
    canvas_index: usize,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct RzlNote {
    #[serde(rename = "type")]
    kind: u8,
    time: f64,
    /// 长按的 `[结束 tick, ?, 结束 floorPosition]`；点按 / 拖动为空数组。
    #[serde(default)]
    other_informations: Vec<f64>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct RzlLine {
    #[serde(default)]
    line_points: Vec<RzlPoint>,
    #[serde(default)]
    notes: Vec<RzlNote>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct RzlKeyPoint {
    time: f64,
    #[serde(default)]
    value: f64,
    #[serde(default)]
    ease_type: u8,
}

#[derive(Deserialize, Default)]
#[serde(rename_all = "camelCase")]
struct RzlCanvas {
    #[serde(default)]
    index: usize,
    #[serde(default)]
    x_position_key_points: Vec<RzlKeyPoint>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct RzlBpmShift {
    time: f64,
    #[serde(default = "one")]
    value: f64,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct RzlChart {
    #[serde(rename = "bPM", default = "one_twenty")]
    bpm: f64,
    #[serde(default)]
    bpm_shifts: Vec<RzlBpmShift>,
    #[serde(default)]
    lines: Vec<RzlLine>,
    #[serde(default)]
    canvas_moves: Vec<RzlCanvas>,
}

fn one() -> f64 {
    1.
}

fn one_twenty() -> f64 {
    120.
}

/// 解析选项。
#[derive(Clone, Copy, Debug)]
pub struct RizlineOptions {
    /// 流速倍率，1 = 原速；乘在 [`PHI_SPEED`] 上。
    pub speed: f64,
    /// 谱面偏移（秒）。
    pub offset: f64,
}

impl Default for RizlineOptions {
    fn default() -> Self {
        Self { speed: 1., offset: 0. }
    }
}

fn x_curve(points: &[RzlPoint]) -> Curve {
    Curve::new(points.iter().map(|it| (it.time, it.x_position, it.ease_type)).collect())
}

fn key_curve(points: &[RzlKeyPoint]) -> Curve {
    Curve::new(points.iter().map(|it| (it.time, it.value, it.ease_type)).collect())
}

/// `tick` 时刻这条 Rizline 线落在哪块画布上（`linePoints` 可以中途换画布）。
fn canvas_at(points: &[RzlPoint], tick: f64) -> usize {
    points
        .iter()
        .rev()
        .find(|it| it.time <= tick)
        .or_else(|| points.first())
        .map_or(0, |it| it.canvas_index)
}

fn make_line(height: AnimFloatF64, notes: Vec<Note>) -> JudgeLine {
    let mut notes = notes;
    let cache = JudgeLineCache::new(&mut notes);
    JudgeLine {
        object: Object {
            alpha: AnimFloat::fixed(1.),
            translation: AnimVector(AnimFloat::fixed(0.), AnimFloat::fixed(JUDGE_Y as f32)),
            rotation: AnimFloat::fixed(0.),
            scale: AnimVector(AnimFloat::fixed(1.), AnimFloat::fixed(1.)),
        },
        // 空颜色动画 ⇒ 用配置里的判定线颜色，与谱面里没写颜色事件的判定线一致。
        color: Anim::default(),
        ctrl_obj: RefCell::default(),
        kind: JudgeLineKind::Normal,
        height,
        incline: AnimFloat::default(),
        notes,
        parent: None,
        rotate_with_parent: false,
        anchor: [0.5, 0.5],
        z_index: 0,
        show_below: false,
        length: None,
        attach_ui: None,
        cache,
    }
}

fn make_note(kind: NoteKind, time: f64, height: f64, x: f32) -> Note {
    Note {
        object: Object {
            alpha: AnimFloat::fixed(1.),
            translation: AnimVector(AnimFloat::fixed(x), AnimFloat::fixed(0.)),
            rotation: AnimFloat::default(),
            scale: AnimVector(AnimFloat::fixed(1.), AnimFloat::fixed(1.)),
        },
        hitsound: HitSound::default_from_kind(&kind),
        kind,
        time,
        height,
        speed: 1.,
        above: true,
        multiple_hint: false,
        fake: false,
        judge: JudgeStatus::NotJudged,
        judge_scale: 1.,
        color: Anim::default(),
        hit_fx_color: Anim::default(),
        protected: false,
        hidden: false,
        pure_config_noise: false,
        water: Default::default(),
        lava: Default::default(),
        rotary_arc: None,
        hold_path: None,
    }
}

/// 解析 `chart.json`，构造成 Phi 样式的 [`Chart`]。
pub fn parse_rizline(bytes: &[u8], extra: ChartExtra, options: RizlineOptions) -> Result<Chart> {
    let bytes = bytes.strip_prefix(&[0xEF, 0xBB, 0xBF]).unwrap_or(bytes);
    let raw: RzlChart = serde_json::from_slice(bytes).context("Rizline: chart.json 解析失败")?;

    let speed = if options.speed.is_finite() && options.speed > 0. { options.speed } else { 1. };
    let flow = PHI_SPEED * speed;
    let clock = Clock::new(raw.bpm, raw.bpm_shifts.iter().map(|it| (it.time, it.value)).collect());

    // 谱面跨度（tick）：最后一条 linePoint、最后一颗按键与长按尾端里最晚的那个。
    let mut chart_end = 0f64;
    for line in &raw.lines {
        for point in &line.line_points {
            chart_end = chart_end.max(point.time);
        }
        for note in &line.notes {
            chart_end = chart_end.max(note.time);
            if let Some(&end) = note.other_informations.first() {
                chart_end = chart_end.max(end);
            }
        }
    }
    let chart_end = chart_end.max(1.);
    let end_time = clock.seconds_at(chart_end).max(1.);

    // 画布的横向位移曲线。
    let canvas_count = raw
        .canvas_moves
        .iter()
        .map(|it| it.index + 1)
        .chain(raw.lines.iter().flat_map(|it| it.line_points.iter().map(|it| it.canvas_index + 1)))
        .max()
        .unwrap_or(0)
        .max(1);
    let canvas_x: Vec<Curve> = (0..canvas_count)
        .map(|index| {
            raw.canvas_moves
                .iter()
                .find(|it| it.index == index)
                .map_or_else(Curve::default, |it| key_curve(&it.x_position_key_points))
        })
        .collect();

    // 先把按键的横向原始值收齐，再统一摊开到整屏。
    struct Pending {
        time: f64,
        kind: u8,
        raw_x: f64,
        end_tick: Option<f64>,
    }
    let mut pending: Vec<Pending> = Vec::with_capacity(raw.lines.iter().map(|it| it.notes.len()).sum());
    for line in &raw.lines {
        if line.line_points.is_empty() {
            continue;
        }
        let x = x_curve(&line.line_points);
        for note in &line.notes {
            let canvas = canvas_at(&line.line_points, note.time).min(canvas_count - 1);
            let raw_x = x.at(note.time) + canvas_x.get(canvas).map_or(0., |it| it.at(note.time));
            pending.push(Pending {
                time: clock.seconds_at(note.time),
                kind: note.kind,
                raw_x,
                end_tick: note.other_informations.first().copied(),
            });
        }
    }

    let (center, factor) = if pending.is_empty() {
        (0., 0.)
    } else {
        let min = pending.iter().map(|it| it.raw_x).fold(f64::INFINITY, f64::min);
        let max = pending.iter().map(|it| it.raw_x).fold(f64::NEG_INFINITY, f64::max);
        let half = ((max - min) / 2.).max(1e-6);
        ((min + max) / 2., PHI_FILL / half)
    };

    let mut notes: Vec<Note> = Vec::with_capacity(pending.len());
    for it in &pending {
        let x = ((it.raw_x - center) * factor) as f32;
        let height = height_at(it.time, flow);
        let kind = match it.kind {
            // 长按
            2 => match it.end_tick {
                Some(end_tick) => {
                    let end = clock.seconds_at(end_tick).max(it.time + 1e-3);
                    NoteKind::Hold { end_time: end, end_height: height_at(end, flow), end_speed: Some(flow) }
                }
                None => {
                    warn!("Rizline: 长按缺少结束时间，按 Tap 处理（tick {}）", it.time);
                    NoteKind::Click
                }
            },
            // 拖动（Catch）
            1 => NoteKind::Drag,
            _ => NoteKind::Click,
        };
        notes.push(make_note(kind, it.time, height, x));
    }
    notes.sort_by(|a, b| a.time.total_cmp(&b.time));

    let mut lines = vec![make_line(speed_curve(end_time, flow), notes)];
    process_lines(&mut lines);

    let bpm_list = BpmList::new(clock.shifts.iter().map(|it| (it.0, clock.bpm * it.1)).collect());
    let mut chart = Chart::new(options.offset, lines, bpm_list, ChartSettings::default(), extra, FxHashMap::default(), Vec::new());
    // 原始 `chart.json` 一并带上：渲染配置要走 Rizline 原生画面时由 [`crate::rizline`] 照着它画。
    chart.rizline = std::str::from_utf8(bytes)
        .ok()
        .and_then(|json| crate::rizline::Chart::from_json(json).ok());
    Ok(chart)
}
