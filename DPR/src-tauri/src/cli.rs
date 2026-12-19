//! 命令行批量渲染：`--batch <目录>` 渲完一轮就退出，`--watch <目录>` 常驻监视新谱面。
//!
//! 每张谱面都另起一个 `--render` 子进程，而不是在同一个进程里连着渲：
//! 渲染入口要建 GL 窗口、加载字体与编码器，连着跑几份容易互相干扰；
//! 子进程还能把「一份崩了」和「后面几份」隔开，退出码也天然拿得到。

use std::{
    collections::HashMap,
    path::{Path, PathBuf},
    process::Command,
    time::{Duration, SystemTime},
};

/// 认得的谱面文件扩展名（不认目录：目录里是什么谱面由 `--input` 那边自己判断）。
const CHART_EXTS: &[&str] = &["pez", "zip", "json", "pec", "pgr", "mc", "malody", "chart"];

/// 只看扩展名，不试着解析：监视目录时每一轮都要扫一遍，解析一遍太重。
fn is_chart_file(path: &Path) -> bool {
    path.extension()
        .and_then(|ext| ext.to_str())
        .map(|ext| CHART_EXTS.contains(&ext.to_ascii_lowercase().as_str()))
        .unwrap_or(false)
}

/// 目录里的谱面文件，按路径排序（同一批文件每次顺序一致，日志好对照）。
fn collect(dir: &Path) -> std::io::Result<Vec<PathBuf>> {
    let mut charts = Vec::new();
    for entry in std::fs::read_dir(dir)? {
        let path = entry?.path();
        if path.is_file() && is_chart_file(&path) {
            charts.push(path);
        }
    }
    charts.sort();
    Ok(charts)
}

/// 起一个渲染子进程的结果。退出码 3 是渲染端因 `--skip-existing` 主动跳过，
/// 不算失败，批量统计里与成功一样不记失败数。
enum RenderResult {
    Success,
    Skipped,
    Failed,
}

/// 起一个渲染子进程渲一张谱面。
fn render_one(path: &Path, extra: &[String]) -> RenderResult {
    let exe = match std::env::current_exe() {
        Ok(exe) => exe,
        Err(err) => {
            crate::console!(error, "[批量] 找不到当前程序路径：{err}");
            return RenderResult::Failed;
        }
    };
    let mut command = Command::new(exe);
    command.arg("--render").arg("--input").arg(path);
    // `--output` / `--config` / `--info` 之类原样交给子进程，渲染参数的解析只写一处。
    for arg in extra {
        command.arg(arg);
    }
    crate::console!("[批量] 渲染 {}", path.display());
    match command.status() {
        Ok(status) if status.success() => RenderResult::Success,
        Ok(status) if status.code() == Some(3) => {
            crate::console!("[批量] 跳过（产物已存在）：{}", path.display());
            RenderResult::Skipped
        }
        Ok(status) => {
            crate::console!(
                warn,
                "[批量] 失败（退出码 {}）：{}",
                status.code().unwrap_or(-1),
                path.display()
            );
            RenderResult::Failed
        }
        Err(err) => {
            crate::console!(error, "[批量] 起渲染进程失败：{err}");
            RenderResult::Failed
        }
    }
}

/// `--batch` / `--watch` 的入口，返回进程退出码（batch 有失败就是 1）。
pub fn run(dir: &str, watch: bool, extra: &[String]) -> i32 {
    let dir = PathBuf::from(dir);
    if !dir.is_dir() {
        crate::console!(error, "[批量] 不是目录：{}", dir.display());
        return 2;
    }

    // 记「已经渲过的文件 + 当时的时间戳」：watch 模式靠它只渲新增/改动过的文件。
    let mut rendered: HashMap<PathBuf, SystemTime> = HashMap::new();
    let mut failed = 0usize;

    loop {
        let charts = match collect(&dir) {
            Ok(charts) => charts,
            Err(err) => {
                crate::console!(error, "[批量] 读取目录失败：{err}");
                return 2;
            }
        };

        let mut batch_count = 0usize;
        for chart in charts {
            let stamp = std::fs::metadata(&chart).and_then(|meta| meta.modified()).ok();
            // 没变过就跳过；顺手把时间戳记在渲染**之前**，渲染期间被改写的文件下一轮还会再渲。
            if let Some(seen) = rendered.get(&chart) {
                if stamp.as_ref() == Some(seen) {
                    continue;
                }
            }
            if let Some(stamp) = stamp {
                rendered.insert(chart.clone(), stamp);
            }
            if matches!(render_one(&chart, extra), RenderResult::Failed) {
                failed += 1;
            }
            batch_count += 1;
        }

        if !watch {
            crate::console!(
                "[批量] 结束：共 {} 张，失败 {} 张",
                rendered.len(),
                failed
            );
            return if failed > 0 { 1 } else { 0 };
        }

        if batch_count > 0 {
            crate::console!("[监视] 本轮渲染 {batch_count} 张，等待新文件…");
        }
        // 轮询间隔不用太短：渲染本身是分钟级的，2 秒足够跟上「一张谱面写盘完成」。
        std::thread::sleep(Duration::from_secs(2));
    }
}
