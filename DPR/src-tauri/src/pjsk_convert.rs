//! PJSK 转谱的两条 tauri 命令。
//!
//! 转换本身在 `src/dpe/pjsk.rs`，这里只补上 tauri 这一侧必须存在的东西：
//! 把路径交给它、把生成好的 `.pez` 写进编辑器的输出目录。做法与 `berry_convert.rs` 一致。

#[path = "dpe/pjsk.rs"]
mod pjsk;

use anyhow::{Context, Result};
use serde::Serialize;
use std::path::PathBuf;
use tauri::ipc::InvokeError;

/// 转换产物的目录：`<程序目录>/dpe/PjskToPhi`（Project SEKAI → Phigros）。
const PJSK_DIR: &str = "PjskToPhi";

/// 转换结果：写到哪里、转进来多少音符。
#[derive(Serialize)]
pub struct Converted {
    /// 产物 `.pez` 的绝对路径
    pub path: String,
    /// 转换出来的音符数
    pub notes: usize,
    /// 产物的显示名（曲名 + 难度）
    pub name: String,
}

/// 探明一个输入里能转什么：几张谱面、包里有哪些音频与曲绘。
#[tauri::command]
pub async fn dpe_pjsk_probe(path: String) -> Result<pjsk::Probe, InvokeError> {
    crate::wrap_async(async move { open(&path)?.probe() }).await
}

/// 转换第 `chart` 张谱面，落到 `<程序目录>/dpe/PjskToPhi/<曲名>.<难度>.pez`，返回它的路径。
#[tauri::command]
pub async fn dpe_pjsk_convert(
    path: String,
    chart: usize,
    options: pjsk::Options,
) -> Result<Converted, InvokeError> {
    crate::wrap_async(async move {
        let source = open(&path)?;
        let output = source.convert(chart, options)?;
        let dir = crate::common::dpe_output_dir(PJSK_DIR)?;
        let target = pjsk::output_path(&dir, &output.name);
        let mut pack = crate::common::ZipPack::create(&target, 9)?;
        for (name, bytes) in &output.files {
            pack.bytes(name, bytes)?;
        }
        // 收尾才把 `.part` 改名成目标文件：半路出错不会留下一个看着能打开、其实不完整的包
        pack.finish()?;
        Ok(Converted {
            path: target.to_string_lossy().to_string(),
            notes: output.notes,
            name: output.name,
        })
    })
    .await
}

/// PJSK 转谱的输出目录：`<程序目录>/dpe/PjskToPhi`。页面用它列已经生成过的谱面包。
#[tauri::command]
pub fn get_dpe_pjsk_dir_path() -> Result<String, InvokeError> {
    crate::common::dpe_output_dir(PJSK_DIR)
        .map(|path| path.to_string_lossy().to_string())
        .map_err(InvokeError::from_anyhow)
}

fn open(path: &str) -> Result<pjsk::Source> {
    let path = PathBuf::from(path);
    pjsk::Source::open(&path).with_context(|| format!("打不开谱面：{}", path.display()))
}
