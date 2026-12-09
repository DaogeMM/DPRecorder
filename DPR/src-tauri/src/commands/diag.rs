//! 诊断页与「一键反馈包」：把问题现场整理成一份能直接发给开发者的东西。
//!
//! 两个入口都只读：`get_diagnostics` 给设置页排一张表，`export_feedback_bundle` 把
//! 「最近一份失败报告 + 最近一天的日志 + 配置」打进一个 zip。用户报错时最常缺的就是
//! 这几样，让人一条条找、一条条贴，多半凑不齐。

use crate::*;
use std::io::Write as _;

/// 诊断页里除环境之外的那几行：安装位置之外的运行时状态（输出盘余量、日志、WebView2）。
fn diagnostics_extras() -> Vec<(String, String)> {
    let mut rows: Vec<(String, String)> = Vec::new();

    rows.push((
        "WebView2".to_owned(),
        diagnose::webview2_version().unwrap_or_else(|| "没读到版本".to_owned()),
    ));

    match common::get_output_dir() {
        Ok(dir) => {
            rows.push(("输出目录".to_owned(), dir.display().to_string()));
            rows.push((
                "剩余空间".to_owned(),
                match diagnose::free_space(&dir) {
                    Some(free) => diagnose::format_bytes(free),
                    None => "问不到（不是本地盘）".to_owned(),
                },
            ));
        }
        Err(err) => rows.push(("输出目录".to_owned(), format!("读不出来：{err}"))),
    }

    if let Ok(dir) = common::logs_dir() {
        let (count, bytes) = dir_stats(&dir);
        rows.push((
            "日志".to_owned(),
            format!("{count} 个，共 {}", diagnose::format_bytes(bytes)),
        ));
        if let Some(latest) = latest_report(&dir) {
            let name = latest
                .file_name()
                .and_then(|name| name.to_str())
                .unwrap_or_default();
            rows.push(("最近报告".to_owned(), name.to_owned()));
        }
    }

    rows
}

/// 整张诊断表（键值对，前端直接排成两列）。
fn diagnostics_rows() -> Vec<(String, String)> {
    let mut rows: Vec<(String, String)> = diagnose::environment()
        .into_iter()
        .map(|(key, value)| (key.to_owned(), value))
        .collect();
    rows.extend(diagnostics_extras());
    rows
}

/// 目录里所有文件的数量与总大小（不递归：日志目录是平的）。
fn dir_stats(dir: &Path) -> (usize, u64) {
    let mut count = 0;
    let mut bytes = 0;
    if let Ok(entries) = std::fs::read_dir(dir) {
        for entry in entries.flatten() {
            if let Ok(meta) = entry.metadata() {
                if meta.is_file() {
                    count += 1;
                    bytes += meta.len();
                }
            }
        }
    }
    (count, bytes)
}

/// 目录里名字以 `prefix` 开头、以 `suffix` 结尾的**最新**文件。
/// 日志文件名里带时间戳，字典序就是时间序，直接排完取最后一个。
fn latest_file(dir: &Path, prefix: &str, suffix: &str) -> Option<PathBuf> {
    let mut found: Vec<PathBuf> = std::fs::read_dir(dir)
        .ok()?
        .flatten()
        .map(|entry| entry.path())
        .filter(|path| {
            path.file_name()
                .and_then(|name| name.to_str())
                .is_some_and(|name| name.starts_with(prefix) && name.ends_with(suffix))
        })
        .collect();
    found.sort();
    found.pop()
}

/// 报告文件名是「日期_时间_内容.txt」。允许把报告挪进日志目录下的子文件夹（便于归档），
/// 所以找最新报告时同时看一层子目录。
fn latest_report(dir: &Path) -> Option<PathBuf> {
    let mut found: Vec<PathBuf> = Vec::new();
    let mut push = |path: PathBuf| {
        if path
            .file_name()
            .and_then(|name| name.to_str())
            .is_some_and(is_report_name)
        {
            found.push(path);
        }
    };
    if let Ok(entries) = std::fs::read_dir(dir) {
        for entry in entries.flatten() {
            let path = entry.path();
            if path.is_dir() {
                if let Ok(children) = std::fs::read_dir(&path) {
                    children.flatten().for_each(|child| push(child.path()));
                }
            } else {
                push(path);
            }
        }
    }
    found.sort();
    found.pop()
}

/// `2026-12-09_22-35-00_渲染失败.txt`：前 19 个字符是「YYYY-MM-DD_HH-MM-SS」。
fn is_report_name(name: &str) -> bool {
    let bytes = name.as_bytes();
    if bytes.len() <= 20 || !name.ends_with(".txt") {
        return false;
    }
    let expected = |index: usize, c: u8| bytes[index] == c;
    let digits = |from: usize, to: usize| bytes[from..to].iter().all(u8::is_ascii_digit);
    digits(0, 4)
        && expected(4, b'-')
        && digits(5, 7)
        && expected(7, b'-')
        && digits(8, 10)
        && expected(10, b'_')
        && digits(11, 13)
        && expected(13, b'-')
        && digits(14, 16)
        && expected(16, b'-')
        && digits(17, 19)
        && expected(19, b'_')
}

/// 设置页「诊断」区要的信息：只读、各条探测都带超时，问不到就少一行。
#[tauri::command]
pub(crate) fn get_diagnostics() -> Vec<(String, String)> {
    diagnostics_rows()
}

/// 把诊断信息写成一份报告文件（成功时也能点），返回文件路径。
///
/// 与失败自动写的那种报告是同一个格式（同一目录、同样的环境抬头），
/// 「渲染得好好的」时候也能留一份底层状态作对照。
#[tauri::command]
pub(crate) fn write_diagnostics_report() -> Result<String, InvokeError> {
    (|| {
        let extras = diagnostics_extras();
        let text = extras
            .iter()
            .map(|(key, value)| format!("{key}：{value}"))
            .collect::<Vec<_>>()
            .join("\n");
        let path = diagnose::write_report("diagnostics", &[("诊断信息", text.as_str())])
            .ok_or_else(|| anyhow::anyhow!("写不出报告：日志目录不可写"))?;
        info!("[诊断] 写出诊断报告 {}", path.display());
        Ok(path.display().to_string())
    })()
    .map_err(InvokeError::from_anyhow)
}

/// 一键反馈包的落点。
#[derive(serde::Serialize)]
pub(crate) struct FeedbackBundle {
    path: String,
    dir: String,
}

/// 把「最近一份失败报告 + 最近一天的日志 + 配置」打成一个 zip，返回它的路径。
///
/// 打包是往公开 issue 上贴的，所以文本里的用户名一律换成占位符（`<用户目录>` / `<用户名>`）；
/// 报告里的显卡型号、系统版本这些该留的照留 —— 没有它们就判不了显卡驱动类的问题。
#[tauri::command]
pub(crate) fn export_feedback_bundle() -> Result<FeedbackBundle, InvokeError> {
    (|| {
        let dir = common::logs_dir()?;
        let stamp = chrono::Local::now().format("%Y-%m-%d_%H-%M-%S");
        let path = dir.join(format!("{stamp}_反馈包.zip"));
        let mut zip = zip::ZipWriter::new(std::fs::File::create(&path)?);
        let options = zip::write::SimpleFileOptions::default()
            .compression_method(zip::CompressionMethod::Deflated);
        let mut put = |name: &str, text: &str| -> std::io::Result<()> {
            zip.start_file(name, options)?;
            zip.write_all(text.as_bytes())
        };

        put(
            "说明.txt",
            "这份包里是 DPRecorder 的运行现场：\n\
             · 报告（日期_时间_内容.txt）：最近一份失败 / 环境诊断报告，含系统、CPU、内存、显卡、ffmpeg、WebView2\n\
             · 日志（*.log）：最近一次运行的日志\n\
             · config.toml：界面配置\n\
             把它们一起发到 issue 里即可（用户名相关的路径已换成占位符）。\n",
        )?;

        if let Some(report) = latest_report(&dir) {
            if let Ok(text) = std::fs::read_to_string(&report) {
                let name = report
                    .file_name()
                    .and_then(|name| name.to_str())
                    .unwrap_or("报告.txt");
                put(name, &clean_text(&text))?;
            }
        }
        if let Some(log) = latest_file(&dir, "", ".log") {
            if let Ok(text) = std::fs::read_to_string(&log) {
                let name = log
                    .file_name()
                    .and_then(|name| name.to_str())
                    .unwrap_or("dpr.log")
                    .to_owned();
                put(&name, &clean_text(&text))?;
            }
        }
        if let Ok(config) = common::get_config_file() {
            if let Ok(text) = std::fs::read_to_string(&config) {
                put("config.toml", &clean_text(&text))?;
            }
        }
        zip.finish()?;

        info!("[诊断] 打包反馈文件 {}", path.display());
        Ok(FeedbackBundle {
            path: path.display().to_string(),
            dir: dir.display().to_string(),
        })
    })()
    .map_err(InvokeError::from_anyhow)
}

/// 抹掉用户名相关的路径片段（打包往公开 issue 上贴，但别把本机用户名带出去）。
fn clean_text(text: &str) -> String {
    let mut out = text.to_owned();
    for (var, placeholder) in [("USERPROFILE", "<用户目录>"), ("USERNAME", "<用户名>")] {
        if let Ok(value) = std::env::var(var) {
            if !value.is_empty() {
                out = out.replace(&value, placeholder);
            }
        }
    }
    out
}
