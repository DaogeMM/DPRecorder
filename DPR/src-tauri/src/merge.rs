//! 「谱面融合」：把几张谱面摊成一张。
//!
//! 做法就是「照搬」：判定线（`judgeLineList`）与噪域（`blockAreaList`）按条目接在后面，
//! 按键在判定线里，跟着一起过来；包里的音乐、曲绘、演出用的 shader 都取自基谱。
//! 谱面可以是几首不同的歌，基谱取**最后选的那一张**（调用方按勾选顺序传，见 `build_merged`）。
//! 融合结果只是一次性的东西 —— 落在临时目录里，每次融合前整个清空。

use anyhow::{bail, Context, Result};
use dps::{
    fs::{self, open_zip, update_zip},
    info::{ChartFormat, ChartInfo},
};
use serde_json::Value;
use std::{
    collections::HashMap,
    ops::DerefMut,
    path::{Path, PathBuf},
};
use tauri::ipc::InvokeError;
use tracing::info;

use crate::common::{collect_chart_files, create_zip};

/// 融合结果的临时子目录（`std::env::temp_dir()` 已被 `lib.rs` 指到 `<程序目录>/tmp`）。
const MERGE_DIR: &str = "merge";

/// 融合后的难度（难度标识与难度文本都写这一份），曲名照旧：只看难度就知道这张是拼出来的。
/// 在融合结果上再生成谱面时，括号里的这个名字会被当成修改链的第一段。
pub(crate) const DIFF_TEXT: &str = "（谱面融合）";

/// 融合包的文件名后缀。路径会显示在渲染页底部，用 ASCII 免得全角括号看着别扭。
const FILE_TAG: &str = "JOIN";

/// 写进 DPE 输出目录的融合包名后缀：跟谱面修改的写法接上（`原名.(谱面融合).pez`），
/// 再拿这个包改一次时，`dpe_generate_modified` 的 `strip_old_marker` 会把它当旧标识裁掉。
const MERGE_FILE_TAG: &str = "(谱面融合)";

/// 融合后的谱师：拼出来的谱面不再沿用各张谱面原来的谱师。
pub(crate) const MERGE_CHARTER: &str = "DPEditor";

/// 融合所选谱面，返回融合结果（一个临时 `.pez`）的绝对路径。
///
/// 路径按勾选顺序给（最后一张是基谱），「格式对不对」前端已经先判过一遍，
/// 这里再兜底判一次。
#[tauri::command]
pub async fn merge_charts(paths: Vec<String>) -> Result<String, InvokeError> {
    crate::wrap_async(async move {
        let paths = paths.into_iter().map(PathBuf::from).collect::<Vec<_>>();
        let out = merge(&paths).await?;
        Ok(out.display().to_string())
    })
    .await
}

/// 融合所选谱面，把结果写进 DPE「谱面修改」的输出目录，返回写出的路径。
///
/// 判据与 [`merge_charts`] 完全相同（至少两张、同一格式），区别只在落点与文件名：
/// 批量页要的是能立刻渲染的临时包，谱面修改页要的是留在「输出」表里、可以反复预览的包。
#[tauri::command]
pub async fn dpe_merge_charts(paths: Vec<String>) -> Result<String, InvokeError> {
    crate::wrap_async(async move {
        let paths = paths.into_iter().map(PathBuf::from).collect::<Vec<_>>();
        let dir = crate::common::dpe_output_dir(crate::common::DPE_MODIFY_DIR)?;
        let (stem, bytes) = build_merged(&paths, &dir).await?;
        let out = dir.join(format!("{stem}.{MERGE_FILE_TAG}.pez"));
        std::fs::write(&out, bytes).with_context(|| format!("无法写入 {}", out.display()))?;
        info!("[谱面] 已融合谱面 {}", out.display());
        Ok(out.display().to_string())
    })
    .await
}

async fn merge(paths: &[PathBuf]) -> Result<PathBuf> {
    let dir = reset_merge_dir()?;
    let (stem, bytes) = build_merged(paths, &dir).await?;
    let out = dir.join(format!("{stem}.{FILE_TAG}.pez"));
    std::fs::write(&out, bytes).with_context(|| format!("cannot write {}", out.display()))?;
    info!("[谱面] 已合并谱面 {}", out.display());
    Ok(out)
}

/// 融合的核心：判据 + 拼出来的包内容。
///
/// `paths` 按勾选顺序给，**最后一张是基谱**：包里的音乐、曲绘、曲名与谱面文件都取它，
/// 这样先挑的歌只贡献判定线与按键。两个落点（批量页的临时目录、谱面修改页的输出目录）共用
/// 这一段；`scratch` 只在基谱是文件夹时用来打临时 zip，两种落点各传自己的目录，互不清对方的产物。
async fn build_merged(paths: &[PathBuf], scratch: &Path) -> Result<(String, Vec<u8>)> {
    if paths.len() < 2 {
        bail!("融合至少需要两张谱面");
    }

    let mut sources = Vec::with_capacity(paths.len());
    for path in paths {
        sources.push(Source::load(path).await?);
    }

    // 基谱是最后选的那张。不同曲目可以拼，但格式必须一致 —— 谱面文本是按条目照搬的，
    // rpe 与官方格式的 JSON 结构对不上。
    let base_index = sources.len() - 1;
    let base = &sources[base_index];
    for source in &sources {
        if source.format != base.format {
            bail!("要融合的谱面格式不一致");
        }
    }

    let merged = merge_json(&sources, base_index)?;
    let info = merged_info(&sources);

    let bytes = base_zip_bytes(&base.path, scratch).await?;
    let mut zip = open_zip(bytes).context("base chart is not a zip archive")?;
    let mut patches = HashMap::new();
    // 谱面文件名沿用基谱的，`info.chart` 与包里其它文件的相对位置就不用动；info 一律写成
    // `info.yml`，它排在 `info.txt` 前面，基谱原来是 txt 的也能盖掉。
    patches.insert(base.info.chart.clone(), serde_json::to_vec(&merged)?);
    patches.insert("info.yml".to_string(), serde_yaml::to_string(&info)?.into_bytes());
    Ok((file_stem(&base.info.name), update_zip(&mut zip, patches)?))
}

/// 一个待融合的谱面：谱面信息、谱面文本（原样，融合时直接搬 JSON 条目）、格式。
///
/// 「采音对比」（`compare.rs`）也要按同样的方式拆开谱面包，所以这份结构连字段一起对 crate 可见。
pub(crate) struct Source {
    pub(crate) path: PathBuf,
    pub(crate) info: ChartInfo,
    pub(crate) text: String,
    pub(crate) format: Format,
}

impl Source {
    pub(crate) async fn load(path: &Path) -> Result<Self> {
        let mut fs = fs::fs_from_file(path)
            .with_context(|| format!("读取谱面失败：{}", path.display()))?;
        let info = fs::load_info(fs.deref_mut())
            .await
            .with_context(|| format!("读取谱面信息失败：{}", path.display()))?;
        let bytes = fs
            .load_file(&info.chart)
            .await
            .with_context(|| format!("读取谱面里的 {} 失败：{}", info.chart, path.display()))?;
        let text = String::from_utf8(bytes).with_context(|| {
            format!("谱面 {} 里的 {} 不是 UTF-8", path.display(), info.chart)
        })?;
        let format = detect_format(&info, &text)?;
        Ok(Self {
            path: path.to_path_buf(),
            info,
            text,
            format,
        })
    }
}

/// 只支持 JSON 的两套格式：`pec` / `pbc` 的按键与判定线不是同一张表，没法按条目照搬。
#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum Format {
    Rpe,
    Pgr,
}

pub(crate) fn detect_format(info: &ChartInfo, text: &str) -> Result<Format> {
    match info.format {
        Some(ChartFormat::Rpe) => Ok(Format::Rpe),
        Some(ChartFormat::Pgr) => Ok(Format::Pgr),
        Some(ChartFormat::Pec) | Some(ChartFormat::Pbc) => {
            bail!("只有 rpe 与官方格式的谱面能做这一步（pec / pbc 不支持）")
        }
        Some(ChartFormat::Rizline) => {
            bail!("只有 rpe 与官方格式的谱面能做这一步（rizline 的判定线随时间变形，不能按条目合并）")
        }
        None => sniff_format(text),
    }
}

/// 与 `GameScene` 载入谱面时的判别一致：rpe 的谱面 JSON 有 `META`，官方格式没有。
fn sniff_format(text: &str) -> Result<Format> {
    if !text.starts_with('{') {
        bail!("只有 rpe 与官方格式的谱面能做这一步（pec / pbc 不支持）");
    }
    Ok(if text.contains("\"META\"") {
        Format::Rpe
    } else {
        Format::Pgr
    })
}

/// 「同一首歌」= 曲名与音乐文件都对得上：同一首曲子的几个难度，这两样是一样的。
/// 谱面融合不再要求这一点（可以拼不同的歌），只有「采音对比」还在用这条判据。
pub(crate) fn same_song(a: &ChartInfo, b: &ChartInfo) -> bool {
    a.name.trim().eq_ignore_ascii_case(b.name.trim())
        && a.music.trim().eq_ignore_ascii_case(b.music.trim())
}

/// 判定线与噪域都按条目照搬。
///
/// 判定线接在基谱的后面而不是插到前面：基谱的判定线索引不变，`extra.json` 里按索引引用
/// 判定线的演出效果才不会被挪位。基谱是**最后选的那张**（`base_index`），它的判定线排在最前，
/// 其余谱面按给的顺序接在后面。噪域是谱面级字段（不在判定线里），原生百分比与 rpe-next
/// 两种条目都原样搬。
fn merge_json(sources: &[Source], base_index: usize) -> Result<Value> {
    let mut lines = Vec::new();
    let mut areas = Vec::new();
    let mut has_areas = false;

    let order = std::iter::once(base_index).chain((0..sources.len()).filter(|&i| i != base_index));
    for index in order {
        let source = &sources[index];
        let value: Value = serde_json::from_str(&source.text).context("chart is not valid json")?;
        let Some(list) = value.get("judgeLineList").and_then(Value::as_array) else {
            bail!("chart has no judgeLineList");
        };
        lines.extend(list.iter().cloned());
        if let Some(list) = value.get("blockAreaList").and_then(Value::as_array) {
            has_areas = true;
            areas.extend(list.iter().cloned());
        }
    }

    let mut base: Value =
        serde_json::from_str(&sources[base_index].text).context("chart is not valid json")?;
    let object = base.as_object_mut().context("chart is not a json object")?;
    object.insert("judgeLineList".to_string(), Value::Array(lines));
    if has_areas {
        object.insert("blockAreaList".to_string(), Value::Array(areas));
    }
    Ok(base)
}

/// 融合后的谱面信息：曲名、曲师、曲绘、音乐都照基谱（最后选的那张）、谱师写 [`MERGE_CHARTER`]、
/// 难度写 `（谱面融合）`、定数留空。
fn merged_info(sources: &[Source]) -> ChartInfo {
    let mut info = sources[sources.len() - 1].info.clone();

    info.charter = MERGE_CHARTER.to_string();

    // 难度标识与难度文本都写同一份：界面上的「难度标识」取自 `diff`、「难度文本」取自
    // `difficulty`，只改一处会留下一个 `JOIN`。
    info.diff = DIFF_TEXT.to_string();
    // `info.yml` 的约定是 `level` 放难度文本、`difficulty` 放定数，`load_info` 会拿前者
    // 覆盖后者（见 `dps::fs::info_from_yaml`），所以两处写同一份文本，定数靠 `lvl` 留空。
    info.level = DIFF_TEXT.to_string();
    info.difficulty = DIFF_TEXT.to_string();
    info.lvl = 0.;
    info
}

/// 融合结果放在临时目录里：它只用一次，每次融合前整个清掉，不留历史。
fn reset_merge_dir() -> Result<PathBuf> {
    let dir = std::env::temp_dir().join(MERGE_DIR);
    if dir.exists() {
        std::fs::remove_dir_all(&dir).with_context(|| format!("cannot clear {}", dir.display()))?;
    }
    std::fs::create_dir_all(&dir).with_context(|| format!("cannot create {}", dir.display()))?;
    Ok(dir)
}

/// 基谱的包内容：`.pez` 直接用它的字节，文件夹先打成一份临时 zip，后面都走 `update_zip`。
pub(crate) async fn base_zip_bytes(path: &Path, dir: &Path) -> Result<Vec<u8>> {
    if path.is_file() {
        return Ok(std::fs::read(path)?);
    }
    let files = collect_chart_files(path.to_path_buf(), path.to_path_buf())?;
    let temp = dir.join("base.zip");
    create_zip(temp.clone(), files).await?;
    let bytes = std::fs::read(&temp)?;
    let _ = std::fs::remove_file(&temp);
    Ok(bytes)
}

/// 输出文件名里的曲名：只留字母数字（含中文）与几个不会惹麻烦的符号。
pub(crate) fn file_stem(name: &str) -> String {
    let stem = name
        .trim()
        .chars()
        .map(|ch| {
            if ch.is_alphanumeric() || matches!(ch, '-' | '_' | '.' | ' ') {
                ch
            } else {
                '_'
            }
        })
        .collect::<String>();
    let stem = stem.trim().to_string();
    if stem.is_empty() {
        "merged".to_string()
    } else {
        stem
    }
}
