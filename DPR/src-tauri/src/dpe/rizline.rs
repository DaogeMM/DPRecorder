//! Rizline 谱面（`chart.json` + `info`）→ Phigros 谱面包。
//!
//! 版式与 `pjsk.rs` 一致：读包 → 探明能转的谱面 → 折成一张 PEC + 一份 `info.yml`。
//! 谱面本身的两处差异决定了这个文件的结构：
//!
//! - **时间就是拍**。Rizline 的 `time` / `endTime` 直接是拍数，不像 PJSK 那样要按 tick 折算，
//!   于是整条链路上不用再乘除拍速，`bp` 只用把 BPM 变化点照抄进去。
//! - **音符没有横向坐标**。每个音符只写「哪一拍、在哪条判定线上」，横坐标由判定线的
//!   `xPosition` 关键帧加上它所在画布的 `xPositionKeyPoints` 叠出来（见 `x_at`）。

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
    /// 音符每秒下落的屏幕高度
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

/// 一个音符：拍、横向位置（屏幕宽度为 1、中心为 0）、长按的止拍与轨迹。
#[derive(Clone, Debug)]
struct Note {
    kind: Kind,
    beat: f64,
    x: f64,
    /// 长按的止拍；点按等于 `beat`
    end: f64,
    /// 长按期间判定线两端的横向位置 `(进度 0~1, 横向位置)`；两端重合就为空
    path: Vec<(f64, f64)>,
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

/// 一份谱面读出来的东西。
#[derive(Clone, Debug)]
struct Parsed {
    meta: Meta,
    /// 拍速表：`(起拍, BPM)`，按拍升序、首项一定在 0 拍
    timeline: Vec<(f64, f64)>,
    /// 音符，按开始拍升序
    notes: Vec<Note>,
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

/// 一条随拍变化的曲线：`(拍, 值, 缓动)`，按拍升序。
struct Track {
    points: Vec<(f64, f64, i64)>,
}

impl Track {
    fn new(mut points: Vec<(f64, f64, i64)>) -> Self {
        points.sort_by(|a, b| a.0.total_cmp(&b.0));
        Self { points }
    }

    /// 这一拍的值；超出两端就按端点值。
    fn at(&self, beat: f64) -> f64 {
        let Some(first) = self.points.first() else { return 0. };
        if beat <= first.0 {
            return first.1;
        }
        let last = self.points.last().unwrap();
        if beat >= last.0 {
            return last.1;
        }
        match self.points.binary_search_by(|it| it.0.total_cmp(&beat)) {
            Ok(at) => self.points[at].1,
            Err(at) => {
                let (start, value, easing) = self.points[at - 1];
                let (end_time, end_value, _) = self.points[at];
                let span = end_time - start;
                if span <= f64::EPSILON {
                    return end_value;
                }
                let progress = ease(easing, (beat - start) / span);
                value + (end_value - value) * progress
            }
        }
    }

    /// 这一拍落在哪一段：返回段起关键帧的下标（取同一时刻的画布编号用）。
    fn index_at(&self, beat: f64) -> usize {
        if self.points.len() <= 1 {
            return 0;
        }
        match self.points.binary_search_by(|it| it.0.total_cmp(&beat)) {
            Ok(at) => at,
            Err(0) => 0,
            Err(at) => at - 1,
        }
    }
}

// ---------------------------------------------------------------- 解析

/// 把 `chart.json` 折成转换要用的中间表示。
///
/// `info` 是包里的元数据（可以为空），`folder` 是谱面所在文件夹名（拿它当难度标签兜底）。
fn parse(chart: &RawChart, info: Option<&RawInfo>, folder: &str) -> Result<Parsed> {
    let timeline = build_timeline(chart);
    let canvases = build_canvases(chart);

    let mut notes = Vec::new();
    for line in &chart.lines {
        // 没有关键帧的线上不会有音符；真遇上了也只会读到 0，跳过即可
        if line.points.is_empty() {
            continue;
        }
        let track = Track::new(line.points.iter().map(|it| (it.time, it.x, it.ease)).collect());
        for raw in &line.notes {
            let beat = raw.time;
            let x = x_at(line, &track, &canvases, beat);
            match raw.kind {
                2 => {
                    // 止拍缺了或早于起点就当成点按，免得生成一条反向的长按
                    let end = raw.extra.first().copied().unwrap_or(beat).max(beat);
                    let path = path_at(line, &track, &canvases, beat, end);
                    notes.push(Note { kind: Kind::Hold, beat, x, end, path });
                }
                1 => notes.push(Note { kind: Kind::Catch, beat, x, end: beat, path: Vec::new() }),
                _ => notes.push(Note { kind: Kind::Tap, beat, x, end: beat, path: Vec::new() }),
            }
        }
    }
    notes.sort_by(|a, b| a.beat.total_cmp(&b.beat));

    Ok(Parsed { meta: meta_of(info, folder), timeline, notes })
}

/// 某一拍的横向位置：判定线的 `xPosition` 加上它此刻所在画布的横向偏移。
fn x_at(line: &RawLine, track: &Track, canvases: &HashMap<i64, Track>, beat: f64) -> f64 {
    let index = track.index_at(beat);
    let canvas = line.points[index].canvas;
    let offset = canvases.get(&canvas).map_or(0., |it| it.at(beat));
    track.at(beat) + offset
}

/// 长按期间判定线两端的横向位置：只给首尾两点。
///
/// 条身按这两点铺成**一条直条**，整条随判定线平移；多采几个点会变成折线，和 Rizline
/// 原谱里那种直条对不上。两端横坐标几乎不差就不写（PEC 里省一行）。
fn path_at(
    line: &RawLine,
    track: &Track,
    canvases: &HashMap<i64, Track>,
    from: f64,
    to: f64,
) -> Vec<(f64, f64)> {
    if to - from <= 1e-6 {
        return Vec::new();
    }
    let start = x_at(line, track, canvases, from);
    let end = x_at(line, track, canvases, to);
    if (end - start).abs() < 1e-3 {
        return Vec::new();
    }
    vec![(0., start), (1., end)]
}

/// 画布编号 → 横向曲线。编号优先读对象里的 `index`，没写就用数组下标。
fn build_canvases(chart: &RawChart) -> HashMap<i64, Track> {
    let mut canvases = HashMap::with_capacity(chart.canvases.len());
    for (index, canvas) in chart.canvases.iter().enumerate() {
        let id = canvas.index.unwrap_or(index as i64);
        let track = Track::new(canvas.x.iter().map(|it| (it.time, it.value, it.ease)).collect());
        canvases.insert(id, track);
    }
    canvases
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
const X_SCALE: f64 = 2048.;

/// 谱面包根上的渲染配置：打开「拉伸按键优化」，Catch（黄键）保持不透明。
///
/// PEC 没有逐键开关，只能靠谱面自带的 `config.toml`；键名与 `RenderConfig` 的 camelCase
/// 字段一致（见 `chart_config.rs` 的白名单）。透明度两项写 1 是显式的：PJSK 转谱会把
/// 黄键压到 0.6，Rizline 的谱面按原样画才不显灰。
const CHART_CONFIG: &str = "noteSplitStretch = true\ndragAlpha = 1\nhitFxAlphaDrag = 1\n";

/// 折成 PEC：一条横判定线 + 一批带自己宽度的按键。
fn build_pec(parsed: &Parsed, filler_sec: f64, options: &Options) -> String {
    let line_y = options.line_y.clamp(0., 1.) as f64;
    let speed = options.speed.max(0.01);
    let width = options.width.max(0.01);

    // 第一行是音频偏移（毫秒）：解析器按 `值 / 1000 - 0.15` 折成谱面偏移，所以写
    // `(filler + 0.15) * 1000`；页面上的「延迟」直接加在这上面
    let mut text = format!("{}\n", num((filler_sec + 0.15) * 1000. + options.delay));
    // `bp` 必须全部写在按键与事件之前
    for (beat, bpm) in &parsed.timeline {
        text.push_str(&format!("bp {} {}\n", num(*beat), num(*bpm)));
    }
    // 判定线：`cp` 的 x 归一化后是 0（1024 是正中），y 按 `值 / 1400 × 2 - 1` 折算
    text.push_str(&format!("cp 0 0 1024 {}\n", num(line_y * 1400.)));
    text.push_str(&format!("cv 0 0 {}\n", num(speed * PEC_SPEED_SCALE / HEIGHT_RATIO)));

    for note in &parsed.notes {
        let at = num(note.x.clamp(-0.5, 0.5) * X_SCALE);
        match note.kind {
            Kind::Tap => text.push_str(&format!("n1 0 {} {} 1 0\n", num(note.beat), at)),
            Kind::Catch => text.push_str(&format!("n4 0 {} {} 1 0\n", num(note.beat), at)),
            // 长按的止拍写在起点之后（`n2 <线> <起拍> <止拍> <x> <above> <fake>`）
            Kind::Hold => text.push_str(&format!(
                "n2 0 {} {} {} 1 0\n",
                num(note.beat),
                num(note.end),
                at
            )),
        }
        let drag = if note.kind == Kind::Catch { options.drag_width.max(0.05) } else { 1. };
        let size = (width * drag).clamp(0.05, 8.);
        if (size - 1.).abs() > 1e-4 {
            text.push_str(&format!("& {}\n", num(size)));
        }
        // 判定线在长按期间平移时补一条轨迹（`~ 进度 横坐标`，DPRecorder 的 PEC 扩展；
        // 只剩首尾两点，条身是一条随线平移的直条；第三方播放器不认识这一行，丢掉也只影响长条的位置）
        if !note.path.is_empty() {
            let mut line = String::from("~");
            for (progress, x) in &note.path {
                line.push_str(&format!(" {} {}", num(*progress), num(x.clamp(-0.5, 0.5) * X_SCALE)));
            }
            text.push_str(&line);
            text.push('\n');
        }
    }
    text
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

    /// 横坐标 = 判定线 + 它所在画布（画布 0 在 4 拍走到 0.2）。
    #[test]
    fn x_adds_canvas_offset() {
        let parsed = sample();
        let x_at = |beat: f64| {
            parsed
                .notes
                .iter()
                .find(|it| (it.beat - beat).abs() < 1e-6)
                .map(|it| it.x)
                .unwrap()
        };
        assert!((x_at(4.0) - 0.3).abs() < 1e-6, "画布 0 上的音符应落在 0.3");
        // 画布 1 只有一帧，且缓动是 13（保持首值），所以一直是 -0.5
        assert!((x_at(2.0) + 0.3).abs() < 1e-6, "画布 1 上的音符应落在 -0.3");
    }

    /// 长按要带上止拍与首尾两点；判定线两端重合时不写轨迹。
    #[test]
    fn hold_keeps_end_and_path() {
        let parsed = sample();
        let hold = parsed.notes.iter().find(|it| it.kind == Kind::Hold).unwrap();
        assert!((hold.end - 12.0).abs() < 1e-6);
        // 线不动，但画布在走：8 拍处 0.1 + 0.4 = 0.5，12 拍处 0.1 + 0.6 = 0.7
        assert_eq!(hold.path.len(), 2);
        assert!((hold.path[0].1 - 0.5).abs() < 1e-6);
        assert!((hold.path[1].1 - 0.7).abs() < 1e-6);
        assert!((hold.path[1].0 - 1.0).abs() < 1e-6);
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
}
