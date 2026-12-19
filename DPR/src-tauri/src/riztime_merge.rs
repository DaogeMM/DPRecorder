//! 「Riztime 合并」：把 Rizline 谱面的 Riztime 数据写进一张 Phigros 谱面。
//!
//! Riztime 指 Rizline 的挑战时段与主题色。这里读取 Rizline 谱面的 `challengeTimes`
//! （tick，按它自己的变速表换算成秒）与 `themes`，写进 Phigros 谱面 JSON 的 `riztime`
//! 字段；Phigros 谱面包本身（音乐、曲绘、判定线）原样保留，只替换谱面文件并补一份 info.yml。

use anyhow::{bail, Context, Result};
use dps::rizline::time_conv::tick_to_seconds;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::io::{Cursor, Read, Write};
use std::ops::DerefMut;
use std::path::{Path, PathBuf};
use tauri::ipc::InvokeError;

/// 合并产物的目录：`<程序目录>/dpe/RiztimeMerge`。
const RIZTIME_DIR: &str = "RiztimeMerge";

#[derive(Clone, Copy, Debug, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct Options {
    /// Riztime 相对谱面时间的偏移（秒），正值让挑战整体后移
    pub offset: f64,
    /// 非 Riztime 时段也铺主题底色；false 时渲染退回谱面原背景（虚化曲绘）
    pub non_riztime_bg: bool,
    /// 输出谱面自带「按键描边」设置；默认开启
    pub note_outline: bool,
}

impl Default for Options {
    fn default() -> Self {
        Self {
            offset: 0.,
            non_riztime_bg: true,
            note_outline: true,
        }
    }
}

#[derive(Serialize)]
pub struct Converted {
    pub path: String,
    pub notes: usize,
    pub name: String,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct PhigrosProbe {
    pub name: String,
    pub composer: String,
    pub charter: String,
    pub diff: String,
    pub lvl: f32,
    pub difficulty: String,
    pub illustration: String,
    pub music: String,
    pub aspect_ratio: f32,
    pub notes: usize,
    pub root: String,
    pub has_riztime: bool,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct RizlineProbe {
    pub name: String,
    pub composer: String,
    pub charter: String,
    pub diff: String,
    pub lvl: f32,
    pub difficulty: String,
    pub illustration: String,
    pub notes: usize,
    pub challenges: usize,
    pub themes: usize,
    pub root: String,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ImportProbe {
    /// `rizline` 或 `phigros`
    pub kind: String,
    pub rizline: Option<RizlineProbe>,
    pub phigros: Option<PhigrosProbe>,
}

/// 按内容判断是 Rizline 还是 Phigros 谱面，并返回对应信息。
#[tauri::command]
pub async fn dpe_riztime_import(path: String) -> Result<ImportProbe, InvokeError> {
    crate::wrap_async(async move {
        let path = PathBuf::from(&path);
        // 先按 Phigros 谱面包读：有 judgeLineList 的谱面优先当成 Phigros，
        // 已经合并过 Riztime 的 Phigros 谱面也不会被误判成 Rizline。
        if let Ok(source) = crate::merge::Source::load(&path).await {
            if source.format == crate::merge::Format::Pgr {
                let notes = count_notes(&source.text);
                let info = source.info;
                return Ok(ImportProbe {
                    kind: "phigros".to_string(),
                    rizline: None,
                    phigros: Some(PhigrosProbe {
                        name: info.name,
                        composer: info.composer,
                        charter: info.charter,
                        diff: info.diff,
                        lvl: info.lvl,
                        difficulty: info.difficulty,
                        illustration: info.illustration,
                        music: info.music,
                        aspect_ratio: info.aspect_ratio,
                        notes,
                        root: path.to_string_lossy().to_string(),
                        has_riztime: source.text.contains("\"riztime\""),
                    }),
                });
            }
        }
        let chart = read_rizline_chart(&path)?;
        let mut info = dps::info::ChartInfo::default();
        if let Ok(mut fs) = dps::fs::fs_from_file(&path) {
            if let Ok(loaded) = dps::fs::load_info(fs.deref_mut()).await {
                info = loaded;
            }
        }
        let notes: usize = chart.lines.iter().map(|line| line.notes.len()).sum();
        Ok(ImportProbe {
            kind: "rizline".to_string(),
            rizline: Some(RizlineProbe {
                name: info.name,
                composer: info.composer,
                charter: info.charter,
                diff: info.diff,
                lvl: info.lvl,
                difficulty: info.difficulty,
                illustration: info.illustration,
                notes,
                challenges: chart.challengeTimes.len(),
                themes: chart.themes.len(),
                root: path.to_string_lossy().to_string(),
            }),
            phigros: None,
        })
    })
    .await
}

/// 合并 Rizline 的 Riztime 到 Phigros 谱面，写到 `<程序目录>/dpe/RiztimeMerge/<曲名>.Riztime.pez`。
#[tauri::command]
pub async fn dpe_riztime_merge(
    rizline_path: String,
    phigros_path: String,
    options: Options,
) -> Result<Converted, InvokeError> {
    crate::wrap_async(async move {
        let rizline_path = PathBuf::from(&rizline_path);
        let phigros_path = PathBuf::from(&phigros_path);
        let chart = read_rizline_chart(&rizline_path)?;
        let source = crate::merge::Source::load(&phigros_path).await?;
        if source.format != crate::merge::Format::Pgr {
            bail!("只能把 Riztime 合并进 Phigros 谱面");
        }

        // Rizline 的时间字段（start / end / transTime）都是 tick，按它自己的 BPM
        // 变速表换算成秒。transTime 分别加在 start 与 end 后，变速段里进入与退出
        // 的换算结果可能不同，所以分开写。
        let challenges: Vec<Value> = chart
            .challengeTimes
            .iter()
            .map(|ct| {
                let start = tick_to_seconds(ct.start, &chart);
                let end = tick_to_seconds(ct.end, &chart);
                json!({
                    "checkPoint": ct.check_point,
                    "start": start,
                    "end": end,
                    "transTime": tick_to_seconds(ct.start + ct.trans_time, &chart) - start,
                    "transTimeEnd": tick_to_seconds(ct.end + ct.trans_time, &chart) - end,
                })
            })
            .collect();
        let themes: Vec<Value> = chart
            .themes
            .iter()
            .map(|theme| {
                let colors: Vec<Value> = theme
                    .colors_list
                    .iter()
                    .map(|c| json!([c.r, c.g, c.b, c.a]))
                    .collect();
                json!({ "colorsList": colors })
            })
            .collect();
        let riztime = json!({
            "offset": options.offset,
            "challenges": challenges,
            "themes": themes,
            "nonRiztimeBg": options.non_riztime_bg,
        });

        let mut value: Value =
            serde_json::from_str(&source.text).context("无法识别为 Phigros 谱面：不是合法 JSON")?;
        let object = value.as_object_mut().context("Phigros 谱面不是 JSON 对象")?;
        object.insert("riztime".to_string(), riztime);
        let chart_bytes = serde_json::to_vec(&value)?;

        // 谱面包自带的 `config.toml`：保住原包里的有效项，再按开关写入按键描边。
        // 开关关闭且原包没有配置时不留空文件，免得渲染页把它当成「谱面自带配置」。
        let existing_config = match crate::chart_config::read(&phigros_path).await {
            Ok(config) => config,
            Err(_) => None,
        };
        let had_config = existing_config.is_some();
        let mut config = existing_config.unwrap_or_default();
        if options.note_outline {
            config.insert("noteOutline".to_string(), Value::Bool(true));
        } else {
            config.remove("noteOutline");
        }
        let config_bytes = if config.is_empty() && !had_config {
            None
        } else {
            Some(toml::to_string(&Value::Object(config))?.into_bytes())
        };

        let dir = crate::common::dpe_output_dir(RIZTIME_DIR)?;
        let stem = format!("{}.Riztime", crate::merge::file_stem(&source.info.name));
        let target = dir.join(format!("{stem}.pez"));
        let bytes = build_package(
            &source,
            &phigros_path,
            &chart_bytes,
            config_bytes.as_deref(),
            &dir,
        )
        .await?;
        let part = target.with_extension("pez.part");
        std::fs::write(&part, &bytes).with_context(|| format!("无法写入 {}", part.display()))?;
        std::fs::rename(&part, &target).with_context(|| format!("无法写入 {}", target.display()))?;

        let notes = count_notes(&source.text);
        let name = format!("{}.Riztime", source.info.name);
        Ok(Converted {
            path: target.to_string_lossy().to_string(),
            notes,
            name,
        })
    })
    .await
}

/// 「Riztime 合并」的输出目录：`<程序目录>/dpe/RiztimeMerge`。
#[tauri::command]
pub fn get_dpe_riztime_dir_path() -> Result<String, InvokeError> {
    crate::common::dpe_output_dir(RIZTIME_DIR)
        .map(|path| path.to_string_lossy().to_string())
        .map_err(InvokeError::from_anyhow)
}

/// 把改好的谱面写回 Phigros 谱面包；文件夹先打临时 zip，单独的谱面 JSON 现做一个小包。
async fn build_package(
    source: &crate::merge::Source,
    path: &Path,
    chart_bytes: &[u8],
    config_bytes: Option<&[u8]>,
    scratch: &Path,
) -> Result<Vec<u8>> {
    let info_yaml = serde_yaml::to_string(&source.info)?.into_bytes();
    let ext = path
        .extension()
        .map(|it| it.to_string_lossy().to_ascii_lowercase())
        .unwrap_or_default();
    let is_archive = path.is_file() && matches!(ext.as_str(), "pez" | "zip");

    if path.is_dir() {
        let bytes = crate::merge::base_zip_bytes(path, scratch).await?;
        let mut zip = dps::fs::open_zip(bytes).context("无法识别为 Phigros 谱面包：不是合法 zip")?;
        return Ok(dps::fs::update_zip(
            &mut zip,
            patch_map(&source.info.chart, chart_bytes, &info_yaml, config_bytes),
        )?);
    }
    if is_archive {
        let bytes = std::fs::read(path)?;
        let mut zip = dps::fs::open_zip(bytes).context("无法识别为 Phigros 谱面包：不是合法 zip")?;
        return Ok(dps::fs::update_zip(
            &mut zip,
            patch_map(&source.info.chart, chart_bytes, &info_yaml, config_bytes),
        )?);
    }

    // 单独的谱面 JSON：连同 info.yml 打一个最小谱面包。
    let mut cursor = Cursor::new(Vec::new());
    {
        let mut writer = zip::ZipWriter::new(&mut cursor);
        let options = zip::write::SimpleFileOptions::default()
            .compression_method(zip::CompressionMethod::Deflated);
        writer.start_file(&source.info.chart, options)?;
        writer.write_all(chart_bytes)?;
        writer.start_file("info.yml", options)?;
        writer.write_all(&info_yaml)?;
        if let Some(config_bytes) = config_bytes {
            writer.start_file("config.toml", options)?;
            writer.write_all(config_bytes)?;
        }
        writer.finish()?;
    }
    Ok(cursor.into_inner())
}

fn patch_map(
    chart_name: &str,
    chart_bytes: &[u8],
    info_yaml: &[u8],
    config_bytes: Option<&[u8]>,
) -> std::collections::HashMap<String, Vec<u8>> {
    let mut patches = std::collections::HashMap::new();
    patches.insert(chart_name.to_string(), chart_bytes.to_vec());
    patches.insert("info.yml".to_string(), info_yaml.to_vec());
    if let Some(config_bytes) = config_bytes {
        patches.insert("config.toml".to_string(), config_bytes.to_vec());
    }
    patches
}

fn count_notes(text: &str) -> usize {
    let Ok(value) = serde_json::from_str::<Value>(text) else {
        return 0;
    };
    value
        .get("judgeLineList")
        .and_then(Value::as_array)
        .map(|lines| {
            lines
                .iter()
                .map(|line| {
                    ["notesAbove", "notesBelow"]
                        .iter()
                        .map(|key| line.get(*key).and_then(Value::as_array).map_or(0, Vec::len))
                        .sum::<usize>()
                })
                .sum()
        })
        .unwrap_or(0)
}

/// 从文件夹、zip/pez 或单个 JSON 里找出第一张 Rizline 谱面。
fn read_rizline_chart(path: &Path) -> Result<dps::rizline::Chart> {
    if path.is_file() {
        let bytes = std::fs::read(path)?;
        if bytes.starts_with(b"PK") {
            let mut archive = zip::ZipArchive::new(Cursor::new(bytes))?;
            for i in 0..archive.len() {
                let mut file = archive.by_index(i)?;
                if file.is_dir() {
                    continue;
                }
                let name = file.name().to_string();
                if !could_be_chart(&name) {
                    continue;
                }
                let mut data = Vec::new();
                file.read_to_end(&mut data)?;
                if let Some(chart) = parse_rizline_bytes(&data) {
                    return Ok(chart);
                }
            }
        } else if let Some(chart) = parse_rizline_bytes(&bytes) {
            return Ok(chart);
        }
    } else if path.is_dir() {
        let mut files = crate::common::collect_chart_files(path.to_path_buf(), path.to_path_buf())?;
        let mut list: Vec<_> = files.drain().collect();
        list.sort_by(|a, b| a.0.cmp(&b.0));
        for (name, file) in list {
            if !could_be_chart(&name) {
                continue;
            }
            let Ok(bytes) = std::fs::read(&file) else {
                continue;
            };
            if let Some(chart) = parse_rizline_bytes(&bytes) {
                return Ok(chart);
            }
        }
    }
    bail!("无法识别为 Rizline 谱面：{}", path.display())
}

fn could_be_chart(name: &str) -> bool {
    let lower = name.to_ascii_lowercase();
    lower.ends_with(".json") || lower.ends_with(".rizline") || !lower.contains('.')
}

fn parse_rizline_bytes(bytes: &[u8]) -> Option<dps::rizline::Chart> {
    let value: Value = serde_json::from_slice(bytes).ok()?;
    value.get("bPM")?;
    value.get("themes")?;
    value.get("challengeTimes")?;
    serde_json::from_value(value).ok()
}
