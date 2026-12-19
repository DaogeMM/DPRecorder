//! 本地谱面导入：压缩包、谱面文件夹、集合式谱面文件夹统一落成 `custom/<uuid>/` 下的一份本地谱面。
//!
//! 集合式谱面（一首歌的 EZ / HD / IN 共用一个文件夹、共用曲绘与音乐）解到本地仍是一个文件夹，
//! 每档难度一条记录：记录名后面缀 `#<难度>`（见 `dps::fs::split_local_path`），每档难度的信息
//! 存在 `info_<难度>.yml`，定数最小的一档当主难度、另写一份 `info.yml`。

dps::tl_file!("import" itl);

use crate::{
    data::{BriefChartInfo, LocalChart},
    dir,
};
use anyhow::{bail, Context, Result};
use chrono::{DateTime, Utc};
use dps::{
    config::Mods,
    dir::Dir,
    ext::unzip_into,
    fs,
    info::ChartInfo,
};
use std::{
    fs::File,
    io::BufReader,
    path::{Path, PathBuf},
};
use tracing::warn;
use uuid::Uuid;

/// 导入来源的最大层级：用户误选了很深的一整个目录树时不至于一直往下走。
const MAX_DEPTH: usize = 6;

/// 一次导入允许解出来的总字节数（4 GiB）。
///
/// 要能装下 [`fs::MAX_CHART_FILE_SIZE`]（2 GiB）的谱面文件再加上音乐与曲绘，所以比谱面文件上限
/// 再宽一倍。超过这个量的基本是误选的整个磁盘目录，解出来会先把手机磁盘撑满，不如在解压前就拒绝。
const MAX_IMPORT_BYTES: u64 = 4 * 1024 * 1024 * 1024;

/// 谱面文件超过 [`fs::MAX_CHART_FILE_SIZE`] 时的报错。
fn chart_too_large_error(name: &str, size: u64) -> anyhow::Error {
    anyhow::Error::msg(itl!("chart-too-large", "name" => name, "size" => fs::human_size(size)))
}

/// 信息文件的名字（`info.yml` / `info_EZ.txt` …）。
fn is_info_name(name: &str) -> bool {
    let name = name.to_ascii_lowercase();
    let rest = name.strip_prefix("info").unwrap_or(&name);
    let rest = rest.strip_prefix('_').unwrap_or(rest);
    let Some((_, ext)) = rest.rsplit_once('.') else {
        return false;
    };
    ["yml", "yaml", "txt", "csv"].contains(&ext)
}

/// 谱面文件的扩展名（RPE 的 `.json`、PEZ 的 `.pec`、PGR 的 `.pgr`）。
fn is_chart_file(path: &Path) -> bool {
    path.extension()
        .map(|it| it.to_string_lossy().to_ascii_lowercase())
        .is_some_and(|it| ["json", "pec", "pgr"].contains(&it.as_str()))
}

/// JSON 里带 `judgeLineList` 才当谱面看，避免把随手放进去的 `data.json` 也认成谱面。
fn looks_like_chart(path: &Path) -> bool {
    use std::io::Read;
    let Ok(mut file) = File::open(path) else {
        return false;
    };
    let mut buf = vec![0; 8192];
    let Ok(count) = file.read(&mut buf) else {
        return false;
    };
    let text = String::from_utf8_lossy(&buf[..count]);
    text.contains("judgeLineList") || path.extension().is_some_and(|it| it != "json")
}

fn file_names(folder: &Path) -> Result<Vec<String>> {
    let mut res = std::fs::read_dir(folder)?
        .map(|it| it.map(|it| it.file_name().to_string_lossy().into_owned()))
        .collect::<std::io::Result<Vec<_>>>()?;
    res.sort();
    Ok(res)
}

/// 这个目录本身就是一张谱面（单谱面或集合式谱面）？
fn is_chart_dir(path: &Path) -> bool {
    let Ok(entries) = std::fs::read_dir(path) else {
        return false;
    };
    for entry in entries.flatten() {
        let path = entry.path();
        if !path.is_file() {
            continue;
        }
        let name = entry.file_name().to_string_lossy().into_owned();
        if is_info_name(&name) || (is_chart_file(&path) && looks_like_chart(&path)) {
            return true;
        }
    }
    false
}

/// 压缩包解压后的总字节数，取自 zip 中央目录（不解压内容）。读不了中央目录时返回 0，
/// 交给后面 `unzip_into` 自己报错。
fn archive_size(path: &Path) -> u64 {
    let Ok(file) = std::fs::File::open(path) else { return 0 };
    let Ok(mut zip) = zip::ZipArchive::new(BufReader::new(file)) else { return 0 };
    (0..zip.len()).filter_map(|i| zip.by_index_raw(i).ok().map(|it| it.size())).sum()
}

/// 目录里文件的总字节数；超过 `remaining` 就提前返回，不用把整棵树走完。
fn dir_size(path: &Path, remaining: u64) -> u64 {
    let mut total = 0;
    let Ok(entries) = std::fs::read_dir(path) else { return total };
    for entry in entries.flatten() {
        if total > remaining {
            return total;
        }
        let Ok(meta) = entry.metadata() else { continue };
        total += if meta.is_dir() {
            dir_size(&entry.path(), remaining.saturating_sub(total))
        } else {
            meta.len()
        };
    }
    total
}

fn display_name(path: &Path) -> String {
    path.file_name().map(|it| it.to_string_lossy().into_owned()).unwrap_or_default()
}

/// 把一个来源（压缩包 / 散装单文件）解到暂存区，返回解出来的目录。
fn extract(path: &Path, staging: &Path) -> Result<PathBuf> {
    let total = archive_size(path);
    if total > MAX_IMPORT_BYTES {
        let size = fs::human_size(MAX_IMPORT_BYTES);
        bail!(itl!("pack-too-large", "name" => display_name(path), "size" => size));
    }
    let dir = staging.join(Uuid::new_v4().to_string());
    std::fs::create_dir_all(&dir)?;
    unzip_into(BufReader::new(File::open(path)?), &Dir::new(&dir)?, true)?;
    Ok(dir)
}

/// 收集所有谱面来源文件夹：本身就是谱面的目录直接用，否则往下找子目录与压缩包。
fn collect_sources(path: &Path, staging: &Path, out: &mut Vec<PathBuf>, depth: usize) -> Result<()> {
    if depth > MAX_DEPTH {
        return Ok(());
    }
    if path.is_dir() {
        if is_chart_dir(path) {
            out.push(path.to_path_buf());
            return Ok(());
        }
        let mut entries = std::fs::read_dir(path)?.collect::<std::io::Result<Vec<_>>>()?;
        entries.sort_by_key(|it| it.file_name());
        for entry in entries {
            let path = entry.path();
            if path.is_dir() {
                collect_sources(&path, staging, out, depth + 1)?;
            } else if fs::is_archive_name(&path) {
                let dir = extract(&path, staging)?;
                collect_sources(&dir, staging, out, depth + 1)?;
            }
        }
    } else if fs::is_archive_name(path) {
        let dir = extract(path, staging)?;
        collect_sources(&dir, staging, out, depth + 1)?;
    } else if is_chart_file(path) {
        // 散装单文件谱面：单独拷进一个文件夹，后面按单谱面文件夹处理
        let size = std::fs::metadata(path).map(|it| it.len()).unwrap_or(0);
        if size > fs::MAX_CHART_FILE_SIZE {
            return Err(chart_too_large_error(&display_name(path), size));
        }
        let dir = staging.join(Uuid::new_v4().to_string());
        std::fs::create_dir_all(&dir)?;
        std::fs::copy(path, dir.join(path.file_name().unwrap()))?;
        out.push(dir);
    }
    Ok(())
}

fn copy_dir(from: &Path, to: &Path) -> Result<()> {
    std::fs::create_dir_all(to)?;
    for entry in std::fs::read_dir(from)? {
        let entry = entry?;
        let source = entry.path();
        let dest = to.join(entry.file_name());
        if source.is_dir() {
            copy_dir(&source, &dest)?;
        } else {
            std::fs::copy(&source, &dest)?;
        }
    }
    Ok(())
}

/// 写一档难度的信息文件；`diff` 为 None 时写主难度的 `info.yml`。
///
/// 文件已经存在时不覆盖：那可能是用户在谱面页改过的信息，重扫不该把它盖回去。
fn write_info_if_missing(folder: &Path, diff: Option<&str>, info: &ChartInfo) -> Result<()> {
    let path = folder.join(fs::difficulty_info_name(diff));
    if !path.exists() {
        std::fs::write(path, serde_yaml::to_string(info)?)?;
    }
    Ok(())
}

/// 谱面文件里文件名主干等于难度标识的那个：`info_EZ.txt` ↔ `EZ.json`。
fn chart_for_tag(folder: &Path, tag: &str) -> Result<Option<String>> {
    for name in file_names(folder)? {
        let path = folder.join(&name);
        if path.is_file()
            && is_chart_file(&path)
            && path.file_stem().is_some_and(|it| it.eq_ignore_ascii_case(tag))
        {
            return Ok(Some(name));
        }
    }
    Ok(None)
}

/// 信息与谱面都齐了才算一张能玩的谱面，否则整份来源丢掉（连同目标文件夹）。
fn ensure_chart(info: &mut ChartInfo) -> Result<()> {
    if info.chart.is_empty() {
        bail!(itl!("invalid-chart"));
    }
    Ok(())
}

/// 读一档难度的信息：源文件是 `info_<难度>.txt` / `.yml` 都行，读出来统一成 `ChartInfo`。
async fn load_difficulty(folder: &Path, tag: &str) -> Result<ChartInfo> {
    let source = ["yml", "yaml", "txt", "csv"]
        .iter()
        .map(|ext| folder.join(format!("info_{tag}.{ext}")))
        .find(|it| it.is_file())
        .with_context(|| format!("missing info file of difficulty {tag}"))?;
    let name = source.file_name().unwrap().to_string_lossy().into_owned();
    let mut info = load_named_info(folder, &name).await?;
    // 同一文件夹里有多份谱面时 `fix_info` 只会挑第一份，这里按难度名对上自己那份
    if let Some(chart) = chart_for_tag(folder, tag)? {
        info.chart = chart;
    }
    ensure_chart(&mut info)?;
    Ok(info)
}

/// 点名读文件夹里的一份信息文件。
async fn load_named_info(folder: &Path, name: &str) -> Result<ChartInfo> {
    let mut chart_fs = fs::fs_from_file(folder)?;
    fs::load_info_file(chart_fs.as_mut(), name).await
}

fn make_chart(local_path: String, info: ChartInfo, added: Option<DateTime<Utc>>) -> LocalChart {
    LocalChart {
        info: BriefChartInfo { id: None, ..info.into() },
        local_path,
        added,
        record: None,
        mods: Mods::default(),
        mods_customized: false,
        speed: None,
        played_unlock: false,
    }
}

/// 扫一个已经落在 `data/charts/` 下的谱面文件夹，返回它的全部难度记录。
///
/// 集合式谱面返回多条（主难度不带后缀、其余带 `#<难度>`）；顺手把缺的 `info_<难度>.yml`
/// 按源信息文件补齐，手抄进去的集合式谱面因此也能直接用。
pub async fn local_chart_entries(local: &str, added: Option<DateTime<Utc>>) -> Result<Vec<LocalChart>> {
    let folder = PathBuf::from(dir::chart_path(local)?);
    let folder = folder.as_path();
    let tags = fs::collection_difficulties(&file_names(folder)?);
    if tags.is_empty() {
        // 单谱面：信息文件本来就在，不重写
        let mut chart_fs = fs::fs_from_file(folder)?;
        let mut info = fs::load_info(chart_fs.as_mut()).await?;
        ensure_chart(&mut info)?;
        return Ok(vec![make_chart(local.to_string(), info, added)]);
    }
    let mut items = Vec::with_capacity(tags.len());
    for tag in tags {
        items.push((tag.clone(), load_difficulty(folder, &tag).await?));
    }
    // 定数升序，同定数按难度标识排；第一档当主难度，记录名不带后缀
    items.sort_by(|a, b| a.1.lvl.total_cmp(&b.1.lvl).then_with(|| a.0.cmp(&b.0)));
    let primary = items[0].0.clone();
    // 每档难度各补一份 `info_<难度>.yml`，之后编辑、读谱都走它
    for (tag, info) in &items {
        write_info_if_missing(folder, Some(tag), info)?;
    }
    // 主难度另存一份 `info.yml`：不带后缀的记录走 `load_info`，读的就是这份
    write_info_if_missing(folder, None, &items[0].1)?;
    // 主难度的信息以 `info.yml` 为准（用户编辑改的正是它）
    let primary_info = load_named_info(folder, "info.yml").await?;
    let mut res = Vec::with_capacity(items.len());
    for (tag, info) in items {
        let (path, info) = if tag == primary {
            (local.to_string(), primary_info.clone())
        } else {
            (format!("{local}#{tag}"), info)
        };
        res.push(make_chart(path, info, added));
    }
    Ok(res)
}

/// 文件夹根上那个谱面文件（`json` / `pec` / `pgr`）的大小，超过上限就返回 `(名字, 字节数)`。
///
/// 谱面文件夹里除了谱面还有音乐、曲绘，只看「文件夹总大小」挡不住一张几百 MB 的谱面文件；
/// 而谱面文件本身会在扫描列表与打开时被整份读进内存，所以这里单独卡它。
fn oversized_chart(dir: &Path) -> Option<(String, u64)> {
    let entries = std::fs::read_dir(dir).ok()?;
    for entry in entries.flatten() {
        let name = entry.file_name().to_string_lossy().into_owned();
        let Some((_, ext)) = name.rsplit_once('.') else { continue };
        if !matches!(ext.to_ascii_lowercase().as_str(), "json" | "pec" | "pgr") {
            continue;
        }
        let Ok(meta) = entry.metadata() else { continue };
        if meta.is_file() && meta.len() > fs::MAX_CHART_FILE_SIZE {
            return Some((name, meta.len()));
        }
    }
    None
}

/// 一个来源文件夹 → 一条或多条本地谱面记录（失败时把目标文件夹删掉）。
async fn import_source(source: &Path) -> Result<Vec<LocalChart>> {
    // 先量一下大小：几 GB 的谱面文件夹复制进来既有磁盘代价，后面读谱面时还会把进程撑爆。
    let size = dir_size(source, MAX_IMPORT_BYTES);
    if size > MAX_IMPORT_BYTES {
        let limit = fs::human_size(MAX_IMPORT_BYTES);
        bail!(itl!("pack-too-large", "name" => display_name(source), "size" => limit));
    }
    let local = format!("custom/{}", Uuid::new_v4());
    let dest = PathBuf::from(dir::chart_path(&local)?);
    copy_dir(source, &dest)?;
    // 复制完再卡一次谱面文件本身：这类谱面导进来也打不开，不如当场说清楚。
    if let Some((name, size)) = oversized_chart(&dest) {
        let _ = std::fs::remove_dir_all(&dest);
        return Err(chart_too_large_error(&name, size));
    }
    match local_chart_entries(&local, Some(Utc::now())).await {
        Ok(it) => Ok(it),
        Err(err) => {
            let _ = std::fs::remove_dir_all(&dest);
            Err(err)
        }
    }
}

/// 导入一批路径（压缩包 / 谱面文件夹 / 装着多张谱面的目录）。
///
/// 单个来源失败只记日志、其余照常导入；一个都没成功才报错。
pub async fn import_paths(paths: Vec<String>) -> Result<Vec<LocalChart>> {
    let staging = PathBuf::from(format!("{}/.import-{}", dir::charts()?, Uuid::new_v4()));
    std::fs::create_dir_all(&staging)?;
    let result = import_inner(&paths, &staging).await;
    let _ = std::fs::remove_dir_all(&staging);
    result
}

async fn import_inner(paths: &[String], staging: &Path) -> Result<Vec<LocalChart>> {
    let mut sources = Vec::new();
    for path in paths {
        collect_sources(Path::new(path), staging, &mut sources, 0)?;
    }
    let mut res = Vec::new();
    let mut first_error = None;
    for source in sources {
        match import_source(&source).await {
            Ok(mut charts) => res.append(&mut charts),
            Err(err) => {
                warn!("failed to import {}: {err:?}", source.display());
                first_error.get_or_insert(err);
            }
        }
    }
    if res.is_empty() {
        // 全部失败时把第一个具体原因抛出去：「无效的谱面」会盖掉「文件过大」这类真正的原因。
        match first_error {
            Some(err) => return Err(err),
            None => bail!(itl!("invalid-chart")),
        }
    }
    Ok(res)
}
