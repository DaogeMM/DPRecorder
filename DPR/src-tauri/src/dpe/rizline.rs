//! Rizline 谱面包的读取与打包。
//!
//! 引擎（`DPS/dps/src/parse/rizline.rs`）直接按 Rizline 的规则读 `chart.json`：
//! 判定线怎么动、按键落在哪里都由谱面自己决定。所以这里**不做任何转制**，
//! 只负责两件事：探明一个输入里有什么，以及把一张谱面连同曲绘、音乐收进一个 `.pez`。
//!
//! 收进包里的文件是 `chart.json` + `info.yml` + 音频 + 曲绘，全部摊在包根上：
//! `info.yml` 的 `format` 写 `rizline`，引擎开谱时据此走原生解析。

use anyhow::{Context, Result};
use serde::Deserialize;
use std::collections::BTreeMap;
use std::fs::File;
use std::path::{Path, PathBuf};
use zip::ZipArchive;

/// 打包选项。只影响写进 `info.yml` 的两个值——渲染参数全部由 DPS 的设置页决定，
/// 不再像旧转谱那样在这里拧判定线位置 / 流速 / 宽度。
#[derive(Clone, Copy, Debug, Deserialize)]
#[serde(default)]
pub struct Options {
    /// 定数覆盖：`> 0` 时写进 `info.yml`，`0` 表示用 `info` 里自带的
    pub level: f32,
    /// 谱面偏移（秒）
    pub delay: f64,
}

impl Default for Options {
    fn default() -> Self {
        Self { level: 0., delay: 0. }
    }
}

/// 输入里的一张谱面。
#[derive(Clone, Debug, Deserialize, serde::Serialize)]
pub struct Entry {
    /// 第几张（`convert` 的参数）
    pub index: usize,
    /// 包内路径
    pub file: String,
    pub title: String,
    pub artist: String,
    pub charter: String,
    /// 曲绘作者（写进 `info.yml`）
    pub illustrator: String,
    /// 难度名（`IN` / `HD` …，没有就用 `RIZ`）
    pub difficulty: String,
    /// 定数
    pub level: f64,
    /// 按键数
    pub notes: usize,
    /// 谱面时长（秒）
    pub duration: f64,
    /// 第一段的 BPM
    pub bpm: f64,
    /// 同层找到的音频
    pub audio: Option<String>,
    /// 同层找到的曲绘
    pub illustration: Option<String>,
}

/// 探明结果。
#[derive(Clone, Debug, Deserialize, serde::Serialize)]
pub struct Probe {
    pub charts: Vec<Entry>,
    /// 包里所有音频（含子目录）
    pub audio: Vec<String>,
    /// 包里所有图片（含子目录）
    pub illustration: Vec<String>,
    /// 输入的绝对路径
    pub root: String,
}

/// 打包结果：写到哪里、收进来多少按键。
#[derive(Clone, Debug, Deserialize, serde::Serialize)]
pub struct Output {
    /// 产物显示名（曲名 + 难度）
    pub name: String,
    /// 按键数
    pub notes: usize,
    /// 包内文件名 → 内容
    pub files: Vec<(String, Vec<u8>)>,
}

// ---------------------------------------------------------------- 谱面结构

/// 只读够用的一层：`bPM`、变速表、每行的按键时间。
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct RzlChart {
    #[serde(rename = "bPM", default = "one_twenty")]
    bpm: f64,
    #[serde(default)]
    bpm_shifts: Vec<RzlShift>,
    #[serde(default)]
    lines: Vec<RzlLine>,
}

fn one_twenty() -> f64 {
    120.
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct RzlShift {
    time: f64,
    #[serde(default = "one")]
    value: f64,
}

fn one() -> f64 {
    1.
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct RzlLine {
    #[serde(default)]
    notes: Vec<RzlNote>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct RzlNote {
    #[serde(default)]
    time: f64,
}

/// 谱面自己的 `info`（无后缀 JSON / `metadata.json` / `info.yml`）。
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

/// 元数据：谱面里的 `info` 优先，缺字段时退到文件夹名。
#[derive(Clone, Debug, Default)]
struct Meta {
    title: String,
    artist: String,
    charter: String,
    illustrator: String,
    difficulty: String,
    level: f64,
}

// ---------------------------------------------------------------- 输入

/// 一份输入：包内路径 → 内容。目录与 zip 都归一成这张表。
pub struct Source {
    files: BTreeMap<String, Vec<u8>>,
    root: String,
    /// 输入就是单个谱面文件时，只认这一张
    single: Option<String>,
}

impl Source {
    pub fn open(path: &Path) -> Result<Self> {
        let root = path.to_string_lossy().to_string();
        if path.is_dir() {
            let mut files = Vec::new();
            collect_dir(path, path, 0, &mut files)?;
            return Ok(Self::from(files, root, None));
        }
        if path.is_file() && matches!(extension_of(path).as_str(), "zip" | "pez" | "rizline") {
            let files = read_zip(path)?;
            return Ok(Self::from(files, root, None));
        }
        // 单个谱面文件：连同同目录的音频 / 曲绘 / info 一起收进来
        let name = file_name_of(path);
        let bytes = std::fs::read(path).with_context(|| format!("读不到 {}", path.display()))?;
        if !is_chart(&bytes) {
            anyhow::bail!("无法识别为 Rizline 谱面：{}", path.display());
        }
        let mut files = vec![(name.clone(), bytes)];
        if let Some(parent) = path.parent() {
            for entry in std::fs::read_dir(parent).into_iter().flatten().flatten() {
                let path = entry.path();
                if !path.is_file() {
                    continue;
                }
                let file = file_name_of(&path);
                if files.iter().any(|(it, _)| it == &file) {
                    continue;
                }
                if !(is_audio(&file) || is_image(&file) || is_meta(&file) || is_chart_file(&file)) {
                    continue;
                }
                files.push((file, std::fs::read(&path)?));
            }
        }
        Ok(Self::from(files, root, Some(name)))
    }

    fn from(files: Vec<(String, Vec<u8>)>, root: String, single: Option<String>) -> Self {
        Self { files: files.into_iter().collect(), root, single }
    }

    pub fn probe(&self) -> Result<Probe> {
        let names: Vec<String> = self.files.keys().cloned().collect();
        let audio: Vec<String> = names.iter().filter(|it| is_audio(it)).cloned().collect();
        let illustration: Vec<String> = names.iter().filter(|it| is_image(it)).cloned().collect();
        let mut charts = Vec::new();
        for (index, file) in self.chart_files().into_iter().enumerate() {
            let raw = self.parse_chart(&file)?;
            charts.push(self.entry_of(index, &file, &raw, &audio, &illustration));
        }
        Ok(Probe { charts, audio, illustration, root: self.root.clone() })
    }

    /// 打包第 `chart` 张谱面。`chart` 超出范围时落到第一张。
    pub fn convert(&self, chart: usize, options: Options) -> Result<Output> {
        let files = self.chart_files();
        let file = files
            .get(chart)
            .or_else(|| files.first())
            .with_context(|| format!("无法识别为 Rizline 谱面：{} 里没有可读的谱面文件", self.root))?;
        let raw = self.parse_chart(file)?;
        let names: Vec<String> = self.files.keys().cloned().collect();
        let audio: Vec<String> = names.iter().filter(|it| is_audio(it)).cloned().collect();
        let illustration: Vec<String> = names.iter().filter(|it| is_image(it)).cloned().collect();
        let entry = self.entry_of(chart, file, &raw, &audio, &illustration);

        let info = build_info(&entry, options);
        let mut output = vec![("chart.json".to_owned(), self.file_bytes(file)?)];
        output.push(("info.yml".to_owned(), info.into_bytes()));
        if let Some(audio) = &entry.audio {
            output.push((file_name_of(Path::new(audio)), self.file_bytes(audio)?));
        }
        if let Some(illustration) = &entry.illustration {
            output.push((file_name_of(Path::new(illustration)), self.file_bytes(illustration)?));
        }
        Ok(Output { name: output_name(&entry.title, &entry.difficulty), notes: entry.notes, files: output })
    }

    /// 能否读成 Rizline 谱面：JSON 解析得开，且至少有一个按键。
    fn chart_files(&self) -> Vec<String> {
        self.files
            .iter()
            .filter(|(name, _)| self.single.as_ref().map_or(true, |it| it == *name))
            .filter(|(_, bytes)| is_chart(bytes))
            .map(|(name, _)| name.clone())
            .collect()
    }

    fn parse_chart(&self, file: &str) -> Result<RzlChart> {
        let bytes = self.file_bytes(file)?;
        serde_json::from_slice(&bytes)
            .with_context(|| format!("无法识别为 Rizline 谱面：解析 {file} 失败"))
    }

    fn file_bytes(&self, file: &str) -> Result<Vec<u8>> {
        self.files
            .get(file)
            .cloned()
            .with_context(|| format!("包里没有 {file}"))
    }

    fn entry_of(&self, index: usize, file: &str, raw: &RzlChart, audio: &[String], illustration: &[String]) -> Entry {
        let dir = dir_of(file);
        let info = self.info_of(dir);
        let meta = meta_of(info.as_ref(), package_of(file));
        let notes = raw.lines.iter().map(|it| it.notes.len()).sum::<usize>();
        let last = raw
            .lines
            .iter()
            .flat_map(|it| it.notes.iter().map(|note| note.time))
            .fold(0., f64::max);
        Entry {
            index,
            file: file.to_owned(),
            title: title_of(&meta, package_of(file), pick_audio(dir, audio).as_deref()),
            artist: meta.artist.clone(),
            charter: meta.charter.clone(),
            illustrator: meta.illustrator.clone(),
            difficulty: meta.difficulty.clone(),
            level: meta.level,
            notes,
            duration: seconds_at(raw, last),
            bpm: raw.bpm,
            audio: pick_audio(dir, audio),
            illustration: pick_illustration(dir, illustration),
        }
    }

    /// 谱面那一层里的 `info`，没有就退到包根。
    fn info_of(&self, dir: &str) -> Option<RawInfo> {
        let mut candidates: Vec<String> = Vec::new();
        for name in ["info", "metadata.json", "info.yml", "info.yaml"] {
            candidates.push(join(dir, name));
        }
        for name in ["info", "metadata.json", "info.yml", "info.yaml"] {
            candidates.push(name.to_owned());
        }
        candidates
            .into_iter()
            .find_map(|name| self.files.get(&name).and_then(|bytes| parse_info(bytes)))
    }
}

/// 谱面 / 元数据交给 `parse_info`：JSON 与 YAML 都按 YAML 读（YAML 是 JSON 的超集）。
fn parse_info(bytes: &[u8]) -> Option<RawInfo> {
    serde_yaml::from_slice::<RawInfo>(bytes).ok()
}

/// 时长：按键时间是「拍」（200 BPM 下 1 拍 = 0.3 秒，与谱面自己写的 floorPosition 对得上），
/// 按变速表积分成秒。
fn seconds_at(raw: &RzlChart, tick: f64) -> f64 {
    if tick <= 0. || raw.bpm <= 0. {
        return 0.;
    }
    let mut shifts: Vec<(f64, f64)> = raw.bpm_shifts.iter().map(|it| (it.time, it.value.max(1e-6))).collect();
    shifts.sort_by(|a, b| a.0.total_cmp(&b.0));
    // 变速点之前的那一段用原速
    let mut points = vec![(0., 1.)];
    for &(at, value) in &shifts {
        if at > 0. {
            points.push((at, value));
        }
    }
    let mut seconds = 0.;
    for (index, &(at, multiplier)) in points.iter().enumerate() {
        let next = points.get(index + 1).map_or(tick, |it| it.0);
        let span = next.min(tick) - at;
        if span <= 0. {
            break;
        }
        seconds += span * 60. / raw.bpm / multiplier;
        if next >= tick {
            break;
        }
    }
    seconds
}

// ---------------------------------------------------------------- 元数据

/// 谱面里的 `info` 优先，缺字段时退到文件夹名。
fn meta_of(info: Option<&RawInfo>, package: &str) -> Meta {
    let info = info.cloned().unwrap_or_default();
    let title = if info.name.trim().is_empty() { info.title.trim().to_owned() } else { info.name.trim().to_owned() };
    let artist = if info.composer.trim().is_empty() { info.artist.trim().to_owned() } else { info.composer.trim().to_owned() };
    let difficulty = if !info.difficulty.trim().is_empty() {
        info.difficulty.trim().to_ascii_uppercase()
    } else if is_difficulty_folder(package) {
        package.trim().to_ascii_uppercase()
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

/// 包名能不能当难度标签：`chart` / `rizline` / `riz` 这类通用名不行。
fn is_difficulty_folder(name: &str) -> bool {
    let name = name.trim();
    !name.is_empty() && !matches!(name.to_ascii_lowercase().as_str(), "chart" | "rizline" | "riz" | "src")
}

/// `info` 里的定数可能是数字也可能是字符串。
fn value_as_f64(value: &serde_json::Value) -> Option<f64> {
    match value {
        serde_json::Value::Number(it) => it.as_f64(),
        serde_json::Value::String(it) => it.trim().parse().ok(),
        _ => None,
    }
}

/// 曲名：`info` 的 `name` → 音频名 → 包名，都没有就用 `Untitled`。
fn title_of(meta: &Meta, package: &str, audio: Option<&str>) -> String {
    let title = meta.title.trim();
    if !title.is_empty() {
        return title.to_owned();
    }
    if let Some(name) = audio {
        if let Some(stem) = Path::new(name).file_stem().map(|it| it.to_string_lossy().trim().to_owned()) {
            if !stem.is_empty() {
                return stem;
            }
        }
    }
    let package = package.trim();
    if !package.is_empty() {
        return package.to_owned();
    }
    "Untitled".to_owned()
}

/// `info.yml`：写引擎的 `ChartInfo` 认的那些键。
///
/// `music` / `illustration` 写包内名字：不写的话引擎会退回 `song.mp3` / `background.png`，
/// 包里的那份对不上，预览时读不到曲绘。
fn build_info(entry: &Entry, options: Options) -> String {
    let level = if options.level > 0. { options.level as f64 } else { entry.level };
    let level_text = if level > 0. { format!("{} {level}", entry.difficulty) } else { entry.difficulty.clone() };
    let music = entry.audio.as_ref().map(|it| file_name_of(Path::new(it))).unwrap_or_default();
    let illustration = entry.illustration.as_ref().map(|it| file_name_of(Path::new(it))).unwrap_or_default();
    let lines = [
        format!("name: {}", yaml_str(entry.title.trim())),
        format!("composer: {}", yaml_str(entry.artist.trim())),
        format!("charter: {}", yaml_str(entry.charter.trim())),
        format!("illustrator: {}", yaml_str(entry.illustrator.trim())),
        format!("diff: {}", yaml_str(&entry.difficulty)),
        format!("level: {}", yaml_str(&level_text)),
        format!("difficulty: {level:.1}"),
        format!("lvl: {level:.1}"),
        "chart: \"chart.json\"".to_owned(),
        format!("music: {}", yaml_str(&music)),
        format!("illustration: {}", yaml_str(&illustration)),
        "format: rizline".to_owned(),
        format!("offset: {}", options.delay),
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

// ---------------------------------------------------------------- 选文件

/// 音频：先看谱面那一层，再退到整个包；同一层里有 `.mp3` 与 `.ogg` 时按格式优先挑一份。
fn pick_audio(dir: &str, candidates: &[String]) -> Option<String> {
    best_audio(&same_dir(dir, candidates)).or_else(|| best_audio(&candidates.iter().collect::<Vec<_>>()))
}

fn best_audio(candidates: &[&String]) -> Option<String> {
    const ORDER: [&str; 6] = ["mp3", "ogg", "wav", "flac", "m4a", "aac"];
    let mut best: Option<(usize, &String)> = None;
    for &name in candidates {
        let rank = ORDER.iter().position(|it| *it == extension_of(Path::new(name))).unwrap_or(ORDER.len());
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
        Path::new(name).file_name().map(|it| it.to_string_lossy().to_lowercase()).unwrap_or_default()
    };
    for keyword in ["illustration", "jacket", "cover", "封面", "header"] {
        if let Some(found) = candidates.iter().find(|it| name_of(it).contains(keyword)) {
            return Some(found.to_string());
        }
    }
    candidates.first().map(|it| it.to_string())
}

/// 同一层里的候选（多层谱面包时，别把别层的音乐配进来）。
fn same_dir<'a>(dir: &str, candidates: &'a [String]) -> Vec<&'a String> {
    candidates.iter().filter(|it| dir_of(it) == dir).collect()
}

fn extension_of(path: &Path) -> String {
    path.extension().map(|it| it.to_string_lossy().to_ascii_lowercase()).unwrap_or_default()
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

/// `info` 的几种写法。
fn is_meta(name: &str) -> bool {
    matches!(file_name_of(Path::new(name)).as_str(), "info" | "metadata.json" | "info.yml" | "info.yaml")
}

/// 谱面文件本身（按扩展名粗筛，内容在 `chart_files` 里再验）。
fn is_chart_file(name: &str) -> bool {
    extension_of(Path::new(name)) == "json" && !is_meta(name)
}

/// 能不能当 Rizline 谱面读：JSON 解析得开，且至少有一个按键。
fn is_chart(bytes: &[u8]) -> bool {
    serde_json::from_slice::<RzlChart>(bytes)
        .map(|raw| raw.lines.iter().any(|line| !line.notes.is_empty()))
        .unwrap_or(false)
}

fn dir_of(name: &str) -> &str {
    name.rsplit_once('/').map(|(dir, _)| dir).unwrap_or("")
}

fn package_of(file: &str) -> &str {
    file.rsplit_once('/').map(|(dir, _)| dir).unwrap_or("")
}

fn join(dir: &str, name: &str) -> String {
    if dir.is_empty() {
        name.to_owned()
    } else {
        format!("{dir}/{name}")
    }
}

fn file_name_of(path: &Path) -> String {
    path.file_name().map(|it| it.to_string_lossy().to_string()).unwrap_or_default()
}

// ---------------------------------------------------------------- 收文件

/// 目录：最多两层，只收音频 / 图片 / json / `info`。
fn collect_dir(root: &Path, dir: &Path, depth: u32, out: &mut Vec<(String, Vec<u8>)>) -> Result<()> {
    if depth > 2 {
        return Ok(());
    }
    let mut entries: Vec<_> = std::fs::read_dir(dir).with_context(|| format!("读不到 {}", dir.display()))?.flatten().collect();
    entries.sort_by_key(|it| it.file_name());
    for entry in entries {
        let path = entry.path();
        let name = file_name_of(&path);
        if name.starts_with('.') {
            continue;
        }
        if path.is_dir() {
            collect_dir(root, &path, depth + 1, out)?;
            continue;
        }
        if !(is_audio(&name) || is_image(&name) || is_meta(&name) || extension_of(&path) == "json") {
            continue;
        }
        if let Some(relative) = relative(root, &path) {
            out.push((relative, std::fs::read(&path)?));
        }
    }
    Ok(())
}

fn read_zip(path: &Path) -> Result<Vec<(String, Vec<u8>)>> {
    let file =
        File::open(path).with_context(|| format!("无法识别为 Rizline 谱面：{}", path.display()))?;
    let mut archive =
        ZipArchive::new(file).with_context(|| format!("无法识别为 Rizline 谱面包：{}", path.display()))?;
    let mut out = Vec::new();
    for index in 0..archive.len() {
        let mut entry = archive.by_index(index)?;
        let Some(name) = entry.enclosed_name() else { continue };
        let name = name.to_string_lossy().replace('\\', "/");
        if entry.is_dir() || name.contains("__MACOSX") || name.rsplit('/').next().is_some_and(|it| it.starts_with('.')) {
            continue;
        }
        let mut bytes = Vec::new();
        std::io::copy(&mut entry, &mut bytes)?;
        out.push((name, bytes));
    }
    Ok(out)
}

fn relative(root: &Path, path: &Path) -> Option<String> {
    let path = path.strip_prefix(root).ok()?;
    Some(path.to_string_lossy().replace('\\', "/"))
}
