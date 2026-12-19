//! 谱面测试：把「能不能解析、音频在不在、事件有没有越界」在渲染前汇总出来，
//! 顺带给出时长与帧数，免得等到渲染失败才看到原因。

use crate::*;
use dps::{
    core::NoteKind,
    scene::{game::WAIT_TIME, GameScene, LoadingScene},
};
use sasa::AudioClip;
use serde::Deserialize;
use std::collections::BTreeMap;
use std::hash::{Hash, Hasher};
use tokio::io::AsyncWriteExt;

#[derive(Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct CheckIssue {
    /// `error` 表示不该开渲，`warn` 只提示。
    pub level: String,
    pub text: String,
}

#[derive(Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct ChartCheck {
    /// 没有 `error` 级问题时为真。
    pub ok: bool,
    pub duration: f64,
    pub frames: u64,
    pub issues: Vec<CheckIssue>,
}

fn issue(level: &str, text: impl Into<String>) -> CheckIssue {
    CheckIssue {
        level: level.to_owned(),
        text: text.into(),
    }
}

fn empty_check(issues: Vec<CheckIssue>) -> ChartCheck {
    ChartCheck {
        ok: false,
        duration: 0.,
        frames: 0,
        issues,
    }
}

/// 谱面测试的完整流程。跑在独立的 `--check` 子进程里：谱面加载的 future 不是 `Send`，
/// 不能直接挂在 Tauri 的异步命令上。
/// 体检与物量统计的结果缓存：同一张谱面反复预览 / 截图时不必重新解析。
/// 键是「路径 + 修改时间 + 大小 + 配置指纹」，谱面或配置一变就失效。
#[derive(Serialize, Deserialize, Default)]
struct ChartCache {
    entries: BTreeMap<String, CachedChart>,
}

#[derive(Serialize, Deserialize, Default)]
struct CachedChart {
    check: Option<ChartCheck>,
    count: Option<u64>,
}

fn chart_cache_file() -> Option<PathBuf> {
    crate::common::CONFIG_DIR
        .get()
        .map(|dir| dir.join("chart_cache.json"))
}

fn chart_cache_key(params: &RenderParams) -> Option<String> {
    let meta = std::fs::metadata(&params.path).ok()?;
    let mtime = meta
        .modified()
        .ok()?
        .duration_since(std::time::UNIX_EPOCH)
        .ok()?
        .as_secs();
    let mut hasher = std::collections::hash_map::DefaultHasher::new();
    serde_json::to_string(&params.config).ok()?.hash(&mut hasher);
    Some(format!(
        "{}|{mtime}|{}|{:x}",
        params.path.display(),
        meta.len(),
        hasher.finish()
    ))
}

fn load_chart_cache() -> ChartCache {
    let Some(file) = chart_cache_file() else {
        return ChartCache::default();
    };
    std::fs::read_to_string(&file)
        .ok()
        .and_then(|text| serde_json::from_str(&text).ok())
        .unwrap_or_default()
}

fn save_chart_cache(cache: &mut ChartCache) {
    let Some(file) = chart_cache_file() else {
        return;
    };
    // 只留最近的一批，避免缓存文件无限长。
    let excess = cache.entries.len().saturating_sub(200);
    if excess > 0 {
        let stale: Vec<String> = cache.entries.keys().take(excess).cloned().collect();
        for key in stale {
            cache.entries.remove(&key);
        }
    }
    let Ok(text) = serde_json::to_string(cache) else {
        return;
    };
    if let Some(parent) = file.parent() {
        std::fs::create_dir_all(parent).ok();
    }
    let tmp = file.with_extension("json.tmp");
    if std::fs::write(&tmp, text).is_ok() {
        let _ = std::fs::rename(&tmp, &file);
    }
}

pub(crate) async fn run_check(params: RenderParams) -> Result<ChartCheck> {
    let key = chart_cache_key(&params);
    if let Some(check) = key
        .as_deref()
        .and_then(|key| load_chart_cache().entries.remove(key))
        .and_then(|entry| entry.check)
    {
        return Ok(check);
    }
    let check = run_check_uncached(params).await?;
    if let Some(key) = key {
        let mut cache = load_chart_cache();
        cache.entries.entry(key).or_default().check = Some(check.clone());
        save_chart_cache(&mut cache);
    }
    Ok(check)
}

async fn run_check_uncached(params: RenderParams) -> Result<ChartCheck> {
    async move {
        let path = params.path.clone();
        let mut config = params.config;
        crate::render::apply_chart_animations(&mut config, &path);

        let mut issues = Vec::new();
        let mut fs = match fs::fs_from_file(&path) {
            Ok(fs) => fs,
            Err(_) => return Ok(empty_check(vec![issue("error", "打不开谱面")])),
        };
        let info = params.info;

        let mut prpr_config = config.to_config();
        prpr_config.mods = dps::config::Mods::AUTOPLAY;
        prpr_config.res_pack_path =
            crate::common::resolve_respack_path(config.res_pack_path.clone(), config.note_outline);

        let mut chart = match GameScene::load_chart(fs.deref_mut(), &info, &prpr_config).await {
            Ok((chart, _format)) => chart,
            Err(_) => {
                return Ok(empty_check(vec![issue("error", "谱面解析失败")]));
            }
        };

        // 音频：文件读不出来或解码失败都直接算错误 —— 渲染到那一步只会得到一张报错窗口。
        let music = match fs.load_file(&info.music).await {
            Ok(bytes) => match AudioClip::new(bytes) {
                Ok(clip) => Some(clip),
                Err(_) => {
                    issues.push(issue("error", "音频解码失败"));
                    None
                }
            },
            Err(_) => {
                issues.push(issue("error", "找不到音频文件"));
                None
            }
        };
        let music_length = music.as_ref().map(|clip| clip.length());

        // 与渲染管线同一套换算：先把谱面修改 / 卡顿变速 / 倒放落到谱面上，再算收尾时刻，
        // 否则「复制音符」这类修改会让时长、体积估计偏小。
        let chart_mods = dps::core::chart_mod::Mods::from_config(&prpr_config);
        if let Some(music_length) = music_length {
            let track_length = prpr_config.play_end_time.unwrap_or(music_length).min(music_length);
            let aspect = prpr_config.aspect_ratio.unwrap_or(info.aspect_ratio);
            if !chart_mods.is_empty() {
                chart.apply_chart_mods(&chart_mods, aspect, track_length);
            }
            if prpr_config.stutter_speed {
                chart.apply_stutter_speed(
                    prpr_config.stutter_speed_interval as f64,
                    prpr_config.stutter_speed_freeze as f64,
                    track_length,
                );
            }
        }
        let offset = chart.offset + info.offset;
        if let Some(music_length) = music_length {
            if prpr_config.reverse {
                let axis = (music_length / 2. - offset).max(chart.max_time() / 2.).max(0.);
                chart.reverse(axis);
            }
        }

        // 按键与判定线的时间轴检查。
        let mut note_count = 0usize;
        let mut negative = 0usize;
        let mut beyond_music = 0usize;
        let mut bad_time = 0usize;
        for (index, line) in chart.lines.iter().enumerate() {
            if !line.max_time().is_finite() {
                issues.push(issue(
                    "warn",
                    format!("判定线 {} 时间轴无效", index + 1),
                ));
            }
            for note in &line.notes {
                note_count += 1;
                if !note.time.is_finite() {
                    bad_time += 1;
                    continue;
                }
                if note.time < 0. {
                    negative += 1;
                }
                if let Some(music_length) = music_length {
                    let end = match &note.kind {
                        NoteKind::Hold { end_time, .. } => end_time.max(note.time),
                        _ => note.time,
                    };
                    if end + offset > music_length + 0.05 {
                        beyond_music += 1;
                    }
                }
            }
        }
        if note_count == 0 {
            issues.push(issue("error", "谱面里没有按键"));
        }
        if bad_time > 0 {
            issues.push(issue(
                "error",
                format!("{bad_time} 个按键时间无效"),
            ));
        }
        if negative > 0 {
            issues.push(issue(
                "warn",
                format!("{negative} 个按键时间为负"),
            ));
        }
        if beyond_music > 0 {
            issues.push(issue(
                "warn",
                format!("{beyond_music} 个按键在音乐结束后"),
            ));
        }

        // 曲绘缺失不阻断渲染（会回退成黑背景），但值得提醒。
        if !info.illustration.is_empty() && fs.load_file(&info.illustration).await.is_err() {
            issues.push(issue(
                "warn",
                format!("缺少曲绘 {}", info.illustration),
            ));
        }

        // 时长与帧数：没有音频时给不出可靠值，退回 0。
        let (duration, frames) = match music_length {
            Some(music_length) => {
                let track_length = GameScene::track_length_with_note_tail(
                    music_length,
                    prpr_config.play_end_time,
                    chart.last_note_time() + offset,
                );
                let speed = config.speed as f64;
                let speed_time_ratio = 1.0 / speed;
                let before_time = if config.render_loading {
                    LoadingScene::TOTAL_TIME + GameScene::BEFORE_DURATION * speed_time_ratio
                } else {
                    0.0
                };
                let chart_length = before_time + track_length * speed_time_ratio
                    - config.play_start_time * speed_time_ratio
                    - offset
                    + WAIT_TIME * speed_time_ratio;
                let video_length = (chart_length + config.ending_length).max(0.);
                (
                    video_length,
                    (video_length * config.fps as f64).ceil() as u64,
                )
            }
            None => (0., 0),
        };

        let ok = !issues.iter().any(|it| it.level == "error");
        Ok(ChartCheck {
            ok,
            duration,
            frames,
            issues,
        })
    }
    .await
}

/// `--check` 子进程入口：stdin 读一行 `RenderParams`，结果以 `@@CHECK@@<json>` 打到 stdout。
pub(crate) fn run_cli() {
    if let Err(err) = run_cli_inner() {
        error!("[谱面测试] {err:#}");
        exit_program(1);
    }
}

fn run_cli_inner() -> Result<()> {
    let mut line = String::new();
    std::io::stdin().read_line(&mut line)?;
    let params: RenderParams = serde_json::from_str(line.trim())?;
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()?;
    let check = runtime.block_on(run_check(params))?;
    println!("@@CHECK@@{}", serde_json::to_string(&check)?);
    Ok(())
}

/// `--count` 的入口：只解析谱面、把物量打到 stdout，供预览 / 渲染前的性能提示用。
pub(crate) fn count_cli() {
    if let Err(err) = count_cli_inner() {
        error!("[物量统计] {err:#}");
        exit_program(1);
    }
}

fn count_cli_inner() -> Result<()> {
    let mut line = String::new();
    std::io::stdin().read_line(&mut line)?;
    let params: RenderParams = serde_json::from_str(line.trim())?;
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()?;
    let count = runtime.block_on(run_count(params))?;
    println!("@@COUNT@@{count}");
    Ok(())
}

/// 物量按渲染时的谱面算：先套谱面修改（复制音符会变多），再数所有判定线上的按键。
///
/// 上千万键的压测谱面先走轻量统计（只扫谱面 JSON，不建场景），否则光是解析就会吃几 GB；
/// 小谱面仍然完整解析，保证「谱面修改」之后的物量是准的。
async fn run_count(params: RenderParams) -> Result<u64> {
    let key = chart_cache_key(&params);
    if let Some(count) = key
        .as_deref()
        .and_then(|key| load_chart_cache().entries.remove(key))
        .and_then(|entry| entry.count)
    {
        return Ok(count);
    }
    let count = run_count_uncached(params).await?;
    if let Some(key) = key {
        let mut cache = load_chart_cache();
        cache.entries.entry(key).or_default().count = Some(count);
        save_chart_cache(&mut cache);
    }
    Ok(count)
}

async fn run_count_uncached(params: RenderParams) -> Result<u64> {
    if let Some(count) = lightweight_count(&params).await {
        if count > LIGHT_COUNT_LIMIT {
            return Ok(count);
        }
    }
    run_count_full(params).await
}

/// 轻量统计超过这个数就不再建场景：压测谱面的物量不需要精确到「谱面修改」之后。
const LIGHT_COUNT_LIMIT: u64 = 100_000;

/// 直接扫谱面 JSON 里每个 `"notes": [...]` 的长度，不分配按键对象。
///
/// 只对 JSON 谱面（pgr / rpe / pez 里的 chart.json）有效；其他格式返回 `None`，
/// 交给完整解析。
async fn lightweight_count(params: &RenderParams) -> Option<u64> {
    let mut fs = fs::fs_from_file(&params.path).ok()?;
    let bytes = fs.load_file(&params.info.chart).await.ok()?;
    count_json_notes(&bytes)
}

/// 找出所有 `"notes"` 键对应的数组并统计元素个数；找不到就返回 `None`。
fn count_json_notes(bytes: &[u8]) -> Option<u64> {
    let mut total = 0u64;
    let mut found = false;
    let mut i = 0usize;
    while i < bytes.len() {
        if bytes[i] != b'"' {
            i += 1;
            continue;
        }
        let (text, next) = read_json_string(bytes, i)?;
        if text == b"notes".as_slice() {
            let mut j = skip_json_ws(bytes, next);
            if bytes.get(j) == Some(&b':') {
                j = skip_json_ws(bytes, j + 1);
                if bytes.get(j) == Some(&b'[') {
                    let (count, after) = count_json_array(bytes, j)?;
                    total += count;
                    found = true;
                    i = after;
                    continue;
                }
            }
        }
        i = next;
    }
    found.then_some(total)
}

/// 读一个 JSON 字符串（`start` 指向开引号），返回内容与闭引号之后的位置。
fn read_json_string(bytes: &[u8], start: usize) -> Option<(&[u8], usize)> {
    let mut i = start + 1;
    while i < bytes.len() {
        match bytes[i] {
            b'\\' => i += 2,
            b'"' => return Some((&bytes[start + 1..i], i + 1)),
            _ => i += 1,
        }
    }
    None
}

fn skip_json_ws(bytes: &[u8], mut i: usize) -> usize {
    while matches!(bytes.get(i), Some(&b' ' | &b'\n' | &b'\r' | &b'\t')) {
        i += 1;
    }
    i
}

/// 数一个 JSON 数组的元素个数，返回数量与数组之后的位置。字符串、嵌套结构都按整体跳过。
fn count_json_array(bytes: &[u8], start: usize) -> Option<(u64, usize)> {
    let mut depth = 1usize;
    let mut i = start + 1;
    let mut commas = 0u64;
    let mut empty = true;
    while i < bytes.len() {
        match bytes[i] {
            b'"' => {
                let (_, next) = read_json_string(bytes, i)?;
                if depth == 1 {
                    empty = false;
                }
                i = next;
                continue;
            }
            b'[' | b'{' => depth += 1,
            b']' | b'}' => {
                depth -= 1;
                if depth == 0 {
                    return Some((if empty { 0 } else { commas + 1 }, i + 1));
                }
            }
            b',' if depth == 1 => commas += 1,
            b' ' | b'\n' | b'\r' | b'\t' => {}
            _ if depth == 1 => empty = false,
            _ => {}
        }
        i += 1;
    }
    None
}

/// 完整解析：物量包含「谱面修改」（复制音符等）之后的按键。
async fn run_count_full(params: RenderParams) -> Result<u64> {
    let path = params.path.clone();
    let mut config = params.config;
    crate::render::apply_chart_animations(&mut config, &path);

    let mut fs = fs::fs_from_file(&path)?;
    let mut prpr_config = config.to_config();
    prpr_config.mods = dps::config::Mods::AUTOPLAY;
    prpr_config.res_pack_path =
        crate::common::resolve_respack_path(config.res_pack_path.clone(), config.note_outline);

    let (mut chart, _) = GameScene::load_chart(fs.deref_mut(), &params.info, &prpr_config).await?;
    let chart_mods = dps::core::chart_mod::Mods::from_config(&prpr_config);
    if !chart_mods.is_empty() {
        // 没给播放结束时间就拿谱面最后一个按键当终点，避免按 f64::MAX 铺满
        let track_length = prpr_config
            .play_end_time
            .unwrap_or_else(|| chart.last_note_time().max(1.));
        let aspect = prpr_config.aspect_ratio.unwrap_or(params.info.aspect_ratio);
        chart.apply_chart_mods(&chart_mods, aspect, track_length);
    }
    Ok(chart.lines.iter().map(|line| line.notes.len() as u64).sum())
}

/// 前端在预览 / 渲染前调这里拿物量；同样走子进程，理由与 `check_chart` 相同。
#[tauri::command]
pub(crate) async fn count_notes(params: RenderParams) -> Result<u64, InvokeError> {
    wrap_async(async move {
        let mut child = cmd_hidden(std::env::current_exe()?)
            .arg("--count")
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::inherit())
            .spawn()?;
        let mut stdin = child.stdin.take().unwrap();
        stdin
            .write_all(format!("{}\n", serde_json::to_string(&params)?).as_bytes())
            .await?;
        drop(stdin);

        let output = child.wait_with_output().await?;
        let stdout = String::from_utf8_lossy(&output.stdout);
        stdout
            .lines()
            .rev()
            .find_map(|line| line.strip_prefix("@@COUNT@@"))
            .and_then(|line| line.trim().parse().ok())
            .ok_or_else(|| anyhow::anyhow!("统计物量没有返回结果"))
    })
    .await
}

/// 前端点「谱面测试」时走这里：起子进程算完再把结果读回来，避免把非 `Send` 的谱面加载
/// future 塞进 Tauri 的异步命令。
#[tauri::command]
pub(crate) async fn check_chart(params: RenderParams) -> Result<ChartCheck, InvokeError> {
    wrap_async(async move {
        let mut child = cmd_hidden(std::env::current_exe()?)
            .arg("--check")
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::inherit())
            .spawn()?;
        let mut stdin = child.stdin.take().unwrap();
        stdin
            .write_all(format!("{}\n", serde_json::to_string(&params)?).as_bytes())
            .await?;
        drop(stdin);

        let output = child.wait_with_output().await?;
        let stdout = String::from_utf8_lossy(&output.stdout);
        let line = stdout
            .lines()
            .rev()
            .find_map(|line| line.strip_prefix("@@CHECK@@"))
            .ok_or_else(|| anyhow::anyhow!("谱面测试进程没有返回结果"))?;
        Ok(serde_json::from_str(line)?)
    })
    .await
}
