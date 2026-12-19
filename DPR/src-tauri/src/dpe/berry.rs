//! Berry Melody 谱面（`.txt`）→ Phigros 谱面（装进 `.pez`）。
//!
//! Berry Melody 的谱面是一份纯文本，分 `#info` / `#speed` / `#anim` / `#note` 四节，
//! 音符只有三种：`Tap` / `Drag` / `Hold`，全是「时间 + 横坐标 + 宽度」的三元组
//! （见 `E:\PRT\Resource\BerryMelody\谱面格式-按键.md`）。它的横坐标本来就在 `-1~1` 上铺开、
//! 每个音符自带宽度，长条还会边走边改横坐标 —— 这正好是 PEC 的模型（`n1` / `n4` / `n2` +
//! `&` 宽度 + `~` 折线），所以整张谱面写成 `chart.pec`，不折成定轨。
//!
//! 三条换算：
//!
//! - **时间**：Berry 的音符时间是「拍」，`#speed` 里的 `BpmChange = 起拍, BPM, …` 就是拍速表，
//!   直接照抄成 PEC 的 `bp`，不用换秒再换回来。
//! - **横坐标**：PEC 的按键横坐标除以 1024 就是世界坐标（`DPS/dps/src/parse/pec.rs` 的
//!   `position_x = it.take_f32()? / 1024.`），而世界坐标里横向 1 单位是半个屏宽，
//!   Berry 的 `x` 同样以 `±1` 铺满屏宽，两边同尺度，乘 1024 就是落点。
//! - **宽度**：PEC 的 `&` 缩的是按键的横向，约定「一个轨道宽 = 1」；Berry 的 `w` 是屏宽的比例，
//!   `0.25` 恰好是一轨（八轨铺满 `-1~1`），所以写成 `w / 0.25`，再乘页面上的宽度倍率。
//!
//! Berry 的 `#anim`（判定线的黑线动画）不参与转换：那一节是判定线的装饰，游玩只需要三个音符表。
//! `Bpm_Start` 包住的音符按另一张 BPM 表计时（286 份官方谱面里只有 7 份用到），这里不处理，
//! 一律按 `BpmGroup:Base` 那张表换算 —— 用到它的谱面时间会偏，其余谱面不受影响。
//!
//! 这个模块只管解析与生成，路径与压缩包读写都由调用方（DPR 的命令层）负责，
//! 与 `dpe/malody.rs` 同一个做法：它既能被预览入口编进去，也能被 `DPR/src-tauri` 按路径引用。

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
    /// 按键宽度的额外倍率：Berry 的宽度先按「一个轨道宽 = 1」折算，再乘这个倍率。
    pub width: f64,
    /// 难度定数：写进 `info.yml` 的 `difficulty`。谱面文件里的 `Level` 是占位值（恒为 `0`），
    /// 真实定数只存在于游戏的曲库信息里，所以由页面填。
    pub level: f32,
    /// 延迟，毫秒：正数让音乐比谱面晚这么多（谱面整体提前），负数是反过来。
    /// 谱面自带的 `ChartDelay` / `MusicDelay` 在拍速换算里用不上，需要对齐时只能手动调这里。
    pub delay: f64,
}

impl Default for Options {
    fn default() -> Self {
        Self { line_y: 0.12, speed: 2.7, width: 1.0, level: 0.0, delay: 0.0 }
    }
}

/// 包内的一张谱面（转换页列表里的一行）。
#[derive(Clone, Debug, Serialize)]
pub struct Entry {
    /// 在 [`Probe::charts`] 里的下标，转换时原样传回。
    pub index: usize,
    /// 谱面文件相对包根的路径（谱面放在下一层文件夹里时带那一段）
    pub file: String,
    pub title: String,
    pub artist: String,
    pub charter: String,
    /// 难度名（`REALITY` / `ILLUSION` / `TWIST` / `RUIN`），由文件名后缀认出来的
    pub difficulty: String,
    /// 谱面里写的 `Level`（官方谱面基本都是占位的 `0`）
    pub level: f64,
    /// 可演奏音符数（Tap + Drag + Hold）
    pub notes: usize,
    /// 其中长条的条数
    pub holds: usize,
    /// 谱面时长，秒
    pub duration: f64,
    /// 基准 BPM（拍速表第一个正数）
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
    /// 谱面包里的各个条目：`info.yml`、`chart.pec`、音频、曲绘。
    pub files: Vec<(String, Vec<u8>)>,
}

/// 音符的种类。Berry 只有这三种。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Kind {
    Tap,
    Drag,
    Hold,
}

/// 一个音符：种类 + 三元组序列 `(拍, 横坐标, 宽度)`。Tap / Drag 只有一组，Hold 是折线。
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

/// `#info` 节里用得上的那几个字段。
#[derive(Clone, Debug, Default)]
struct Meta {
    title: String,
    artist: String,
    charter: String,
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

/// 转换的输入：一个谱面包（文件夹或 `.zip`）、或者单个 `.txt` 谱面。
///
/// 一个正常的 Berry Melody 谱面包只有三件东西：音乐、曲绘、谱面（谱面文件名末尾带难度代号）。
/// 所以打开时就把整包读进内存（音频十几 MB，谱面一两 MB），文件夹与压缩包之后走同一条路径，
/// 探明与转换都只读这份快照。
pub struct Source {
    /// 包名（文件夹名 / 压缩包名去后缀）：谱面文件名里没有难度代号时，难度从它末尾读
    package: String,
    /// 输入本身（文件夹、压缩包，或单张谱面所在的文件夹）：页面读曲绘用
    root: String,
    /// 包里的全部文件：相对路径 → 字节
    files: Vec<(String, Vec<u8>)>,
    /// 输入是单个 `.txt` 时只转它
    single: Option<String>,
}

impl Source {
    /// 打开一个输入。单个 `.txt` 只转它，音频与曲绘从它所在的文件夹里找。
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
            "txt" => {
                let name = file_name_of(path);
                let bytes = std::fs::read(path)
                    .with_context(|| format!("读不出谱面 {}", path.display()))?;
                let parent = path
                    .parent()
                    .filter(|it| !it.as_os_str().is_empty())
                    .unwrap_or(Path::new("."));
                let mut files = vec![(name.clone(), bytes)];
                // 同一层里的音频与曲绘一起收进来：单独拖一张谱面时只能这么找到音乐
                if let Ok(entries) = std::fs::read_dir(parent) {
                    for entry in entries.flatten() {
                        let mate = file_name_of(&entry.path());
                        if mate == name || !(is_audio(&mate) || is_image(&mate)) {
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
                "无法识别为 Berry Melody 谱面（{other}）：请选择谱面包文件夹、.zip 谱面包或 .txt 谱面文件"
            ),
        }
    }

    /// 输入里能转的谱面文件名（按名字排好，顺序稳定）。
    ///
    /// 认谱面看内容不看名字：同一个文件夹里还可能躺着说明文档、剧情脚本之类的 `.txt`。
    pub fn charts(&self) -> Result<Vec<String>> {
        if let Some(name) = &self.single {
            return Ok(vec![name.clone()]);
        }
        let mut charts: Vec<String> = self
            .files
            .iter()
            .filter(|(name, bytes)| extension_of(Path::new(name)) == "txt" && is_chart(bytes))
            .map(|(name, _)| name.clone())
            .collect();
        charts.sort();
        if charts.is_empty() {
            bail!("无法识别为 Berry Melody 谱面：找不到带 `#note` 的 `.txt` 谱面");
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
        let (_, bytes) = self
            .files
            .iter()
            .find(|(file, _)| file == name)
            .with_context(|| format!("包里没有 {name}"))?;
        let text = std::str::from_utf8(bytes).with_context(|| format!("谱面不是 UTF-8：{name}"))?;
        parse(text).with_context(|| format!("无法识别为 Berry Melody 谱面：解析 {name} 失败"))
    }

    /// 探明输入里能转什么。
    pub fn probe(&self) -> Result<Probe> {
        let (audio, illustration) = self.candidates();
        let names = self.charts()?;
        let mut charts = Vec::with_capacity(names.len());
        for (index, name) in names.iter().enumerate() {
            let parsed = self.load(name)?;
            charts.push(entry_of(index, name, &self.package, &parsed, &audio, &illustration));
        }
        Ok(Probe {
            charts,
            audio,
            illustration,
            root: self.root.clone(),
        })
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
            bail!("这张谱面里没有音符（`#note` 节里的 Tap / Drag / Hold 都是空的）");
        }
        let (audio, illustration) = self.candidates();
        let audio = pick_audio(&audio).with_context(|| {
            format!("谱面包里没有音频，请把音乐一起放进去（`.mp3` / `.ogg` 之类）")
        })?;
        let illustration = pick_illustration(&illustration);
        let title = title_from(&parsed, Some(&audio), &self.package);

        let audio_bytes = self
            .read(&audio)
            .with_context(|| format!("读不出音频 {audio}"))?;
        let audio_entry = format!("music{}", dotted_extension(Path::new(&audio)));
        // 曲绘在包里的名字统一成 `illustration.<后缀>`：`info.yml` 引用的是**包内名字**，
        // 不是源文件的名字（源文件名里有曲名，写进去就成了包内不存在的路径）
        let illustration_entry = illustration
            .as_ref()
            .map(|name| format!("illustration{}", dotted_extension(Path::new(name))));

        let mut files = Vec::with_capacity(4);
        let chart_bytes = build_pec(&parsed, &options).into_bytes();
        let info = build_info(
            &parsed,
            &title,
            &name,
            &self.package,
            &audio_entry,
            illustration_entry.as_deref(),
            options,
        );
        files.push(("info.yml".to_owned(), info.into_bytes()));
        files.push(("chart.pec".to_owned(), chart_bytes));
        files.push((audio_entry, audio_bytes));
        if let (Some(source), Some(entry)) = (&illustration, illustration_entry.as_ref()) {
            if let Ok(bytes) = self.read(source) {
                files.push((entry.clone(), bytes));
            }
        }

        Ok(Output {
            name: output_name(&title, &name, &self.package),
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
        if !(is_audio(&relative) || is_image(&relative) || extension_of(&path) == "txt") {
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
    let file = std::fs::File::open(path)
        .with_context(|| format!("无法识别为 Berry Melody 谱面包：{}", path.display()))?;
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
        if name.starts_with("__MACOSX") || name.rsplit('/').next().is_some_and(|it| it.starts_with('.')) {
            continue;
        }
        let mut bytes = Vec::with_capacity(entry.size() as usize);
        entry.read_to_end(&mut bytes)?;
        files.push((name, bytes));
    }
    Ok(files)
}

/// 这份字节是不是一张谱面：`#note` 与 `#info` 两节都得有。
fn is_chart(bytes: &[u8]) -> bool {
    std::str::from_utf8(bytes).is_ok_and(|text| text.contains("#note") && text.contains("#info"))
}

fn relative(root: &Path, path: &Path) -> Option<String> {
    path.strip_prefix(root)
        .ok()
        .map(|it| it.to_string_lossy().replace('\\', "/"))
}

fn file_name_of(path: &Path) -> String {
    path.file_name().map(|it| it.to_string_lossy().to_string()).unwrap_or_default()
}

fn file_stem_of(path: &Path) -> String {
    path.file_stem().map(|it| it.to_string_lossy().to_string()).unwrap_or_default()
}

/// 解析一份谱面文本。
fn parse(text: &str) -> Result<Parsed> {
    let text = text.strip_prefix('\u{feff}').unwrap_or(text);
    let lines: Vec<&str> = text.lines().map(str::trim).collect();

    let mut meta = Meta::default();
    // 裸写的 `BpmChange:` 与 `BpmGroup:名字:` 里的 `$ BpmChange =` 分开收，最后再挑一张表
    let mut bare: Vec<(f64, f64)> = Vec::new();
    let mut groups: Vec<(String, Vec<(f64, f64)>)> = Vec::new();
    let mut current: Option<usize> = None;
    let mut notes: Vec<Note> = Vec::new();

    let mut section = "";
    let mut i = 0;
    while i < lines.len() {
        let line = lines[i];
        i += 1;
        if line.is_empty() {
            continue;
        }
        if line.starts_with('#') {
            section = line;
            continue;
        }
        match section {
            "#info" => {
                let Some((key, value)) = split_field(line) else { continue };
                match key {
                    "Title" => meta.title = value,
                    "Artist" => meta.artist = value,
                    "Charter" => meta.charter = value,
                    "Level" => meta.level = value.parse().unwrap_or(0.0),
                    _ => {}
                }
            }
            "#speed" => {
                if let Some(rest) = line.strip_prefix("BpmGroup:") {
                    // `BpmGroup:Base:{` —— 名字在 `BpmGroup:` 与 `:{` 之间
                    let name = rest
                        .trim_end_matches('{')
                        .trim_end_matches(':')
                        .trim()
                        .to_owned();
                    groups.push((name, Vec::new()));
                    current = Some(groups.len() - 1);
                } else if line.starts_with("};") {
                    current = None;
                } else if let Some(rest) = line.strip_prefix("BpmChange:") {
                    if let Some(point) = bpm_point(rest) {
                        bare.push(point);
                    }
                } else if let Some(rest) = line.strip_prefix("$ BpmChange") {
                    let rest = rest.trim_start_matches([' ', '=']);
                    if let Some(point) = bpm_point(rest) {
                        if let Some(at) = current {
                            groups[at].1.push(point);
                        }
                    }
                }
            }
            "#note" => {
                let Some((key, rest)) = split_note_line(line) else { continue };
                match key {
                    "Tap" | "Drag" | "Hold" => {
                        // 一条音符可能折成好几行：值以逗号收尾就接着往下读
                        let mut values = rest.to_owned();
                        while !line_ends_statement(&values) && i < lines.len() {
                            values.push(' ');
                            values.push_str(lines[i]);
                            i += 1;
                        }
                        let values = strip_statement_end(&values);
                        let numbers = parse_numbers(values);
                        if numbers.is_empty() || numbers.len() % 3 != 0 {
                            bail!(
                                "第 {i} 行的 {key} 音符数字个数不是 3 的倍数：{}",
                                values.trim()
                            );
                        }
                        let kind = match key {
                            "Tap" => Kind::Tap,
                            "Drag" => Kind::Drag,
                            _ => Kind::Hold,
                        };
                        let points = numbers
                            .chunks(3)
                            .map(|it| (it[0], it[1], it[2]))
                            .collect::<Vec<_>>();
                        notes.push(Note { kind, points });
                    }
                    "Bpm_Start" => {
                        // `Bpm_Start::{ $BpmGroup=名字 };`：整块跳过（那一小段按别的表计时，见模块注释）
                        if !line.ends_with("};") {
                            skip_block(&lines, &mut i, "};");
                        }
                    }
                    "Bpm_End" => {}
                    "[" | "{" => {
                        // 音符后面的属性块与 `$ Block` 标记块：只影响判定线的装饰与按键的绘制，
                        // 音符本体已经由三元组定死，整块跳过
                        let end = if key == "{" { "};" } else { "];" };
                        // 单行写全的块（`{ $ Block = False };`）不用再往下跳
                        if !line.ends_with(end) {
                            skip_block(&lines, &mut i, end);
                        }
                    }
                    _ => {}
                }
            }
            _ => {}
        }
    }

    if notes.is_empty() {
        bail!("`#note` 节里没有找到 Tap / Drag / Hold");
    }
    notes.sort_by(|a, b| a.start().total_cmp(&b.start()));

    let timeline = pick_timeline(&bare, &groups);
    Ok(Parsed { meta, timeline, notes })
}

/// 挑一张拍速表：有 `Base` 组就用它，否则用裸写的 `BpmChange:`，再否则用第一个组。
fn pick_timeline(bare: &[(f64, f64)], groups: &[(String, Vec<(f64, f64)>)]) -> Vec<(f64, f64)> {
    let chosen = groups
        .iter()
        .find(|(name, _)| name.eq_ignore_ascii_case("base"))
        .map(|(_, points)| points.as_slice())
        .or_else(|| (!bare.is_empty()).then_some(bare))
        .or_else(|| groups.iter().find(|(_, points)| !points.is_empty()).map(|(_, it)| it.as_slice()));
    let mut points: Vec<(f64, f64)> = chosen.unwrap_or_default().to_vec();
    // 只认正数 BPM，按拍排好，同一拍留第一条，首项补到 0 拍
    points.retain(|(_, bpm)| *bpm > 0.0);
    points.sort_by(|a, b| a.0.total_cmp(&b.0));
    points.dedup_by(|a, b| (a.0 - b.0).abs() < 1e-6);
    match points.first().copied() {
        Some((beat, bpm)) if beat > 0.0 => {
            points.insert(0, (0.0, bpm));
            points
        }
        Some(_) => points,
        None => vec![(0.0, 120.0)],
    }
}

/// `BpmChange` / `$ BpmChange` 后面的数字：`起拍, BPM, …`，后面的字段与计时无关。
fn bpm_point(text: &str) -> Option<(f64, f64)> {
    let mut it = text.trim_start_matches([' ', '=']).split(',').map(str::trim);
    let beat = it.next()?.parse().ok()?;
    let bpm = it.next()?.parse().ok()?;
    Some((beat, bpm))
}

/// `Key: 值;` / `Key = 值` 这种单值字段。
fn split_field(line: &str) -> Option<(&str, String)> {
    let at = line.find([':', '='])?;
    let key = line[..at].trim();
    let value = line[at + 1..].trim().trim_end_matches(';').trim().to_owned();
    Some((key, value))
}

/// 拆开 `#note` 的一行：`Tap: 1, 0, 0.25;` → (`Tap`, `1, 0, 0.25`)。
fn split_note_line(line: &str) -> Option<(&str, &str)> {
    if let Some(rest) = line.strip_prefix('[') {
        return Some(("[", rest));
    }
    if let Some(rest) = line.strip_prefix('{') {
        return Some(("{", rest));
    }
    let at = line.find(':')?;
    let key = line[..at].trim();
    // `Tap` / `Drag` / `Hold` 后面可能直接跟 `::`（`Bpm_Start::{`），键名不受影响
    let key = key.trim_end_matches(':').trim();
    Some((key, &line[at + 1..]))
}

/// 一条音符语句是否写完了：值以 `;` 或 `:` 收尾（`:` 是后面还挂着一个 `{ … }` 标记块）。
fn line_ends_statement(text: &str) -> bool {
    let text = text.trim();
    text.ends_with(';') || text.ends_with(':')
}

/// 去掉语句末尾的 `;` 与挂着的 `:`。
fn strip_statement_end(text: &str) -> &str {
    text.trim().trim_end_matches([';', ':']).trim()
}

/// 逗号分隔的数字。
fn parse_numbers(text: &str) -> Vec<f64> {
    text.split(',')
        .map(str::trim)
        .filter(|it| !it.is_empty())
        .filter_map(|it| it.parse::<f64>().ok())
        .collect()
}

/// 跳过一块 `[ … ];` / `{ … };`，`i` 停在这块的结束行之后。
fn skip_block(lines: &[&str], i: &mut usize, end: &str) {
    // 一开始的那一行本身可能就带着结尾（`{ $ Block = False };`）
    while *i < lines.len() {
        let line = lines[*i];
        *i += 1;
        if line.ends_with(end) {
            return;
        }
    }
}

/// 拍 → 秒：沿拍速表分段累加。
fn seconds_at(timeline: &[(f64, f64)], beat: f64) -> f64 {
    let mut seconds = 0.0;
    let mut last_beat = timeline[0].0;
    let mut last_bpm = timeline[0].1;
    for &(next_beat, bpm) in timeline.iter().skip(1) {
        if next_beat >= beat {
            break;
        }
        seconds += (next_beat - last_beat) * 60.0 / last_bpm;
        last_beat = next_beat;
        last_bpm = bpm;
    }
    seconds + (beat - last_beat) * 60.0 / last_bpm
}

// ---------------------------------------------------------------- PEC

/// PGR 的按键高度是「秒 × 流速 ÷ 它」，PEC 的判定线高度却是直接积分流速，两边要下落得一样快，
/// 就得把这份换算折进 `cv` 的数值里（值见 `DPS/dps/src/core.rs`）。
const HEIGHT_RATIO: f64 = 0.83175;

/// PEC 的 `cv` 数值与流速之间还隔着这一份：解析器把它除以 5.85 才是流速（见 `pec.rs` 的 `b"v"`）。
const PEC_SPEED_SCALE: f64 = 5.85;

/// Berry 的宽度里「一个轨道宽」是多少：八轨铺满 `-1~1`，一轨就是 `0.25`。
const LANE_WIDTH: f64 = 0.25;

/// 折成 PEC：一条横判定线 + 一批带自己宽度的按键。
fn build_pec(parsed: &Parsed, options: &Options) -> String {
    let line_y = options.line_y.clamp(0., 1.) as f64;
    let speed = options.speed.max(0.01);
    let width_scale = options.width.max(0.01);

    // 第一行是音频偏移（毫秒）：解析器按 `值 / 1000 - 0.15` 折成谱面偏移，这里写 150 就是零偏移；
    // 页面上的「延迟」直接加在这上面，正数让音乐比谱面晚
    let mut text = format!("{}\n", num(150. + options.delay));
    // `bp` 必须全部写在按键与事件之前
    for (beat, bpm) in &parsed.timeline {
        text.push_str(&format!("bp {} {}\n", num(*beat), num(*bpm)));
    }
    // 判定线：`cp` 的 x 归一化后是 0（1024 是正中），y 按 `值 / 1400 × 2 - 1` 折算
    text.push_str(&format!("cp 0 0 1024 {}\n", num(line_y * 1400.)));
    text.push_str(&format!(
        "cv 0 0 {}\n",
        num(speed * PEC_SPEED_SCALE / HEIGHT_RATIO)
    ));

    for note in &parsed.notes {
        let (beat, x, width) = note.points[0];
        let at = num(x * 1024.);
        match note.kind {
            Kind::Tap => text.push_str(&format!("n1 0 {} {} 1 0\n", num(beat), at)),
            Kind::Drag => text.push_str(&format!("n4 0 {} {} 1 0\n", num(beat), at)),
            Kind::Hold => text.push_str(&format!(
                "n2 0 {} {} {} 1 0\n",
                num(beat),
                num(note.end()),
                at
            )),
        }
        // 宽度写一行 `&`：它缩放的是按键的横向（一个轨道宽 = 1）
        let size = (width / LANE_WIDTH * width_scale).clamp(0.2, 8.);
        if (size - 1.).abs() > 1e-4 {
            text.push_str(&format!("& {}\n", num(size)));
        }
        // 长条边走边改横坐标：`~ 进度 横坐标 …`，dps 把条身沿这条折线铺成曲线
        if note.kind == Kind::Hold && note.points.len() > 2 && moves(note) {
            let start = note.start();
            let span = (note.end() - start).max(1e-6);
            let mut path = String::from("~");
            for (beat, x, _) in &note.points {
                let progress = ((beat - start) / span).clamp(0., 1.);
                path.push_str(&format!(" {} {}", num(progress), num(x * 1024.)));
            }
            text.push_str(&path);
            text.push('\n');
        }
    }
    text
}

/// 长条的折线里有没有横向位移（没有就不用写 `~`）。
fn moves(note: &Note) -> bool {
    let first = note.points[0].1;
    note.points.iter().any(|it| (it.1 - first).abs() > 1e-6)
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

/// 难度名：谱面文件名末尾的 `RL` / `IL` / `TT` / `RU`（`白と黒のバケモノ RU.txt` 的 `RU`），
/// 也兼容 `_RU` / `-RU` / 全名 `RUIN` 这几种写法；谱面名里没有就从包名末尾读，
/// 两处都认不出来就留空。
fn difficulty_of(file: &str, package: &str) -> String {
    let stem_of = |name: &str| {
        Path::new(name)
            .file_stem()
            .map(|it| it.to_string_lossy().to_string())
            .unwrap_or_default()
    };
    difficulty_token(&stem_of(file))
        .or_else(|| difficulty_token(package))
        .unwrap_or_default()
}

/// 一串名字末尾的难度代号（`白と黒のバケモノ RU` → `RUIN`）。
fn difficulty_token(name: &str) -> Option<String> {
    let tail = name.rsplit([' ', '_', '-', '.']).next()?.to_ascii_uppercase();
    Some(
        match tail.as_str() {
            "RL" | "REALITY" => "REALITY",
            "IL" | "ILLUSION" => "ILLUSION",
            "TT" | "TWIST" => "TWIST",
            "RU" | "RUIN" => "RUIN",
            _ => return None,
        }
        .to_owned(),
    )
}

/// 音频：同一首歌常有 `.mp3` 与 `.ogg` 两份，按格式优先挑一份。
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

/// 曲绘：优先名字里带 `header` 的那张（Berry 的曲绘表头），否则认 `封面` / `cover` / `jacket`，
/// 再否则取排在最前的那张。谱面包里正常只有一张图，这条链只是给杂乱的老素材兜底。
fn pick_illustration(candidates: &[String]) -> Option<String> {
    let name_of = |name: &String| {
        Path::new(name)
            .file_name()
            .map(|it| it.to_string_lossy().to_lowercase())
            .unwrap_or_default()
    };
    for keyword in ["header", "封面", "cover", "jacket"] {
        if let Some(found) = candidates.iter().find(|it| name_of(it).contains(keyword)) {
            return Some(found.clone());
        }
    }
    candidates.first().cloned()
}

fn entry_of(
    index: usize,
    file: &str,
    package: &str,
    parsed: &Parsed,
    audio: &[String],
    illustration: &[String],
) -> Entry {
    let picked = pick_audio(audio);
    Entry {
        index,
        file: file.to_owned(),
        title: title_from(parsed, picked.as_deref(), package),
        artist: parsed.meta.artist.trim().to_owned(),
        charter: parsed.meta.charter.trim().to_owned(),
        difficulty: difficulty_of(file, package),
        level: parsed.meta.level,
        notes: parsed.notes.len(),
        holds: parsed.notes.iter().filter(|it| it.kind == Kind::Hold).count(),
        duration: parsed.duration(),
        bpm: parsed.timeline[0].1,
        audio: picked,
        illustration: pick_illustration(illustration),
    }
}

/// 曲名：`#info` 里的 `Title` 是编辑器留下的占位串（`黑白monster1` 这类），音频文件名才是真曲名；
/// 音频名是 `music` / `bgm` 这种通用名时退回包名（去掉末尾的难度代号），两个都空才用 `#info`。
fn title_from(parsed: &Parsed, audio: Option<&str>, package: &str) -> String {
    const GENERIC: [&str; 7] = ["music", "bgm", "bga", "audio", "song", "track", "音乐"];
    if let Some(name) = audio {
        let stem = Path::new(name)
            .file_stem()
            .map(|it| it.to_string_lossy().to_string())
            .unwrap_or_default();
        // 提取出来的音频名可能带「音乐 」这种前缀，去掉
        let stem = match stem.split_once(' ') {
            Some((head, tail)) if head == "音乐" => tail.to_owned(),
            _ => stem,
        };
        let stem = stem.trim();
        if !stem.is_empty() && !GENERIC.contains(&stem.to_lowercase().as_str()) {
            return stem.to_owned();
        }
    }
    let from_package = package_stem(package);
    if !from_package.is_empty() {
        return from_package;
    }
    let title = parsed.meta.title.trim();
    if title.is_empty() {
        "Untitled".to_owned()
    } else {
        title.to_owned()
    }
}

/// 包名去掉末尾的难度代号：`白と黒のバケモノ RUIN` → `白と黒のバケモノ`。
fn package_stem(package: &str) -> String {
    let mut parts: Vec<&str> = package.split([' ', '_', '-']).collect();
    if parts.len() > 1 && difficulty_token(parts[parts.len() - 1]).is_some() {
        parts.pop();
    }
    parts.join(" ").trim().to_owned()
}

/// `info.yml`：只写单字键（`ChartInfo` 按 camelCase 反序列化，单字键两边同名）。
fn build_info(
    parsed: &Parsed,
    title: &str,
    file: &str,
    package: &str,
    music: &str,
    illustration: Option<&str>,
    options: Options,
) -> String {
    let difficulty = difficulty_of(file, package);
    let difficulty = if difficulty.is_empty() { "Berry".to_owned() } else { difficulty };
    let level = options.level.max(0.0);
    let level_text = if level > 0.0 {
        format!("{difficulty} {level}")
    } else {
        difficulty.clone()
    };
    let lines = [
        format!("name: {}", yaml_str(title)),
        format!("composer: {}", yaml_str(parsed.meta.artist.trim())),
        format!("charter: {}", yaml_str(parsed.meta.charter.trim())),
        format!("illustrator: {}", yaml_str("")),
        format!("level: {}", yaml_str(&level_text)),
        format!("difficulty: {level:.1}"),
        format!("diff: {}", yaml_str(&difficulty)),
        "chart: chart.pec".to_owned(),
        format!("music: {music}"),
        format!("illustration: {}", illustration.unwrap_or("")),
        "format: pec".to_owned(),
        // Berry 的长条没有头：不画头、按下去不放打击音，头与尾各计一个物量。
        "berryHold: true".to_owned(),
    ];
    lines.join("\n") + "\n"
}

/// YAML 里的一段文本：一律写成双引号字符串，换行压成空格。
fn yaml_str(text: &str) -> String {
    let text = text
        .replace(['\r', '\n'], " ")
        .replace('\\', "\\\\")
        .replace('"', "\\\"");
    format!("\"{text}\"")
}

/// 产物文件名（不含扩展名）：`<曲名>.<难度>`。
fn output_name(title: &str, file: &str, package: &str) -> String {
    let difficulty = difficulty_of(file, package);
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
        "berry".to_owned()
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

    /// 一小段三节齐全的谱面：两行重复的拍速、一条 Tap、一条带 `$ Block` 的 Drag、一条折线 Hold。
    const SAMPLE: &str = "\u{feff}#info\nTitle: 占位;\nArtist: 作曲;\nCharter: 谱师;\nBpmText: 205;\nLevel: 0;\n\n#speed\nBpmGroup:Base:{\n$ BpmChange = 0, 205, 1, 0\n};\n\n#anim\nEnvironment: Moon;\n\n#note\nTap: 5, 0.25, 0.25;\nDrag: 6, -0.5, 0.19:\n{\n$ Block = False\n};\nHold: 20, 0, 0.25, 20.5, 0.5, 0.25, 21, -0.29, 0.25;\n[\n$ Freq = 40\n];\n";

    #[test]
    fn parses_three_kinds() {
        let parsed = parse(SAMPLE).unwrap();
        assert_eq!(parsed.notes.len(), 3);
        assert_eq!(parsed.timeline, vec![(0.0, 205.0)]);
        assert_eq!(parsed.meta.charter, "谱师");
        assert_eq!(parsed.notes[0].kind, Kind::Tap);
        assert_eq!(parsed.notes[0].points, vec![(5.0, 0.25, 0.25)]);
        assert_eq!(parsed.notes[1].kind, Kind::Drag);
        assert_eq!(parsed.notes[2].kind, Kind::Hold);
        assert_eq!(parsed.notes[2].points.len(), 3);
        assert_eq!(parsed.notes[2].end(), 21.0);
    }

    /// 折行的长条：值以逗号收尾时要接着往下读。
    #[test]
    fn parses_wrapped_hold() {
        let text = "#info\n#speed\nBpmChange: 0, 120, 1;\n#note\nHold: 1, 0, 0.25,\n2, 0.5, 0.25,\n3, 0, 0.25;\n";
        let parsed = parse(text).unwrap();
        assert_eq!(parsed.notes.len(), 1);
        assert_eq!(parsed.notes[0].points, vec![(1.0, 0.0, 0.25), (2.0, 0.5, 0.25), (3.0, 0.0, 0.25)]);
    }

    #[test]
    fn pec_has_timeline_and_notes() {
        let parsed = parse(SAMPLE).unwrap();
        let pec = build_pec(&parsed, &Options::default());
        let lines: Vec<&str> = pec.lines().collect();
        assert_eq!(lines[0], "150");
        assert_eq!(lines[1], "bp 0 205");
        assert!(pec.contains("n1 0 5 256 1 0"));
        assert!(pec.contains("n4 0 6 -512 1 0"));
        assert!(pec.contains("n2 0 20 21 0 1 0"));
        // 宽 0.25 恰好一轨 → 不写 `&`；Hold 的横坐标变了 → 写 `~`
        assert!(!pec.contains("& 1\n"));
        assert!(pec.contains("~ 0 0 0.5 512 1 -296.96"));
    }

    #[test]
    fn difficulty_comes_from_file_name() {
        assert_eq!(difficulty_of("HeiBai RU.txt", ""), "RUIN");
        assert_eq!(difficulty_of("其他难度/HeiBai IL.txt", ""), "ILLUSION");
        assert_eq!(difficulty_of("song_TT.txt", ""), "TWIST");
        assert_eq!(difficulty_of("whatever.txt", ""), "");
        // 谱面名里没有难度代号时从包名末尾读
        assert_eq!(difficulty_of("chart.txt", "白と黒のバケモノ RUIN"), "RUIN");
        assert_eq!(package_stem("白と黒のバケモノ RUIN"), "白と黒のバケモノ");
    }

    #[test]
    fn timeline_falls_back_to_bare_changes() {
        let text = "#speed\nBpmChange: 0, 180, 1;\nBpmChange: 8, 90, 1;\n#note\nTap: 1, 0, 0.25;\n";
        assert_eq!(parse(text).unwrap().timeline, vec![(0.0, 180.0), (8.0, 90.0)]);
    }

    #[test]
    fn seconds_follow_tempo_changes() {
        let timeline = vec![(0.0, 120.0), (4.0, 240.0)];
        // 前 4 拍 120 BPM = 2 秒，之后 4 拍 240 BPM = 1 秒
        assert!((seconds_at(&timeline, 8.0) - 3.0).abs() < 1e-9);
    }

    /// `info.yml` 里引用的是**包内名字**（`illustration.png` / `music.ogg`），不是源文件名。
    #[test]
    fn info_refers_to_packed_names() {
        let source = Source {
            package: "白と黒のバケモノ RUIN".to_owned(),
            root: String::new(),
            files: vec![
                ("白と黒のバケモノ RUIN.txt".to_owned(), SAMPLE.as_bytes().to_vec()),
                ("白と黒のバケモノ.ogg".to_owned(), b"ogg".to_vec()),
                ("白と黒のバケモノ.png".to_owned(), b"png".to_vec()),
            ],
            single: None,
        };
        let output = source.convert(0, Options { level: 13.6, ..Options::default() }).unwrap();
        let info = std::str::from_utf8(
            &output.files.iter().find(|(name, _)| name == "info.yml").unwrap().1,
        )
        .unwrap();
        assert!(info.contains("illustration: illustration.png"), "{info}");
        assert!(info.contains("music: music.ogg"), "{info}");
        assert!(info.contains("diff: \"RUIN\""), "{info}");
        assert!(output.files.iter().any(|(name, _)| name == "illustration.png"));
        assert!(output.files.iter().any(|(name, _)| name == "music.ogg"));
    }
}
