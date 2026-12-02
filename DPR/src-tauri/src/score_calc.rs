//! Editor「分数计算器」的几条 tauri 命令。
//!
//! 计算本身在 `dps::score`（引擎侧）：这里只负责把谱面读出来、把结果写回一个**新的谱面包**。
//! 写进去的是包根上的 `strategy.json`，引擎在 AUTOPLAY 下按它出分（见 `DPS/dps/src/score.rs`）。

use std::collections::HashMap;
use std::io::Write;
use std::path::{Path, PathBuf};

use anyhow::{Context, Result};
use dps::{
    fs::{self},
    info::ChartInfo,
    score::{PlannedNote, ScoreStrategy, StrategyOption},
    scene::GameScene,
};
use serde::{Deserialize, Serialize};
use tauri::ipc::InvokeError;
use tracing::info;

use crate::common;

/// 谱面信息栏要显示的内容。
#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ScoreChartInfo {
    /// 导入的谱面路径（原样带回，写谱面时用）。
    pub path: String,
    /// 与渲染页 `parse_chart` 同一份谱面信息：曲名 / 难度 / 曲绘路径 / 谱师都从这儿取。
    pub info: ChartInfo,
    /// 各键型的按键数（不含 fake）。
    pub tap: u32,
    pub hold: u32,
    pub drag: u32,
    pub flick: u32,
    /// 四个键型之和。
    pub total: u32,
}

/// 写谱面时前端回传的候选策略（只带落盘需要的字段）。
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct StrategyInput {
    pub name: String,
    pub note_count: u32,
    /// `[Perfect, Good, Bad, Miss]`：只用来拼输出文件名。
    #[serde(default)]
    pub counts: [u32; 4],
    #[serde(default)]
    pub max_combo: u32,
    #[serde(default)]
    pub notes: Vec<PlannedNote>,
}

/// 读一张谱面：信息 + 解析好的 `Chart`。
///
/// 解析走 `GameScene::load_chart_no_textures`，与真正游玩同一条读法，只是不给判定线建贴图 ——
/// 这条命令跑在后台线程上，没有图形上下文。`.pez` 与 `.zip` 两种谱面包都由 `fs_from_file` 认。
async fn open(path: &str) -> Result<(ChartInfo, dps::core::Chart)> {
    let path = PathBuf::from(path);
    let mut fs = fs::fs_from_file(&path).with_context(|| format!("读取谱面失败：{}", path.display()))?;
    let info = fs::load_info(&mut *fs).await?;
    let config = dps::config::Config::default();
    let (chart, _) = GameScene::load_chart_no_textures(&mut *fs, &info, &config).await?;
    Ok((info, chart))
}

/// 在一条独立的线程上跑一段要用到 `Chart` 的异步代码。
///
/// `Chart` 里带着 `Rc` / 贴图句柄，**不是 `Send`**，所以不能直接待在 tauri 命令的
/// （要求 `Send` 的）future 里。这里把整段搬进 `spawn_blocking`，在那边新起一个
/// current-thread 运行时把它跑完，只把 `Send` 的结果带回来。
async fn detached<T, F>(f: F) -> Result<T>
where
    T: Send + 'static,
    F: FnOnce() -> Result<T> + Send + 'static,
{
    let joined = tauri::async_runtime::spawn_blocking(move || {
        // `f` 自己会在当前阻塞线程上开一个 current-thread 运行时；这里不能再套一层 `block_on`，
        // 否则就是「运行时里再起运行时」，tokio 会直接 panic。
        //
        // `load_chart` 会给 RPE 的图片判定线建贴图，而贴图要图形上下文；后台线程没有上下文，
        // 这类谱面会在解析中途 panic。接住它，换成一句能看懂的提示。
        std::panic::catch_unwind(std::panic::AssertUnwindSafe(f))
            .map_err(|_| anyhow::anyhow!("该谱面含有图片判定线，分数计算暂不支持这类谱面"))
    })
    .await
    .map_err(|err| anyhow::anyhow!("后台任务失败：{err}"))?;
    joined?
}

/// 导入一张谱面：返回谱面信息栏要显示的字段。
#[tauri::command]
pub async fn score_calc_probe(path: String) -> Result<ScoreChartInfo, InvokeError> {
    detached(move || detached_runtime(probe(&path)))
        .await
        .map_err(InvokeError::from_anyhow)
}

/// 在一个新开的 current-thread 运行时上把一个（可能不 `Send` 的）future 跑完。
fn detached_runtime<F: std::future::Future>(future: F) -> F::Output {
    tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .expect("创建本地运行时")
        .block_on(future)
}

async fn probe(path: &str) -> Result<ScoreChartInfo> {
    let (info, chart) = open(path).await?;
    let counts = dps::score::note_counts(&chart);
    info!(
        "[分数计算器] 读入谱面 {}（{} {} / TAP {} HOLD {} DRAG {} FLICK {}，共 {}）",
        path, info.name, info.level, counts.tap, counts.hold, counts.drag, counts.flick, counts.total
    );
    Ok(ScoreChartInfo {
        path: path.to_string(),
        info,
        tap: counts.tap,
        hold: counts.hold,
        drag: counts.drag,
        flick: counts.flick,
        total: counts.total,
    })
}

/// 按目标分数算候选策略。
#[tauri::command]
pub async fn score_calc_plan(
    path: String,
    score_total: u32,
    target_score: u32,
    limit: Option<usize>,
) -> Result<Vec<StrategyOption>, InvokeError> {
    detached(move || detached_runtime(plan(&path, score_total, target_score, limit.unwrap_or(8))))
        .await
        .map_err(InvokeError::from_anyhow)
}

async fn plan(path: &str, score_total: u32, target_score: u32, limit: usize) -> Result<Vec<StrategyOption>> {
    let (info, chart) = open(path).await?;
    let total = if score_total == 0 { info.score_total } else { score_total };
    Ok(dps::score::plan(&chart, info.berry_hold, total, target_score, limit))
}

/// 把选中的策略写进一张新谱面：`<dpe>/score/<原名>.score.pez`，返回新文件的绝对路径。
#[tauri::command]
pub async fn score_calc_write(
    source: String,
    option: StrategyInput,
    score_total: u32,
    target_score: u32,
) -> Result<String, InvokeError> {
    detached(move || detached_runtime(write(&source, option, score_total, target_score)))
        .await
        .map_err(InvokeError::from_anyhow)
}

async fn write(source: &str, option: StrategyInput, score_total: u32, target_score: u32) -> Result<String> {
    let source = PathBuf::from(source);
    if !source.exists() {
        anyhow::bail!("谱面不存在：{}", source.display());
    }
    let stem = source
        .file_stem()
        .map(|it| it.to_string_lossy().to_string())
        .unwrap_or_else(|| "chart".to_string());
    // 文件名带上这条策略的关键数字：`原名.指定分数.(Perfect.Good.Bad/Miss.最大连击).pez`，
    // 在输出目录里不点开也能分清哪份是哪条策略。
    let [perfect, good, bad, miss] = option.counts;
    let dest = common::dpe_output_dir(common::DPE_SCORE_DIR)?.join(format!(
        "{stem}.{target_score}.({perfect}.{good}.{}.{}).pez",
        bad + miss,
        option.max_combo
    ));
    let strategy = ScoreStrategy {
        version: 1,
        name: option.name,
        score_total,
        target_score,
        note_count: option.note_count,
        notes: option.notes,
    };
    let json = serde_json::to_string_pretty(&strategy)?;
    write_package(&source, &json, &dest)?;
    info!("[分数计算器] 写入 {} 条判定 → {}", strategy.notes.len(), dest.display());
    Ok(dest.to_string_lossy().to_string())
}

/// 分数计算器的产物目录：`<程序目录>/dpe/score`。
#[tauri::command]
pub fn get_dpe_score_dir_path() -> Result<String, InvokeError> {
    common::dpe_output_dir(common::DPE_SCORE_DIR)
        .map(|path| path.to_string_lossy().to_string())
        .map_err(InvokeError::from_anyhow)
}

/// 复制一张谱面包，并在包根放上 `strategy.json`。
///
/// `.pez` / `.zip` 直接改压缩包；摊开的目录先整目录打成一个包 —— 两种输入都产出同一个
/// `.pez`，用户不用关心自己导入的是哪种。
fn write_package(source: &Path, json: &str, dest: &Path) -> Result<()> {
    if source.is_dir() {
        let file = std::fs::File::create(dest)?;
        let mut zip = zip::ZipWriter::new(file);
        let options = zip::write::SimpleFileOptions::default().compression_method(zip::CompressionMethod::Deflated);
        add_dir(&mut zip, source, "", options)?;
        zip.start_file(dps::score::STRATEGY_FILE, options)?;
        zip.write_all(json.as_bytes())?;
        zip.finish()?;
        return Ok(());
    }
    let bytes = std::fs::read(source)?;
    let mut archive = fs::open_zip(bytes)?;
    let patches = HashMap::from([(dps::score::STRATEGY_FILE.to_string(), json.as_bytes().to_vec())]);
    let out = fs::update_zip(&mut archive, patches)?;
    std::fs::write(dest, out)?;
    Ok(())
}

/// 把目录摊进 zip：`prefix` 是当前层的路径前缀（带 `/`）。
fn add_dir(
    zip: &mut zip::ZipWriter<std::fs::File>,
    root: &Path,
    prefix: &str,
    options: zip::write::SimpleFileOptions,
) -> Result<()> {
    for entry in std::fs::read_dir(root)? {
        let entry = entry?;
        let path = entry.path();
        let name = entry.file_name().to_string_lossy().to_string();
        if path.is_dir() {
            add_dir(zip, &path, &format!("{prefix}{name}/"), options)?;
        } else if !(prefix.is_empty() && name == dps::score::STRATEGY_FILE) {
            zip.start_file(format!("{prefix}{name}"), options)?;
            zip.write_all(&std::fs::read(&path)?)?;
        }
    }
    Ok(())
}
