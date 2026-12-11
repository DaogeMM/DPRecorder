//! Rizline 谱面（`chart.json` + `info`）→ Phigros 谱面包。
//!
//! 版式与 `pjsk.rs` 一致：读包 → 探明能转的谱面 → 折成一张 PEC + 一份 `info.yml`。
//! 谱面本身的两处差异决定了这个文件的结构：
//!
//! - **时间就是拍**。Rizline 的 `time` / `endTime` 直接是拍数，不像 PJSK 那样要按 tick 折算，
//!   于是整条链路上不用再乘除拍速，`bp` 只用把 BPM 变化点照抄进去。
//! - **音符没有横向坐标**。每个音符只写「哪一拍、在哪条判定线上」，横坐标由判定线的
//!   `xPosition` 关键帧、它所在画布的 `xPositionKeyPoints`、相机的缩放与横移合成（见 [`x_at`]）：
//!   三条互不相干的曲线，缓动各按自己关键帧上的 `easeType` 走。
//!   这个横坐标取的是**音符自己那一拍**的值，落下过程中不随判定线移动，所以一列音符会摊成原谱
//!   的缓动曲线（见 [`Note`]）；长按例外：判定之后条身跟着线平移。
//! - **下落速度随画布变**。音符的高度是「它自己的地面位置 − 画布累计的地面位置」，画布的
//!   `speedKeyPoints` 给出累计曲线（见 [`Fall`]），节奏一变同一块画布上的音符间距就变。
//!   PEC 的每条线只有一条 `cv` 曲线，所以一条源判定线要按画布拆成几条 PEC 线（见 [`Track`]）。

use std::collections::HashMap;
use std::path::{Path, PathBuf};

use anyhow::{bail, Context, Result};
use serde::{Deserialize, Serialize};

// ---------------------------------------------------------------- 对外接口

/// 页面上的排版参数。字段与 PJSK 那一页同名同义。
#[derive(Clone, Copy, Debug, Deserialize, Serialize)]
#[serde(default)]
pub struct Options {
    /// 判定线高度（0 是屏幕下缘、1 是上缘）
    pub line_y: f32,
    /// 下落速度倍数：1 = 照 Rizline 各画布自己的滚速，越大音符来得越快
    pub speed: f64,
    /// 按键宽度倍数（1 = 按键贴图的原始宽度）
    pub width: f64,
    /// 黄键（Catch）再乘一次宽度
    pub drag_width: f64,
    /// 难度定数，0 表示用谱面包里 `info` 的 `diff`
    pub level: f32,
    /// 音频偏移（毫秒），正数让音乐比谱面晚
    pub delay: f64,
}

impl Default for Options {
    fn default() -> Self {
        Self { line_y: 0.12, speed: 2.7, width: 1.0, drag_width: 1.0, level: 0.0, delay: 0.0 }
    }
}

/// 谱面包里的一张谱面，喂给页面的表格。
#[derive(Clone, Debug, Serialize)]
pub struct Entry {
    pub index: usize,
    /// 包内相对路径（`chart.json` 或 `IN/chart.json`）
    pub file: String,
    pub title: String,
    pub artist: String,
    pub charter: String,
    /// 难度标签；Rizline 的谱面里通常没有，用包内文件夹名或 `RIZ` 兜底
    pub difficulty: String,
    /// 难度定数（`info` 的 `diff`）
    pub level: f64,
    pub notes: usize,
    /// 末音符到 0 拍的秒数
    pub duration: f64,
    pub bpm: f64,
    pub audio: Option<String>,
    pub illustration: Option<String>,
}

/// 探明结果：能转哪几张、包里有哪些音频与曲绘。
#[derive(Clone, Debug, Serialize)]
pub struct Probe {
    pub charts: Vec<Entry>,
    pub audio: Vec<String>,
    pub illustration: Vec<String>,
    pub root: String,
}

/// 一次转换的产物。
#[derive(Clone, Debug)]
pub struct Output {
    /// 产物文件名（不含扩展名），`<曲名>.<难度>`
    pub name: String,
    /// 转换出来的音符数（页面回显用）
    pub notes: usize,
    /// 谱面包里的各个条目：`info.yml`、`chart.pec`、`config.toml`、音频、曲绘
    pub files: Vec<(String, Vec<u8>)>,
}

// ---------------------------------------------------------------- 中间表示

/// 音符的种类。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Kind {
    /// `type` 0：点按
    Tap,
    /// `type` 1：Catch（需要接住的那类，画成黄键）
    Catch,
    /// `type` 2：长按
    Hold,
}

/// 一个音符：拍、长按的止拍、横向位置、挂在哪条判定线上。
///
/// Rizline 的音符本身没有横坐标，它的落点由「判定的那一拍，那条判定线在哪」决定：参考实现里
/// 音符的 x 就是 `线.xPosition + 画布.x` 在**音符自己那一拍**的值，往下落的过程中不随判定线
/// 移动（`tick > info.time` 之后才改成跟着当前时刻走）。所以点按/黄键把横坐标冻结在判定那一拍，
/// 长按挂在自己那条会动的线上、判定后条身才随线平移。
#[derive(Clone, Debug)]
struct Note {
    kind: Kind,
    beat: f64,
    /// 长按的止拍；点按等于 `beat`
    end: f64,
    /// 冻结的横向位置（屏幕宽为 1，`±0.5` 是屏幕两边）；长按恒为 `0`，靠判定线带
    x: f64,
    /// 挂在哪条 PEC 判定线上：下标指向 `Parsed::lines`
    line: usize,
}

/// 谱面包里读出来的几个元数据。
#[derive(Clone, Debug, Default)]
struct Meta {
    title: String,
    artist: String,
    charter: String,
    illustrator: String,
    /// 难度标签（`info` 没写时用包内文件夹名，再没有就是 `RIZ`）
    difficulty: String,
    /// 难度定数
    level: f64,
}

/// 一条 PEC 判定线：横向轨迹，加上挂在它上面的音符按哪条曲线往下落。
///
/// Rizline 的一条源判定线可能横跨好几块画布，而每块画布的滚速曲线不一样（音符的下落快慢与
/// 间距都由它决定）；PEC 的每条线只能有一条 `cv` 曲线，所以源线要按画布拆成几条 PEC 线。
/// 点按/黄键那几条是**静止**的（`events` 为空，线恒在正中，音符各自的冻结横坐标写在音符行上）；
/// 长按各占一条会动的线，判定之后条身随线平移。
#[derive(Clone, Debug, Default)]
struct Track {
    /// 横向轨迹：写成 PEC 的 `cp` / `cm` 事件；空表示这条线不动
    events: Vec<LineEvent>,
    /// 下落曲线（每拍下落多少屏高）；`None` 表示谱面没给画布滚速，退回统一速度
    fall: Option<Fall>,
}

/// 一份谱面读出来的东西。
#[derive(Clone, Debug)]
struct Parsed {
    meta: Meta,
    /// 拍速表：`(起拍, BPM)`，按拍升序、首项一定在 0 拍
    timeline: Vec<(f64, f64)>,
    /// 音符，按开始拍升序
    notes: Vec<Note>,
    /// 判定线：每条带音符的源判定线按画布拆出来的 PEC 线
    lines: Vec<Track>,
}

impl Parsed {
    fn duration(&self) -> f64 {
        let last = self.notes.iter().map(|it| it.end).fold(0.0_f64, f64::max);
        seconds_at(&self.timeline, last)
    }
}

// ---------------------------------------------------------------- 原始 JSON

/// `chart.json` 的顶层。少了哪张表都当空表，不报错。
#[derive(Clone, Debug, Default, Deserialize)]
#[serde(default)]
struct RawChart {
    #[serde(rename = "bPM", alias = "bpm")]
    bpm: f64,
    #[serde(rename = "bpmShifts")]
    shifts: Vec<RawShift>,
    lines: Vec<RawLine>,
    #[serde(rename = "canvasMoves")]
    canvases: Vec<RawCanvas>,
    #[serde(rename = "cameraMove")]
    camera: RawCamera,
}

/// BPM 变化点：`value` 是基准 BPM（`bPM`）的倍率。
#[derive(Clone, Debug, Default, Deserialize)]
#[serde(default)]
struct RawShift {
    time: f64,
    value: f64,
    /// 变化点之间的缓动；BPM 表是逐点跳变的，这里不读
    #[serde(rename = "easeType")]
    #[allow(dead_code)]
    ease: i64,
}

/// 一条判定线。
#[derive(Clone, Debug, Default, Deserialize)]
#[serde(default)]
struct RawLine {
    #[serde(rename = "linePoints")]
    points: Vec<RawLinePoint>,
    notes: Vec<RawNote>,
}

/// 判定线的关键帧：`xPosition` 是横向位置，`canvasIndex` 是它此刻挂在哪块画布上。
#[derive(Clone, Debug, Default, Deserialize)]
#[serde(default)]
struct RawLinePoint {
    time: f64,
    #[serde(rename = "xPosition")]
    x: f64,
    #[serde(rename = "easeType")]
    ease: i64,
    #[serde(rename = "canvasIndex")]
    canvas: i64,
}

/// 一个音符。`otherInformations` 的含义随 `type` 变，长按时是
/// `[止拍, 尾部画布, 尾部地面位置]`，点按 / Catch 一般是空数组（个别谱面会残留三项，不读）。
#[derive(Clone, Debug, Default, Deserialize)]
#[serde(default)]
struct RawNote {
    #[serde(rename = "type")]
    kind: i64,
    time: f64,
    #[serde(rename = "otherInformations")]
    extra: Vec<f64>,
}

/// 一块画布：横向偏移与滚速各有一串关键帧。数组下标就是编号。
#[derive(Clone, Debug, Default, Deserialize)]
#[serde(default)]
struct RawCanvas {
    index: Option<i64>,
    #[serde(rename = "xPositionKeyPoints")]
    x: Vec<RawCanvasPoint>,
    #[serde(rename = "speedKeyPoints")]
    speed: Vec<RawSpeedPoint>,
}

/// 画布的滚速关键帧。`value` 是流速（屏高每秒），`floorPosition` 是到这一帧为止累计的下落量。
///
/// 累计量才是下落曲线的真身：它随时间是折线（关键帧之间线性），而 `value` 是折线每一段的斜率。
/// 两者在谱面里同时给出，缺失时按 `value` 积分补。
#[derive(Clone, Debug, Default, Deserialize)]
#[serde(default)]
struct RawSpeedPoint {
    time: f64,
    value: f64,
    #[serde(rename = "floorPosition")]
    floor: Option<f64>,
}

/// 相机：整体缩放与整体横移，两者各一串关键帧。
///
/// 它不挂在任何一条判定线上，而是把所有线的横坐标一起放大、再一起平移：
/// 世界横坐标 = 缩放 × (线自己 + 画布 − 相机横移)。
#[derive(Clone, Debug, Default, Deserialize)]
#[serde(default)]
struct RawCamera {
    #[serde(rename = "scaleKeyPoints")]
    scale: Vec<RawCanvasPoint>,
    #[serde(rename = "xPositionKeyPoints")]
    x: Vec<RawCanvasPoint>,
}

/// 画布关键帧。`value` 是画布的横向偏移（屏幕宽度为 1）。
#[derive(Clone, Debug, Default, Deserialize)]
#[serde(default)]
struct RawCanvasPoint {
    time: f64,
    value: f64,
    #[serde(rename = "easeType")]
    ease: i64,
}

/// 包里的 `info`（没有后缀的 JSON，第三方转换器用）或 `metadata.json`。
#[derive(Clone, Debug, Default, Deserialize)]
#[serde(default)]
struct RawInfo {
    name: String,
    #[serde(rename = "songName", alias = "title")]
    title: String,
    composer: String,
    #[serde(rename = "artist")]
    artist: String,
    charter: String,
    illustrator: String,
    #[serde(rename = "diff", alias = "level")]
    level: Option<serde_json::Value>,
    difficulty: String,
}

// ---------------------------------------------------------------- 缓动

/// Rizline 的 `easeType`（0–18）。
///
/// 13 / 14 不是曲线而是两个特例：13 保持首值到这一帧结束才跳、14 一到手就跳成末值。
/// 关键帧上的 `easeType` 描述的是「从这一帧走到下一帧」的走法，所以插值取起始帧的那个。
fn ease(kind: i64, progress: f64) -> f64 {
    let t = progress.clamp(0., 1.);
    let back = |n: i32| 1. - (1. - t).powi(n);
    let forth = |n: i32| t.powi(n);
    let both = |n: i32| {
        if t < 0.5 {
            0.5 * (2. * t).powi(n)
        } else {
            1. - 0.5 * (2. - 2. * t).powi(n)
        }
    };
    match kind {
        1 => forth(2),
        2 => back(2),
        3 => both(2),
        4 => forth(3),
        5 => back(3),
        6 => both(3),
        7 => forth(4),
        8 => back(4),
        9 => both(4),
        10 => forth(5),
        11 => back(5),
        12 => both(5),
        13 => 0.,
        14 => 1.,
        15 => 1. - (1. - t * t).max(0.).sqrt(),
        16 => (1. - (t - 1.).powi(2)).max(0.).sqrt(),
        17 => (t * std::f64::consts::FRAC_PI_2).sin(),
        18 => 1. - (t * std::f64::consts::FRAC_PI_2).cos(),
        // 0 与认不出的都按线性
        _ => t,
    }
}

/// 一段曲线：`(起点拍, 起点值, 终点拍, 终点值, 缓动)`。
type Seg = (f64, f64, f64, f64, i64);

/// 一条随拍变化的曲线：`(拍, 值, 缓动)`，按拍升序。`easeType` 描述从这一帧走到下一帧的走法。
#[derive(Clone, Debug, Default)]
struct Curve {
    frames: Vec<(f64, f64, i64)>,
}

impl Curve {
    fn new(mut frames: Vec<(f64, f64, i64)>) -> Self {
        frames.sort_by(|a, b| a.0.total_cmp(&b.0));
        Self { frames }
    }

    /// 覆盖这一拍的那一段；`beat` 正好落在关键帧上时取从这一帧开始的那段。
    ///
    /// 最后一个关键帧之后没有下一段，返回一段零长的，值就是那一帧的值。
    fn segment(&self, beat: f64) -> Option<Seg> {
        self.segment_side(beat, false)
    }

    /// [`Curve::segment`] 的偏侧版本：`left` 为真时取这一拍之前的段。
    ///
    /// 13 / 14 是在关键帧那一拍上跳变的，取「之前」的那一段才能拿到跳变前的值。
    fn segment_side(&self, beat: f64, left: bool) -> Option<Seg> {
        if self.frames.is_empty() {
            return None;
        }
        let mut at = 0;
        for (index, frame) in self.frames.iter().enumerate() {
            let passed = if left { frame.0 < beat } else { frame.0 <= beat + 1e-9 };
            if passed {
                at = index;
            } else {
                break;
            }
        }
        let (t0, v0, ease) = self.frames[at];
        match self.frames.get(at + 1) {
            Some(next) => Some((t0, v0, next.0, next.1, ease)),
            None => Some((t0, v0, t0, v0, ease)),
        }
    }

    /// 这一拍的值；超出两端就按端点值。
    fn value(&self, beat: f64) -> f64 {
        self.value_side(beat, false)
    }

    /// 这一拍的值；`left` 为真时取这一拍之前的段（关键帧那一拍还没跳过去）。
    fn value_side(&self, beat: f64, left: bool) -> f64 {
        self.segment_side(beat, left).map_or(0., |seg| seg_value(seg, beat))
    }
}

/// 段里某一拍的值。`ease` 是段起关键帧的缓动：13 整段停留在首值、14 一上来就是末值。
fn seg_value(seg: Seg, beat: f64) -> f64 {
    let (t0, v0, t1, v1, kind) = seg;
    if t1 - t0 <= 1e-9 {
        return v1;
    }
    let progress = ((beat - t0) / (t1 - t0)).clamp(0., 1.);
    // 正好落在段起这一拍：取关键帧自己的值。14 是「一到手就跳成末值」，但跳变从下一瞬间开始，
    // 关键帧那一刻仍要读出它写的值（参考实现的 find_value 先判等再插值，也是这个口径）
    if progress <= 0. {
        return v0;
    }
    v0 + (v1 - v0) * ease(kind, progress)
}

/// 相机：整体缩放与整体横移，两条曲线各按自己关键帧的 `easeType` 走。
///
/// 它不在判定线上，而是作用在所有线的最外层：世界横坐标 = 缩放 × (线 + 画布 − 横移)。
/// 空表表示谱面没装相机，缩放取 1、横移取 0。
#[derive(Clone, Debug, Default)]
struct Camera {
    scale: Curve,
    x: Curve,
}

impl Camera {
    fn build(raw: &RawCamera) -> Self {
        Self {
            scale: Curve::new(raw.scale.iter().map(|it| (it.time, it.value, it.ease)).collect()),
            x: Curve::new(raw.x.iter().map(|it| (it.time, it.value, it.ease)).collect()),
        }
    }

    fn scale(&self, beat: f64) -> f64 {
        self.scale_side(beat, false)
    }

    fn scale_side(&self, beat: f64, left: bool) -> f64 {
        if self.scale.frames.is_empty() {
            1.
        } else {
            self.scale.value_side(beat, left)
        }
    }

    fn x(&self, beat: f64) -> f64 {
        self.x_side(beat, false)
    }

    fn x_side(&self, beat: f64, left: bool) -> f64 {
        self.x.value_side(beat, left)
    }

    /// `[start, end]` 里缩放与横移是不是一直没变。
    ///
    /// 只有相机不动的段才能整段交给一条 `cm`：相机在动时世界横坐标是「相机曲线 × 线曲线」，
    /// 不是任何一条 Rizline 缓动，只能细分。
    fn still_in(&self, start: f64, end: f64) -> bool {
        let middle = (start + end) * 0.5;
        let scale = self.scale(start);
        let x = self.x(start);
        (self.scale_side(end, true) - scale).abs() <= X_TOLERANCE
            && (self.scale(middle) - scale).abs() <= X_TOLERANCE
            && (self.x_side(end, true) - x).abs() <= X_TOLERANCE
            && (self.x(middle) - x).abs() <= X_TOLERANCE
    }
}

// ---------------------------------------------------------------- 解析

/// 把 `chart.json` 折成转换要用的中间表示。
///
/// `info` 是包里的元数据（可以为空），`folder` 是谱面所在文件夹名（拿它当难度标签兜底）。
fn parse(chart: &RawChart, info: Option<&RawInfo>, folder: &str) -> Result<Parsed> {
    let timeline = build_timeline(chart);
    let canvases = build_canvases(chart);
    let camera = Camera::build(&chart.camera);
    let falls = build_falls(chart);

    let mut notes = Vec::new();
    let mut lines: Vec<Track> = Vec::new();

    for line in &chart.lines {
        // 没有关键帧的线上不会有音符；真遇上了也只会读到 0，跳过即可
        if line.points.is_empty() || line.notes.is_empty() {
            continue;
        }
        // 按画布分组：一块画布一条下落曲线（`cv` 是逐线写的）
        let mut groups: Vec<(i64, Vec<&RawNote>, Vec<&RawNote>)> = Vec::new();
        for raw in &line.notes {
            let canvas = note_canvas(line, raw, &canvases);
            let index = match groups.iter().position(|it| it.0 == canvas) {
                Some(index) => index,
                None => {
                    groups.push((canvas, Vec::new(), Vec::new()));
                    groups.len() - 1
                }
            };
            if kind_of(raw.kind) == Kind::Hold {
                groups[index].1.push(raw);
            } else {
                groups[index].2.push(raw);
            }
        }

        for (canvas, holds, others) in groups {
            let fall = falls.get(&canvas).cloned().flatten();
            // 点按/黄键：一条静止的线，音符的横坐标各自冻结在自己判定那一拍
            if !others.is_empty() {
                let id = lines.len();
                lines.push(Track { events: Vec::new(), fall: fall.clone() });
                for raw in others {
                    notes.push(Note {
                        kind: kind_of(raw.kind),
                        beat: raw.time,
                        end: note_end(raw),
                        x: x_at(line, &canvases, &camera, raw.time),
                        line: id,
                    });
                }
            }
            // 长按：一条会动的线，从最早的头部那一拍开始按原谱轨迹平移
            if !holds.is_empty() {
                let from = holds.iter().map(|it| it.time).fold(f64::MAX, f64::min);
                let to = holds.iter().map(|it| note_end(it)).fold(from, f64::max);
                let id = lines.len();
                lines.push(Track {
                    events: line_events(line, &canvases, &camera, from, to),
                    fall,
                });
                for raw in holds {
                    notes.push(Note {
                        kind: Kind::Hold,
                        beat: raw.time,
                        end: note_end(raw),
                        x: 0.,
                        line: id,
                    });
                }
            }
        }
    }
    notes.sort_by(|a, b| a.beat.total_cmp(&b.beat));

    Ok(Parsed { meta: meta_of(info, folder), timeline, notes, lines })
}

/// `type` → 音符种类；认不出的按点按处理。
fn kind_of(kind: i64) -> Kind {
    match kind {
        2 => Kind::Hold,
        1 => Kind::Catch,
        _ => Kind::Tap,
    }
}

/// 一个音符踩在哪块画布上：取它那一拍之前最后一个关键帧的 `canvasIndex`。
///
/// 长按取**尾部**画布：条身长度由尾部画布的地面位置积分决定（引擎按尾部画布的曲线算止点高度），
/// 头部与尾部跨了画布时，把它放进尾部那条 PEC 线，条身长度才对得上。
fn note_canvas(line: &RawLine, raw: &RawNote, canvases: &HashMap<i64, Curve>) -> i64 {
    if raw.kind == 2 {
        if let Some(tail) = raw.extra.get(1) {
            let id = *tail as i64;
            if canvases.contains_key(&id) {
                return id;
            }
        }
    }
    let mut canvas = 0;
    for point in &line.points {
        if point.time <= raw.time + 1e-9 {
            canvas = point.canvas;
        } else {
            break;
        }
    }
    canvas
}

/// 一个音符的止拍：长按取 `otherInformations[0]`，缺了或早于起点就当成点按。
fn note_end(raw: &RawNote) -> f64 {
    if raw.kind == 2 {
        raw.extra.first().copied().unwrap_or(raw.time).max(raw.time)
    } else {
        raw.time
    }
}

/// 某一拍的横向位置：判定线自己的 `xPosition`、画布偏移、相机缩放与横移三层叠起来的世界坐标。
///
/// 段内两端各取「自己的 `xPosition` + 自己画布此刻的偏移」，再按段起点那一帧的 `easeType` 插值，
/// 最后整段乘相机缩放、减相机横移。画布偏移按当前这一拍取，不冻结在段起点 —— 判定线的关键帧、
/// 画布的关键帧、相机的关键帧是三条独立的曲线，`easeType` 只描述线自己怎么走。
fn x_at(line: &RawLine, canvases: &HashMap<i64, Curve>, camera: &Camera, beat: f64) -> f64 {
    x_at_side(line, canvases, camera, beat, false)
}

/// [`x_at`] 的偏侧版本：`left` 为真时取这一拍之前的值（13 / 14 在关键帧那一拍上跳变）。
fn x_at_side(
    line: &RawLine,
    canvases: &HashMap<i64, Curve>,
    camera: &Camera,
    beat: f64,
    left: bool,
) -> f64 {
    let scale = camera.scale_side(beat, left);
    let shift = camera.x_side(beat, left);
    let points = &line.points;
    if points.is_empty() {
        return -scale * shift;
    }
    let (start, end, progress) = segment_at(points, beat, left);
    let offset = |index: usize| {
        canvases.get(&points[index].canvas).map_or(0., |it| it.value_side(beat, left))
    };
    let from = points[start].x + offset(start);
    let to = points[end].x + offset(end);
    // 正好落在关键帧这一拍：直接取这一帧（14 的跳变从下一瞬间开始，见 [`seg_value`]）
    let easing = if progress <= 0. { 0. } else { ease(points[start].ease, progress) };
    scale * (from + (to - from) * easing - shift)
}

/// 某一拍落在判定线的哪一段：段起下标、段止下标（最后一个关键帧之后段止就是它自己）、段内进度。
fn segment_at(points: &[RawLinePoint], beat: f64, left: bool) -> (usize, usize, f64) {
    let mut start = 0;
    for (index, point) in points.iter().enumerate() {
        let passed = if left { point.time < beat } else { point.time <= beat + 1e-9 };
        if passed {
            start = index;
        } else {
            break;
        }
    }
    let end = (start + 1).min(points.len() - 1);
    let span = points[end].time - points[start].time;
    // 同拍的两帧之间没有进度可言，按「还没开始走」算
    let progress = if end == start || span <= 1e-9 {
        0.
    } else {
        ((beat - points[start].time) / span).clamp(0., 1.)
    };
    (start, end, progress)
}

/// 转成 PEC 的一条事件。
#[derive(Clone, Copy, Debug, PartialEq)]
enum LineEvent {
    /// `cp`：把线直接挪到 `x`（跳变）
    Step { beat: f64, x: f64 },
    /// `cm`：从 `start` 到 `end` 按 `tween` 缓动到 `x`
    Tween { start: f64, end: f64, x: f64, tween: i64 },
}

/// 值相同就当作没动的阈值（屏宽）
const X_TOLERANCE: f64 = 1e-6;

/// 用线性 `cm` 逼近曲线时的容差（屏宽）：世界坐标里 1 = 一屏宽，5e-4 在 1080p 上不到 1 像素
const X_ACCURACY: f64 = 5e-4;

/// 细分最深切到 2^8 份：病态谱面也不至于把事件表撑爆
const SUBDIVIDE_DEPTH: u32 = 8;

/// Rizline 的缓动编号 → PEC 的 `tween` 编号（编号表见 [`ease`]）。
///
/// Rizline 与 PEC 的编号次序不一样，这里逐项对上；PEC 侧的编号含义见引擎的 `RPE_TWEEN_MAP`。
/// 13 / 14 没有对应：它们不是缓动，是「到点才跳」，用 `cp` 表达。12（InOutQuint）对应引擎里
/// 追加在表尾的 30 号。
fn tween_of(ease: i64) -> Option<i64> {
    Some(match ease {
        0 => 1,   // linear
        1 => 5,   // InQuad → QuadIn
        2 => 4,   // OutQuad → QuadOut
        3 => 7,   // InOutQuad → QuadInOut
        4 => 9,   // InCubic → CubicIn
        5 => 8,   // OutCubic → CubicOut
        6 => 12,  // InOutCubic → CubicInOut
        7 => 11,  // InQuart → QuartIn
        8 => 10,  // OutQuart → QuartOut
        9 => 13,  // InOutQuart → QuartInOut
        10 => 15, // InQuint → QuintIn
        11 => 14, // OutQuint → QuintOut
        12 => 30, // InOutQuint → QuintInOut（引擎表尾追加的那一项）
        13 | 14 => return None,
        15 => 19, // InCirc → CircIn
        16 => 18, // OutCirc → CircOut
        17 => 2,  // OutSine → SineOut
        18 => 3,  // InSine → SineIn
        // 和 `ease` 的兜底一致：认不出的按线性
        _ => 1,
    })
}

/// `[start, end]` 里这块画布的偏移是不是一直没动。
///
/// 画布的关键帧都在切点上，所以区间内最多只有一段；取三段采样比逐段比对简单。
fn canvas_still(canvases: &HashMap<i64, Curve>, canvas: i64, start: f64, end: f64) -> bool {
    let Some(curve) = canvases.get(&canvas) else { return true };
    let begin = curve.value(start);
    let finish = curve.value_side(end, true);
    let middle = curve.value((start + end) * 0.5);
    (begin - finish).abs() <= X_TOLERANCE && (begin - middle).abs() <= X_TOLERANCE
}

/// 这一段能不能用一条 `cm` 精确表达；能就返回该挂的缓动编号。
///
/// 只有「判定线这一段正好是它的完整一段」或者「判定线不动、画布正好是完整一段」才可能精确：
/// 子区间只是某段曲线的一部分时，再套上那一段的缓动等于让缓动在这里重新走一遍，轨迹就歪了
/// （一条 InOutQuad 会被走成好几条）。相机在动时同理，外层还乘着相机曲线，只能细分。
fn exact_tween(
    line: &RawLine,
    canvases: &HashMap<i64, Curve>,
    camera: &Camera,
    start: f64,
    end: f64,
    from: usize,
    to: usize,
) -> Option<i64> {
    if !camera.still_in(start, end) {
        return None;
    }
    let points = &line.points;
    let line_moves = (points[to].x - points[from].x).abs() > X_TOLERANCE;
    if !line_moves {
        // 线不动时位置的形状就是画布的形状，但要两端同一块画布、且这一段正好是画布的一整段
        if points[from].canvas != points[to].canvas {
            return None;
        }
        let seg = canvases.get(&points[from].canvas)?.segment((start + end) * 0.5)?;
        let spans = (seg.0 - start).abs() <= 1e-6 && (seg.2 - end).abs() <= 1e-6;
        return spans.then(|| tween_of(seg.4)).flatten();
    }
    let spans = (points[from].time - start).abs() <= 1e-6
        && (points[to].time - end).abs() <= 1e-6
        && from != to;
    if !spans {
        return None;
    }
    let line_tween = tween_of(points[from].ease)?;
    if points[from].canvas != points[to].canvas {
        // 两端各在自己的画布上：两块画布都不动时，两端的世界位置就是常量
        return (canvas_still(canvases, points[from].canvas, start, end)
            && canvas_still(canvases, points[to].canvas, start, end))
        .then_some(line_tween);
    }
    if canvas_still(canvases, points[from].canvas, start, end) {
        return Some(line_tween);
    }
    // 同一块画布也在走：只有缓动相同时，两条缓动才能合成一条
    let seg = canvases.get(&points[from].canvas)?.segment((start + end) * 0.5)?;
    let spans = (seg.0 - start).abs() <= 1e-6 && (seg.2 - end).abs() <= 1e-6;
    let canvas_tween = tween_of(seg.4)?;
    (spans && canvas_tween == line_tween).then_some(line_tween)
}

/// 用一串线性 `cm` 逼近这一小段：二分到弦与曲线的差不超过 [`X_ACCURACY`]。
///
/// 只量中点不够：两端缓动都对称时中点正好落在弦上，一条直线就把整段吞掉了。
fn subdivide(
    line: &RawLine,
    canvases: &HashMap<i64, Curve>,
    camera: &Camera,
    start: f64,
    begin: f64,
    end: f64,
    finish: f64,
    depth: u32,
    events: &mut Vec<LineEvent>,
) {
    let deviation = |fraction: f64| {
        let beat = start + (end - start) * fraction;
        let chord = begin + (finish - begin) * fraction;
        (x_at(line, canvases, camera, beat) - chord).abs()
    };
    if depth >= SUBDIVIDE_DEPTH
        || [0.25, 0.5, 0.75].iter().all(|fraction| deviation(*fraction) <= X_ACCURACY)
    {
        events.push(LineEvent::Tween { start, end, x: finish, tween: 1 });
        return;
    }
    let middle = (start + end) * 0.5;
    let mid = x_at(line, canvases, camera, middle);
    subdivide(line, canvases, camera, start, begin, middle, mid, depth + 1, events);
    subdivide(line, canvases, camera, middle, mid, end, finish, depth + 1, events);
}

/// 一条判定线在 `[from, to]` 里的横向轨迹，写成 PEC 的 `cp` / `cm` 事件。
///
/// 切点取判定线自己的关键帧、它用到的画布的关键帧、相机的关键帧，以及两端：子区间里线、画布、
/// 相机至多各有一段。子区间正好是曲线的一整段时，整段交给引擎按原缓动实时插值；只是某段的一部分、
/// 或者相机在动时，只能按 [`X_ACCURACY`] 细分成线性 `cm` —— 套原缓动会让缓动在每段上各走一遍。
/// 13 / 14 的到点跳变写成 `cp`。
fn line_events(
    line: &RawLine,
    canvases: &HashMap<i64, Curve>,
    camera: &Camera,
    from: f64,
    to: f64,
) -> Vec<LineEvent> {
    let mut events = vec![LineEvent::Step { beat: from, x: x_at(line, canvases, camera, from) }];
    if to - from <= 1e-6 {
        return events;
    }

    let mut cuts = vec![from];
    cuts.extend(line.points.iter().map(|it| it.time).filter(|beat| *beat > from && *beat < to));
    let first = segment_at(&line.points, from, false).0;
    let last = (segment_at(&line.points, to, false).0 + 1).min(line.points.len() - 1);
    let mut used: Vec<i64> = Vec::new();
    for point in &line.points[first..=last] {
        if !used.contains(&point.canvas) {
            used.push(point.canvas);
        }
    }
    for canvas in used {
        if let Some(canvas) = canvases.get(&canvas) {
            cuts.extend(
                canvas.frames.iter().map(|it| it.0).filter(|beat| *beat > from && *beat < to),
            );
        }
    }
    // 相机的关键帧也是曲线的折点：跨过它，世界横坐标的算式就换了一段
    for curve in [&camera.scale, &camera.x] {
        cuts.extend(curve.frames.iter().map(|it| it.0).filter(|beat| *beat > from && *beat < to));
    }
    cuts.push(to);
    cuts.sort_by(|a, b| a.total_cmp(b));
    cuts.dedup_by(|a, b| (*a - *b).abs() < 1e-9);

    let mut previous = x_at(line, canvases, camera, from);
    for pair in cuts.windows(2) {
        let (start, end) = (pair[0], pair[1]);
        if end - start <= 1e-6 {
            continue;
        }
        let (point, next) = {
            let (first, second, _) = segment_at(&line.points, (start + end) * 0.5, false);
            (first, second)
        };
        let begin = x_at_side(line, canvases, camera, start, false);
        if (begin - previous).abs() > X_TOLERANCE {
            events.push(LineEvent::Step { beat: start, x: begin });
        }
        // 段末取跳变之前的值：13 是「保持首值到这一帧结束才跳」，跳变由下面的 `cp` 补
        let finish = x_at_side(line, canvases, camera, end, true);
        if (finish - begin).abs() > X_TOLERANCE {
            match exact_tween(line, canvases, camera, start, end, point, next) {
                Some(tween) => events.push(LineEvent::Tween { start, end, x: finish, tween }),
                None => {
                    subdivide(line, canvases, camera, start, begin, end, finish, 0, &mut events)
                }
            }
        }
        previous = finish;
        let after = x_at_side(line, canvases, camera, end, false);
        if (after - previous).abs() > X_TOLERANCE {
            events.push(LineEvent::Step { beat: end, x: after });
            previous = after;
        }
    }
    events
}

/// 画布编号 → 横向曲线。编号优先读对象里的 `index`，没写就用数组下标。
fn build_canvases(chart: &RawChart) -> HashMap<i64, Curve> {
    let mut canvases = HashMap::with_capacity(chart.canvases.len());
    for (index, canvas) in chart.canvases.iter().enumerate() {
        let id = canvas.index.unwrap_or(index as i64);
        let track = Curve::new(canvas.x.iter().map(|it| (it.time, it.value, it.ease)).collect());
        canvases.insert(id, track);
    }
    canvases
}

/// 一块画布的下落曲线：`(拍, 地面位置)`，按拍升序，关键帧之间线性。
///
/// 地面位置就是音符离判定线多远（屏高为 1）的那个「多远」：音符的 `floorPosition` 与它的差
/// 决定高度，相邻音符的间距也是它差出来的。所以转换时只要把这条折线的斜率写成 PEC 的 `cv`，
/// 引擎按同样的斜率积分回去，音符的高度与间距就跟原谱一样。
///
/// 谱面里 `floorPosition` 与 `value`（流速）同时给出，优先用前者；全都没给时按 `value` 积分。
#[derive(Clone, Debug, Default)]
struct Fall {
    points: Vec<(f64, f64)>,
}

impl Fall {
    /// 读一块画布的滚速表；一点滚速关键帧都没有时返回 `None`（这条线退回统一速度）。
    fn build(canvas: &RawCanvas) -> Option<Self> {
        if canvas.speed.is_empty() {
            return None;
        }
        let mut frames: Vec<RawSpeedPoint> =
            canvas.speed.iter().filter(|it| it.time.is_finite()).cloned().collect();
        frames.sort_by(|a, b| a.time.total_cmp(&b.time));
        let mut points = Vec::with_capacity(frames.len() + 1);
        if frames.iter().all(|it| it.floor.is_some()) {
            points.push((0., 0.));
            points.extend(frames.iter().map(|it| (it.time, it.floor.unwrap_or(0.))));
            points.sort_by(|a, b| a.0.total_cmp(&b.0));
            points.dedup_by(|a, b| (a.0 - b.0).abs() < 1e-9);
            // 第一帧之前没有数据：按第一段的斜率往回补到 0 拍，别让高度从 0 跳一下
            if points[0].0 > 1e-6 {
                let (t0, f0) = points[0];
                let f1 = points.get(1).map_or(f0, |it| it.1);
                let t1 = points.get(1).map_or(t0, |it| it.0);
                let slope = if t1 - t0 > 1e-9 { (f1 - f0) / (t1 - t0) } else { 0. };
                points[0] = (0., f0 - slope * t0);
            }
            return Some(Self { points });
        }
        // 没有累计量：自己按流速积一遍。`value` 是「从这一帧起」的斜率
        let mut points = vec![(0., 0.)];
        let mut floor = 0.;
        let mut last_time = 0.;
        let mut last_speed = frames[0].value;
        for frame in &frames {
            if frame.time <= 1e-9 {
                last_speed = frame.value;
                continue;
            }
            floor += (frame.time - last_time) * last_speed;
            points.push((frame.time, floor));
            last_time = frame.time;
            last_speed = frame.value;
        }
        Some(Self { points })
    }

    /// 这一拍往后每一拍下落多少；超出表尾按最后一段的斜率。
    fn slope_after(&self, beat: f64) -> Option<f64> {
        for pair in self.points.windows(2) {
            let (t0, f0) = pair[0];
            let (t1, f1) = pair[1];
            if t1 - t0 <= 1e-9 || t0 > beat + 1e-9 {
                continue;
            }
            if beat < t1 {
                return Some((f1 - f0) / (t1 - t0));
            }
        }
        self.points.windows(2).rev().find_map(|pair| {
            let (t0, f0) = pair[0];
            let (t1, f1) = pair[1];
            (t1 - t0 > 1e-9).then_some((f1 - f0) / (t1 - t0))
        })
    }

    /// `[from, to]` 里每一段的 `(起拍, 斜率)`：PEC 的 `cv` 事件表，段起一拍一条。
    fn events(&self, from: f64, to: f64) -> Vec<(f64, f64)> {
        let mut events = Vec::new();
        for pair in self.points.windows(2) {
            let (t0, f0) = pair[0];
            let (t1, f1) = pair[1];
            if t1 - t0 <= 1e-9 || t1 <= from {
                continue;
            }
            if t0 >= to {
                break;
            }
            events.push((t0.max(from), (f1 - f0) / (t1 - t0)));
        }
        // 整段都在表尾之后：按最后一段的斜率补一条，别让这段音符悬在半空
        if events.is_empty() {
            if let Some(slope) = self.slope_after(from) {
                events.push((from, slope));
            }
        }
        // 斜率相同的相邻段合成一条：Rizline 的滚速表逐帧列关键帧，原样搬会把
        // `cv` 写成几十万行，而斜率没变的段对高度曲线毫无影响
        let mut merged: Vec<(f64, f64)> = Vec::with_capacity(events.len());
        for (beat, slope) in events {
            match merged.last() {
                Some((_, last)) if (slope - *last).abs() <= 1e-9 => {}
                _ => merged.push((beat, slope)),
            }
        }
        merged
    }
}

/// 画布编号 → 下落曲线。没有滚速关键帧的画布不出现在表里。
fn build_falls(chart: &RawChart) -> HashMap<i64, Option<Fall>> {
    let mut falls = HashMap::with_capacity(chart.canvases.len());
    for (index, canvas) in chart.canvases.iter().enumerate() {
        let id = canvas.index.unwrap_or(index as i64);
        falls.insert(id, Fall::build(canvas));
    }
    falls
}

/// 拍速表：`bPM` 乘上每个变化点的倍率。首项一定补在 0 拍。
fn build_timeline(chart: &RawChart) -> Vec<(f64, f64)> {
    let base = if chart.bpm > 0. { chart.bpm } else { 120. };
    let mut shifts: Vec<(f64, f64)> = chart
        .shifts
        .iter()
        .map(|it| (it.time, if it.value > 0. { base * it.value } else { base }))
        .collect();
    shifts.sort_by(|a, b| a.0.total_cmp(&b.0));
    if shifts.first().map_or(true, |it| it.0 > 1e-6) {
        shifts.insert(0, (0., base));
    }
    // 同一拍上重复的变化点只留最后一个
    let mut timeline: Vec<(f64, f64)> = Vec::with_capacity(shifts.len());
    for (time, bpm) in shifts {
        match timeline.last_mut() {
            Some(last) if (last.0 - time).abs() < 1e-6 => last.1 = bpm,
            _ => timeline.push((time, bpm)),
        }
    }
    timeline
}

/// 拍 → 秒：按拍速表分段积分。
fn seconds_at(timeline: &[(f64, f64)], beat: f64) -> f64 {
    let mut seconds = 0.;
    for (index, (start, bpm)) in timeline.iter().enumerate() {
        let end = timeline.get(index + 1).map_or(beat, |it| it.0);
        if end <= *start {
            continue;
        }
        let span = (beat.min(end) - start).max(0.);
        seconds += span * 60. / bpm;
        if beat <= end {
            break;
        }
    }
    seconds
}

/// `info` / 文件夹名 → 转换要用的元数据。
fn meta_of(info: Option<&RawInfo>, folder: &str) -> Meta {
    let info = info.cloned().unwrap_or_default();
    let title = if !info.name.trim().is_empty() {
        info.name.trim().to_owned()
    } else {
        info.title.trim().to_owned()
    };
    let artist = if info.composer.trim().is_empty() {
        info.artist.trim().to_owned()
    } else {
        info.composer.trim().to_owned()
    };
    let difficulty = if !info.difficulty.trim().is_empty() {
        info.difficulty.trim().to_ascii_uppercase()
    } else if is_difficulty_folder(folder) {
        folder.trim().to_ascii_uppercase()
    } else {
        "RIZ".to_owned()
    };
    Meta {
        title,
        artist,
        charter: info.charter.trim().to_owned(),
        illustrator: info.illustrator.trim().to_owned(),
        difficulty,
        level: info.level.as_ref().and_then(value_as_f64).unwrap_or(0.),
    }
}

/// 谱面所在文件夹名能不能当难度标签：空、`chart`、`rizline` 这类通用名不行。
fn is_difficulty_folder(folder: &str) -> bool {
    let name = folder.trim();
    !name.is_empty()
        && !matches!(name.to_ascii_lowercase().as_str(), "chart" | "rizline" | "riz" | "src")
}

/// `info` 里的定数可能是数字也可能是字符串。
fn value_as_f64(value: &serde_json::Value) -> Option<f64> {
    match value {
        serde_json::Value::Number(it) => it.as_f64(),
        serde_json::Value::String(it) => it.trim().parse().ok(),
        _ => None,
    }
}

// ---------------------------------------------------------------- PEC

/// PGR 的按键高度是「秒 × 流速 ÷ 它」，PEC 的判定线高度却是直接积分流速，两边要下落得一样快，
/// 就得把这份换算折进 `cv` 的数值里（值见 `DPS/dps/src/core.rs`）。
const HEIGHT_RATIO: f64 = 0.83175;

/// PEC 的 `cv` 数值与流速之间还隔着这一份：解析器把它除以 5.85 才是流速（见 `pec.rs` 的 `b"v"`）。
const PEC_SPEED_SCALE: f64 = 5.85;

/// Rizline 的横向位置以屏幕宽度为 1（`±0.5` 是两边），PEC 的按键坐标以 `±1` 为两边，
/// 所以写进谱面前要乘 2 —— 顺带把 `±1024` 的口径对上（解析器再除 1024）。
///
/// 原谱允许判定线与长按走到屏幕外（`x` 超出 `±0.5`），PEC 的坐标没有上下限，照写即可：
/// 出界的那一段在画面上被裁掉，与 Rizline 一致。
const X_SCALE: f64 = 2048.;

/// 谱面包根上的渲染配置：打开「拉伸按键优化」，Catch（黄键）保持不透明。
///
/// PEC 没有逐键开关，只能靠谱面自带的 `config.toml`；键名与 `RenderConfig` 的 camelCase
/// 字段一致（见 `chart_config.rs` 的白名单）。透明度两项写 1 是显式的：PJSK 转谱会把
/// 黄键压到 0.6，Rizline 的谱面按原样画才不显灰。
const CHART_CONFIG: &str = "noteSplitStretch = true\ndragAlpha = 1\nhitFxAlphaDrag = 1\n";

/// 折成 PEC：每条 PEC 判定线各写一条自己的横向轨迹与下落曲线，音符贴在线上（横坐标 0）。
fn build_pec(parsed: &Parsed, filler_sec: f64, options: &Options) -> String {
    let line_y = options.line_y.clamp(0., 1.) as f64;
    let speed = options.speed.max(0.01);
    let width = options.width.max(0.01);
    let drag_width = options.drag_width.max(0.05);

    // 第一行是音频偏移（毫秒）：解析器按 `值 / 1000 - 0.15` 折成谱面偏移，所以写
    // `(filler + 0.15) * 1000`；页面上的「延迟」直接加在这上面
    let mut text = format!("{}\n", num((filler_sec + 0.15) * 1000. + options.delay));
    // `bp` 必须全部写在按键与事件之前
    for (beat, bpm) in &parsed.timeline {
        text.push_str(&format!("bp {} {}\n", num(*beat), num(*bpm)));
    }
    // `cp` 的 x 归属线：解析器按 `值 / 1024 - 1` 折成世界坐标，所以 1024 是正中；y 按
    // `值 / 1400 × 2 - 1` 折算。每条线按自己的缓动写出 `cp` / `cm` 事件，引擎按事件实时插值
    let y = num(line_y * 1400.);
    let speed_value = num(speed * PEC_SPEED_SCALE / HEIGHT_RATIO);
    // 画布的地面位置（每秒多少个屏高）折成「每拍多少个高度单位」：引擎的 `cv` 值先除
    // `PEC_SPEED_SCALE` 再逐拍积分，所以这里乘回去。第一拍的速度是基准拍速。
    let base_bpm = parsed.timeline.first().map_or(120., |it| it.1);
    let fall_scale = speed / HEIGHT_RATIO * base_bpm / 60. * PEC_SPEED_SCALE;
    let end_beat = parsed.notes.iter().map(|it| it.end).fold(0.0_f64, f64::max);

    // 没有音符的谱面也留一条线，否则引擎没有判定线可画
    if parsed.lines.is_empty() {
        text.push_str(&format!("cp 0 0 1024 {y}\n"));
        text.push_str(&format!("cv 0 0 {speed_value}\n"));
    }
    for (index, track) in parsed.lines.iter().enumerate() {
        if track.events.is_empty() {
            text.push_str(&format!("cp {index} 0 1024 {y}\n"));
        }
        for event in &track.events {
            match *event {
                LineEvent::Step { beat, x } => {
                    text.push_str(&format!("cp {index} {} {} {y}\n", num(beat), num(to_pec_x(x))));
                }
                LineEvent::Tween { start, end, x, tween } => {
                    // 拍只写三位小数，挤成同一个拍的两端会让 `cm` 零长，丢掉这一段
                    if (end - start) < 5e-4 {
                        continue;
                    }
                    text.push_str(&format!(
                        "cm {index} {} {} {} {y} {tween}\n",
                        num(start),
                        num(end),
                        num(to_pec_x(x))
                    ));
                }
            }
        }
        // 下落曲线：每条 `cv` 是「从这一拍起每拍下落多少」，引擎逐段积分成音符高度
        match &track.fall {
            Some(fall) if end_beat > 0. => {
                for (beat, slope) in fall.events(0., end_beat) {
                    text.push_str(&format!(
                        "cv {index} {} {}\n",
                        num(beat),
                        num(slope * fall_scale)
                    ));
                }
            }
            // 没给滚速表的线（以及没有音符的谱面）：全谱一个统一速度
            _ => text.push_str(&format!("cv {index} 0 {speed_value}\n")),
        }
    }

    for note in &parsed.notes {
        let line = note.line.min(parsed.lines.len().saturating_sub(1));
        // 音符行的横坐标是相对判定线正中的偏移（口径同 `to_pec_x`，但 0 是正中）
        let x = num(note.x * X_SCALE);
        match note.kind {
            Kind::Tap => text.push_str(&format!("n1 {line} {} {x} 1 0\n", num(note.beat))),
            Kind::Catch => text.push_str(&format!("n4 {line} {} {x} 1 0\n", num(note.beat))),
            // 长按的止拍写在起点之后（`n2 <线> <起拍> <止拍> <x> <above> <fake>`）
            Kind::Hold => text.push_str(&format!(
                "n2 {line} {} {} {x} 1 0\n",
                num(note.beat),
                num(note.end)
            )),
        }
        let drag = if note.kind == Kind::Catch {
            drag_width
        } else {
            1.
        };
        let size = (width * drag).clamp(0.05, 8.);
        if (size - 1.).abs() > 1e-4 {
            text.push_str(&format!("& {}\n", num(size)));
        }
    }
    text
}

/// 把 Rizline 的横向位置（屏宽为 1）写进 PEC 的坐标口径：`1024` 是正中，`±1024` 是两边。
///
/// 不夹在 `±0.5`：原谱的线可以走出屏幕，夹住会把出界的长按拖回边上来。
fn to_pec_x(x: f64) -> f64 {
    x * X_SCALE + 1024.
}

/// 去掉多余的小数位：整数不带小数点，其余最多三位。
fn num(value: f64) -> String {
    let rounded = (value * 1000.).round() / 1000.;
    if rounded == rounded.trunc() && rounded.abs() < 1e9 {
        format!("{}", rounded as i64)
    } else {
        format!("{rounded}")
    }
}

// ---------------------------------------------------------------- 元数据

/// 音频：先看谱面那一层，再退到整个包；同一层里有 `.mp3` 与 `.ogg` 时按格式优先挑一份。
fn pick_audio(dir: &str, candidates: &[String]) -> Option<String> {
    best_audio(&same_dir(dir, candidates)).or_else(|| best_audio(&candidates.iter().collect::<Vec<_>>()))
}

fn best_audio(candidates: &[&String]) -> Option<String> {
    const ORDER: [&str; 6] = ["mp3", "ogg", "wav", "flac", "m4a", "aac"];
    let mut best: Option<(usize, &String)> = None;
    for &name in candidates {
        let rank = ORDER
            .iter()
            .position(|it| *it == extension_of(Path::new(name)))
            .unwrap_or(ORDER.len());
        if best.map_or(true, |(at, _)| rank < at) {
            best = Some((rank, name));
        }
    }
    best.map(|(_, name)| name.to_string())
}

/// 曲绘：优先名字里带 `illustration` / `jacket` / `cover` / `封面` 的那张，否则取排在最前的那张。
fn pick_illustration(dir: &str, candidates: &[String]) -> Option<String> {
    let same = same_dir(dir, candidates);
    best_illustration(&same).or_else(|| best_illustration(&candidates.iter().collect::<Vec<_>>()))
}

fn best_illustration(candidates: &[&String]) -> Option<String> {
    let name_of = |name: &String| {
        Path::new(name)
            .file_name()
            .map(|it| it.to_string_lossy().to_lowercase())
            .unwrap_or_default()
    };
    for keyword in ["illustration", "jacket", "cover", "封面", "header"] {
        if let Some(found) = candidates.iter().find(|it| name_of(it).contains(keyword)) {
            return Some(found.to_string());
        }
    }
    candidates.first().map(|it| it.to_string())
}

/// 包内路径所在的文件夹（`IN/chart.json` → `IN`，根上就是空串）。
fn dir_of(name: &str) -> &str {
    name.rsplit_once('/').map(|(dir, _)| dir).unwrap_or("")
}

fn entry_of(
    index: usize,
    file: &str,
    parsed: &Parsed,
    audio: &[String],
    illustration: &[String],
) -> Entry {
    let dir = dir_of(file);
    Entry {
        index,
        file: file.to_owned(),
        title: title_of(&parsed.meta, package_of(file), None),
        artist: parsed.meta.artist.clone(),
        charter: parsed.meta.charter.clone(),
        difficulty: parsed.meta.difficulty.clone(),
        level: parsed.meta.level,
        notes: parsed.notes.len(),
        duration: parsed.duration(),
        bpm: parsed.timeline[0].1,
        audio: pick_audio(dir, audio),
        illustration: pick_illustration(dir, illustration),
    }
}

/// 同一层里的候选（多层谱面包时，别把别层的音乐配进来）。
fn same_dir<'a>(dir: &str, candidates: &'a [String]) -> Vec<&'a String> {
    candidates.iter().filter(|it| dir_of(it) == dir).collect()
}


/// 包名：谱面所在的那层文件夹名（`…/怪獣になりたい/chart.json` → `怪獣になりたい`）。
fn package_of(file: &str) -> &str {
    file.rsplit_once('/').map(|(dir, _)| dir).unwrap_or("")
}

/// 曲名：`info` 的 `name` → 音频名 → 包名，都没有就用 `Untitled`。
fn title_of(meta: &Meta, package: &str, audio: Option<&str>) -> String {
    let title = meta.title.trim();
    if !title.is_empty() {
        return title.to_owned();
    }
    if let Some(name) = audio {
        let stem = Path::new(name)
            .file_stem()
            .map(|it| it.to_string_lossy().to_string())
            .unwrap_or_default();
        if !stem.trim().is_empty() {
            return stem.trim().to_owned();
        }
    }
    let package = package.trim();
    if !package.is_empty() {
        return package.to_owned();
    }
    "Untitled".to_owned()
}

/// `info.yml`：只写单字键（`ChartInfo` 按 camelCase 反序列化，单字键两边同名）。
///
/// `music` / `illustration` 写**包内名字**：不写的话引擎会退回 `song.mp3` / `background.png`，
/// 包里的那份对不上，渲染页读曲绘时会报「读取资源失败」。
fn build_info(
    parsed: &Parsed,
    title: &str,
    music: &str,
    illustration: Option<&str>,
    options: Options,
) -> String {
    let difficulty = parsed.meta.difficulty.clone();
    let level = if options.level > 0.0 { options.level as f64 } else { parsed.meta.level };
    let level_text = if level > 0.0 {
        format!("{difficulty} {level}")
    } else {
        difficulty.clone()
    };
    let lines = [
        format!("name: {}", yaml_str(title)),
        format!("composer: {}", yaml_str(parsed.meta.artist.trim())),
        format!("charter: {}", yaml_str(parsed.meta.charter.trim())),
        format!("illustrator: {}", yaml_str(parsed.meta.illustrator.trim())),
        format!("level: {}", yaml_str(&level_text)),
        format!("difficulty: {level:.1}"),
        format!("diff: {}", yaml_str(&difficulty)),
        "chart: chart.pec".to_owned(),
        // 空串要写成 `""`：裸写会变成 YAML 的 null，`ChartInfo` 的 `music` / `illustration`
        // 是普通 `String`，读到 null 会整份 `info.yml` 反序列化失败
        format!("music: {}", yaml_str(music)),
        format!("illustration: {}", yaml_str(illustration.unwrap_or(""))),
        "format: pec".to_owned(),
    ];
    lines.join("\n") + "\n"
}

/// YAML 里的一段文本：一律写成双引号字符串，换行压成空格。
fn yaml_str(text: &str) -> String {
    let text = text.replace(['\r', '\n'], " ").replace('\\', "\\\\").replace('"', "\\\"");
    format!("\"{text}\"")
}

/// 产物文件名（不含扩展名）：`<曲名>.<难度>`。
fn output_name(title: &str, difficulty: &str) -> String {
    if difficulty.is_empty() {
        title.to_owned()
    } else {
        format!("{title}.{difficulty}")
    }
}

/// 便于命令层拼路径：`<目录>/<曲名>.<难度>.pez`。
pub fn output_path(dir: &Path, name: &str) -> PathBuf {
    dir.join(format!("{}.pez", file_stem(name)))
}

/// 产物文件名整理：只留字母数字与 `-_. `。
pub fn file_stem(name: &str) -> String {
    let stem: String = name
        .chars()
        .filter(|ch| ch.is_alphanumeric() || matches!(ch, '-' | '_' | '.' | ' '))
        .collect();
    let stem = stem.trim().to_owned();
    if stem.is_empty() {
        "rizline".to_owned()
    } else {
        stem
    }
}

fn extension_of(path: &Path) -> String {
    path.extension()
        .map(|it| it.to_string_lossy().to_ascii_lowercase())
        .unwrap_or_default()
}

/// `.png` 这种带点的后缀；没有后缀就是空串。
fn dotted_extension(path: &Path) -> String {
    match path.extension() {
        Some(extension) => format!(".{}", extension.to_string_lossy().to_ascii_lowercase()),
        None => String::new(),
    }
}

fn is_audio(name: &str) -> bool {
    matches!(
        extension_of(Path::new(name)).as_str(),
        "ogg" | "mp3" | "wav" | "m4a" | "aac" | "flac" | "opus" | "wma"
    )
}

fn is_image(name: &str) -> bool {
    matches!(
        extension_of(Path::new(name)).as_str(),
        "jpg" | "jpeg" | "png" | "webp" | "gif" | "bmp"
    )
}

/// 元数据文件：Rizline 第三方转换器摊在包根的 `info`（没有后缀），或 `metadata.json`。
fn is_meta(name: &str) -> bool {
    let base = name.rsplit('/').next().unwrap_or(name);
    base == "info" || base == "metadata.json"
}

// ---------------------------------------------------------------- 输入

pub struct Source {
    /// 包名（文件夹名 / 压缩包名去后缀）：曲名与音频名都取不到时的兜底
    package: String,
    /// 输入本身（文件夹、压缩包，或单张谱面所在的文件夹）：页面读曲绘用
    root: String,
    /// 包里的全部文件：相对路径 → 字节
    files: Vec<(String, Vec<u8>)>,
    /// 输入是单个 `.json` 时只转它
    single: Option<String>,
}

impl Source {
    /// 打开一个输入。单个 `.json` 只转它，音频 / 曲绘 / `info` 从它所在的文件夹里找。
    pub fn open(path: &Path) -> Result<Self> {
        if path.is_dir() {
            let mut files = Vec::new();
            collect_dir(path, path, 0, &mut files)?;
            return Ok(Self {
                package: file_name_of(path),
                root: path.to_string_lossy().to_string(),
                files,
                single: None,
            });
        }
        if !path.is_file() {
            bail!("找不到谱面：{}", path.display());
        }
        match extension_of(path).as_str() {
            "zip" => Ok(Self {
                package: file_stem_of(path),
                root: path.to_string_lossy().to_string(),
                files: read_zip(path)?,
                single: None,
            }),
            "json" => {
                let name = file_name_of(path);
                let bytes =
                    std::fs::read(path).with_context(|| format!("读不出谱面 {}", path.display()))?;
                let parent = path
                    .parent()
                    .filter(|it| !it.as_os_str().is_empty())
                    .unwrap_or(Path::new("."));
                let mut files = vec![(name.clone(), bytes)];
                // 同一层里的音频、曲绘、info 一起收进来：单独拖一张谱面时只能这么配齐
                if let Ok(entries) = std::fs::read_dir(parent) {
                    for entry in entries.flatten() {
                        let mate = file_name_of(&entry.path());
                        if mate == name
                            || !(is_audio(&mate)
                                || is_image(&mate)
                                || mate.ends_with(".json")
                                || is_meta(&mate))
                        {
                            continue;
                        }
                        if let Ok(bytes) = std::fs::read(entry.path()) {
                            files.push((mate, bytes));
                        }
                    }
                }
                Ok(Self {
                    package: file_name_of(parent),
                    root: parent.to_string_lossy().to_string(),
                    files,
                    single: Some(name),
                })
            }
            other => bail!(
                "打不开 {other} 文件：请拖入谱面包文件夹、`.zip` 谱面包，或一张 `chart.json`"
            ),
        }
    }

    /// 输入里能转的谱面文件名（按名字排好，顺序稳定）。
    ///
    /// 认谱面看内容不看名字：同一个包里还躺着 `info` 之类的文档、音频、曲绘。
    pub fn charts(&self) -> Result<Vec<String>> {
        if let Some(name) = &self.single {
            return Ok(vec![name.clone()]);
        }
        let mut charts: Vec<String> = self
            .files
            .iter()
            .filter(|(name, bytes)| extension_of(Path::new(name)) == "json" && is_chart(bytes))
            .map(|(name, _)| name.clone())
            .collect();
        charts.sort();
        if charts.is_empty() {
            bail!("这个谱面包里没有 Rizline 谱面（带 `lines` 的 `chart.json`）");
        }
        Ok(charts)
    }

    /// 包里的音频 / 图片候选（相对包根的路径）。
    fn candidates(&self) -> (Vec<String>, Vec<String>) {
        let mut audio = Vec::new();
        let mut illustration = Vec::new();
        for (name, _) in &self.files {
            if is_audio(name) {
                audio.push(name.clone());
            } else if is_image(name) {
                illustration.push(name.clone());
            }
        }
        (audio, illustration)
    }

    /// 读出并解析一张谱面（从内存里的快照）。
    fn load(&self, name: &str) -> Result<Parsed> {
        let bytes = self.read(name)?;
        let raw: RawChart = serde_json::from_slice(&bytes)
            .with_context(|| format!("谱面不是能读的 Rizline JSON：{name}"))?;
        let folder = folder_of(name);
        parse(&raw, self.info_for(name).as_ref(), &folder)
            .with_context(|| format!("解析谱面 {name} 失败"))
    }

    /// 与这张谱面配套的 `info` / `metadata.json`：同一层里的那一份，没有就取包里的第一份。
    fn info_for(&self, chart: &str) -> Option<RawInfo> {
        let dir = chart.rsplit_once('/').map(|(at, _)| at).unwrap_or("");
        let same_dir = |name: &str| name.rsplit_once('/').map(|(at, _)| at).unwrap_or("") == dir;
        let read = |name: &str| -> Option<RawInfo> {
            let bytes = self.read(name).ok()?;
            serde_json::from_slice(&bytes).ok()
        };
        self.files
            .iter()
            .filter(|(name, _)| is_meta(name) && same_dir(name))
            .find_map(|(name, _)| read(name))
            .or_else(|| self.files.iter().filter(|(name, _)| is_meta(name)).find_map(|(name, _)| read(name)))
    }

    /// 探明输入里能转什么。
    pub fn probe(&self) -> Result<Probe> {
        let (audio, illustration) = self.candidates();
        let names = self.charts()?;
        let mut charts = Vec::with_capacity(names.len());
        for (index, name) in names.iter().enumerate() {
            let parsed = self.load(name)?;
            charts.push(entry_of(index, name, &parsed, &audio, &illustration));
        }
        Ok(Probe { charts, audio, illustration, root: self.root.clone() })
    }

    /// 转换第 `chart` 张谱面，返回 `.pez` 的内容。
    pub fn convert(&self, chart: usize, options: Options) -> Result<Output> {
        let names = self.charts()?;
        let name = names
            .get(chart)
            .with_context(|| format!("输入里没有第 {} 张谱面", chart + 1))?
            .clone();
        let parsed = self.load(&name)?;
        if parsed.notes.is_empty() {
            bail!("这张谱面里没有音符（`lines` 下全是空表）");
        }
        let dir = name.rsplit_once('/').map(|(at, _)| at).unwrap_or("");

        let (audio_all, illustration_all) = self.candidates();
        let audio = pick_audio(dir, &audio_all)
            .with_context(|| "谱面包里没有音频，请把音乐一起放进去（`.mp3` / `.ogg` 之类）".to_owned())?;
        let illustration = pick_illustration(dir, &illustration_all);
        let title = title_of(&parsed.meta, &self.package, Some(audio.as_str()));

        let audio_bytes = self.read(&audio).with_context(|| format!("读不出音频 {audio}"))?;
        let audio_entry = format!("music{}", dotted_extension(Path::new(&audio)));
        // 曲绘在包里的名字统一成 `illustration.<后缀>`：`info.yml` 引用的是**包内名字**
        let illustration_entry = illustration
            .as_ref()
            .map(|name| format!("illustration{}", dotted_extension(Path::new(name))));

        let mut files = Vec::with_capacity(5);
        files.push((
            "info.yml".to_owned(),
            build_info(&parsed, &title, &audio_entry, illustration_entry.as_deref(), options)
                .into_bytes(),
        ));
        files.push(("chart.pec".to_owned(), build_pec(&parsed, 0., &options).into_bytes()));
        files.push(("config.toml".to_owned(), CHART_CONFIG.as_bytes().to_vec()));
        files.push((audio_entry, audio_bytes));
        if let (Some(source), Some(entry)) = (&illustration, illustration_entry.as_ref()) {
            if let Ok(bytes) = self.read(source) {
                files.push((entry.clone(), bytes));
            }
        }

        Ok(Output {
            name: output_name(&title, &parsed.meta.difficulty),
            notes: parsed.notes.len(),
            files,
        })
    }

    /// 按包内路径取字节。
    fn read(&self, name: &str) -> Result<Vec<u8>> {
        self.files
            .iter()
            .find(|(file, _)| file == name)
            .map(|(_, bytes)| bytes.clone())
            .with_context(|| format!("包里没有 {name}"))
    }
}

/// 把文件夹里（最多两层）的谱面、音频、曲绘读进内存。其他文件一律跳过 ——
/// 源文件夹里可能还躺着几百 MB 的无关东西。
fn collect_dir(root: &Path, dir: &Path, depth: u32, out: &mut Vec<(String, Vec<u8>)>) -> Result<()> {
    let entries = std::fs::read_dir(dir).with_context(|| format!("读不出目录 {}", dir.display()))?;
    for entry in entries {
        let path = entry?.path();
        if path.is_dir() {
            if depth < 2 {
                collect_dir(root, &path, depth + 1, out)?;
            }
            continue;
        }
        let Some(relative) = relative(root, &path) else { continue };
        if !(is_audio(&relative) || is_image(&relative) || extension_of(&path) == "json" || is_meta(&relative))
        {
            continue;
        }
        let bytes = std::fs::read(&path).with_context(|| format!("读不出 {}", path.display()))?;
        out.push((relative, bytes));
    }
    Ok(())
}

/// 读一个 `.zip` 谱面包：跳过目录与 `__MACOSX` / 隐藏文件。
fn read_zip(path: &Path) -> Result<Vec<(String, Vec<u8>)>> {
    use std::io::Read;
    let file =
        std::fs::File::open(path).with_context(|| format!("打不开压缩包 {}", path.display()))?;
    let mut archive = zip::ZipArchive::new(file)
        .with_context(|| format!("不是能打开的压缩包：{}", path.display()))?;
    let mut files = Vec::with_capacity(archive.len());
    for index in 0..archive.len() {
        let mut entry = archive.by_index(index)?;
        if entry.is_dir() {
            continue;
        }
        let Some(name) = entry.enclosed_name() else { continue };
        let name = name.to_string_lossy().replace('\\', "/");
        if name.starts_with("__MACOSX")
            || name.rsplit('/').next().is_some_and(|it| it.starts_with('.'))
        {
            continue;
        }
        let mut bytes = Vec::with_capacity(entry.size() as usize);
        entry.read_to_end(&mut bytes)?;
        files.push((name, bytes));
    }
    Ok(files)
}

/// 这份字节是不是一张谱面：能解析成 `chart.json`，且某条判定线上有音符。
fn is_chart(bytes: &[u8]) -> bool {
    serde_json::from_slice::<RawChart>(bytes)
        .is_ok_and(|chart| chart.lines.iter().any(|it| !it.notes.is_empty()))
}

/// 谱面所在的文件夹名（拿它当难度标签的兜底）。
fn folder_of(name: &str) -> String {
    name.rsplit_once('/')
        .map(|(dir, _)| dir.rsplit('/').next().unwrap_or(dir).to_owned())
        .unwrap_or_default()
}

fn relative(root: &Path, path: &Path) -> Option<String> {
    path.strip_prefix(root).ok().map(|it| it.to_string_lossy().replace('\\', "/"))
}

fn file_name_of(path: &Path) -> String {
    path.file_name().map(|it| it.to_string_lossy().to_string()).unwrap_or_default()
}

fn file_stem_of(path: &Path) -> String {
    path.file_stem().map(|it| it.to_string_lossy().to_string()).unwrap_or_default()
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 一块画布从 0 拍线性挪到 8 拍、再挪到 12 拍；一条线固定在 0.1，上面三个音符。
    const SAMPLE: &str = r#"{
        "bPM": 200.0,
        "bpmShifts": [{"time": 0.0, "value": 1.0, "easeType": 0, "floorPosition": 0.0}],
        "canvasMoves": [
            {"xPositionKeyPoints": [
                {"time": 0.0, "value": 0.0, "easeType": 0, "floorPosition": 0.0},
                {"time": 8.0, "value": 0.4, "easeType": 0, "floorPosition": 0.0},
                {"time": 12.0, "value": 0.6, "easeType": 0, "floorPosition": 0.0}
            ]},
            {"xPositionKeyPoints": [
                {"time": 0.0, "value": -0.5, "easeType": 13, "floorPosition": 0.0}
            ]}
        ],
        "lines": [
            {"linePoints": [{"time": 0.0, "xPosition": 0.1, "easeType": 0, "canvasIndex": 0, "floorPosition": 0.0}],
             "notes": [
                {"type": 0, "time": 4.0, "floorPosition": 1.2, "otherInformations": []},
                {"type": 1, "time": 6.0, "floorPosition": 1.8, "otherInformations": [164.0, 0.0, 0.0]},
                {"type": 2, "time": 8.0, "floorPosition": 2.4, "otherInformations": [12.0, 0.0, 3.6]}
             ]},
            {"linePoints": [{"time": 0.0, "xPosition": 0.2, "easeType": 0, "canvasIndex": 1, "floorPosition": 0.0}],
             "notes": [{"type": 0, "time": 2.0, "floorPosition": 0.6, "otherInformations": []}]}
        ]
    }"#;

    fn sample() -> Parsed {
        let raw: RawChart = serde_json::from_str(SAMPLE).unwrap();
        parse(&raw, None, "").unwrap()
    }

    /// 映射表逐项对住 Rizline 的编号：13 / 14 不是缓动（返回 `None`），12 用引擎表尾追加的 30。
    #[test]
    fn tween_ids_match_rizline_easing() {
        let table = [1, 5, 4, 7, 9, 8, 12, 11, 10, 13, 15, 14, 30, 0, 0, 19, 18, 2, 3];
        for (ease, expected) in table.iter().enumerate() {
            assert_eq!(tween_of(ease as i64).unwrap_or(0), *expected, "缓动 {ease} 映射错了");
        }
        // 表外的编号按线性，与 `ease` 的兜底一致
        assert_eq!(tween_of(-1), Some(1));
        assert_eq!(tween_of(20), Some(1));
    }

    /// 点按/黄键的横坐标冻结在自己判定那一拍（参考实现按 `info.time` 取 x，往下落时不跟着线走）；
    /// 长按挂一条会动的线：头部之前线不动，判定之后按原谱轨迹平移。
    #[test]
    fn notes_freeze_at_their_beat() {
        let parsed = sample();
        assert_eq!(parsed.lines.len(), 3);
        // 两条静止线（点按、黄键各一组），一条长按的动线
        assert!(parsed.lines[0].events.is_empty(), "{:?}", parsed.lines[0].events);
        assert!(parsed.lines[2].events.is_empty(), "{:?}", parsed.lines[2].events);
        // 按拍排序：2 拍（0.2 − 0.5）、4 拍（0.1 + 画布 0.2）、6 拍（0.1 + 画布 0.3）
        assert!((parsed.notes[0].x + 0.3).abs() < 1e-9, "{:?}", parsed.notes[0]);
        assert!((parsed.notes[1].x - 0.3).abs() < 1e-9, "{:?}", parsed.notes[1]);
        assert!((parsed.notes[2].x - 0.4).abs() < 1e-9, "{:?}", parsed.notes[2]);
        assert_eq!(parsed.notes[0].line, 2);
        assert_eq!(parsed.notes[1].line, 0);
        // 长按 8 → 12 拍：线从 8 拍起沿画布轨迹走到 12 拍
        assert_eq!(parsed.notes[3].line, 1);
        assert_events(
            &parsed.lines[1].events,
            &[(8.0, 0.5, None), (8.0, 0.7, Some(1))],
        );
    }

    /// 缓动交给引擎实时算：画布按 Rizline 3（QuadInOut）走，产物是一条 `cm`，不是采样点。
    #[test]
    fn line_follows_easing() {
        assert_events(&eased_hold(3), &[(0.0, 0.0, None), (0.0, 0.8, Some(7))]);
    }

    /// 13（整段保持首值、到点才跳）：只能写到点那一拍上的 `cp`。
    #[test]
    fn line_keeps_step_easing_sharp() {
        assert_events(&eased_hold(13), &[(0.0, 0.0, None), (4.0, 0.8, None)]);
    }

    /// 画布在中途一步跳到别处：轨迹在同一拍上跨过去，不提前斜着爬。
    #[test]
    fn line_keeps_canvas_switch_sharp() {
        let text = r#"{"bPM": 120.0, "canvasMoves": [
            {"xPositionKeyPoints": [
                {"time": 0.0, "value": 0.0, "easeType": 13},
                {"time": 2.0, "value": 0.6, "easeType": 13}
            ]}],
            "lines": [{"linePoints": [{"time": 0.0, "xPosition": -0.3, "easeType": 0, "canvasIndex": 0}],
                "notes": [{"type": 2, "time": 0.0, "otherInformations": [4.0]}]}]}"#;
        let raw: RawChart = serde_json::from_str(text).unwrap();
        let parsed = parse(&raw, None, "").unwrap();
        assert_events(&parsed.lines[0].events, &[(0.0, -0.3, None), (2.0, 0.3, None)]);
    }

    /// 线自己与画布同时在动、缓动还不一样：只能细分成线性 `cm`，值仍沿原曲线走。
    #[test]
    fn both_moving_subdivides() {
        let text = r#"{"bPM": 120.0, "canvasMoves": [
            {"xPositionKeyPoints": [
                {"time": 0.0, "value": 0.0, "easeType": 3},
                {"time": 4.0, "value": 0.8, "easeType": 0}
            ]}],
            "lines": [{"linePoints": [
                    {"time": 0.0, "xPosition": 0.0, "easeType": 0, "canvasIndex": 0},
                    {"time": 4.0, "xPosition": 0.2, "easeType": 0, "canvasIndex": 0}
                ],
                "notes": [{"type": 2, "time": 0.0, "otherInformations": [4.0]}]}]}"#;
        let raw: RawChart = serde_json::from_str(text).unwrap();
        let parsed = parse(&raw, None, "").unwrap();
        let events = &parsed.lines[0].events;
        let flat = flat(events);
        assert!(flat.len() > 2, "两边都在动时应该细分：{events:?}");
        assert!(flat.len() <= 1 + (1 << SUBDIVIDE_DEPTH) as usize, "{events:?}");
        assert!(flat[1..].iter().all(|it| it.2 == Some(1)), "细分应写成线性 `cm`");
        assert!((flat[0].1 - 0.0).abs() < 1e-9);
        assert!((flat.last().unwrap().1 - 1.0).abs() < 1e-6, "末端仍是线的 0.2 + 画布的 0.8");
        assert!(flat.windows(2).all(|pair| pair[1].1 >= pair[0].1 - 1e-9), "值单调不减");
    }

    /// 判定线的一段被画布关键帧切断时，子区间只是原段的一部分：套原缓动会让缓动在这里重走一遍，
    /// 所以必须细分。整条轨迹与 [`x_at`] 的差要小到看不出来。
    #[test]
    fn partial_segment_is_sampled() {
        let text = r#"{"bPM": 120.0, "canvasMoves": [
            {"xPositionKeyPoints": [
                {"time": 0.0, "value": 0.0, "easeType": 0},
                {"time": 2.0, "value": 0.0, "easeType": 0}
            ]}],
            "lines": [{"linePoints": [
                    {"time": 0.0, "xPosition": 0.0, "easeType": 3, "canvasIndex": 0},
                    {"time": 4.0, "xPosition": 0.8, "easeType": 0, "canvasIndex": 0}
                ],
                "notes": [{"type": 2, "time": 0.0, "otherInformations": [4.0]}]}]}"#;
        let raw: RawChart = serde_json::from_str(text).unwrap();
        let parsed = parse(&raw, None, "").unwrap();
        let events = &parsed.lines[0].events;
        assert!(
            flat(events).iter().skip(1).all(|it| it.2 == Some(1)),
            "切断的一段应细分成线性 `cm`：{events:?}"
        );
        let canvases = build_canvases(&raw);
        let camera = Camera::build(&raw.camera);
        let mut worst = 0.0_f64;
        for step in 0..=400 {
            let beat = 4. * step as f64 / 400.;
            worst =
                worst.max((eval(events, beat) - x_at(&raw.lines[0], &canvases, &camera, beat)).abs());
        }
        assert!(worst < 2e-3, "轨迹偏差 {worst}：{events:?}");
    }

    /// 画布从 0 拍到 4 拍把判定线从 0 推到 0.8，缓动由参数给；线自己不动。返回这条线的事件。
    fn eased_hold(easing: i64) -> Vec<LineEvent> {
        let text = format!(
            r#"{{"bPM": 120.0, "canvasMoves": [
                {{"xPositionKeyPoints": [
                    {{"time": 0.0, "value": 0.0, "easeType": {easing}}},
                    {{"time": 4.0, "value": 0.8, "easeType": 0}}
                ]}}],
                "lines": [{{"linePoints": [{{"time": 0.0, "xPosition": 0.0, "easeType": 0, "canvasIndex": 0}}],
                    "notes": [{{"type": 2, "time": 0.0, "otherInformations": [4.0]}}]}}]}}"#
        );
        let raw: RawChart = serde_json::from_str(&text).unwrap();
        let parsed = parse(&raw, None, "").unwrap();
        parsed.lines[0].events.clone()
    }

    /// `(拍, 值, 缓动)`：`cp` 的缓动是 `None`。
    fn flat(events: &[LineEvent]) -> Vec<(f64, f64, Option<i64>)> {
        events
            .iter()
            .map(|event| match *event {
                LineEvent::Step { beat, x } => (beat, x, None),
                LineEvent::Tween { start, x, tween, .. } => (start, x, Some(tween)),
            })
            .collect()
    }

    /// 按引擎的规则取事件表在某一拍的值：`cp` 直接给值，`cm` 从上一帧的值按缓动插过去。
    fn eval(events: &[LineEvent], beat: f64) -> f64 {
        let mut value = 0.;
        for event in events {
            match *event {
                LineEvent::Step { beat: at, x } => {
                    if at <= beat {
                        value = x;
                    }
                }
                LineEvent::Tween { start, end, x, tween } => {
                    if end <= beat {
                        value = x;
                    } else if start <= beat {
                        let progress = (beat - start) / (end - start);
                        return value + (x - value) * ease(rizline_of(tween), progress);
                    }
                }
            }
        }
        value
    }

    /// PEC 的 `tween` 编号换回 Rizline 的缓动编号（[`tween_of`] 的反向）。
    fn rizline_of(tween: i64) -> i64 {
        (0..=18).find(|ease| tween_of(*ease) == Some(tween)).unwrap_or(0)
    }

    fn assert_events(events: &[LineEvent], expected: &[(f64, f64, Option<i64>)]) {
        let flat = flat(events);
        assert_eq!(flat.len(), expected.len(), "{events:?}");
        for (got, want) in flat.iter().zip(expected) {
            assert!((got.0 - want.0).abs() < 1e-6, "拍不对：{events:?}");
            assert!((got.1 - want.1).abs() < 1e-6, "位置不对：{events:?}");
            assert_eq!(got.2, want.2, "缓动不对：{events:?}");
        }
    }

    /// 拍 → 秒按 `bPM` 折，长按时长也是拍。
    #[test]
    fn seconds_follow_bpm() {
        let parsed = sample();
        assert!((parsed.duration() - 3.6).abs() < 1e-6, "12 拍 @ 200 BPM = 3.6 s");
    }

    /// 两条 `bp`：`bPM` 是基准，变化点的 `value` 是倍率。
    #[test]
    fn timeline_multiplies_shift() {
        let raw: RawChart = serde_json::from_str(SAMPLE).unwrap();
        assert_eq!(build_timeline(&raw), vec![(0.0, 200.0)]);
        let raw: RawChart = serde_json::from_str(
            r#"{"bPM": 150.0, "bpmShifts": [{"time": 0.0, "value": 1.0}, {"time": 8.0, "value": 2.0}]}"#,
        )
        .unwrap();
        assert_eq!(build_timeline(&raw), vec![(0.0, 150.0), (8.0, 300.0)]);
    }

    /// 产物名字与包里那段无后缀的元数据。
    #[test]
    fn info_file_is_metadata() {
        assert!(is_meta("info"));
        assert!(is_meta("pack/info"));
        assert!(is_meta("metadata.json"));
        assert!(!is_meta("chart.json"));
        assert_eq!(file_stem("Never Say Goodbye.RIZ"), "Never Say Goodbye.RIZ");
        assert_eq!(output_name("曲名", "RIZ"), "曲名.RIZ");
    }

    /// 相机：缩放与横移叠在线与画布外面（世界横坐标 = 缩放 × (线 + 画布 − 横移)）。
    #[test]
    fn camera_scales_and_shifts() {
        let text = r#"{"bPM": 120.0,
            "cameraMove": {
                "scaleKeyPoints": [
                    {"time": 0.0, "value": 1.0, "easeType": 0},
                    {"time": 4.0, "value": 2.0, "easeType": 0}
                ],
                "xPositionKeyPoints": [
                    {"time": 0.0, "value": 0.0, "easeType": 0},
                    {"time": 4.0, "value": 0.5, "easeType": 0}
                ]
            },
            "canvasMoves": [{"xPositionKeyPoints": [{"time": 0.0, "value": 0.0, "easeType": 0}]}],
            "lines": [{"linePoints": [{"time": 0.0, "xPosition": 0.2, "easeType": 0, "canvasIndex": 0}],
                "notes": [{"type": 2, "time": 0.0, "otherInformations": [4.0]}]}]}"#;
        let raw: RawChart = serde_json::from_str(text).unwrap();
        let camera = Camera::build(&raw.camera);
        let canvases = build_canvases(&raw);
        assert!((x_at(&raw.lines[0], &canvases, &camera, 0.0) - 0.2).abs() < 1e-9);
        // 4 拍：缩放 2、横移 0.5 → (0.2 + 0 − 0.5) × 2
        assert!((x_at(&raw.lines[0], &canvases, &camera, 4.0) + 0.6).abs() < 1e-9);

        // 相机在动时整段只能细分：值仍沿原曲线，不能套某一段的缓动
        let parsed = parse(&raw, None, "").unwrap();
        let events = &parsed.lines[0].events;
        assert!(flat(events).len() > 2, "相机在动时应细分：{events:?}");
        for step in 0..=160 {
            let beat = 4. * step as f64 / 160.;
            let want = x_at(&raw.lines[0], &canvases, &camera, beat);
            assert!((eval(events, beat) - want).abs() < 2e-3, "{beat} 拍：{events:?}");
        }
    }

    /// 一条源线上的点按踩了两块画布：拆成两条静止的 PEC 线，横坐标各自冻结，下落曲线各用自己画布的。
    #[test]
    fn notes_split_by_canvas() {
        let text = r#"{"bPM": 120.0, "canvasMoves": [
            {"xPositionKeyPoints": [{"time": 0.0, "value": 0.0, "easeType": 0}],
             "speedKeyPoints": [{"time": 0.0, "value": 1.0, "floorPosition": 0.0},
                                {"time": 4.0, "value": 1.0, "floorPosition": 4.0}]},
            {"xPositionKeyPoints": [{"time": 0.0, "value": 0.0, "easeType": 0}],
             "speedKeyPoints": [{"time": 0.0, "value": 2.0, "floorPosition": 0.0},
                                {"time": 4.0, "value": 2.0, "floorPosition": 8.0}]}],
            "lines": [{"linePoints": [
                    {"time": 0.0, "xPosition": 0.0, "easeType": 0, "canvasIndex": 0},
                    {"time": 2.0, "xPosition": 0.3, "easeType": 0, "canvasIndex": 1}
                ],
                "notes": [
                    {"type": 0, "time": 1.0, "otherInformations": []},
                    {"type": 0, "time": 3.0, "otherInformations": []}
                ]}]}"#;
        let raw: RawChart = serde_json::from_str(text).unwrap();
        let parsed = parse(&raw, None, "").unwrap();
        assert_eq!(parsed.lines.len(), 2, "两块画布应拆成两条 PEC 线");
        assert!(parsed.lines.iter().all(|it| it.events.is_empty()), "点按的线不动");
        // 横坐标冻结在各自判定那一拍：1 拍线走到 0.15，3 拍停在 0.3
        assert!((parsed.notes[0].x - 0.15).abs() < 1e-9, "{:?}", parsed.notes[0]);
        assert!((parsed.notes[1].x - 0.3).abs() < 1e-9, "{:?}", parsed.notes[1]);
        // 下落斜率各看自己画布的滚速表
        assert_eq!(parsed.lines[0].fall.as_ref().unwrap().slope_after(1.0), Some(1.0));
        assert_eq!(parsed.lines[1].fall.as_ref().unwrap().slope_after(3.0), Some(2.0));
        assert_eq!(parsed.notes[0].line, 0);
        assert_eq!(parsed.notes[1].line, 1);
    }

    /// 长按跨画布时挂在**尾部**画布那条线上：条身长度由尾部画布的地面位置积分出来。
    #[test]
    fn hold_rides_tail_canvas() {
        let text = r#"{"bPM": 120.0, "canvasMoves": [
            {"xPositionKeyPoints": [{"time": 0.0, "value": 0.0, "easeType": 0}]},
            {"xPositionKeyPoints": [{"time": 0.0, "value": 0.0, "easeType": 0}]}],
            "lines": [{"linePoints": [
                    {"time": 0.0, "xPosition": 0.0, "easeType": 0, "canvasIndex": 0},
                    {"time": 2.0, "xPosition": 0.2, "easeType": 0, "canvasIndex": 1}
                ],
                "notes": [{"type": 2, "time": 1.0, "otherInformations": [3.0, 1.0, 2.0]}]}]}"#;
        let raw: RawChart = serde_json::from_str(text).unwrap();
        let parsed = parse(&raw, None, "").unwrap();
        assert_eq!(parsed.lines.len(), 1);
        // 头部画布不在其它音符上，只为尾部画布建一条线；音符落在那条上
        assert_eq!(parsed.notes[0].line, 0);
        assert!((parsed.notes[0].end - 3.0).abs() < 1e-9);
    }
}
