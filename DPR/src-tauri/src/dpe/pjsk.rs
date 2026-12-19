//! Project SEKAI（PJSK）谱面 → Phigros 谱面（装进 `.pez`）。
//!
//! 一个 PJSK 谱面包是三样东西：`manifest.json`（曲名、曲师、难度、谱面文件名）、`score.json`
//! （谱面本体）、音频与曲绘。`score.json` 里只有两张表：
//!
//! - `MusicScoreEventDataList`：BPM（`eventType 0`）、滚动速度（`1` / `2`）、拍号（`3`）。
//!   时间单位是 tick，**480 tick = 1 拍**（`TICKS_PER_BEAT`），所以拍 = `ticks / 480`，
//!   正好是 PEC 的时间单位，不用换秒再换回来。
//! - `NoteList`：每颗键记 `ticks`、`laneStart` / `laneEnd`（十二轨里的起止轨）、
//!   `category` + `noteBaseType`（同一件事的两种编号）、`type`（`0` 普通 / `1` critical）、
//!   `noteLineType`（`0` 起 / `1` 中继 / `2` 止）、`previousConnectionId` / `nextConnectionId`
//!   （滑条与长条的链）。
//!
//! 十二轨铺满屏宽：第 `i` 轨的中心在 `-1 + (i + 0.5) * 2 / 12`，一轨宽 `2 / 12` 世界单位。
//! PEC 的 `&` 缩的是按键横向，`& 1` 的满宽约 `0.2635` 世界单位（`NOTE_WIDTH`），
//! 所以一轨要写 `& 0.6325`。
//!
//! 两类键，按**链**转换而不是按 `category` 逐颗转换：`previousConnectionId` /
//! `nextConnectionId` 把一条键的头、身、尾串成一条链，链里混着不同的 `category`
//! （例如 `5,7,13`：滑条头 + 长条身 + 滑条尾）。先整条串出来，再看链的样子：
//!
//! - 多节点、且链上有滑条身（`1` / `2` / `4` / `5` / `7` / `8` / `11` / `13`）→ Drag 填充：
//!   链上每个节点一颗 `n4`，节点之间隔得远（超过 `FILL_STEP` 拍）时按这个步长插值补几颗，
//!   横向与宽度都随两端插值。可见滑条头（`1`）先出一颗 `n1`——PJSK 里这种头要点一下再滑；
//!   链上的箭头（`3` / `8`）各自出一颗 Flick，它们所在的那一拍不再出 Drag。
//!   不写 `n2` / `~` / `w`：PJSK 的滑条本来就是「按住划过去」，一串 Drag 更接近原手感。
//! - 单节点链（例如那 395 条单独出现的 `category 4`）就是一颗键：滑条尾 / 中继按 Drag
//!   （`2` / `4` / `5` / `11`）、箭头按 Flick（`3` / `8`）、其余按 Tap。
//! - 链里有装饰键（`category 9` / `10`）时整条丢掉：它们不参与演奏。
//!
//! 不参与转换的部分：滚动速度事件（PEC 的 `cv` 是整条判定线一个值，中途变化会打架）、
//! `isSkip` / `guideColor`（样本里恒为 false / null）、critical（只影响配色，PEC 没有）。
//!
//! 产物在包根上附一份 `config.toml`：打开「拉伸按键优化」，并把 Drag（黄键）的按键透明度
//! 压到 `0.6`、Drag 的打击特效透明度压到 `0.3`。十二轨的按键比 PEC 默认宽，不拆片画端帽会被
//! 拉变形；黄键是滑条铺出来的，比 Tap 淡一截，压暗后更接近原谱，密排时的特效也不至于糊成一片。
//! 这份配置跟着谱面走，渲染页导入时由 DPR 合并进工作配置。

use std::collections::HashMap;
use std::path::{Path, PathBuf};

use anyhow::{bail, Context, Result};
use serde::{Deserialize, Serialize};

/// 判定线高度、流速、按键宽度、难度定数、延迟 —— 转换页上的参数。
#[derive(Clone, Copy, Debug, Deserialize, Serialize)]
#[serde(default)]
pub struct Options {
    /// 判定线钉在屏幕纵向的哪个高度：`0` 是屏幕底边、`1` 是屏幕顶边、`0.5` 是正中。
    pub line_y: f32,
    /// 按键流速，与 DPR「定轨谱面」的流速同义。
    pub speed: f64,
    /// 按键宽度的额外倍率：十二轨的横向先按实宽折算，再乘这个倍率。
    pub width: f64,
    /// 黄键（Drag 填充）在 [`Options::width`] 之外再乘的倍率：只有 Drag 吃这一项。
    ///
    /// Phigros 的黄键贴图是 25:1 的细条，按轨宽满宽铺开时比 PJSK 的滑条细，调大能把条身
    /// 压厚一点（横向也会跟着变宽）；Tap / Flick 不受影响。
    pub drag_width: f64,
    /// 难度定数：写进 `info.yml` 的 `difficulty`。`0` 表示用 `manifest.json` 里的 `playLevel`。
    pub level: f32,
    /// 延迟，毫秒：正数让音乐比谱面晚这么多（谱面整体提前），负数是反过来。
    pub delay: f64,
}

impl Default for Options {
    fn default() -> Self {
        Self { line_y: 0.12, speed: 2.7, width: 1.0, drag_width: 1.0, level: 0.0, delay: 0.0 }
    }
}

/// 包内的一张谱面（转换页列表里的一行）。
#[derive(Clone, Debug, Serialize)]
pub struct Entry {
    /// 在 [`Probe::charts`] 里的下标，转换时原样传回。
    pub index: usize,
    /// 谱面文件相对包根的路径
    pub file: String,
    pub title: String,
    pub artist: String,
    pub charter: String,
    /// 难度名（`EASY` / `NORMAL` / `HARD` / `EXPERT` / `MASTER` / `APPEND`）
    pub difficulty: String,
    /// `manifest.json` 里的 `playLevel`（定数）
    pub level: f64,
    /// 可演奏音符数
    pub notes: usize,
    /// 谱面时长，秒
    pub duration: f64,
    /// 基准 BPM（第一张谱面的第一条 BPM 事件）
    pub bpm: f64,
    /// 包里的音频文件名
    pub audio: Option<String>,
    /// 包里的曲绘文件名
    pub illustration: Option<String>,
}

/// 转换页要显示的东西：能转几张谱面，以及包里有哪些音频 / 曲绘候选。
#[derive(Clone, Debug, Serialize)]
pub struct Probe {
    pub charts: Vec<Entry>,
    pub audio: Vec<String>,
    pub illustration: Vec<String>,
    /// 真正打开的那一层（页面读曲绘用）
    pub root: String,
}

/// 转换结果：`.pez` 里该有哪些条目，按写入顺序排好。
pub struct Output {
    /// 产物文件名（不含扩展名），`<曲名>.<难度>`。
    pub name: String,
    /// 转换出来的音符数（页面回显用）
    pub notes: usize,
    /// 谱面包里的各个条目：`info.yml`、`chart.pec`、`config.toml`、音频、曲绘。
    pub files: Vec<(String, Vec<u8>)>,
}

/// 音符的种类。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[allow(dead_code)]
enum Kind {
    Tap,
    Flick,
    Drag,
}

/// 一个音符：种类 + 三元组 `(拍, 横坐标, 轨数)`。
#[derive(Clone, Debug)]
struct Note {
    kind: Kind,
    points: Vec<(f64, f64, f64)>,
}

impl Note {
    fn start(&self) -> f64 {
        self.points[0].0
    }

    fn end(&self) -> f64 {
        self.points[self.points.len() - 1].0
    }
}

/// `manifest.json` 里用得上的那几个字段。
#[derive(Clone, Debug, Default, Deserialize)]
#[serde(default)]
struct RawManifest {
    title: String,
    #[serde(rename = "scoreTitle")]
    score_title: String,
    composer: String,
    #[serde(rename = "audioFileName")]
    audio_file_name: String,
    #[serde(rename = "jacketFileName")]
    jacket_file_name: String,
    #[serde(rename = "scoreFileName")]
    score_file_name: String,
    /// 谱面时间 0 在音频里的位置（秒），也就是开头垫的静音长度
    #[serde(rename = "fillerSec")]
    filler_sec: f64,
    #[serde(rename = "musicDifficultyType")]
    difficulty: String,
    #[serde(rename = "playLevel")]
    play_level: f64,
}

/// `manifest.json` 收成转换要用的几个量。
#[derive(Clone, Debug, Default)]
struct Meta {
    title: String,
    artist: String,
    difficulty: String,
    level: f64,
}

/// 一份谱面读出来的东西。
#[derive(Clone, Debug)]
struct Parsed {
    meta: Meta,
    /// 拍速表：`(起拍, BPM)`，按拍升序、首项补到 0 拍
    timeline: Vec<(f64, f64)>,
    /// 音符，按开始拍升序
    notes: Vec<Note>,
}

impl Parsed {
    fn duration(&self) -> f64 {
        let last = self.notes.iter().map(Note::end).fold(0.0_f64, f64::max);
        seconds_at(&self.timeline, last)
    }
}

// ---------------------------------------------------------------- 原始 JSON

/// `score.json` 的顶层。少了哪张表都当空表，不报错。
#[derive(Clone, Debug, Default, Deserialize)]
#[serde(default)]
#[allow(dead_code)]
struct RawScore {
    #[serde(rename = "NoteList")]
    notes: Vec<RawNote>,
    #[serde(rename = "MusicScoreEventDataList")]
    events: Vec<RawEvent>,
    #[serde(rename = "MusicScoreTicksMax")]
    ticks_max: f64,
}

/// 一颗键。字段名与官方 JSON 一字不差，缺的用默认值；只读得上的几个字段在下面用，
/// 其余字段（`base_type` / `direction` / `critical` / `skip` / `decoration`）留着当格式说明。
#[derive(Clone, Debug, Default, Deserialize)]
#[serde(default)]
#[allow(dead_code)]
struct RawNote {
    id: i64,
    /// 时间，tick（480 tick = 1 拍）
    ticks: f64,
    #[serde(rename = "laneStart")]
    lane_start: i64,
    #[serde(rename = "laneEnd")]
    lane_end: i64,
    /// `0` 点按 / `3` 方向 / `13` 长条 / 其余是滑条的各段
    category: i64,
    #[serde(rename = "noteBaseType")]
    base_type: i64,
    /// `0` 起 / `1` 中继 / `2` 止（长条与滑条的分段标记）
    #[serde(rename = "noteLineType")]
    line_type: i64,
    #[serde(rename = "previousConnectionId")]
    prev: i64,
    #[serde(rename = "nextConnectionId")]
    next: i64,
    direction: i64,
    #[serde(rename = "isSkip")]
    skip: bool,
    #[serde(rename = "isDecoration")]
    decoration: bool,
    /// `0` 普通 / `1` critical（只是配色，不影响判定）
    #[serde(rename = "type")]
    critical: i64,
}

/// 一条事件：BPM / 流速 / 拍号。
#[derive(Clone, Debug, Default, Deserialize)]
#[serde(default)]
struct RawEvent {
    #[serde(rename = "eventType")]
    event_type: i64,
    ticks: f64,
    #[serde(rename = "changeValue")]
    value: serde_json::Value,
}

// ---------------------------------------------------------------- 输入

/// 转换的输入：一个谱面包（文件夹或 `.zip`），或者单个 `score.json`。
///
/// 打开时就把整包读进内存（音频十几 MB、谱面一两 MB），文件夹与压缩包之后走同一条路径，
/// 探明与转换都只读这份快照。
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
    /// 打开一个输入。单个 `.json` 只转它，音频 / 曲绘 / `manifest.json` 从它所在的文件夹里找。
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
                let bytes = std::fs::read(path)
                    .with_context(|| format!("读不出谱面 {}", path.display()))?;
                let parent = path
                    .parent()
                    .filter(|it| !it.as_os_str().is_empty())
                    .unwrap_or(Path::new("."));
                let mut files = vec![(name.clone(), bytes)];
                // 同一层里的音频、曲绘、manifest 一起收进来：单独拖一张谱面时只能这么配齐
                if let Ok(entries) = std::fs::read_dir(parent) {
                    for entry in entries.flatten() {
                        let mate = file_name_of(&entry.path());
                        if mate == name || !(is_audio(&mate) || is_image(&mate) || mate.ends_with(".json"))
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
                "无法识别为 PJSK 谱面（{other}）：请选择谱面包文件夹、.zip 谱面包或 score.json"
            ),
        }
    }

    /// 输入里能转的谱面文件名（按名字排好，顺序稳定）。
    ///
    /// 认谱面看内容不看名字：同一个包里还躺着 `manifest.json` 之类的文档。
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
            bail!("无法识别为 PJSK 谱面：找不到带 `NoteList` 的 `.json` 谱面");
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
        let raw: RawScore = serde_json::from_slice(&bytes)
            .with_context(|| format!("无法识别为 PJSK 谱面：{name} 不是能读的 JSON"))?;
        parse(&raw).with_context(|| format!("无法识别为 PJSK 谱面：解析 {name} 失败"))
    }

    /// 与这张谱面配套的 `manifest.json`：同一层里、`scoreFileName` 对得上（或没写）的那一份。
    fn manifest_for(&self, chart: &str) -> RawManifest {
        let dir = chart.rsplit_once('/').map(|(at, _)| at).unwrap_or("");
        let base = chart.rsplit('/').next().unwrap_or(chart);
        let mut fallback: Option<RawManifest> = None;
        for (name, bytes) in &self.files {
            if !name.ends_with(".json") || name == chart {
                continue;
            }
            let same_dir = name.rsplit_once('/').map(|(at, _)| at).unwrap_or("") == dir;
            if !same_dir {
                continue;
            }
            let Ok(manifest) = serde_json::from_slice::<RawManifest>(bytes) else { continue };
            if manifest.title.is_empty() && manifest.score_file_name.is_empty() {
                continue;
            }
            if manifest.score_file_name == base || manifest.score_file_name.is_empty() {
                return manifest;
            }
            fallback.get_or_insert(manifest);
        }
        fallback.unwrap_or_default()
    }

    /// `manifest.json` 里写的文件名 → 包内实际路径。写的是裸文件名、文件却在子层时也认。
    fn resolve(&self, dir: &str, name: &str) -> Option<String> {
        let name = name.trim();
        if name.is_empty() {
            return None;
        }
        let joined = if dir.is_empty() { name.to_owned() } else { format!("{dir}/{name}") };
        if self.files.iter().any(|(file, _)| file == &joined) {
            return Some(joined);
        }
        if self.files.iter().any(|(file, _)| file == name) {
            return Some(name.to_owned());
        }
        self.files
            .iter()
            .find(|(file, _)| file.ends_with(&format!("/{name}")))
            .map(|(file, _)| file.clone())
    }

    /// 探明输入里能转什么。
    pub fn probe(&self) -> Result<Probe> {
        let (audio, illustration) = self.candidates();
        let names = self.charts()?;
        let mut charts = Vec::with_capacity(names.len());
        for (index, name) in names.iter().enumerate() {
            let parsed = self.load(name)?;
            charts.push(entry_of(index, name, &self.manifest_for(name), &parsed, &audio, &illustration));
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
        let mut parsed = self.load(&name)?;
        if parsed.notes.is_empty() {
            bail!("这张谱面里没有音符（`NoteList` 是空的）");
        }
        let manifest = self.manifest_for(&name);
        parsed.meta = meta_of(&manifest);
        let dir = name.rsplit_once('/').map(|(at, _)| at).unwrap_or("");

        let (audio_all, illustration_all) = self.candidates();
        let audio = self
            .resolve(dir, &manifest.audio_file_name)
            .or_else(|| pick_audio(&audio_all))
            .with_context(|| {
                "谱面包里没有音频，请把音乐一起放进去（`.mp3` / `.ogg` 之类）".to_owned()
            })?;
        let illustration = self
            .resolve(dir, &manifest.jacket_file_name)
            .or_else(|| pick_illustration(&illustration_all));
        let title = title_from(&manifest, Some(audio.as_str()), &self.package);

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
        files.push(("chart.pec".to_owned(), build_pec(&parsed, manifest.filler_sec, &options).into_bytes()));
        files.push(("config.toml".to_owned(), CHART_CONFIG.as_bytes().to_vec()));
        files.push((audio_entry, audio_bytes));
        if let (Some(source), Some(entry)) = (&illustration, illustration_entry.as_ref()) {
            if let Ok(bytes) = self.read(source) {
                files.push((entry.clone(), bytes));
            }
        }

        Ok(Output { name: output_name(&title, &parsed.meta.difficulty), notes: parsed.notes.len(), files })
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
        let texture = extension_of(&path);
        if !(is_audio(&relative) || is_image(&relative) || texture == "json") {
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
        std::fs::File::open(path)
            .with_context(|| format!("无法识别为 PJSK 谱面包：{}", path.display()))?;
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

/// 这份字节是不是一张谱面：能解析成 `score.json` 且 `NoteList` 不为空。
fn is_chart(bytes: &[u8]) -> bool {
    serde_json::from_slice::<RawScore>(bytes).is_ok_and(|score| !score.notes.is_empty())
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

// ---------------------------------------------------------------- 解析

/// 480 tick = 1 拍（PJSK 的时间单位）。
const TICKS_PER_BEAT: f64 = 480.0;

/// 轨道数：十二轨铺满屏宽。
const LANES: f64 = 12.0;

/// 一轨的世界宽度（十二轨铺满 `-1~1`）。
const LANE_WIDTH: f64 = 2.0 / LANES;

/// PEC / PGR 里 `& 1` 的按键满宽：`DPS/dps/src/core/resource.rs` 的
/// `NOTE_WIDTH_RATIO_BASE = 0.13175016` 的两倍。
const NOTE_WIDTH: f64 = 2.0 * 0.13175016;

/// 解析一份 `score.json`（元数据由调用方从 `manifest.json` 补上）。
fn parse(raw: &RawScore) -> Result<Parsed> {
    if raw.notes.is_empty() {
        bail!("`NoteList` 里没有音符");
    }
    let timeline = build_timeline(&raw.events);
    let notes = build_notes(&raw.notes);
    if notes.is_empty() {
        bail!("`NoteList` 里没有能演奏的音符");
    }
    Ok(Parsed { meta: Meta::default(), timeline, notes })
}

/// BPM 事件 → 拍速表：只收正数，按拍排好，同一拍留第一条，首项补到 0 拍。
fn build_timeline(events: &[RawEvent]) -> Vec<(f64, f64)> {
    let mut points: Vec<(f64, f64)> = events
        .iter()
        .filter(|event| event.event_type == 0)
        .filter_map(|event| {
            let bpm = match &event.value {
                serde_json::Value::Number(number) => number.as_f64()?,
                serde_json::Value::String(text) => text.trim().parse::<f64>().ok()?,
                _ => return None,
            };
            (bpm > 0.0).then_some((event.ticks / TICKS_PER_BEAT, bpm))
        })
        .collect();
    points.sort_by(|a, b| a.0.total_cmp(&b.0));
    points.dedup_by(|a, b| (a.0 - b.0).abs() < 1e-9);
    match points.first().copied() {
        Some((beat, bpm)) if beat > 0.0 => {
            points.insert(0, (0.0, bpm));
            points
        }
        Some(_) => points,
        None => vec![(0.0, 120.0)],
    }
}

/// 拍 → 秒：按拍速表逐段积分（表首项总是 0 拍）。
fn seconds_at(timeline: &[(f64, f64)], beat: f64) -> f64 {
    let mut seconds = 0.0;
    let mut previous = 0.0;
    let mut bpm = timeline.first().map(|it| it.1).unwrap_or(120.0);
    for &(at, next_bpm) in timeline {
        if at >= beat {
            break;
        }
        if at > previous {
            seconds += (at - previous) * 60.0 / bpm;
            previous = at;
        }
        bpm = next_bpm;
    }
    seconds + (beat - previous).max(0.0) * 60.0 / bpm
}

/// 一颗键在 PEC 里的三元组：`(拍, 横坐标, 轨数)`。
fn point_of(note: &RawNote) -> (f64, f64, f64) {
    let start = note.lane_start;
    let end = note.lane_end;
    let center = (start as f64 + end as f64) / 2.0;
    let x = -1.0 + (center + 0.5) * 2.0 / LANES;
    let span = ((end - start).abs() as f64 + 1.0).clamp(1.0, LANES);
    (note.ticks / TICKS_PER_BEAT, x, span)
}

/// 顺着 `nextConnectionId` 走出一整条链，先回退到链头。
///
/// 只看连接关系，不按 `category` 分族：PJSK 的一条键（长条、滑条）是头、身、尾用
/// `nextConnectionId` 串起来的整体，按 category 分族会把一条键拆成好几颗。
fn walk(raw: &[RawNote], index: &HashMap<i64, usize>, start: usize) -> Vec<usize> {
    let mut head = start;
    for _ in 0..raw.len() {
        match index.get(&raw[head].prev) {
            Some(&at) if at != head => head = at,
            _ => break,
        }
    }
    let mut run = Vec::new();
    let mut cur = head;
    for _ in 0..raw.len() {
        run.push(cur);
        match index.get(&raw[cur].next) {
            Some(&at) if at != cur => cur = at,
            _ => break,
        }
    }
    run
}

/// 一条链折成音符：多节点链整条按 Drag 铺满，单节点链按单颗键出。
fn chain_notes(raw: &[RawNote], run: &[usize]) -> Vec<Note> {
    if run.is_empty() {
        return Vec::new();
    }
    // 纯装饰滑条（`category 9` 与 `10`）不参与演奏，整条丢掉
    if run.iter().any(|&at| matches!(raw[at].category, 9 | 10)) {
        return Vec::new();
    }
    if run.len() > 1 && run.iter().any(|&at| is_slide_body(raw[at].category)) {
        drag_fill(raw, run)
    } else {
        run.iter().map(|&at| single_note(&raw[at])).collect()
    }
}

/// 链上有这些类别的音符，整条就是一条要滑过去的滑条（滑条头、中继、滑条尾）：
/// 纯 Tap / 箭头不算。
fn is_slide_body(category: i64) -> bool {
    matches!(category, 1 | 2 | 4 | 5 | 7 | 8 | 11 | 13)
}

/// 相邻节点之间最多隔多少拍：更远时中间按这个步长插值补 Drag，让整条滑条在时间上连续、
/// 玩家得一路跟过去（PJSK 的滑条本来就是按住划，不画曲长条）。
const FILL_STEP: f64 = 0.25;

/// 把整条链拆成 Drag：每个节点一颗，节点之间隔得远就补几颗，横向 / 宽度按两端线性插值。
///
/// 可见滑条头（`category 1`）先出一颗 Tap——PJSK 里这种头要点一下再滑；隐藏头（`7`）直接滑。
/// 链上的箭头（`3` / `8`）各自出一颗 Flick，它们所在的那一拍不再出 Drag（箭头就是那颗键），
/// 但仍是插值的端点。
fn drag_fill(raw: &[RawNote], run: &[usize]) -> Vec<Note> {
    let mut points: Vec<(f64, f64, f64)> = Vec::new();
    for &at in run {
        let point = point_of(&raw[at]);
        // 同一拍上的多个几何点只留一个
        if points.last().is_some_and(|last| (last.0 - point.0).abs() < 1e-9) {
            continue;
        }
        points.push(point);
    }
    let mut out = Vec::new();
    let mut arrows: Vec<f64> = Vec::new();
    for &at in run {
        let note = &raw[at];
        if matches!(note.category, 3 | 8) {
            out.push(single_note(note));
            arrows.push(note.ticks / TICKS_PER_BEAT);
        }
    }
    let tap_head = raw[run[0]].category == 1;
    if tap_head {
        out.push(single_note(&raw[run[0]]));
    }
    for (index, point) in points.iter().enumerate() {
        let replaced = (index == 0 && tap_head) || arrows.iter().any(|at| (at - point.0).abs() < 1e-9);
        if !replaced {
            out.push(Note { kind: Kind::Drag, points: vec![*point] });
        }
        let Some(next) = points.get(index + 1) else { continue };
        let gap = next.0 - point.0;
        if gap <= FILL_STEP {
            continue;
        }
        let steps = (gap / FILL_STEP).ceil() as usize;
        for step in 1..steps {
            let t = step as f64 / steps as f64;
            out.push(Note {
                kind: Kind::Drag,
                points: vec![(
                    point.0 + gap * t,
                    point.1 + (next.1 - point.1) * t,
                    point.2 + (next.2 - point.2) * t,
                )],
            });
        }
    }
    out
}

/// 单颗键的落法：滑条的尾与中继按 Drag 出（落单的滑条），箭头按 Flick 出，
/// 其余的 tap 与带头 tap 的滑动头按 Tap 出。
fn single_note(raw: &RawNote) -> Note {
    let kind = match raw.category {
        2 | 4 | 5 | 11 => Kind::Drag,
        3 | 8 => Kind::Flick,
        _ => Kind::Tap,
    };
    Note { kind, points: vec![point_of(raw)] }
}

/// 把一整张 `NoteList` 折成音符表：按连接关系串成链，再逐链折成音符。
fn build_notes(raw: &[RawNote]) -> Vec<Note> {
    let mut index: HashMap<i64, usize> = HashMap::with_capacity(raw.len());
    for (at, note) in raw.iter().enumerate() {
        index.entry(note.id).or_insert(at);
    }
    let mut used = vec![false; raw.len()];
    let mut notes: Vec<Note> = Vec::new();

    for at in 0..raw.len() {
        if used[at] {
            continue;
        }
        let run = walk(raw, &index, at);
        for &member in &run {
            used[member] = true;
        }
        notes.extend(chain_notes(raw, &run));
    }

    notes.sort_by(|a, b| a.start().total_cmp(&b.start()));
    notes
}

// ---------------------------------------------------------------- PEC

/// PGR 的按键高度是「秒 × 流速 ÷ 它」，PEC 的判定线高度却是直接积分流速，两边要下落得一样快，
/// 就得把这份换算折进 `cv` 的数值里（值见 `DPS/dps/src/core.rs`）。
const HEIGHT_RATIO: f64 = 0.83175;

/// PEC 的 `cv` 数值与流速之间还隔着这一份：解析器把它除以 5.85 才是流速（见 `pec.rs` 的 `b"v"`）。
const PEC_SPEED_SCALE: f64 = 5.85;

/// 谱面包根上的渲染配置：打开「拉伸按键优化」，并把 Drag（黄键）压淡。
///
/// PEC 没有逐键开关，只能靠谱面自带的 `config.toml`；键名与 `RenderConfig` 的 camelCase
/// 字段一致（见 `chart_config.rs` 的白名单）。黄键在 PJSK 里是滑条铺出来的，比 Tap 淡一截，
/// 按键透明度压到 `0.6` 更接近原谱；打击特效再压到 `0.3`，密排时不至于糊成一片。
const CHART_CONFIG: &str = "noteSplitStretch = true\ndragAlpha = 0.6\nhitFxAlphaDrag = 0.3\n";

/// 折成 PEC：一条横判定线 + 一批带自己宽度的按键。
fn build_pec(parsed: &Parsed, filler_sec: f64, options: &Options) -> String {
    let line_y = options.line_y.clamp(0., 1.) as f64;
    let speed = options.speed.max(0.01);
    let width_scale = options.width.max(0.01);

    // 第一行是音频偏移（毫秒）：解析器按 `值 / 1000 - 0.15` 折成谱面偏移。谱面时间 0 落在音频的
    // `fillerSec` 处（`manifest.json` 开头垫的静音，实测大歌 6.82 s），所以写
    // `(fillerSec + 0.15) * 1000`；页面上的「延迟」直接加在这上面，正数让音乐比谱面晚
    let mut text = format!("{}\n", num((filler_sec + 0.15) * 1000. + options.delay));
    // `bp` 必须全部写在按键与事件之前
    for (beat, bpm) in &parsed.timeline {
        text.push_str(&format!("bp {} {}\n", num(*beat), num(*bpm)));
    }
    // 判定线：`cp` 的 x 归一化后是 0（1024 是正中），y 按 `值 / 1400 × 2 - 1` 折算
    text.push_str(&format!("cp 0 0 1024 {}\n", num(line_y * 1400.)));
    text.push_str(&format!("cv 0 0 {}\n", num(speed * PEC_SPEED_SCALE / HEIGHT_RATIO)));

    for note in &parsed.notes {
        let (beat, x, width) = note.points[0];
        let at = num(x * 1024.);
        match note.kind {
            Kind::Tap => text.push_str(&format!("n1 0 {} {} 1 0\n", num(beat), at)),
            Kind::Flick => text.push_str(&format!("n3 0 {} {} 1 0\n", num(beat), at)),
            Kind::Drag => text.push_str(&format!("n4 0 {} {} 1 0\n", num(beat), at)),
        }
        // 宽度写一行 `&`：它缩放的是按键的横向，一轨写 `0.6325`。Drag（黄键）再乘页面上的
        // 「黄键宽度」——PJSK 的滑条按轨宽满宽铺出来比黄键贴图（25:1）细，想贴近原谱就往大调
        let drag = if note.kind == Kind::Drag { options.drag_width.max(0.05) } else { 1. };
        let size = (width * LANE_WIDTH / NOTE_WIDTH * width_scale * drag).clamp(0.05, 8.);
        if (size - 1.).abs() > 1e-4 {
            text.push_str(&format!("& {}\n", num(size)));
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

/// `manifest.json` → 转换要用的元数据。
fn meta_of(manifest: &RawManifest) -> Meta {
    Meta {
        title: if manifest.title.trim().is_empty() {
            manifest.score_title.clone()
        } else {
            manifest.title.clone()
        },
        artist: manifest.composer.trim().to_owned(),
        difficulty: manifest.difficulty.trim().to_ascii_uppercase(),
        level: manifest.play_level,
    }
}

/// 音频：同一个包常有 `.mp3` 与 `.ogg` 两份，按格式优先挑一份。
fn pick_audio(candidates: &[String]) -> Option<String> {
    const ORDER: [&str; 6] = ["mp3", "ogg", "wav", "flac", "m4a", "aac"];
    let mut best: Option<(usize, &String)> = None;
    for name in candidates {
        let rank = ORDER
            .iter()
            .position(|it| *it == extension_of(Path::new(name)))
            .unwrap_or(ORDER.len());
        if best.map_or(true, |(at, _)| rank < at) {
            best = Some((rank, name));
        }
    }
    best.map(|(_, name)| name.clone())
}

/// 曲绘：优先名字里带 `jacket` / `cover` / `封面` 的那张，否则取排在最前的那张。
fn pick_illustration(candidates: &[String]) -> Option<String> {
    let name_of = |name: &String| {
        Path::new(name)
            .file_name()
            .map(|it| it.to_string_lossy().to_lowercase())
            .unwrap_or_default()
    };
    for keyword in ["jacket", "cover", "封面", "header"] {
        if let Some(found) = candidates.iter().find(|it| name_of(it).contains(keyword)) {
            return Some(found.clone());
        }
    }
    candidates.first().cloned()
}

fn entry_of(
    index: usize,
    file: &str,
    manifest: &RawManifest,
    parsed: &Parsed,
    audio: &[String],
    illustration: &[String],
) -> Entry {
    let meta = meta_of(manifest);
    Entry {
        index,
        file: file.to_owned(),
        title: title_of(&meta, package_of(file), None),
        artist: meta.artist,
        charter: String::new(),
        difficulty: meta.difficulty,
        level: meta.level,
        notes: parsed.notes.len(),
        duration: parsed.duration(),
        bpm: parsed.timeline[0].1,
        audio: pick_audio(audio),
        illustration: pick_illustration(illustration),
    }
}

/// 包名：谱面所在的那层文件夹名（`…/怪獣になりたい/score.json` → `怪獣になりたい`）。
fn package_of(file: &str) -> &str {
    file.rsplit_once('/').map(|(dir, _)| dir).unwrap_or("")
}

/// 曲名：`manifest.json` 的 `title` → 音频名 → 包名，都没有就用 `Untitled`。
fn title_from(manifest: &RawManifest, audio: Option<&str>, package: &str) -> String {
    let meta = meta_of(manifest);
    title_of(&meta, package, audio)
}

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
    let difficulty = if parsed.meta.difficulty.is_empty() {
        "PJSK".to_owned()
    } else {
        parsed.meta.difficulty.clone()
    };
    // 页面上的定数为 0 时用 `manifest.json` 的 `playLevel`
    let level = if options.level > 0.0 { options.level as f64 } else { parsed.meta.level };
    let level_text = if level > 0.0 {
        format!("{difficulty} {level}")
    } else {
        difficulty.clone()
    };
    let lines = [
        format!("name: {}", yaml_str(title)),
        format!("composer: {}", yaml_str(parsed.meta.artist.trim())),
        format!("charter: {}", yaml_str("")),
        format!("illustrator: {}", yaml_str("")),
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
        "pjsk".to_owned()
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

#[cfg(test)]
mod tests {
    use super::*;

    /// 一小段谱面：一条 Tap、一条两节点的滑条、一条三节点的滑条、一条方向键。
    const SAMPLE: &str = r#"{
        "NoteList": [
            {"id": 1, "ticks": 480, "laneStart": 0, "laneEnd": 1, "category": 0, "noteBaseType": 1, "previousConnectionId": -1, "nextConnectionId": -1, "type": 0},
            {"id": 2, "ticks": 960, "laneStart": 4, "laneEnd": 5, "category": 13, "noteBaseType": 6, "noteLineType": 0, "previousConnectionId": -1, "nextConnectionId": 3, "type": 0},
            {"id": 3, "ticks": 1440, "laneStart": 4, "laneEnd": 5, "category": 13, "noteBaseType": 6, "noteLineType": 2, "previousConnectionId": 2, "nextConnectionId": -1, "type": 0},
            {"id": 4, "ticks": 1920, "laneStart": 8, "laneEnd": 9, "category": 1, "noteBaseType": 2, "noteLineType": 0, "previousConnectionId": -1, "nextConnectionId": 5, "type": 0},
            {"id": 5, "ticks": 2400, "laneStart": 4, "laneEnd": 5, "category": 2, "noteBaseType": 5, "noteLineType": 1, "previousConnectionId": 4, "nextConnectionId": 6, "type": 0},
            {"id": 6, "ticks": 2880, "laneStart": 0, "laneEnd": 1, "category": 5, "noteBaseType": 12, "noteLineType": 2, "previousConnectionId": 5, "nextConnectionId": -1, "type": 0},
            {"id": 7, "ticks": 3360, "laneStart": 6, "laneEnd": 7, "category": 3, "noteBaseType": 3, "direction": 1, "previousConnectionId": -1, "nextConnectionId": -1, "type": 1}
        ],
        "MusicScoreEventDataList": [
            {"eventType": 0, "ticks": 0, "changeValue": 220.0},
            {"eventType": 3, "ticks": 0, "changeValue": "4/4"},
            {"eventType": 1, "ticks": 0, "changeValue": 1.0}
        ],
        "MusicScoreTicksMax": 3840
    }"#;

    fn notes_of(sample: &str) -> Vec<Note> {
        build_notes(&serde_json::from_str::<RawScore>(sample).unwrap().notes)
    }

    #[test]
    fn chains_become_drag_fills() {
        let notes = notes_of(SAMPLE);
        // Tap、两节点链铺成 5 颗 Drag、带头 tap 的三节点链铺成 1 Tap + 8 Drag、方向键
        assert_eq!(notes.len(), 16);
        let beats: Vec<f64> = notes.iter().map(|it| it.start()).collect();
        assert_eq!(
            beats,
            vec![1.0, 2.0, 2.25, 2.5, 2.75, 3.0, 4.0, 4.25, 4.5, 4.75, 5.0, 5.25, 5.5, 5.75, 6.0, 7.0]
        );
        assert_eq!(notes[0].kind, Kind::Tap);
        assert_eq!(notes[5].kind, Kind::Tap);
        assert_eq!(notes[15].kind, Kind::Flick);
        assert!(notes[1..5].iter().all(|it| it.kind == Kind::Drag));
        assert!(notes[6..15].iter().all(|it| it.kind == Kind::Drag));
    }

    #[test]
    fn timeline_starts_at_zero() {
        let score: RawScore = serde_json::from_str(SAMPLE).unwrap();
        assert_eq!(build_timeline(&score.events), vec![(0.0, 220.0)]);
        let later: RawScore = serde_json::from_str(
            r#"{"NoteList": [], "MusicScoreEventDataList": [{"eventType": 0, "ticks": 1920, "changeValue": 180}]}"#,
        )
        .unwrap();
        assert_eq!(build_timeline(&later.events), vec![(0.0, 180.0), (4.0, 180.0)]);
    }

    #[test]
    fn pec_has_notes_and_track_width() {
        let score: RawScore = serde_json::from_str(SAMPLE).unwrap();
        let parsed = parse(&score).unwrap();
        let pec = build_pec(&parsed, 0.0, &Options::default());
        let lines: Vec<&str> = pec.lines().collect();
        assert_eq!(lines[0], "150");
        // `fillerSec` 决定谱面时间 0 落在音频的哪里：6.82 s 加解析器那 0.15 s 就是偏移
        assert_eq!(
            build_pec(&parsed, 6.82, &Options::default()).lines().next(),
            Some("6970")
        );
        assert_eq!(lines[1], "bp 0 220");
        assert!(pec.contains("n1 0 1 -853.333 1 0"), "{pec}");
        // 滑条不再写长条：整条链拆成 Drag，节点之间按 0.25 拍补满
        assert!(pec.contains("n4 0 2 -170.667 1 0"), "{pec}");
        assert!(pec.contains("n4 0 2.25 -170.667 1 0"), "{pec}");
        assert!(pec.contains("n1 0 4 512 1 0"), "{pec}");
        // 4→5 的中间点横向按两端插值：512 → -170.667
        assert!(pec.contains("n4 0 4.25 341.333 1 0"), "{pec}");
        assert!(!pec.contains("n2 "), "{pec}");
        assert!(!pec.contains('~'), "{pec}");
        // 两轨宽 → `& 1.265`（十二轨铺满屏宽，`& 1` 约 1.58 轨）
        assert!(pec.contains("& 1.265"), "{pec}");
        assert!(pec.contains("n3 0 7 170.667 1 0"), "{pec}");
    }

    /// 「黄键宽度」只放大 Drag：Tap / Flick 的 `&` 保持按轨宽折出来的值。
    #[test]
    fn drag_width_scales_only_drags() {
        // 每条按键行配它后面那行 `&`（可能没有）
        fn pairs(pec: &str) -> Vec<(String, Option<f64>)> {
            let mut out: Vec<(String, Option<f64>)> = Vec::new();
            for line in pec.lines() {
                if line.starts_with("n1 ") || line.starts_with("n3 ") || line.starts_with("n4 ") {
                    out.push((line.to_owned(), None));
                } else if let Some(rest) = line.strip_prefix("& ") {
                    if let Some(last) = out.last_mut() {
                        last.1 = rest.parse().ok();
                    }
                }
            }
            out
        }

        let score: RawScore = serde_json::from_str(SAMPLE).unwrap();
        let parsed = parse(&score).unwrap();
        let base = pairs(&build_pec(&parsed, 0.0, &Options::default()));
        let wide = pairs(&build_pec(
            &parsed,
            0.0,
            &Options { drag_width: 2.0, ..Options::default() },
        ));
        assert_eq!(base.len(), wide.len());
        assert!(base.iter().any(|it| it.0.starts_with("n4 ")));
        for ((base_line, base_width), (wide_line, wide_width)) in base.iter().zip(&wide) {
            assert_eq!(base_line, wide_line);
            if base_line.starts_with("n4 ") {
                // 2 轨宽 = 1.265，翻倍后 2.53
                assert_eq!(
                    (*base_width, *wide_width),
                    (Some(1.265), Some(2.53)),
                    "{base_line}"
                );
            } else {
                assert_eq!(base_width, wide_width, "{base_line}");
            }
        }
    }

    #[test]
    fn difficulty_comes_from_manifest() {
        let manifest: RawManifest = serde_json::from_str(
            r#"{"title": "怪獣になりたい", "musicDifficultyType": "append", "playLevel": 38, "audioFileName": "audio.mp3"}"#,
        )
        .unwrap();
        let meta = meta_of(&manifest);
        assert_eq!(meta.difficulty, "APPEND");
        assert_eq!(meta.level, 38.0);
        assert_eq!(title_from(&manifest, None, ""), "怪獣になりたい");
        assert_eq!(output_name("怪獣になりたい", "APPEND"), "怪獣になりたい.APPEND");
    }

    #[test]
    fn slide_chain_fills_every_node() {
        // 全是 `noteLineType 0` 的滑条链：节点之间隔 1 拍，按 0.25 拍补满 Drag
        let sample = r#"{
            "NoteList": [
                {"id": 1, "ticks": 480, "laneStart": 0, "laneEnd": 1, "category": 13, "noteLineType": 0, "previousConnectionId": -1, "nextConnectionId": 2},
                {"id": 2, "ticks": 960, "laneStart": 0, "laneEnd": 1, "category": 13, "noteLineType": 0, "previousConnectionId": 1, "nextConnectionId": 3},
                {"id": 3, "ticks": 1440, "laneStart": 0, "laneEnd": 3, "category": 13, "noteLineType": 0, "previousConnectionId": 2, "nextConnectionId": -1}
            ]
        }"#;
        let notes = notes_of(sample);
        assert_eq!(notes.len(), 9);
        assert!(notes.iter().all(|it| it.kind == Kind::Drag));
        assert_eq!(notes[0].start(), 1.0);
        assert_eq!(notes[8].start(), 3.0);
    }

    /// 产物能被引擎读回来：Drag 数量、偏移都对得上。
    #[test]
    fn chart_parses_in_engine() {
        let score: RawScore = serde_json::from_str(SAMPLE).unwrap();
        let parsed = parse(&score).unwrap();
        let pec = build_pec(&parsed, 6.82, &Options::default());
        let chart = dps::parse::parse_pec(&pec, dps::core::ChartExtra::default()).unwrap();
        assert!((chart.offset - 6.82).abs() < 1e-9, "{}", chart.offset);
        assert_eq!(chart.lines.len(), 1);
        assert_eq!(chart.lines[0].notes.len(), 16);
    }

    #[test]
    fn output_carries_chart_config() {
        let manifest = r#"{"title": "stretch", "audioFileName": "audio.mp3"}"#;
        let source = Source {
            package: "pkg".to_owned(),
            root: "C:/pkg".to_owned(),
            files: vec![
                ("score.json".to_owned(), SAMPLE.as_bytes().to_vec()),
                ("manifest.json".to_owned(), manifest.as_bytes().to_vec()),
                ("audio.mp3".to_owned(), b"audio".to_vec()),
            ],
            single: None,
        };
        let output = source.convert(0, Options::default()).unwrap();
        let config = output
            .files
            .iter()
            .find(|(name, _)| name == "config.toml")
            .expect("产物里应当带 config.toml");
        assert_eq!(config.1, CHART_CONFIG.as_bytes());
        let table: toml::Table = toml::from_str(CHART_CONFIG).unwrap();
        assert_eq!(table.get("noteSplitStretch").and_then(|it| it.as_bool()), Some(true));
        // 黄键压淡：按键透明度 0.6、打击特效透明度 0.3
        assert_eq!(table.get("dragAlpha").and_then(|it| it.as_float()), Some(0.6));
        assert_eq!(table.get("hitFxAlphaDrag").and_then(|it| it.as_float()), Some(0.3));
        // `info.yml` 里的音频 / 曲绘写包内名字，没曲绘时写成空串 `""`
        let info = output.files.iter().find(|(name, _)| name == "info.yml").unwrap();
        let info = String::from_utf8_lossy(&info.1);
        assert!(info.contains("music: \"music.mp3\""), "{info}");
        assert!(info.contains("illustration: \"\"\n"), "{info}");
    }
}
