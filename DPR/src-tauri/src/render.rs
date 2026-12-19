// Prevents additional console window on Windows in release, DO NOT REMOVE!!
dps::tl_file!("render");

// 渲染管线按职责拆开：配置 / ffmpeg 查找 / 编码器探测 / 特殊演出 / 音频，
// 主流程（`generate_resource`、`main`、帧循环）留在本文件。
mod audio;
mod config;
mod encoder;
mod ffmpeg;
mod special;

pub(crate) use audio::*;
pub(crate) use config::*;
pub(crate) use encoder::*;
pub(crate) use ffmpeg::*;
pub(crate) use special::*;


use crate::{
    common::{get_output_dir, parse_args, read_config, test_output_dir, CliArgs},
    diagnose,
    ipc::IPCEvent,
    task::generate_filename,
    ASSET_PATH,
};
use anyhow::{bail, Context, Result};
use macroquad::{miniquad::gl::*, prelude::*};
use ndarray::{s, Array1};
use dps::{
    config::{ChallengeModeColor, Config, Mods},
    core::{internal_id, HitSound, MSRenderTarget, Note, NoteKind, ResourcePack},
    ext::{NotNanExt, SafeTexture, BLACK_TEXTURE},
    fs::{self, FileSystem},
    info::ChartInfo,
    scene::{game::WAIT_TIME, BasicPlayer, EndingScene, GameMode, GameScene, LoadingScene},
    score::{plan_lead, PlanJudgement},
    time::TimeManager,
    ui::{FontArc, TextPainter},
    Main,
};
use rustc_hash::FxHashMap;
use sasa::AudioClip;
use serde::{Deserialize, Serialize};
use std::{
    cell::RefCell,
    cmp::Ordering,
    io::{BufRead, BufWriter, Write},
    ops::DerefMut,
    path::{Path, PathBuf},
    process::{Command, Stdio},
    rc::Rc,
    sync::atomic::{AtomicBool, AtomicU64, Ordering as AtomicOrdering},
    sync::Arc,
    time::{Duration, Instant},
};
use std::{ffi::OsStr, fmt::Write as _};

/// 交给 ffmpeg 写的临时文件：**只占一个路径，不预先建文件**。
///
/// 为什么不跟别处一样用 `tempfile::NamedTempFile`：这里的文件马上要交给**另一个进程**
/// （ffmpeg）创建并写入。Windows 上「本进程先建好、再让 ffmpeg 带写权限打开」会撞上共享
/// 冲突 / 删除挂起，而 ffmpeg 把 `ERROR_SHARING_VIOLATION` 与 `ERROR_ACCESS_DENIED` 一律
/// 报成 `Permission denied`（就是 `Error opening output file …` 那条）。让 ffmpeg 自己用
/// `-y` 建，就没有这个交接。
///
/// 顺带解决另一个问题：`tmp/` 目录里会堆满历史遗留的 `.tmpXXXXXX`（渲染进程被取消时
/// 来不及析构），这里用 `Drop` 明确删掉自己那份。
struct TempPath {
    path: PathBuf,
}

impl TempPath {
    fn new(label: &str) -> Self {
        static SEQ: AtomicU64 = AtomicU64::new(0);
        let nanos = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_nanos())
            .unwrap_or(0);
        let seq = SEQ.fetch_add(1, AtomicOrdering::Relaxed);
        Self {
            path: std::env::temp_dir().join(format!(
                "dpr-{label}-{}-{seq}-{nanos}.wav",
                std::process::id()
            )),
        }
    }

    fn path(&self) -> &Path {
        &self.path
    }
}

impl Drop for TempPath {
    fn drop(&mut self) {
        let _ = std::fs::remove_file(&self.path);
    }
}

/// 渲染期间阻止系统自动休眠。
///
/// 一个长谱面要跑十几分钟，中途进睡眠会让 ffmpeg 子进程和读回一起停住（甚至因为驱动重置失败）。
/// `SetThreadExecutionState` 设的状态归**调用它的那个线程**所有，所以单开一个线程设上、
/// 阻塞等 `Drop` 发信号，再在那个线程里复位成 `ES_CONTINUOUS`。
/// 非 Windows 平台没有这个接口，这里退化成「什么都不做」。
struct SleepGuard {
    stop: Option<std::sync::mpsc::Sender<()>>,
    thread: Option<std::thread::JoinHandle<()>>,
}

#[cfg(windows)]
impl SleepGuard {
    fn new() -> Self {
        let (stop, wait) = std::sync::mpsc::channel::<()>();
        let thread = std::thread::spawn(move || {
            let _ = set_thread_execution_state(true);
            // 渲染结束（`SleepGuard` 被 drop）或进程退出（发送端断开）都会让 recv 返回
            let _ = wait.recv();
            let _ = set_thread_execution_state(false);
        });
        Self {
            stop: Some(stop),
            thread: Some(thread),
        }
    }
}

#[cfg(not(windows))]
impl SleepGuard {
    fn new() -> Self {
        Self {
            stop: None,
            thread: None,
        }
    }
}

impl Drop for SleepGuard {
    fn drop(&mut self) {
        drop(self.stop.take());
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
    }
}

/// 在当前线程上打开 / 关闭「阻止系统休眠」。
#[cfg(windows)]
fn set_thread_execution_state(keep_awake: bool) -> bool {
    extern "system" {
        fn SetThreadExecutionState(es_flags: u32) -> u32;
    }
    const ES_CONTINUOUS: u32 = 0x8000_0000;
    const ES_SYSTEM_REQUIRED: u32 = 0x0000_0001;
    let flags = if keep_awake {
        ES_CONTINUOUS | ES_SYSTEM_REQUIRED
    } else {
        ES_CONTINUOUS
    };
    // 返回 0 表示调用失败；这里只当尽力而为，失败不影响渲染
    unsafe { SetThreadExecutionState(flags) != 0 }
}

/// 渲染配置：GUI、`config.toml`(CLI)、预设文件共用这一个结构。
///
/// ---------- 新增 / 修改一个渲染参数时按这个顺序改（漏一处就会出现「界面有、渲染不认」或反之） ----------
/// 1. 本结构体加字段（snake_case）+ 一句 `///` 中文注释写清含义与默认值。
///    序列化看下面两个属性：`rename_all = "camelCase"` ⇒ JSON / TOML 里一律用 camelCase；
///    `default` ⇒ 旧预设 / 旧 config.toml 缺这个键时自动取 `impl Default`，不会反序列化失败。
/// 2. `to_config()` 把它透传给 DPS 的 `dps::config::Config`（只有渲染真的要用它时才需要动这里，
///    此时 DPS 侧还要另加字段并在 `DPS/dps/src/core/` 里读取）。
/// 3. `impl Default for RenderConfig` 加默认值 —— **必须和前端 `src/model.ts` 的 `DEFAULT_RENDER_CONFIG` 一致**，
///    否则「界面显示的默认值」和「命令行直接渲染的默认值」会对不上。
///    例外是八套谱面演出动画的参数：它们的默认值只在 `assets/chart-animation.toml` 里写一份，
///    这里与前端都从 `dps::config::Config::default()` 取（前端启动时向后端要一份）。
/// 4. `config.toml` 加一行 `camelCaseKey = 值   # 中文说明`。注意只有 CLI 不带 `--config` 时才读 toml，
///    且 dev 时实际被读的是 exe 同目录那份 `src-tauri/target/debug/config.toml`
///    （见本文件下面 `current_exe()?.parent().unwrap().join("config.toml")` 那段），两份都要同步。
///    GUI 渲染不走 toml：前端 `buildConfig()` 把 JSON 直接发给 `post_render`，所以 GUI 的默认值由 model.ts 决定。
/// 5. 前端三处 + i18n + 上下级 `:disabled` 的写法，见 `src/model.ts` 里 `RenderConfig` 接口上方的注释
///    （`ConfigView.vue` 的 ref / `buildConfig()` / `applyConfig()` / 模板控件 / 两个语言的 config.json /
///    「高级页: 功能之间的先后关系」那段注释里登记层级）。
/// 6. 改完跑 `& .\node_modules\.bin\vue-tsc.CMD --noEmit -p tsconfig.app.json --composite false`
///    （本仓库没有测试套件）。

#[derive(Deserialize, Serialize, Clone)]
#[serde(rename_all = "camelCase")]
pub struct RenderParams {
    pub path: PathBuf,
    pub info: ChartInfo,
    pub config: RenderConfig,
}

/// 高性能模式：让进程优先用高能显卡。
///
/// 这两个环境变量是 NVIDIA / AMD 的官方私有约定（Optimus / PowerXpress 的「应用级显卡偏好」），
/// 驱动在**创建 GL 上下文时**读它们 —— 所以必须在第一次碰 GL 之前调用：本函数在 `render::main()`
/// 里紧跟着读出配置就调，而渲染进程的上下文要到后面 `get_internal_gl()` 才建。
/// 值必须是字面量 `"1"`；只设 `NvOptimusEnablement` 不够，A 卡要另一个名字。
/// 没法验证是否真的切到独显（驱动不告诉我们），所以这里只设变量、不报错，
/// 真正的选卡结果由显卡驱动决定；万一没生效也只是回到核显，不会坏画面。
#[cfg(target_os = "windows")]
fn prefer_high_performance_gpu() {
    use std::os::windows::ffi::OsStrExt;

    // 直接用 kernel32 的 FFI：本 crate 的 winapi 没开 `winbase` feature 里的
    // SetEnvironmentVariableW，为一个函数去动依赖不划算（见 `Cargo.toml` 的 winapi features）。
    #[link(name = "kernel32")]
    extern "system" {
        fn SetEnvironmentVariableW(name: *const u16, value: *const u16) -> i32;
    }

    // 逐字写成 UTF-16 加 NUL；不能用 OsStr 的字节宽度假设（这里全是 ASCII 字面量）
    let wide = |s: &str| -> Vec<u16> { std::ffi::OsStr::new(s).encode_wide().chain(Some(0)).collect() };
    unsafe {
        SetEnvironmentVariableW(
            wide("NvOptimusEnablement").as_ptr(),
            wide("1").as_ptr(),
        );
        SetEnvironmentVariableW(
            wide("AmdPowerXpressRequestHighPerformance").as_ptr(),
            wide("1").as_ptr(),
        );
    }
}

/// 非 Windows 平台没有这套「应用级显卡偏好」约定，什么都不做（保持同一个调用点）。
#[cfg(not(target_os = "windows"))]
fn prefer_high_performance_gpu() {}

/// 帧读回时是否已经在 GL 里做过上下翻转（＝ ffmpeg 那一趟不用再 `-vf vflip`）。
///
/// 全局只写一次、在起 ffmpeg 之前（`mark_readback_flip`），读的地方是每帧的读回；
/// `Relaxed` 足够 —— 值在一个线程里写，读回循环只关心它已经写完了。
static READBACK_FLIP: AtomicBool = AtomicBool::new(false);

/// 高性能模式下，若这次真的让 GPU 参与编码，就把上下翻转挪进 `glReadPixels`
/// （负高度读回），ffmpeg 侧去掉 `-vf vflip` —— 省掉每帧一整趟 CPU 的整帧翻转。
///
/// 只在硬件编码器下这么做：软件编码器（libx264 / libx265）的整条滤镜链都在 CPU 上，
/// 若此时改读回方向而不改 `-vf`，画面会上下颠倒。跨进程（GUI / 我们的子进程）也可能被设过，
/// 所以不用环境变量传状态。
fn mark_readback_flip(enabled: bool) {
    READBACK_FLIP.store(enabled, AtomicOrdering::Relaxed);
    if enabled {
        crate::console!("[高性能模式] 帧读回交由 GPU 翻转，省掉 ffmpeg 的 -vf vflip");
    }
}

/// 命令行里显示一段参数：带空格的加双引号，好让人直接复制去终端里跑。
///
/// 只用于**显示**（日志与 `[渲染] ffmpeg 命令` 那行）；真正的参数仍按原样交给 `Command`，
/// 所以这里的引号规则不必与 Windows 的解析完全一致。
fn quote_arg(arg: &str) -> String {
    if arg.is_empty() || arg.contains(|c: char| c.is_whitespace() || c == '"') {
        format!("\"{}\"", arg.replace('"', "\\\""))
    } else {
        arg.to_owned()
    }
}

pub async fn build_player(config: &RenderConfig) -> Result<BasicPlayer> {
    // 空串等同于「没选头像」（界面把清空也存成 `Some("")`），别拿空路径去读文件。
    let avatar = match config.player_avatar.as_deref().map(str::trim) {
        Some(path) if !path.is_empty() => {
            let bytes = tokio::fs::read(path)
                .await
                .with_context(|| format!("{}：{}", tl!("load-avatar-failed"), path))?;
            // 不能用 `Texture2D::from_file_with_format`：它只认 png / tga，选一张 JPG 头像就 panic
            Some(
                dps::ext::decode_avatar(&bytes)
                    .with_context(|| format!("{}：{}", tl!("load-avatar-failed"), path))?,
            )
        }
        _ => None,
    };
    Ok(BasicPlayer {
        avatar,
        id: 0,
        rks: config.player_rks,
    })
}



pub async fn generate_resource(
    is_cli: bool,
    generate_output: bool,
    cli_arg: Option<&CliArgs>,
) -> Result<(
    Box<dyn FileSystem + Send + Sync>,
    PathBuf,
    RenderConfig,
    ChartInfo,
    PathBuf,
)> {
    if is_cli {
        let owned_cli;
        let cli = match cli_arg {
            Some(cli) => cli,
            None => {
                let (parsed, error) = parse_args(std::env::args().collect());
                if let Some(error) = error {
                    bail!("{error}");
                }
                owned_cli = parsed;
                &owned_cli
            }
        };

        // 配置文件也按 exe 位置找；错误里带上路径，否则「没有 config.toml」看不出找的是哪
        let read_config_toml = || -> Result<RenderConfig> {
            let path = std::env::current_exe()?
                .parent()
                .unwrap()
                .join("config.toml");
            crate::console!("[配置] 读取 {}", path.display());
            let text = std::fs::read_to_string(&path)
                .with_context(|| format!("读取配置失败：{}", path.display()))?;
            toml::from_str(&text)
                .with_context(|| format!("配置文件不是合法 TOML：{}", path.display()))
        };

        let config_value_from_arg = |arg: &str| -> Result<serde_json::Value> {
            match serde_json::from_str::<serde_json::Value>(arg) {
                Ok(value) => {
                    crate::console!("[配置] 使用传入的 JSON 配置");
                    Ok(value)
                }
                Err(error) => {
                    crate::console!(warn, "[配置] 传入的 JSON 配置解析失败：{error}");
                    crate::console!(warn, "[配置] 改用 {} 里的配置", arg);
                    let text = std::fs::read_to_string(arg)
                        .with_context(|| format!("读取配置失败：{arg}"))?;
                    let value: toml::Value = toml::from_str(&text)
                        .with_context(|| format!("配置文件不是合法 TOML：{arg}"))?;
                    serde_json::to_value(value).context("配置无法转换成 JSON")
                }
            }
        };
        let mut config: RenderConfig = if let Some(preset_name) = &cli.preset {
            let presets = crate::common::load_presets()?;
            let preset = presets
                .get(preset_name)
                .ok_or_else(|| anyhow::anyhow!("找不到预设：{preset_name}"))?;
            crate::console!("[配置] 使用预设 {preset_name}");
            let mut value = serde_json::to_value(preset)?;
            if let Some(config_arg) = &cli.config {
                merge_json(&mut value, config_value_from_arg(config_arg)?);
                crate::console!("[配置] 预设上叠加 --config");
            }
            serde_json::from_value(value)?
        } else if let Some(config_arg) = &cli.config {
            serde_json::from_value(config_value_from_arg(config_arg)?)?
        } else {
            read_config_toml()?
        };

        let path = cli
            .input
            .clone()
            .ok_or_else(|| anyhow::anyhow!("缺少 --input <谱面文件>"))?;
        apply_chart_animations(&mut config, Path::new(&path));

        let mut fs = fs::fs_from_file(path.as_ref())
            .with_context(|| tl!("load-chart-failed", "path" => path.clone()))?;

        let mut info: ChartInfo = if let Some(info) = &cli.info {
            serde_json::from_str(&info)?
        } else {
            fs::load_info(fs.deref_mut()).await?
        };
        // 「背景暗淡」现在是渲染参数里的全局设置，覆盖谱面信息里的同名值。
        info.background_dim = config.background_dim;

        let output_path = if generate_output {
            let file_name = generate_filename(&info, &config, Some(Path::new(&path)));

            let output_path = if let Some(frames) = &cli.frames {
                PathBuf::from(frames)
            } else if cli.time.is_some() {
                let stem = Path::new(&file_name)
                    .file_stem()
                    .and_then(|s| s.to_str())
                    .unwrap_or("output")
                    .to_string();
                let png_name = format!("{stem}.png");
                if let Some(output_string) = &cli.output {
                    let output_dir = PathBuf::from(output_string);
                    if output_dir.extension().is_some() {
                        output_dir
                    } else {
                        test_output_dir(output_dir.clone())?;
                        output_dir.join(png_name)
                    }
                } else {
                    get_output_dir()?.join(png_name)
                }
            } else if let Some(output_string) = &cli.output {
                let output_dir = PathBuf::from(output_string);
                if output_dir.extension().is_some() {
                    output_dir
                } else {
                    test_output_dir(output_dir.clone())?;
                    output_dir.join(file_name)
                }
            } else {
                get_output_dir()?.join(file_name)
            };
            crate::console!("[输出] {}", output_path.display());
            output_path
        } else {
            PathBuf::new()
        };

        Ok((fs, output_path, config, info, PathBuf::from(path)))
    } else {
        let mut stdin = std::io::stdin().lock();

        let mut line = String::new();
        stdin.read_line(&mut line)?;
        let params: RenderParams = serde_json::from_str(line.trim())?;
        let path = params.path;

        let output_path = if generate_output {
            line.clear();
            stdin.read_line(&mut line)?;
            serde_json::from_str::<PathBuf>(line.trim())?
        } else {
            PathBuf::new()
        };

        let fs = fs::fs_from_file(&path)
            .with_context(|| tl!("load-chart-failed", "path" => path.display().to_string()))?;

        let mut config = params.config;
        apply_chart_animations(&mut config, &path);
        let info = params.info;

        Ok((fs, output_path, config, info, path))
    }
}

/// 把 `overlay` 合并进 `base`：对象递归合并，其它类型整体覆盖。
fn merge_json(base: &mut serde_json::Value, overlay: serde_json::Value) {
    match (base, overlay) {
        (serde_json::Value::Object(base_map), serde_json::Value::Object(overlay_map)) => {
            for (key, value) in overlay_map {
                if let Some(slot) = base_map.get_mut(&key) {
                    if slot.is_object() && value.is_object() {
                        merge_json(slot, value);
                    } else {
                        *slot = value;
                    }
                } else {
                    base_map.insert(key, value);
                }
            }
        }
        (base_slot, overlay_value) => *base_slot = overlay_value,
    }
}

/// 把一行 JSON 写到 stdout（`--json`）；日志走 stderr，不会混进来。
fn emit_json(value: serde_json::Value) {
    println!("{value}");
}

/// 帧序列目录里是否已经有上一轮导出的帧（`--skip-existing` 用）。
fn frame_sequence_exists(dir: &Path) -> bool {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return false;
    };
    entries.flatten().any(|entry| {
        let name = entry.file_name();
        let name = name.to_string_lossy();
        name.starts_with("frame_") && name.ends_with(".png")
    })
}

/// 帧循环跑完后处理打击音轨：去掉溺水 / 被烧死按键对应的音效，写成最终 wav。
///
/// 视频路径把它交给最后的 remux，逐帧导出直接混进帧目录里的 `audio.wav`，两边同一份口径。
fn write_final_sfx_wav(
    ffmpeg: &str,
    sample_rate: u32,
    output_sfx: &mut Array1<f32>,
    output_sfx_len: usize,
    sfx_placed: &mut Vec<(f64, &Array1<f32>, f64, u8, f64, f64)>,
    drowned_notes: &[(f64, u8, f64)],
    stereo_hit: bool,
) -> Result<Option<TempPath>> {
    if sfx_placed.is_empty() {
        return Ok(None);
    }
    let sample_rate_f64 = sample_rate as f64;
    let mut removed = 0usize;
    for (pos, sfx, note_time, kind_tag, note_height, position_x) in sfx_placed.drain(..) {
        let hit = drowned_notes.iter().any(|(t, k, h)| {
            *k == kind_tag && (t - note_time).abs() < 1e-6 && (h - note_height).abs() < 1e-6
        });
        if !hit {
            continue;
        }
        let position = (pos * sample_rate_f64).ceil() as usize * 2;
        let end = position + sfx.len();
        if end > output_sfx_len {
            continue;
        }
        let mut slice = output_sfx.slice_mut(s![position..end]);
        // 必须和 `place_sfx` 用同一组增益：否则「立体按键」开着时减不掉溺水按键那一段。
        let (left, right) = stereo_hit_gains(stereo_hit, position_x);
        if left == 1. && right == 1. {
            slice -= sfx;
        } else {
            for (i, sample) in sfx.iter().enumerate() {
                slice[i] -= sample * if i % 2 == 0 { left } else { right };
            }
        }
        removed += 1;
    }
    if removed > 0 {
        crate::console!("[进水] 已从打击音轨里去掉 {removed} 个溺水按键的音效");
    }
    let wav = TempPath::new("sfx");
    write_audio_wav(
        ffmpeg,
        wav.path(),
        sample_rate,
        output_sfx.as_slice().unwrap(),
    )?;
    Ok(Some(wav))
}


/// 开渲前至少要留出的空间：一次渲染的中间产物 + 成片动辄几 GB，写满时 ffmpeg 只会留一句
/// `No space left on device`，整段渲染时间白费。
const SPACE_BEFORE_RENDER: u64 = 1024 * 1024 * 1024;
/// 渲染途中每 30 秒复查一次时要求的最低余量（已经写进去的东西不能白丢）。
const SPACE_WHILE_RENDERING: u64 = 300 * 1024 * 1024;
/// 渲染途中复查余量的间隔。
const SPACE_CHECK_INTERVAL: Duration = Duration::from_secs(30);

/// 检查输出文件所在分区还剩多少空间；问不到（网络盘 / 非本地盘）就当没有约束。
fn require_output_space(output_path: &Path, minimum: u64) -> Result<()> {
    let Some(dir) = output_path.parent() else {
        return Ok(());
    };
    match diagnose::free_space(dir) {
        Some(free) if free < minimum => bail!(
            "输出目录剩余空间不足：{} 只剩 {}，至少需要 {}。清理磁盘，或把输出目录换到别的分区再渲染（{}）",
            dir.display(),
            diagnose::format_bytes(free),
            diagnose::format_bytes(minimum),
            output_path.display()
        ),
        _ => Ok(()),
    }
}

/// ffmpeg 版本偏旧时提示一句。
///
/// 再老的版本缺 `alimiter` / `rubberband` 这些滤镜，滤镜链构建失败时只报一句
/// `No such filter`，用户对不上号。只提示、不拦：能跑通的旧版本不该被挡在门外。
fn warn_old_ffmpeg(ffmpeg: &str) {
    let Some((major, minor)) = ffmpeg_version(ffmpeg) else {
        return;
    };
    if (major, minor) < (4, 2) {
        crate::console!(
            warn,
            "[预检] 这份 ffmpeg 是 {major}.{minor}，版本偏旧：缺滤镜时会渲染失败，建议换 5.0 以上的完整版"
        );
    }
}

pub async fn main(cmd: bool) -> Result<()> {
    render_main(cmd, &CliArgs::default()).await.map(|_| ())
}

/// 命令行直接渲染（`--render`）的入口：解析参数、校验，按模式渲染并返回退出码。
/// `Ok(0)` 成功，`Ok(2)` 参数错误，`Ok(3)` 因 `--skip-existing` 跳过，`Err` 是渲染失败。
pub async fn cli_main() -> Result<i32> {
    let (cli, error) = parse_args(std::env::args().collect());
    let json = cli.json;
    if let Some(error) = error {
        crate::console!("[命令行] {error}");
        if json {
            emit_json(serde_json::json!({ "ok": false, "error": error }));
        }
        return Ok(2);
    }
    if let Err(error) = cli.validate() {
        crate::console!("[命令行] {error}");
        if json {
            emit_json(serde_json::json!({ "ok": false, "error": error }));
        }
        return Ok(2);
    }
    match render_main(true, &cli).await {
        Ok(code) => Ok(code),
        Err(err) => {
            if json {
                emit_json(serde_json::json!({ "ok": false, "error": format!("{err:#}") }));
            }
            Err(err)
        }
    }
}

async fn render_main(cmd: bool, cli: &CliArgs) -> Result<i32> {
    // 渲染全程静音：引擎里的实时播放（AUTOPLAY 按键音、进水受击 / 死亡音效、BGM、结尾曲）
    // 只是在跑帧时被听见，成片的音轨全部由这个进程离线合成 / 混流 ⇒ 直接关掉实时播放。
    dps::ext::set_audio_silent(true);
    // 长谱面渲染期间别让系统睡过去：渲染一停，ffmpeg 子进程与帧读回都会一起卡住
    let _awake = SleepGuard::new();
    let loading_time = Instant::now();
    let (mut fs, output_path, mut config, info, chart_path) =
        generate_resource(cmd, true, if cmd { Some(cli) } else { None }).await?;
    // 逐帧导出：命令行 `--frames <目录>` 直接给目录；GUI 的「逐帧导出」由父进程通过
    // 环境变量开启，输出目录走 stdin 的第二行（`output_path` 就是那个目录）。
    let export_frames = std::env::var_os("DPR_EXPORT_FRAMES").is_some();
    let frames_dir = if export_frames {
        Some(output_path.clone())
    } else {
        cli.frames.as_ref().map(PathBuf::from)
    };
    if cli.skip_existing {
        let exists = if frames_dir.is_some() {
            output_path.is_dir() && frame_sequence_exists(&output_path)
        } else {
            output_path.is_file()
        };
        if exists {
            crate::console!("[输出] 已存在，跳过：{}", output_path.display());
            if cli.json {
                emit_json(serde_json::json!({
                    "ok": true,
                    "skipped": true,
                    "mode": cli.mode(),
                    "chart": chart_path.display().to_string(),
                    "output": output_path.display().to_string(),
                }));
            }
            return Ok(3);
        }
    }
    if let Some(time) = cli.time {
        let used = snapshot(
            RenderParams {
                path: chart_path.clone(),
                info,
                config,
            },
            time,
            output_path.clone(),
            cli.alpha,
        )
        .await?;
        if cli.json {
            emit_json(serde_json::json!({
                "ok": true,
                "mode": "frame",
                "chart": chart_path.display().to_string(),
                "output": output_path.display().to_string(),
                "time": used,
                "alpha": cli.alpha,
            }));
        }
        return Ok(0);
    }
    // 高性能模式的第一件事：在碰 GL / 建窗口**之前**把高能显卡偏好在进程上设好
    // （后面 `get_internal_gl()` 才会创建 GL 上下文）。见 `prefer_high_performance_gpu`。
    if config.high_performance {
        prefer_high_performance_gpu();
    }

    set_pc_assets_folder(ASSET_PATH.get().unwrap().to_str().unwrap());
    use crate::ipc::client::*;
    let ipc = !cmd && std::env::var_os("DPR_NO_IPC").is_none();
    let font = FontArc::try_from_vec(load_file("font.ttf").await?)?;
    let mut painter = TextPainter::new(font);
    let volume_music = std::mem::take(&mut config.volume_music);
    let volume_sfx = std::mem::take(&mut config.volume_sfx);
    // 「声道设定」只影响成片：这里先把两组增益编成滤镜片段。
    // 音乐（含结尾曲）在主 ffmpeg 那一趟用；真正的打击音要等帧跑完才知道哪些溺水死亡了，
    // 是在最后那趟 remux 里混进来的，所以按键音的片段留到 remux 再用。
    let music_channel_gain = channel_gain_filter(config.music_left_gain, config.music_right_gain);
    let sfx_channel_gain = channel_gain_filter(config.sfx_left_gain, config.sfx_right_gain);
    let mut prpr_config = config.to_config();
    prpr_config.mods = Mods::AUTOPLAY;
    // `--alpha` 是命令行开关，界面上由 `transparentBg` 配置项控制，两者任一打开都生效
    prpr_config.transparent_bg |= cli.alpha;
    // 资源包：跟着 config 里选的那份走；没选、或选中的包已被删掉，就用默认皮肤
    // （`appendant.outline` 优先、其次 `appendant.official`，都没有就用程序自带的那份 `assets/respack`）。
    prpr_config.res_pack_path =
        crate::common::resolve_respack_path(config.res_pack_path.clone(), config.note_outline);
    // 「Milthm 界面」固定用 Milthm 皮肤（界面上没有「资源包」这一项可选），与引擎侧同一条口径；
    // 包里缺素材时 `Resource::new` 那边会自己退回默认皮肤。
    if prpr_config.render_ui_milthm {
        if let Some(path) = dps::core::appendant::pack(dps::core::appendant::MILTHM) {
            prpr_config.res_pack_path = Some(path.display().to_string());
        }
    }
    let Some(ffmpeg) = find_ffmpeg()? else {
        bail!("FFmpeg not found")
    };
    // 预检：ffmpeg 版本偏旧 / 输出分区空间不够都在这里先说出来，别等渲到一半才失败
    warn_old_ffmpeg(&ffmpeg);
    require_output_space(&output_path, SPACE_BEFORE_RENDER)?;

    let pause_requested = Arc::new(AtomicBool::new(false));
    if !cmd && ipc {
        let pause_requested = Arc::clone(&pause_requested);
        let render_thread = std::thread::current();
        std::thread::spawn(move || {
            let stdin = std::io::stdin();
            let mut line = String::new();
            loop {
                line.clear();
                match stdin.read_line(&mut line) {
                    Ok(0) => break,
                    Ok(_) => match line.trim() {
                        "pause" => pause_requested.store(true, AtomicOrdering::SeqCst),
                        "resume" => {
                            pause_requested.store(false, AtomicOrdering::SeqCst);
                            render_thread.unpark();
                        }
                        _ => {}
                    },
                    Err(_) => break,
                }
            }
        });
    }

    let (mut chart, format) = GameScene::load_chart(fs.deref_mut(), &info, &prpr_config)
        .await
        .with_context(|| tl!("load-chart-failed", "path" => info.chart.clone()))?;
    let res_pack = ResourcePack::from_path(prpr_config.res_pack_path.as_ref())
        .await
        .context("Failed to load resource pack")?;
    let sample_rate = 48000;
    let sample_rate_f64 = sample_rate as f64;
    let music: Result<_> = async { AudioClip::new(fs.load_file(&info.music).await?) }.await;
    let music = music.with_context(|| tl!("load-music-failed", "path" => info.music.clone()))?;
    // 采样率不是 48kHz 的音频统一重采样到渲染管线用的 48kHz（见 `resample_to`）。
    let music = resample_to(&music, sample_rate, "music");
    let music_length = music.length();
    let music_sample_rate = music.sample_rate();

    // 谱面修改本来在 `GameScene::new` 里做，但下面这条打击音轨是从 `chart` 的按键音头离线铺出来的 ——
    // 音轨还按原谱面铺、画面却按改过的谱面画，就成了「改谱后按键音和画面对不上」。
    // 所以先把同一批修改落到 `chart` 上，参数与 `GameScene::new` 里那份一致：同一个纵横比、
    // 同一个 `track_length`（`Resource::new` 里也是这么算的）。`GameScene::new` 之后还会按同一份
    // 配置再调一次，那边被 `Chart::chart_mods_applied` 挡掉，不会改两遍。
    let chart_mods = dps::core::chart_mod::Mods::from_config(&prpr_config);
    if !chart_mods.is_empty() {
        let aspect = prpr_config.aspect_ratio.unwrap_or(info.aspect_ratio);
        let track_length = prpr_config.play_end_time.unwrap_or(music_length).min(music_length);
        chart.apply_chart_mods(&chart_mods, aspect, track_length);
    }
    // 「卡顿变速」同样会改按键高度（打击音轨按按键时刻铺，不改就和画面对不上），
    // 参数与 `GameScene::new` 保持一致；那边再调一次会被 `Chart::stutter_speed_applied` 挡掉。
    if prpr_config.stutter_speed {
        let track_length = prpr_config.play_end_time.unwrap_or(music_length).min(music_length);
        chart.apply_stutter_speed(
            prpr_config.stutter_speed_interval as f64,
            prpr_config.stutter_speed_freeze as f64,
            track_length,
        );
    }
    let offset = chart.offset + info.offset;

    // 「谱面倒放」：把谱面沿时间轴翻过来，之后照常正向播放 —— 速度、按键落点、判定都不变，只是
    // 时间顺序反了。必须排在 `track_length` 与打击音轨之前：`track_length` 按最后一个按键收尾，
    // 翻过之后「最后一个按键」也换了位置；音轨则按 `chart` 里按键的 `time` 铺，谱面不先翻，
    // 画面倒着走、按键音却还在原处响。镜像轴默认取半个音乐长度（`L / 2 - offset`，`offset` 是
    // 音乐时间相对谱面时间的差），谱面写到音乐结束之后的按键再把轴往后让，免得它们翻成负时间。
    // `GameScene::new` 看到 `Chart::reversed` 就不会再翻一次。
    let reverse_axis = prpr_config.reverse.then(|| {
        let axis = (music_length / 2. - offset).max(chart.max_time() / 2.).max(0.);
        chart.reverse(axis);
        axis
    });
    // 谱面里可能有写到音乐结束之后的按键（长条尾端尤其常见）：成片长度若仍按音乐长度收尾，
    // 这些按键在录像里会被切断。与 `GameScene::new` 共用同一条规则，保证录像的结束时刻与
    // 场景实际收尾一致。按键时刻是谱面时间，实际响在 `time + offset`，先换算到音频时间再比。
    let track_length = GameScene::track_length_with_note_tail(
        music_length,
        prpr_config.play_end_time,
        chart.last_note_time() + offset,
    );
    let ending_music = resample_to(&res_pack.endings[0], sample_rate, "ending_music");
    let ending_music_sample_rate = ending_music.sample_rate();
    // 按键音走引擎同一套挑选（「Milthm 界面」下换 Milthm 的 click / drag，削静音并对齐峰值），
    // 否则成片里还是皮肤原音，与试玩 / 预览听到的对不上。
    let (hit_click, hit_drag, hit_flick) = dps::core::hit_clips(&res_pack, prpr_config.render_ui_milthm);
    let sfx_click = resample_to(&hit_click, sample_rate, "sfx_click");
    let sfx_drag = resample_to(&hit_drag, sample_rate, "sfx_drag");
    let sfx_flick = resample_to(&hit_flick, sample_rate, "sfx_flick");
    let sfx_protect_time = if let Some(sfx_longest) = chart
        .hitsounds
        .values()
        .max_by_key(|v| v.length().not_nan())
    {
        sfx_longest.length()
    } else {
        sfx_drag.length()
    };

    // 音乐倒放：按采样帧成对翻转（立体声的两个 f32 是一帧）。翻转等价于绕 `L / 2` 镜像，
    // 谱面镜像的轴若往后让过（见上），就在开头垫 `Δ = 2A + 2*offset - L` 秒静音补回去 ——
    // 这样倒过来的按键与倒过来的音乐仍然逐样本对齐。
    let music = {
        let mut samples = music.to_vec();
        if let Some(axis) = reverse_axis {
            let frames = samples.len() / 2;
            for i in 0..frames / 2 {
                let j = frames - 1 - i;
                samples.swap(2 * i, 2 * j);
                samples.swap(2 * i + 1, 2 * j + 1);
            }
            let pad = ((2. * axis + 2. * offset - music_length) * music_sample_rate as f64).ceil();
            if pad > 0. {
                let mut padded = vec![0.; pad as usize * 2];
                padded.extend_from_slice(&samples);
                samples = padded;
            }
        }
        Array1::from_vec(samples)
    };
    let ending_music = Array1::from_vec(ending_music.to_vec());
    let sfx_click = Array1::from_vec(sfx_click.to_vec());
    let sfx_drag = Array1::from_vec(sfx_drag.to_vec());
    let sfx_flick = Array1::from_vec(sfx_flick.to_vec());

    let mut gl = unsafe { get_internal_gl() };

    let fps = config.fps;
    let speed = config.speed as f64;
    let speed_time_ratio = 1.0 / speed;

    let before_time: f64 = if config.render_loading {
        LoadingScene::TOTAL_TIME + GameScene::BEFORE_DURATION * speed_time_ratio
    } else {
        0.0
    };
    let before_time_music: f64 = if config.render_loading {
        LoadingScene::TOTAL_TIME * speed + GameScene::BEFORE_DURATION
    } else {
        0.0
    };

    let chart_length = before_time + track_length * speed_time_ratio
        - config.play_start_time * speed_time_ratio
        - offset
        + WAIT_TIME * speed_time_ratio;
    let chart_length_music = before_time_music + track_length
        - config.play_start_time
        - offset
        + WAIT_TIME;
    let chart_length_sfx = track_length - config.play_start_time - offset + WAIT_TIME;
    let video_length = chart_length + config.ending_length;
    let video_length_music = chart_length_music + config.ending_length; // chart_length needs to be divided by speed, but music needs to be rendered at the original speed, which is changed by ffmpeg
    let video_frames = (video_length * fps as f64).ceil() as u64;

    let encoder_list = if config.hevc {
        ENCODER_LIST_HEVC
    } else {
        ENCODER_LIST_AVC
    };

    let ffmpeg_encoder = if frames_dir.is_some() {
        // 逐帧导出只写 PNG，不需要视频编码器；留空即可，后面在真正开跑前就返回了。
        String::new()
    } else if let Some(ffmpeg_encoder) = get_encoder(&ffmpeg, &config, encoder_list, true) {
        ffmpeg_encoder
    } else {
        bail!(tl!("no-hwacc"))
    };

    if frames_dir.is_none() {
        crate::console!("[编码器] 选用 {}", ffmpeg_encoder);

        // 高性能模式：把上下翻转挪进 GPU 的帧读回（见 `mark_readback_flip` 上的注释）。
        // 只有硬件编码器才这么做 —— 软件编码器的滤镜链在 CPU 上，改读回方向不改 `-vf` 会颠倒。
        if config.high_performance && is_hardware_encoder_name(&ffmpeg_encoder) {
            mark_readback_flip(true);
        }
    }

    // 各阶段耗时先攒着，收尾时合成一行打出来 —— 逐行打会把控制台刷满，中间还夹着别的日志。
    let mut stages: Vec<(&'static str, Duration)> = Vec::new();
    stages.push(("加载", loading_time.elapsed()));
    crate::console!("[谱面] 时长 {:.2}s，共 {} 帧", video_length, video_frames);

    let render_start_time = Instant::now();

    if ipc {
        send(IPCEvent::Mixing);
    }

    let output_music_len = (video_length_music * music_sample_rate as f64).ceil() as usize * 2;
    let output_sfx_len = ((video_length + sfx_protect_time) * sample_rate_f64).ceil() as usize * 2;
    let output_ending_music_delay =
        chart_length + GameScene::WAIT_AFTER_TIME * speed_time_ratio + EndingScene::BPM_WAIT_TIME;
    let output_ending_music_len =
        ((video_length - output_ending_music_delay).max(0.) * sample_rate_f64).ceil() as usize * 2;
    let output_ending_music_delay_string = output_ending_music_delay * 1000.;
    let output_ending_music_delay_string = format!(
        "{}|{}",
        output_ending_music_delay_string, output_ending_music_delay_string
    );

    let mut output_music = Array1::from_vec(vec![0.0_f32; output_music_len]);
    let mut output_sfx = Array1::from_vec(vec![0.0_f32; output_sfx_len]);
    let mut output_ending_music = Array1::from_vec(vec![0.0_f32; output_ending_music_len]);
    // 结尾曲的长度是「视频时长 − 结尾曲该开始的位置」，没配「结尾长度」时算出来就是 0：
    // 这时整条结尾轨都跳过（下面连 `[3:a]` 这个输入和滤镜一起撤掉）。留着一条空 wav 交给
    // 主 ffmpeg，只会换来 `Ignoring maximum wav data size` 与 `Output file is empty,
    // nothing was encoded` 两条看着像渲染出了问题的告警。
    let has_ending_music = output_ending_music_len > 0;
    // 配了「结尾长度」却算不出结尾曲的长度，只有两种可能：视频比结尾曲该开始的位置还短，
    // 或者资源包里的结尾曲是空的。两种都给一句提示 —— 不然用户只会看到主 ffmpeg 的
    // `Output file is empty`，以为渲染本身出了问题。
    if config.ending_length > 0. && !has_ending_music {
        crate::console!(
            warn,
            "[预检] 视频只有 {:.2}s，比结尾曲起点 {:.2}s 还短：这次不会有结尾曲（调小「结尾长度」或不用它即可）",
            video_length,
            output_ending_music_delay
        );
    }
    if config.ending_length > 0. && has_ending_music && ending_music.is_empty() {
        crate::console!(warn, "[预检] 资源包里的结尾曲是空的：成片里不会有结尾曲");
    }

    // 「立体按键」：打击音按按键横向位置偏到对应声道；关闭时两个增益都是 1，走原来的整段相加。
    let stereo_hit = config.stereo_hit;
    let mut place_sfx = |pos: f64, clip: &Array1<f32>, position_x: f64| {
        let position = (pos * sample_rate_f64).ceil() as usize * 2;
        let len = clip.len();
        let end = position + len;
        if end > output_sfx_len {
            return;
        }
        let mut slice = output_sfx.slice_mut(s![position..end]);
        let (left, right) = stereo_hit_gains(stereo_hit, position_x);
        if left == 1. && right == 1. {
            slice += clip;
        } else {
            for (i, sample) in clip.iter().enumerate() {
                slice[i] += sample * if i % 2 == 0 { left } else { right };
            }
        }
    };

    if volume_music != 0.0 {
        let music_time = Instant::now();
        let pos = (before_time - offset.min(0.)) * speed;
        let position_wrtie = (pos * music_sample_rate as f64).ceil() as usize * 2;
        let position_read = ((offset.max(0.) + config.play_start_time) * music_sample_rate as f64)
            .ceil() as usize
            * 2;
        let music_len = (chart_length_music * music_sample_rate as f64).ceil() as usize * 2;
        let len = (music.len() - position_read)
            .min(output_music_len - position_wrtie)
            .min(music_len - position_wrtie);
        let clip = music.slice(s![position_read..position_read + len]);
        let mut slice = output_music.slice_mut(s![position_wrtie..position_wrtie + len]);
        slice += &clip;
        stages.push(("混音", music_time.elapsed()));
    }

    type HitSoundMap = FxHashMap<String, Array1<f32>>;
    let mut extra_sfxs: HitSoundMap = HitSoundMap::with_capacity_and_hasher(16, Default::default());

    chart.hitsounds.iter().for_each(|(name, clip)| {
        extra_sfxs.insert(name.clone(), Array1::from_vec(clip.to_vec()));
    });

    let get_hitsound = |note: &Note| match &note.hitsound {
        HitSound::None => None,
        // Berry 的长条不放打击音：音轨也别铺它的音头，否则成片里长条照样响一声。
        // 与游玩侧 `Judge` 同一口径（那边看的是同一份 `berryHold`）。
        _ if info.berry_hold && matches!(note.kind, NoteKind::Hold { .. }) => None,
        HitSound::Click => Some(&sfx_click),
        HitSound::Flick => Some(&sfx_flick),
        HitSound::Drag => Some(&sfx_drag),
        HitSound::Custom(s) => extra_sfxs.get(s),
    };

    // 「立体按键」要按键在判定时刻的横向位置（谱面坐标 -1..1）：把翻译动画拨到按键时刻再读，
    // 静止的谱面（RPE / PEC 的 position_x）直接就是常量。
    let note_position = |note: &Note| {
        let mut translation = note.object.translation.clone();
        translation.set_time(note.time);
        translation.0.now() as f64
    };

    /// 这一遍真正铺进打击音轨的条目：
    /// `(视频内时刻, 素材, 谱面时刻, 类型标签, 纵向高度, 横向位置)`。
    /// 帧循环跑完之后用它把「溺水死亡的按键」对应的条目从缓冲里减掉。
    type SfxEntry<'a> = (f64, &'a Array1<f32>, f64, u8, f64, f64);
    let mut sfx_placed: Vec<SfxEntry> = Vec::new();

    if volume_sfx != 0.0 {
        let sfx_time = Instant::now();
        let judge_offset = config.judge_offset;
        let sfx_start_time = config.play_start_time - config.judge_offset;
        let sfx_end_time = sfx_start_time + chart_length_sfx;
        // 「分数策略」的谱面要按策略铺音：点名的 Miss 不响，Good 提前到点按的那一刻响，
        // 没点名的也带上和回放相同的随机提前量 —— 否则成片里漏掉的按键照样「嗒」一声，
        // 和试玩 / 预览里听到的对不上。
        let score_plan = chart
            .score_strategy
            .as_ref()
            .map(|it| it.plan_map(&chart));
        let mut sfx_list: Vec<SfxEntry> = Vec::with_capacity(
            chart
                .lines
                .iter()
                .map(|line| line.notes.len())
                .sum::<usize>(),
        );
        for (line_index, line) in chart.lines.iter().enumerate() {
            for (note_index, note) in line.notes.iter().enumerate() {
                if note.fake {
                    continue;
                }
                let plan = score_plan
                    .as_ref()
                    .and_then(|it| it.get(&(line_index as u32, note_index as u32)))
                    .copied();
                if matches!(plan, Some(PlanJudgement::Miss)) {
                    continue;
                }
                // 只有带策略的谱面才有随机提前量；普通谱面仍按判定线上的时刻铺音
                let lead = if score_plan.is_some() { plan_lead(plan, line_index, note_index) } else { 0.0 };
                let time = note.time - lead;
                if !(time > sfx_start_time && time < sfx_end_time) {
                    continue;
                }
                let Some(sfx) = get_hitsound(note) else {
                    continue;
                };
                sfx_list.push((
                    before_time + time * speed_time_ratio + judge_offset
                        - config.play_start_time * speed_time_ratio,
                    sfx,
                    time,
                    dps::core::water::note_kind_tag(&note.kind),
                    note.height,
                    note_position(note),
                ));
            }
        }
        let len = sfx_list.len();

        let kept_sfx_list: Vec<SfxEntry> = if config.audio_mix_optimization {
            sfx_list.sort_by(|a, b| {
                let a1 = round_to_step(a.0, 0.005);
                let a2 = round_to_step(b.0, 0.005);
                match a1.partial_cmp(&a2).unwrap_or(Ordering::Equal) {
                    Ordering::Less => Ordering::Less,
                    Ordering::Greater => Ordering::Greater,
                    Ordering::Equal => {
                        let p1 = a.1.as_ptr() as usize;
                        let p2 = b.1.as_ptr() as usize;
                        p1.cmp(&p2)
                    }
                }
            });

            let mut kept_sfx_list: Vec<SfxEntry> = Vec::with_capacity(len);
            let mut last_arr: Option<&Array1<f32>> = None;
            let mut last_t = 0.0;
            let mut count = 0;

            for &(pos, clip, note_time, kind_tag, note_height, position_x) in &sfx_list {
                let pos = round_to_step(pos, 0.005);
                let is_new_group = match last_arr {
                    None => true,
                    Some(prev) => !std::ptr::eq(prev, clip) || pos != last_t,
                };

                if is_new_group {
                    last_arr = Some(clip);
                    last_t = pos;
                    count = 1;
                    kept_sfx_list.push((pos, clip, note_time, kind_tag, note_height, position_x));
                } else if count < 3 {
                    kept_sfx_list.push((pos, clip, note_time, kind_tag, note_height, position_x));
                    count += 1;
                }
            }
            kept_sfx_list
        } else {
            sfx_list
        };

        let num = kept_sfx_list.len();
        if ipc {
            send(IPCEvent::MixingSfx(num as u64));
        }
        for (pos, sfx, note_time, kind_tag, note_height, position_x) in kept_sfx_list {
            place_sfx(pos, sfx, position_x);
            sfx_placed.push((pos, sfx, note_time, kind_tag, note_height, position_x));
            if ipc {
                send(IPCEvent::Sfx);
            }
        }

        let elapsed = sfx_time.elapsed();
        stages.push(("打击音效", elapsed));
        if config.audio_mix_optimization {
            crate::console!(
                "[谱面] 打击音效 {} 个（等效 {:.2} 个/秒，实际 {:.2} 个/秒）",
                len,
                len as f32 / elapsed.as_secs_f32(),
                num as f32 / elapsed.as_secs_f32()
            )
        } else {
            crate::console!(
                "[谱面] 打击音效 {} 个（{:.2} 个/秒）",
                num,
                num as f32 / elapsed.as_secs_f32()
            )
        }
    }

    if volume_music != 0.0 && output_ending_music_len > 0 {
        let ending_time = Instant::now();
        let mut position_wrtie = 0;
        while position_wrtie < output_ending_music_len {
            let len = (ending_music.len()).min(output_ending_music_len - position_wrtie);
            let clip = ending_music.slice(s![..len]);
            let mut slice = output_ending_music.slice_mut(s![position_wrtie..position_wrtie + len]);
            slice += &clip;
            position_wrtie += len;
        }
        stages.push(("结尾", ending_time.elapsed()));
    }

    if ipc {
        send(IPCEvent::Mixing);
    }
    let output_music_temp = TempPath::new("music");
    let output_sfx_temp = TempPath::new("sfx");
    let output_ending_temp = TempPath::new("ending");

    {
        let output_audio_time = Instant::now();

        let output_audio =
            |output: &Path, sample_rate: u32, samples: ndarray::Array1<f32>| -> Result<()> {
                let mut proc = cmd_hidden(&ffmpeg)
                    .args(
                        format!(
                            "-y -f f32le -ar {} -ac 2 -i pipe:0 -c:a pcm_f32le -f wav",
                            sample_rate
                        )
                        .split_whitespace(),
                    )
                    .arg(output)
                    .args(["-loglevel", "warning"])
                    .stdin(Stdio::piped())
                    .stdout(Stdio::piped())
                    .stderr(Stdio::inherit())
                    .spawn()
                    .with_context(|| tl!("run-ffmpeg-failed"))?;
                let input = proc.stdin.as_mut().unwrap();
                let slice = samples.as_slice().unwrap();
                let byte_slice = unsafe {
                    std::slice::from_raw_parts(
                        slice.as_ptr() as *const u8,
                        std::mem::size_of_val(slice),
                    )
                };
                let mut writer = BufWriter::with_capacity(64 * 1024, input);
                writer.write_all(byte_slice)?;
                writer.flush()?;

                drop(writer);
                // 这条 wav 是主 ffmpeg 的第 2/3 路输入，状态不检查的话它没写成只会表现成
                // 下游「Output file is empty, nothing was encoded」这种指向 ffmpeg 内部、
                // 看不出是哪一步坏了的日志。
                let status = proc.wait()?;
                if !status.success() {
                    bail!(
                        "写音频 {} 失败：ffmpeg 退出码 {}",
                        output.display(),
                        diagnose::format_exit_code(status.code().unwrap_or_default())
                    );
                }
                // 退出成功也可能一个字节都没写（喂进去的样本是空的）：这时下游会报
                // 「Output file is empty, nothing was encoded」，读的人根本对不上是哪一路。
                // 44 字节是 wav 头的大小，比它还小就等于没有数据。
                let size = std::fs::metadata(output).map(|meta| meta.len()).unwrap_or(0);
                if size <= 44 {
                    bail!(
                        "写音频 {} 失败：ffmpeg 正常退出，但文件里没有数据（这一路没有东西可写）",
                        output.display()
                    );
                }
                Ok(())
            };

        output_audio(output_music_temp.path(), music_sample_rate, output_music)?;
        // 打击音轨在主 ffmpeg 那一趟只给一条**等长静音**（保持滤镜结构不变）：真正的打击音轨
        // 要等帧循环跑完、知道哪些按键溺水死了之后才写得出来，由最后那趟 remux 混进来。
        write_silent_wav(&ffmpeg, output_sfx_temp.path(), sample_rate, output_sfx_len)?;
        if has_ending_music {
            output_audio(
                output_ending_temp.path(),
                ending_music_sample_rate,
                output_ending_music,
            )?;
        } else {
            crate::console!(
                "[音频] 结尾曲的起点在视频结尾之后，这一轨跳过（结尾长度 {}s，视频 {:.2}s）",
                config.ending_length,
                video_length
            );
        }

        stages.push(("写音频", output_audio_time.elapsed()));
    }

    if ipc {
        send(IPCEvent::Loading);
    }

    let preparing_render_time = Instant::now();
    let (vw, vh) = config.resolution;
    let mst = Rc::new(MSRenderTarget::new((vw, vh), config.sample_count));

    // 高性能模式的「GPU 翻转」离屏目标：帧先 blit 进它（上下镜像），再从它读回。
    // 见下面帧循环里 `READBACK_FLIP` 分支的注释。没开高性能模式时两个 id 都是 0，一个字节都不碰。
    let mut flip_tex: GLuint = 0;
    let mut flip_fbo: GLuint = 0;
    if READBACK_FLIP.load(AtomicOrdering::Relaxed) {
        unsafe {
            glGenTextures(1, &mut flip_tex);
            glBindTexture(GL_TEXTURE_2D, flip_tex);
            glTexParameteri(GL_TEXTURE_2D, GL_TEXTURE_MIN_FILTER, GL_NEAREST as _);
            glTexParameteri(GL_TEXTURE_2D, GL_TEXTURE_MAG_FILTER, GL_NEAREST as _);
            glTexImage2D(
                GL_TEXTURE_2D,
                0,
                GL_RGB8 as _,
                vw as _,
                vh as _,
                0,
                GL_RGB,
                GL_UNSIGNED_BYTE,
                std::ptr::null(),
            );
            glGenFramebuffers(1, &mut flip_fbo);
            glBindFramebuffer(GL_FRAMEBUFFER, flip_fbo);
            glFramebufferTexture2D(
                GL_FRAMEBUFFER,
                GL_COLOR_ATTACHMENT0,
                GL_TEXTURE_2D,
                flip_tex,
                0,
            );
            let status = glCheckFramebufferStatus(GL_FRAMEBUFFER);
            if status != GL_FRAMEBUFFER_COMPLETE {
                crate::console!(
                    warn,
                    "[高性能模式] 翻转用的离屏 FBO 不完整（status=0x{status:x}），这一遍仍走 ffmpeg 的 vflip"
                );
                glDeleteFramebuffers(1, &flip_fbo);
                glDeleteTextures(1, &flip_tex);
                flip_fbo = 0;
                flip_tex = 0;
                mark_readback_flip(false);
            }
            glBindFramebuffer(GL_FRAMEBUFFER, 0);
        }
    }

    let my_time: Rc<RefCell<f64>> = Rc::new(RefCell::new(0.));
    let tm = TimeManager::manual(Box::new({
        let my_time = Rc::clone(&my_time);
        move || *(*my_time).borrow()
    }));
    static MSAA: AtomicBool = AtomicBool::new(false);
    let player = build_player(&config).await?;
    let mut main = if config.render_loading {
        Main::new(
            Box::new(
                LoadingScene::new(
                    Some((chart, format)),
                    GameMode::Normal,
                    info,
                    &prpr_config,
                    fs,
                    Some(player),
                    None,
                    None,
                )
                .await?,
            ),
            tm,
            {
                let mut cnt = 0;
                let mst = Rc::clone(&mst);
                move || {
                    cnt += 1;
                    if cnt == 1 || cnt == 3 {
                        MSAA.store(true, AtomicOrdering::SeqCst);
                        Some(mst.input())
                    } else {
                        MSAA.store(false, AtomicOrdering::SeqCst);
                        Some(mst.output())
                    }
                }
            },
        )
        .await?
    } else {
        let mut fs: Box<dyn FileSystem> = fs;
        let background =
            match LoadingScene::load_background(&mut fs, &prpr_config, &info.illustration).await {
                Ok((ill, bg)) => Some((ill, bg)),
                Err(err) => {
                    warn!(
                        "[渲染] 背景图加载失败：{}",
                        crate::common::error_chain(&err)
                    );
                    None
                }
            };
        let (illustration, background): (SafeTexture, SafeTexture) = background
            .map(|(ill, back)| (ill.into(), back.into()))
            .unwrap_or_else(|| (BLACK_TEXTURE.clone(), BLACK_TEXTURE.clone()));
        Main::new(
            Box::new(
                GameScene::new(
                    Some((chart, format)),
                    GameMode::Normal,
                    info,
                    prpr_config,
                    fs,
                    Some(player),
                    background,
                    illustration,
                    None,
                    None,
                )
                .await?,
            ),
            tm,
            {
                let mut cnt = 0;
                let mst = Rc::clone(&mst);
                move || {
                    cnt += 1;
                    if cnt == 1 || cnt == 3 {
                        MSAA.store(true, AtomicOrdering::SeqCst);
                        Some(mst.input())
                    } else {
                        MSAA.store(false, AtomicOrdering::SeqCst);
                        Some(mst.output())
                    }
                }
            },
        )
        .await?
    };
    main.top_level = false;
    main.viewport = Some((0, 0, vw as i32, vh as i32));

    let bitrate_control = if config.dynamic_bitrate_control {
        if ffmpeg_encoder == encoder_list[0] && !config.mpeg4 {
            "-cq"
        } else if ffmpeg_encoder == encoder_list[1]
            || config.mpeg4
            || ffmpeg_encoder == encoder_list[3]
        {
            "-q"
        } else if ffmpeg_encoder == encoder_list[2] {
            "-qp_p"
        } else if ffmpeg_encoder == config.custom_encoder.as_deref().unwrap_or_default() {
            "-q"
        } else {
            "-crf"
        }
    } else {
        "-b:v"
    };

    // 输入段队列长度：位置跟着 ffmpeg 版本走（见 `thread_queue_size_is_input`），
    // 新版要写在输出段，所以这里只决定它属于哪一段，真正拼字符串在下面两处。
    let thread_queue_size_is_input = thread_queue_size_is_input(&ffmpeg);

    // 帧读回来的时候顺手让 GPU 打包成 `yuv420p`（见 `YUV_FRAGMENT_SHADER`）：
    // - 显存→内存每像素从 4 B 降到 1.5 B（1080p 一帧少搬 5.2 MB），而且 `glReadPixels`
    //   每帧只有一次，它搬多少就是多少；
    // - 读回来的字节流 ffmpeg 直接能编码，CPU 侧的 swscale（RGB→YUV）整段省掉。
    // 色度按 2×2 下采样，宽高必须是偶数；奇数分辨率退回原来的 RGBA 读回。
    let gpu_yuv = vw % 2 == 0 && vh % 2 == 0;
    // 打包贴图的行数：一个像素装 4 字节，整帧 1.5 B/px ⇒ 行数 = 高 × 3 / 8（向上取整）。
    let yuv_height = (vh * 3 + 7) / 8;
    // 一帧交给 ffmpeg 的字节数。
    let byte_size = if gpu_yuv {
        (vw * vh * 3 / 2) as usize
    } else {
        (vw * vh * 4) as usize
    };
    // 打包贴图要读回多少字节：最后一行的尾巴可能比 byte_size 长，多出来的丢掉。
    let packed_byte_size = if gpu_yuv {
        (vw * yuv_height * 4) as usize
    } else {
        byte_size
    };

    let mut args = "-probesize 50M -y -f rawvideo -c:v rawvideo".to_owned();
    if ffmpeg_encoder == encoder_list[0] {
        args += " -hwaccel_output_format cuda";
    }
    write!(
        &mut args,
        " -s {vw}x{vh} -r {fps} -pix_fmt {}",
        if gpu_yuv { "yuv420p" } else { "rgba" }
    )?;
    if thread_queue_size_is_input {
        args += " -thread_queue_size 1024";
    }
    args += " -i pipe:0";

    let mut ffmpeg_audio_filter_music = if config.loudness_equalization {
        format!(
            "[2:a]loudnorm=I=-16:LRA=24:TP=-1,aresample={}:resampler=swr",
            sample_rate,
        )
    } else {
        format!("[2:a]aresample={}:resampler=swr", sample_rate,)
    };

    let ffmpeg_audio_filter_music_volume = format!(",volume={}", volume_music);
    ffmpeg_audio_filter_music += &ffmpeg_audio_filter_music_volume;

    let ffmpeg_audio_filter_music_speed = if config.speed != 1.0 {
        format!(",rubberband=tempo={}", config.speed)
    } else {
        String::new()
    };
    ffmpeg_audio_filter_music += &ffmpeg_audio_filter_music_speed;
    // 音乐的左右声道放在最后：音量 / 变速都处理完，再按最终的立体声画面收放两个声道。
    // 按键音这一趟只是静音占位（真正的音轨在最后那趟 remux 里混进来），不在这里加。
    ffmpeg_audio_filter_music += &music_channel_gain;
    ffmpeg_audio_filter_music += "[a2];";

    let mut ffmpeg_audio_filter_sfx = format!("[1:a]volume={}", volume_sfx);

    let ffmpeg_audio_filter_sfx_limit = if config.force_limit {
        // `alimiter` 的 `limit` 只收 0.0625 ~ 1（界面按 0~1 卡着），
        // 老预设 / 谱面 config.toml 里留下的越界值在这里收一下，别让整趟渲染挂掉。
        format!(
            ",alimiter=limit={}:level=false:attack=0.1:release=1",
            config.limit_threshold.clamp(0.0625, 1.0)
        )
    } else {
        String::new()
    };

    ffmpeg_audio_filter_sfx += &ffmpeg_audio_filter_sfx_limit;
    ffmpeg_audio_filter_sfx += "[a1];";

    // 结尾曲也是音乐，左右声道跟音乐走同一组增益。没有结尾曲（`has_ending_music` 为假）时
    // 第 3 路输入根本没给，这里的 `[3:a]` 也必须一起撤掉。
    let ffmpeg_audio_filter_ending = if has_ending_music {
        format!(
            "[3:a]volume={}{},adelay={}[a3];",
            volume_music, music_channel_gain, output_ending_music_delay_string
        )
    } else {
        String::new()
    };

    // 混音有几路输入跟着结尾曲走：`[a3]` 没有时 `inputs=3` 也要改成 2。
    let mix_rest = if has_ending_music { "[a2][a3]" } else { "[a2]" };
    let mix_count = if has_ending_music { 3 } else { 2 };

    // 「分离音轨」：音乐（含结尾曲）与按键音各出一条轨，不再 amix 到一起。
    // 音轨顺序固定为 0 = 音乐、1 = 按键音；`[a1]` 这一趟只是等长静音占位，
    // 拿它 `asplit` 一份给音乐轨定长（原来 mix 时也是靠它 `duration=first` 对齐视频长度）。
    let (ffmpeg_audio_filter_mix, ffmpeg_audio_map) = if config.separate_tracks {
        let music_track = if config.hires {
            format!("[a1]asplit=2[a1s][a1m];[a1m]{mix_rest}amix=inputs={mix_count}:duration=first:normalize=0[am]")
        } else {
            format!("[a1]asplit=2[a1s][a1m];[a1m]{mix_rest}amix=inputs={mix_count}:duration=first:normalize=0[am0];[am0]alimiter=limit=1.0:level=false:attack=0.1:release=1[am]")
        };
        let sfx_track = if config.hires {
            "[a1s]anull[as]".to_owned()
        } else {
            "[a1s]alimiter=limit=1.0:level=false:attack=0.1:release=1[as]".to_owned()
        };
        (
            format!("{music_track};{sfx_track}"),
            // 按键音那条轨在播放器 / 剪辑软件里显示成 `sfx`（mp4/mov 的 stream title 走
            // `handler_name`，别的容器认 `title`，两个都写上）。
            " -map [am] -map [as] -metadata:s:a:1 title=sfx -metadata:s:a:1 handler_name=sfx".to_owned(),
        )
    } else if config.hires {
        (
            format!("[a1]{mix_rest}amix=inputs={mix_count}:duration=first:normalize=0[a]"),
            " -map [a]".to_owned(),
        )
    } else {
        (
            format!("[a1]{mix_rest}amix=inputs={mix_count}:duration=first:normalize=0[aa];[aa]alimiter=limit=1.0:level=false:attack=0.1:release=1[a]"),
            " -map [a]".to_owned(),
        )
    };

    let ffmpeg_audio_filter = format!(
        "{}{}{}{}",
        ffmpeg_audio_filter_music,
        ffmpeg_audio_filter_sfx,
        ffmpeg_audio_filter_ending,
        ffmpeg_audio_filter_mix
    );

    // `-vf vflip`：原料是自下而上读回来的，这里整帧翻回来。
    // GPU 打包时行序已经在着色器里翻过了（`gpu_yuv`），高性能模式的读回翻转在显存里做
    // （`READBACK_FLIP`），这两种情况都不能再翻 —— 再翻一次就上下颠倒。
    let vflip_filter = if gpu_yuv || READBACK_FLIP.load(AtomicOrdering::Relaxed) {
        ""
    } else {
        " -vf vflip"
    };

    // 高性能模式的第三件事：连 RGB→YUV 也交给显卡。`-pix_fmt rgba` 让 NVENC 直接吃渲染出来的
    // RGBA 帧（驱动在显卡上转 YUV），这样 ffmpeg 那一侧完全没有 swscale。只有探测通过才用。
    // GPU 已经把帧打包成 yuv420p 时（`gpu_yuv`）不需要它，那条路连显存里那一趟转换都省了。
    let gpu_color_convert = frames_dir.is_none()
        && !gpu_yuv
        && READBACK_FLIP.load(AtomicOrdering::Relaxed)
        && nvenc_native_rgba(&ffmpeg_encoder)
        && encoder_accepts_rgba_input(&ffmpeg, &ffmpeg_encoder);
    if gpu_color_convert {
        crate::console!("[高性能模式] RGBA→YUV 交给 NVENC 在显卡上做，省掉 ffmpeg 的 swscale");
    }
    let pixel_format = if gpu_color_convert { "rgba" } else { "yuv420p" };

    // 逐帧导出：PNG 帧和混好的音频写进同一个目录（`frame_000000.png` + `audio.wav`）。
    if let Some(frames_dir) = &frames_dir {
        std::fs::create_dir_all(frames_dir)
            .with_context(|| format!("创建帧输出目录失败：{}", frames_dir.display()))?;
        // 清掉上一轮留下的帧，避免旧帧混进新序列。
        if let Ok(entries) = std::fs::read_dir(frames_dir) {
            for entry in entries.flatten() {
                let name = entry.file_name();
                let name = name.to_string_lossy();
                if name.starts_with("frame_") && name.ends_with(".png") {
                    let _ = std::fs::remove_file(entry.path());
                }
            }
        }
        let (vw, vh) = config.resolution;
        let frames_alpha = cli.alpha || config.transparent_bg;
        let pattern = frames_dir.join("frame_%06d.png");
        let vf = if frames_alpha {
            "vflip,format=rgba"
        } else {
            "vflip,format=rgb24"
        };
        let fps_str = fps.to_string();
        let size = format!("{vw}x{vh}");
        let mut child = cmd_hidden(&ffmpeg)
            .args([
                "-y",
                "-f",
                "rawvideo",
                "-pix_fmt",
                "rgba",
                "-video_size",
            ])
            .arg(&size)
            .arg("-framerate")
            .arg(&fps_str)
            .args(["-i", "pipe:0", "-vf", vf])
            .args(["-start_number", "0", "-loglevel", "error"])
            .arg(&pattern)
            .stdin(Stdio::piped())
            .stdout(Stdio::null())
            .stderr(Stdio::inherit())
            .spawn()
            .with_context(|| tl!("run-ffmpeg-failed"))?;
        let mut input = child.stdin.take().unwrap();
        let mut pixels = vec![0u8; (vw * vh * 4) as usize];
        let fps_f = fps as f64;
        let started = Instant::now();
        // 进水 / 岩浆音效由帧循环内实时记到事件日志，先清掉之前攒下的。
        let _ = dps::core::water::take_sfx_events();
        let _ = dps::core::lava::take_sfx_events();
        let _ = dps::core::lava::take_dead_notes();
        if ipc {
            send(IPCEvent::RenderFrame(video_frames));
        }
        for frame in 0..video_frames {
            if !cmd && pause_requested.load(AtomicOrdering::SeqCst) {
                crate::console!("[渲染] 已暂停");
                if ipc {
                    send(IPCEvent::Paused);
                }
                while pause_requested.load(AtomicOrdering::SeqCst) {
                    std::thread::park();
                }
                crate::console!("[渲染] 继续渲染");
                if ipc {
                    send(IPCEvent::Resumed);
                }
            }
            *my_time.borrow_mut() = (frame as f64) / fps_f;
            gl.quad_gl.render_pass(Some(mst.output().render_pass));
            main.update()?;
            main.render(&mut painter)?;
            if *my_time.borrow() <= LoadingScene::TOTAL_TIME && config.render_loading {
                draw_rectangle(0., 0., 0., 0., Color::default());
            }
            gl.flush();
            if MSAA.load(AtomicOrdering::SeqCst) {
                mst.blit();
            }
            let gl_err = unsafe {
                while glGetError() != GL_NO_ERROR {}
                glBindFramebuffer(GL_READ_FRAMEBUFFER, internal_id(mst.output()));
                glBindBuffer(GL_PIXEL_PACK_BUFFER, 0);
                glReadPixels(
                    0,
                    0,
                    vw as _,
                    vh as _,
                    GL_RGBA,
                    GL_UNSIGNED_BYTE,
                    pixels.as_mut_ptr() as _,
                );
                glGetError()
            };
            if gl_err != GL_NO_ERROR {
                bail!("读取帧像素失败（第 {frame} 帧，GL 错误 0x{gl_err:x}）");
            }
            input.write_all(&pixels)?;
            if ipc {
                send(IPCEvent::Frame);
            }
        }
        drop(input);
        let status = child.wait()?;
        if !status.success() {
            bail!(
                "ffmpeg 写帧序列失败（退出码 {}），帧目录不完整：{}",
                diagnose::format_exit_code(status.code().unwrap_or_default()),
                frames_dir.display()
            );
        }
        // 帧循环里记下的进水 / 岩浆音效与溺水按键，与视频路径同一套口径。
        let water_sfx_events = dps::core::water::take_sfx_events();
        let lava_sfx_events = dps::core::lava::take_sfx_events();
        let mut dead_notes = dps::core::water::take_drowned_notes();
        dead_notes.extend(dps::core::lava::take_dead_notes());
        let sfx_wav = if volume_sfx != 0.0 && !sfx_placed.is_empty() {
            write_final_sfx_wav(
                &ffmpeg,
                sample_rate,
                &mut output_sfx,
                output_sfx_len,
                &mut sfx_placed,
                &dead_notes,
                stereo_hit,
            )?
        } else {
            None
        };
        let (water_wav, played) = write_water_sfx_wav(
            &ffmpeg,
            &water_sfx_events,
            &lava_sfx_events,
            sample_rate,
            video_length,
            before_time,
            speed_time_ratio,
            config.play_start_time,
        )?;
        // 逐帧导出的音轨按「主混音 + 进水音」一次混成：打击音直接用真正的 wav
        // （视频路径那条是静音占位，真正的打击音在 remux 里才补进来）。
        let mut audio_chain = format!(
            "{}{}[1:a]volume={}{}[a0];",
            ffmpeg_audio_filter_music,
            ffmpeg_audio_filter_ending,
            volume_sfx,
            sfx_channel_gain
        );
        let mut audio_inputs = mix_count + 1;
        let mut water_label = "";
        if played > 0 {
            let water_filter = if config.force_limit {
                format!(
                    "alimiter=limit={}:level=false:attack=0.1:release=1",
                    config.limit_threshold.clamp(0.0625, 1.0)
                )
            } else {
                "anull".to_owned()
            };
            audio_chain += &format!("[4:a]{water_filter}[w];");
            audio_inputs += 1;
            water_label = "[w]";
        }
        let single_mix = if config.hires {
            format!(
                "[a0]{mix_rest}{water_label}amix=inputs={audio_inputs}:duration=first:normalize=0[a]"
            )
        } else {
            format!(
                "[a0]{mix_rest}{water_label}amix=inputs={audio_inputs}:duration=first:normalize=0[aa];[aa]alimiter=limit=1.0:level=false:attack=0.1:release=1[a]"
            )
        };
        audio_chain += &single_mix;
        let map = "-map [a]";
        let audio_output = frames_dir.join("audio.wav");
        let mut audio_cmd = cmd_hidden(&ffmpeg);
        audio_cmd
            .args(["-y", "-f", "lavfi", "-i"])
            .arg(format!("anullsrc=r={sample_rate}:cl=stereo"))
            .arg("-i")
            .arg(
                sfx_wav
                    .as_ref()
                    .map(|wav| wav.path())
                    .unwrap_or(output_sfx_temp.path()),
            )
            .arg("-i")
            .arg(output_music_temp.path());
        // 结尾曲位置固定占第 3 路输入（没有结尾曲时给一条静音占位），这样进水音永远是
        // 第 4 路，滤镜里的 `[4:a]` 不会因为结尾曲缺失而错位。
        audio_cmd.arg("-i").arg(if has_ending_music {
            output_ending_temp.path()
        } else {
            output_sfx_temp.path()
        });
        if played > 0 {
            audio_cmd.arg("-i").arg(water_wav.path());
        }
        let audio_status = audio_cmd
            .arg("-filter_complex")
            .arg(&audio_chain)
            .args(map.split_whitespace())
            .args(["-c:a", "pcm_f32le", "-f", "wav", "-loglevel", "warning"])
            .arg(&audio_output)
            .stdin(Stdio::null())
            .stdout(Stdio::inherit())
            .stderr(Stdio::inherit())
            .spawn()
            .with_context(|| tl!("run-ffmpeg-failed"))?
            .wait()?;
        if !audio_status.success() {
            bail!(
                "ffmpeg 写音频失败（退出码 {}）：{}",
                diagnose::format_exit_code(audio_status.code().unwrap_or_default()),
                audio_output.display()
            );
        }
        crate::console!(
            "[帧序列] 已导出 {} 帧到 {}（耗时 {:.1}s）",
            video_frames,
            frames_dir.display(),
            started.elapsed().as_secs_f64()
        );
        if cli.json {
            emit_json(serde_json::json!({
                "ok": true,
                "mode": "frames",
                "chart": chart_path.display().to_string(),
                "output": frames_dir.display().to_string(),
                "frames": video_frames,
                "fps": fps,
                "duration": video_length,
                "alpha": frames_alpha,
            }));
        }
        if ipc {
            send(IPCEvent::Done(started.elapsed().as_secs_f64()));
        }
        return Ok(0);
    }

    let mut args2 = format!(
        "-c:a {} -c:v {} -movflags +faststart -pix_fmt {} {} {} -filter_complex {} -map 0:v:0{}{} -f {}",
        if config.hires {
            "pcm_f32le"
        } else {
            "aac -b:a 320k"
        },
        ffmpeg_encoder,
        pixel_format,
        bitrate_control,
        config.bitrate,
        ffmpeg_audio_filter,
        ffmpeg_audio_map,
        vflip_filter,
        if config.hires { "mov" } else { "mp4" }
    );
    // 新版 ffmpeg 的 `-thread_queue_size` 是输出选项：得排在所有 `-i` 之后、输出文件之前。
    if !thread_queue_size_is_input {
        args2.insert_str(0, "-thread_queue_size 1024 ");
    }

    stages.push(("准备", preparing_render_time.elapsed()));

    // 打印出来的命令与真正跑的命令用同一份输入表：这行是排查时最常用的东西，必须能原样复制去跑。
    let mut audio_inputs: Vec<&Path> = vec![output_sfx_temp.path(), output_music_temp.path()];
    if has_ending_music {
        audio_inputs.push(output_ending_temp.path());
    }
    let mut command: Vec<String> = vec![ffmpeg.clone()];
    command.extend(args.split_whitespace().map(str::to_owned));
    for input in &audio_inputs {
        command.push("-i".to_owned());
        command.push(input.display().to_string());
    }
    command.extend(args2.split_whitespace().map(str::to_owned));
    command.push(output_path.display().to_string());
    crate::console!(
        "[渲染] ffmpeg 命令：{}",
        // 带空格的路径要加引号，否则复制到终端里跑会断在空格处（谱面与曲名里空格很常见）
        command
            .iter()
            .map(|arg| quote_arg(arg))
            .collect::<Vec<_>>()
            .join(" ")
    );

    let mut proc = {
        let mut command = cmd_hidden(&ffmpeg);
        command.args(args.split_whitespace());
        for input in &audio_inputs {
            command.arg("-i").arg(input);
        }
        command
            .args(args2.split_whitespace())
            .arg(&output_path)
            .args(["-loglevel", "warning"])
            .stdin(Stdio::piped())
            .stdout(Stdio::inherit())
            .stderr(Stdio::inherit())
            .spawn()
            .with_context(|| tl!("run-ffmpeg-failed"))?
    };
    let mut input = proc.stdin.take().unwrap();

    // GPU 打包器：一张「宽 × yuv_height」的离屏贴图 + 一个把画面写成 yuv420p 字节的材质。
    // 贴图里每个像素装 4 个字节，所以读回来的字节流就是 ffmpeg 要的原始帧。
    let yuv_pack: Option<(RenderTarget, Material)> = if gpu_yuv {
        let target = render_target(vw, yuv_height);
        let material = load_material(
            YUV_VERTEX_SHADER,
            YUV_FRAGMENT_SHADER,
            MaterialParams {
                uniforms: vec![("screenSize".to_owned(), UniformType::Float2)],
                textures: vec!["screenTexture".to_owned()],
                ..Default::default()
            },
        )
        .map_err(|e| anyhow::anyhow!("load yuv pack material failed: {e}"))?;
        material.set_uniform("screenSize", vec2(vw as f32, vh as f32));
        Some((target, material))
    } else {
        None
    };

    const N: usize = 5; // Buffer Size
    let mut pbos: [GLuint; N] = [0; N];
    unsafe {
        use miniquad::gl::*;
        glGenBuffers(N as _, pbos.as_mut_ptr());
        for pbo in pbos {
            glBindBuffer(GL_PIXEL_PACK_BUFFER, pbo);
            glBufferData(
                GL_PIXEL_PACK_BUFFER,
                packed_byte_size as _,
                std::ptr::null(),
                GL_STREAM_READ,
            );
        }
        glBindBuffer(GL_PIXEL_PACK_BUFFER, 0);
    }

    if ipc {
        send(IPCEvent::RenderFrame(video_frames));
    }
    let render_time = Instant::now();

    let fps = fps as f64;
    let frames_per_10 = (video_frames / 10).max(1);
    let frames = video_frames;
    let mut pause_duration = Duration::ZERO;
    let mut last_space_check = Instant::now();

    // 进水 / 岩浆音效（受伤/死亡/灼烧）是实时播放的，渲染器只能靠引擎记的事件日志事后补进
    // 音轨；这里先清掉实时播放时攒下的事件，这一遍渲染记到的才是「这段视频里该响哪几下」。
    let _ = dps::core::water::take_sfx_events();
    let _ = dps::core::lava::take_sfx_events();
    let _ = dps::core::lava::take_dead_notes();

    for frame in 0..frames {
        if !cmd && pause_requested.load(AtomicOrdering::SeqCst) {
            crate::console!("[渲染] 已暂停");
            if ipc {
                send(IPCEvent::Paused);
            }
            let pause_begin = Instant::now();
            while pause_requested.load(AtomicOrdering::SeqCst) {
                std::thread::park();
            }
            pause_duration += pause_begin.elapsed();
            crate::console!("[渲染] 继续渲染");
            if ipc {
                send(IPCEvent::Resumed);
            }
        }

        let now = (frame as f64) / fps;
        *my_time.borrow_mut() = now.max(0.);
        gl.quad_gl.render_pass(Some(mst.output().render_pass));
        main.update()?;
        main.render(&mut painter)?;
        if *my_time.borrow() <= LoadingScene::TOTAL_TIME && config.render_loading {
            draw_rectangle(0., 0., 0., 0., Color::default());
        }
        gl.flush();

        if MSAA.load(AtomicOrdering::SeqCst) {
            mst.blit();
        }


        // 命令行直接渲染（`dpr --render`）时人就在终端前面：一行原地刷新，写清百分比、
        // 帧数与已用/预计剩余时间。父进程渲染（`cmd`）这一路不打 —— 它的 stderr 是管道，
        // 往里面塞 `\r` 只会把「输出」面板的文本搞乱，进度由父进程自己按 IPC 打。
        if !cmd && frame % frames_per_10 == 0 {
            let ratio = frame as f64 / video_frames as f64;
            let used = render_time
                .elapsed()
                .saturating_sub(pause_duration)
                .as_secs_f64();
            let progress = round_to_step((ratio * 100.).ceil(), 10.0);
            let estimate = if ratio > 0.01 {
                let total = used / ratio;
                format!("剩余约 {:.0}s", (total - used).max(0.))
            } else {
                "剩余约 --s".to_owned()
            };
            crate::common::console_progress(&format!(
                "[渲染] {:.0}%（{}/{} 帧，已用 {:.1}s，{}）",
                progress, frame, video_frames, used, estimate
            ));
            crate::common::set_console_title(&format!("DPRecorder — 渲染 {:.0}%", progress));
        }

        // 渲染中途也复查余量：几分钟的片子能写掉好几 GB，写满时 ffmpeg 只会以
        // `No space left on device` 退出，已经跑过的这段时间就白费了。
        if last_space_check.elapsed() >= SPACE_CHECK_INTERVAL {
            last_space_check = Instant::now();
            require_output_space(&output_path, SPACE_WHILE_RENDERING)?;
        }

        // 本帧的「显存 → 内存」：GPU 打包时先跑一趟 YUV 着色器，再从打包贴图读回；
        // 否则退回原来的 RGBA 读回（高性能模式下还会先在显存里翻一遍）。
        let readback_fbo;
        let (read_w, read_h);
        if let Some((yuv_target, yuv_material)) = &yuv_pack {
            yuv_material.set_texture("screenTexture", mst.output().texture);
            // zoom 取 1、target/offset 取 0 ⇒ 世界坐标就是裁剪坐标，
            // 所以下面那个 2×2 的矩形正好盖满整个打包贴图。
            set_camera(&Camera2D {
                zoom: vec2(1., 1.),
                render_target: Some(*yuv_target),
                ..Default::default()
            });
            gl_use_material(*yuv_material);
            draw_rectangle(-1., -1., 2., 2., WHITE);
            gl_use_default_material();
            gl.flush();
            readback_fbo = internal_id(*yuv_target);
            read_w = vw;
            read_h = yuv_height;
        } else {
            unsafe {
                // 高性能模式（`READBACK_FLIP`）：先用 `glBlitFramebuffer` 在显存里上下翻一遍再读回，
                // 省掉 ffmpeg 那一趟 CPU 的 `-vf vflip`。
                //
                // 这里**不能**用「`glReadPixels` 传负高度」那套（那样整段视频会全黑）：
                // 规格里 ReadPixels 的 width/height 必须非负，负高度只会得到 `GL_INVALID_VALUE`，
                // PBO 里留着全零 ⇒ 黑帧。`glBlitFramebuffer` 的源/目标矩形则**允许** y0 > y1，
                // 所以镜像交给它做（目标矩形 y 从 vh 到 0 就是上下翻转），全程在 GPU 上。
                if READBACK_FLIP.load(AtomicOrdering::Relaxed) {
                    glBindFramebuffer(GL_READ_FRAMEBUFFER, internal_id(mst.output()));
                    glBindFramebuffer(GL_DRAW_FRAMEBUFFER, flip_fbo);
                    glBlitFramebuffer(
                        0,
                        0,
                        vw as _,
                        vh as _,
                        0,
                        vh as _,
                        vw as _,
                        0,
                        GL_COLOR_BUFFER_BIT,
                        GL_NEAREST,
                    );
                    readback_fbo = flip_fbo;
                } else {
                    readback_fbo = internal_id(mst.output());
                }
            }
            read_w = vw;
            read_h = vh;
        }

        unsafe {
            glBindFramebuffer(GL_READ_FRAMEBUFFER, readback_fbo);
            glBindBuffer(GL_PIXEL_PACK_BUFFER, pbos[frame as usize % N]);
            glReadPixels(
                0,
                0,
                read_w as _,
                read_h as _,
                GL_RGBA,
                GL_UNSIGNED_BYTE,
                std::ptr::null_mut(),
            );
            if frame >= N as u64 - 1 {
                glBindBuffer(GL_PIXEL_PACK_BUFFER, pbos[(frame + 1) as usize % N]);
                let src: *const u8 =
                    glMapBuffer(GL_PIXEL_PACK_BUFFER, 0x88B8 /* GL_READ_ONLY */);
                if !src.is_null() {
                    // 打包贴图比字节流长的那点尾巴（最多 3 字节）不能喂给 ffmpeg
                    input.write_all(&std::slice::from_raw_parts(src, byte_size))?;
                }
                glUnmapBuffer(GL_PIXEL_PACK_BUFFER);
            }
        }

        if ipc {
            send(IPCEvent::Frame);
        }
    }
    unsafe {
        let start = (frames as usize + 1) % N;
        for i in 0..N - 1 {
            glBindBuffer(GL_PIXEL_PACK_BUFFER, pbos[(start + i) % N]);
            let src: *const u8 = glMapBuffer(GL_PIXEL_PACK_BUFFER, 0x88B8 /* GL_READ_ONLY */);
            if !src.is_null() {
                input.write_all(&std::slice::from_raw_parts(src, byte_size))?;
            }
            glUnmapBuffer(GL_PIXEL_PACK_BUFFER);
        }
        glDeleteBuffers(N as _, pbos.as_ptr());
        if flip_fbo != 0 {
            glDeleteFramebuffers(1, &flip_fbo);
            glDeleteTextures(1, &flip_tex);
        }
    }
    drop(input);
    let water_sfx_events = dps::core::water::take_sfx_events();
    let lava_sfx_events = dps::core::lava::take_sfx_events();
    // 「已经溺水死亡 / 被烧死的按键不该再响它自己的打击音效」：把它们的条目从内存里的打击音轨
    // 里减掉（同一位置、同一素材 ⇒ 精确抵消，而且发生在任何滤镜之前，不受 limiter 影响），
    // 写成第二条 wav 交给下面那趟 remux。
    let mut dead_notes = dps::core::water::take_drowned_notes();
    dead_notes.extend(dps::core::lava::take_dead_notes());
    let drowned_notes = dead_notes;
    let mut sfx_wav: Option<TempPath> = None;
    // 注意：主 ffmpeg 那一趟的打击音轨是**静音占位**（见上面的 `write_silent_wav`），
    // 真正的打击音一律由这里写出的 `sfx_wav` 在最后的 remux 里混进去。
    // 因此只要铺过音（`sfx_placed` 非空）就必须写出这条 wav，否则普通渲染会丢掉全部打击音。
    if volume_sfx != 0.0 && !sfx_placed.is_empty() {
        sfx_wav = write_final_sfx_wav(
            &ffmpeg,
            sample_rate,
            &mut output_sfx,
            output_sfx_len,
            &mut sfx_placed,
            &drowned_notes,
            stereo_hit,
        )?;
    }
    if cmd {
        crate::console!("[渲染] 完成 {}/{} 帧", video_frames, video_frames);
    }
    crate::common::console_progress_done();
    crate::common::set_console_title("DPRecorder");
    let actual_render_time = render_time.elapsed().saturating_sub(pause_duration);
    stages.push(("渲染", actual_render_time));
    crate::console!(
        "[渲染] 平均 {:.2} 帧/秒",
        frames as f64 / actual_render_time.as_secs_f64()
    );
    // 帧全部写完 ffmpeg 才失败的情况（磁盘写满、编码器收尾时崩、参数被拒……）以前被 `?` 掉的是
    // 拿状态的 IO 结果、状态码本身直接丢掉 ⇒ 任务显示成功，磁盘上却是残缺甚至 0 字节的文件。
    let status = proc.wait()?;
    if !status.success() {
        bail!(
            "ffmpeg 编码失败（退出码 {}），输出文件不完整：{}\n完整命令见上面那行「ffmpeg 命令」",
            diagnose::format_exit_code(status.code().unwrap_or_default()),
            output_path.display()
        );
    }
    if !water_sfx_events.is_empty() || !lava_sfx_events.is_empty() || sfx_wav.is_some() {
        let water_time = Instant::now();
        match mix_water_sfx(
            &ffmpeg,
            &output_path,
            &water_sfx_events,
            &lava_sfx_events,
            sfx_wav.as_ref().map(|wav| wav.path()),
            volume_sfx,
            sample_rate,
            video_length,
            before_time,
            speed_time_ratio,
            config.play_start_time,
            config.hires,
            config.force_limit,
            config.limit_threshold,
            &sfx_channel_gain,
            config.separate_tracks,
        ) {
            Ok(()) => stages.push(("混音", water_time.elapsed())),
            Err(err) => crate::console!(warn, "[混音] 混入进水 / 打击音轨失败（视频本身正常）：{err}"),
        }
    }
    // 各阶段耗时一行到底：逐行打太占地方，真正要对比的时候又不好一眼看完。
    let total = loading_time.elapsed();
    let detail = stages
        .iter()
        .map(|(name, time)| format!("{name} {:.1}s", time.as_secs_f64()))
        .collect::<Vec<_>>()
        .join(" · ");
    crate::console!("[耗时] {detail} · 总 {:.1}s", total.as_secs_f64());
    // 成功也留一份报告：用户说「上次渲得好好的、这次不行」时，两次的报告一对比就知道哪变了
    // （报告开头是系统 / 显卡 / ffmpeg 版本，后面是这次的参数与各阶段耗时）。
    let success = [
        (
            "结果",
            format!(
                "渲染成功：{frames} 帧，平均 {:.2} 帧/秒，总耗时 {:.1}s",
                frames as f64 / actual_render_time.as_secs_f64(),
                total.as_secs_f64()
            ),
        ),
        (
            "编码器",
            format!("{ffmpeg_encoder} · 像素格式 {pixel_format} · 码率控制 {bitrate_control} {}", config.bitrate),
        ),
        ("耗时", detail.clone()),
        ("输出文件", output_path.display().to_string()),
        (
            "渲染配置",
            serde_json::to_string_pretty(&config).unwrap_or_default(),
        ),
    ];
    let success_sections: Vec<(&str, &str)> = success.iter().map(|(key, value)| (*key, value.as_str())).collect();
    if let Some(path) = diagnose::write_report(
        &format!("render-done_{}", diagnose::chart_tag(&chart_path)),
        &success_sections,
    ) {
        crate::console!("[报告] 这次渲染的报告：{}", path.display());
    }
    if ipc {
        send(IPCEvent::Done(render_start_time.elapsed().as_secs_f64()));
    }
    if cli.json {
        emit_json(serde_json::json!({
            "ok": true,
            "mode": "video",
            "chart": chart_path.display().to_string(),
            "output": output_path.display().to_string(),
            "frames": video_frames,
            "fps": fps,
            "duration": video_length,
        }));
    }
    Ok(0)
}



/// 单帧截图：父进程用 `--snapshot` 起这个进程，stdin 依次给三行 JSON ——
/// `RenderParams`、时间点（秒，从视频开头算）、输出 PNG 路径。
pub async fn snapshot_main() -> Result<()> {
    dps::ext::set_audio_silent(true);
    let stdin = std::io::stdin();
    let mut line = String::new();
    stdin.read_line(&mut line)?;
    let params: RenderParams = serde_json::from_str(line.trim())?;
    line.clear();
    stdin.read_line(&mut line)?;
    let time: f64 = serde_json::from_str(line.trim())?;
    line.clear();
    stdin.read_line(&mut line)?;
    let output: PathBuf = serde_json::from_str(line.trim())?;
    let used = snapshot(params, time, output, false).await?;
    // 只把「实际截的是哪个时间点」这一行写到 stdout：父进程（`export_frame`）要读它
    // 来判断时间点是不是被夹到了谱面范围内。控制台日志走 stderr，不会混进来。
    println!("{used}");
    Ok(())
}

/// 返回实际用到的时间点（秒，视频时间轴）：超出谱面范围时已经夹到区间内。
async fn snapshot(params: RenderParams, time: f64, output: PathBuf, alpha: bool) -> Result<f64> {
    if !time.is_finite() || time < 0. {
        bail!("截图时间点无效");
    }
    let path = params.path.clone();
    let mut config = params.config;
    apply_chart_animations(&mut config, &path);
    if config.high_performance {
        prefer_high_performance_gpu();
    }
    // 快进长谱面时同样别让系统睡过去，一次截图也可能跑几十秒。
    let _awake = SleepGuard::new();

    set_pc_assets_folder(ASSET_PATH.get().unwrap().to_str().unwrap());
    let font = FontArc::try_from_vec(load_file("font.ttf").await?)?;
    let mut painter = TextPainter::new(font);
    let mut prpr_config = config.to_config();
    prpr_config.mods = Mods::AUTOPLAY;
    prpr_config.transparent_bg |= alpha;
    prpr_config.res_pack_path =
        crate::common::resolve_respack_path(config.res_pack_path.clone(), config.note_outline);
    // 「Milthm UI」固定用 Milthm 皮肤，与渲染、引擎侧同一条口径。
    if prpr_config.render_ui_milthm {
        if let Some(path) = dps::core::appendant::pack(dps::core::appendant::MILTHM) {
            prpr_config.res_pack_path = Some(path.display().to_string());
        }
    }
    let Some(ffmpeg) = find_ffmpeg()? else {
        bail!("FFmpeg not found")
    };

    let fs = fs::fs_from_file(&path)
        .with_context(|| tl!("load-chart-failed", "path" => path.display().to_string()))?;
    let mut fs: Box<dyn FileSystem> = fs;
    let info = params.info;
    let (chart, format) = GameScene::load_chart(fs.deref_mut(), &info, &prpr_config)
        .await
        .with_context(|| tl!("load-chart-failed", "path" => info.chart.clone()))?;
    let player = build_player(&config).await?;
    let background =
        match LoadingScene::load_background(&mut fs, &prpr_config, &info.illustration).await {
            Ok((ill, bg)) => Some((ill, bg)),
            Err(err) => {
                warn!(
                    "[截图] 背景图加载失败：{}",
                    crate::common::error_chain(&err)
                );
                None
            }
        };
    let (illustration, background): (SafeTexture, SafeTexture) = background
        .map(|(ill, back)| (ill.into(), back.into()))
        .unwrap_or_else(|| (BLACK_TEXTURE.clone(), BLACK_TEXTURE.clone()));

    let (vw, vh) = config.resolution;
    let mst = Rc::new(MSRenderTarget::new((vw, vh), config.sample_count));
    let my_time: Rc<RefCell<f64>> = Rc::new(RefCell::new(0.));
    let tm = TimeManager::manual(Box::new({
        let my_time = Rc::clone(&my_time);
        move || *(*my_time).borrow()
    }));
    // 谱面终点（音乐长度，含最后一个按键的尾巴）：截图时间点要夹在它之内 ——
    // 落在谱面之前 / 之后只会截到一张静止的空白帧。
    let scene = GameScene::new(
        Some((chart, format)),
        GameMode::Normal,
        info,
        prpr_config,
        fs,
        Some(player),
        background,
        illustration,
        None,
        None,
    )
    .await?;
    let track_length = scene.res.track_length;
    let mut main = Main::new(
        Box::new(scene),
        tm,
        {
            let mst = Rc::clone(&mst);
            // 与成片路径同一套顺序：场景画进离屏目标，HUD 再直接叠在同一张上，最后读这张的像素。
            // 不要在这里 `blit()` —— 那次 blit 会把刚画好的 HUD 盖掉。
            move || Some(mst.output())
        },
    )
    .await?;
    main.top_level = false;
    main.viewport = Some((0, 0, vw as i32, vh as i32));

    let mut gl = unsafe { get_internal_gl() };
    let fps = config.fps as f64;
    // 成片开头可能带加载片头（LoadingScene，共 2.4s）；这里不建那个场景，
    // 所以把请求的成片时间减去片头，截出来的帧才与视频同一时刻对得上。
    // 想要片头那几帧就关掉「渲染加载画面」。
    let skip = if config.render_loading {
        LoadingScene::TOTAL_TIME
    } else {
        0.
    };
    let requested = (time - skip).max(0.);
    // 时间点限制在谱面范围内：谱面那段按流速换算成视频时间（`speed = 0.5` 时 1 秒谱面占 2 秒视频）。
    let chart_end = (track_length / (config.speed as f64).max(1e-3)).max(0.);
    let time = requested.min(chart_end);
    if time + 1e-6 < requested {
        crate::console!(
            "[截图] 时间点 {:.3}s 超出谱面范围（0 ~ {:.3}s），已改到 {:.3}s",
            requested,
            chart_end,
            time
        );
    }
    // 上限 3 小时：时间点写成天文数字时不至于把进程卡死。
    let target = ((time * fps).round().max(0.) as u64).min((3.0 * 3600.0 * fps) as u64);
    crate::console!("[截图] 目标 {:.3}s（第 {} 帧），快进中…", time, target);
    let started = Instant::now();
    // 只 update 不 render：场景状态（判定、连击、粒子）按时间步进，
    // 比从头逐帧画一遍快得多；画面上真正需要的只有目标帧。
    for frame in 0..=target {
        *my_time.borrow_mut() = frame as f64 / fps;
        gl.quad_gl.render_pass(Some(mst.output().render_pass));
        main.update()?;
    }
    *my_time.borrow_mut() = target as f64 / fps;
    main.update()?;

    gl.quad_gl.render_pass(Some(mst.output().render_pass));
    main.render(&mut painter)?;
    gl.flush();

    let mut pixels = vec![0u8; (vw * vh * 4) as usize];
    unsafe {
        // 先把之前帧遗留的错误清掉，否则下面的检查会误报。
        while glGetError() != GL_NO_ERROR {}
        glBindFramebuffer(GL_READ_FRAMEBUFFER, internal_id(mst.output()));
        glReadPixels(
            0,
            0,
            vw as _,
            vh as _,
            GL_RGBA,
            GL_UNSIGNED_BYTE,
            pixels.as_mut_ptr() as _,
        );
    }
    // 读像素失败时缓冲里全是 0：写成 PNG 会是一张全透明图，看图软件上就是一片白。
    // 与其交一张白图，不如把 GL 错误报出来。
    let gl_err = unsafe { glGetError() };
    if gl_err != GL_NO_ERROR {
        bail!("读取截图像素失败（GL 错误 0x{gl_err:x}）");
    }

    if let Some(parent) = output.parent() {
        std::fs::create_dir_all(parent).ok();
    }
    // 交给 ffmpeg 编码 PNG，省掉一个图像编码依赖；`vflip` 是因为 `glReadPixels`
    // 读出来的行序是自下而上，而 PNG 要求自上而下；`format=rgb24` 丢掉 alpha ——
    // FBO 的 alpha 不可靠，带 alpha 的 PNG 会被看图软件当成透明底、看起来一片白。
    // 显式要透明底（`--alpha`）时反而要保留 alpha，同时引擎按透明背景渲染。
    let png_format = if alpha { "rgba" } else { "rgb24" };
    let vf = format!("vflip,format={png_format}");
    let mut child = cmd_hidden(&ffmpeg)
        .args(["-y", "-f", "rawvideo", "-pix_fmt", "rgba", "-video_size"])
        .arg(format!("{vw}x{vh}"))
        .args(["-i", "pipe:0", "-frames:v", "1", "-vf"])
        .arg(&vf)
        .args(["-loglevel", "error"])
        .arg(&output)
        .stdin(Stdio::piped())
        .stdout(Stdio::null())
        .stderr(Stdio::inherit())
        .spawn()
        .with_context(|| tl!("run-ffmpeg-failed"))?;
    child.stdin.take().unwrap().write_all(&pixels)?;
    let status = child.wait()?;
    if !status.success() {
        bail!("ffmpeg 写 PNG 失败：{status}");
    }
    crate::console!(
        "[截图] 已导出 {}（{:.3}s，耗时 {:.1}s）",
        output.display(),
        time,
        started.elapsed().as_secs_f64()
    );
    Ok(time)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 改写只换值：键上面的说明、键的顺序、缩进都留着；字符串里的 `#` 不是注释。
    #[test]
    fn chart_animation_patch_keeps_comments() {
        let text = "\
# 雪降 SP
[xuejiang]
# 伪造分数用的音符数
fakeNotes = 1.0
burstCombo = 1
diffFake = \"IN Lv.I2\"

[rr]
# 打击特效颜色
hitFxColor = \"#000000\"
hitFxScale = 1.0
";
        let mut xuejiang = FxHashMap::default();
        xuejiang.insert("fakeNotes".to_string(), toml::Value::Float(305.0));
        xuejiang.insert("burstCombo".to_string(), toml::Value::Integer(240));
        xuejiang.insert("diffFake".to_string(), toml::Value::String("SP Lv.?".into()));
        let mut rr = FxHashMap::default();
        rr.insert("hitFxColor".to_string(), toml::Value::String("#FBA373".into()));
        let mut values: FxHashMap<String, FxHashMap<String, toml::Value>> = FxHashMap::default();
        values.insert("xuejiang".to_string(), xuejiang);
        values.insert("rr".to_string(), rr);

        let patched = patch_chart_animation(text, &values);

        assert!(patched.contains("# 伪造分数用的音符数"));
        assert!(patched.contains("fakeNotes = 305.0"));
        assert!(patched.contains("burstCombo = 240"));
        assert!(patched.contains("diffFake = \"SP Lv.?\""));
        // 值里带 `#` 的颜色不能被当成注释切掉
        assert!(patched.contains("hitFxColor = \"#FBA373\""));
        assert!(patched.contains("# 打击特效颜色"));
        // 没给新值的键原样留着
        assert!(patched.contains("hitFxScale = 1.0"));
        // 行数不变（没有多余的换行被塞进来或吞掉）
        assert_eq!(patched.lines().count(), text.lines().count());
    }

    /// 颜色键在配置里是 `#RRGGBB`，写回文件也按色号（大写），不再变回三浮点数组；
    /// 浮点最多三位小数。
    #[test]
    fn chart_animation_values_write_hex_colors() {
        let values = chart_animation_values(&RenderConfig::default());

        assert!(matches!(
            values.get("mopemope").and_then(|it| it.get("colorA")),
            Some(toml::Value::String(text)) if *text == text.to_uppercase() && text.len() == 7
        ));
        assert!(matches!(
            values.get("rr").and_then(|it| it.get("hitFxColor")),
            Some(toml::Value::String(text)) if text.starts_with('#')
        ));
        for value in values.values().flat_map(|table| table.values()) {
            // 颜色、文字键是字符串，只校验浮点
            let toml::Value::Float(it) = value else { continue };
            assert!(
                (*it * 1000.).round() / 1000. == *it,
                "浮点没收到三位小数：{value}"
            );
        }
    }

    /// `to_config()` 里手写了几百行映射，漏一个键就是「界面能改、渲染不认」而且不报错。
    ///
    /// 这里把每个键换成一个不同的值再映射一遍：引擎侧同名的键跟着变，才算真的透传。
    /// 只比同名键 —— 分辨率、编码器这些渲染专有键引擎里本来就没有。
    #[test]
    fn to_config_passes_every_key() {
        let base_config = RenderConfig::default();
        let base_engine = serde_json::to_value(base_config.to_config()).expect("引擎配置序列化");
        let base_self = serde_json::to_value(&base_config).expect("渲染配置序列化");
        let base_self = base_self.as_object().expect("渲染配置是对象");
        // `offset` 只走谱面信息（`ChartInfo.offset`）：`RenderView` 的 `buildParams()` 会把它覆盖进 `info`，
        // 引擎再加 `config.offset` 就叠两次（见 `CONFIG_INFO_ONLY` 的注释），所以这里只留它一个。
        const NOT_WIRED: &[&str] = &["offset"];
        let mut dead = Vec::new();
        let mut untested = Vec::new();
        for (key, value) in base_self {
            let Some(engine_base) = base_engine.get(key.as_str()) else { continue };
            let mut tested = false;
            let mut passed = false;
            for bumped in perturb(value) {
                let mut raw = serde_json::Value::Object(base_self.clone());
                raw[key.as_str()] = bumped;
                let Ok(rc) = serde_json::from_value::<RenderConfig>(raw) else { continue };
                tested = true;
                let engine = serde_json::to_value(rc.to_config()).expect("引擎配置序列化");
                if engine.get(key.as_str()) != Some(engine_base) {
                    passed = true;
                    break;
                }
            }
            if !passed {
                if tested {
                    dead.push(key.clone());
                } else {
                    untested.push(key.clone());
                }
            }
        }
        dead.retain(|key| !NOT_WIRED.contains(&key.as_str()));
        assert!(dead.is_empty(), "这些键没有传进 dps::config::Config：{dead:?}");
        // 枚举词、色号这类「随便改就反序列化失败」的键不该占多数，否则这条测试就形同虚设
        assert!(
            untested.len() * 4 < base_self.len(),
            "太多键没法验证（{} / {}）：{untested:?}",
            untested.len(),
            base_self.len()
        );
    }

    /// 给一个 JSON 值找几个「不同且大概率合法」的取值；反序列化失败的由调用方跳过。
    fn perturb(value: &serde_json::Value) -> Vec<serde_json::Value> {        use serde_json::Value;
        match value {
            Value::Bool(it) => vec![Value::Bool(!it)],
            Value::Number(it) => {
                let mut out = Vec::new();
                if let Some(n) = it.as_i64() {
                    out.push(Value::from(n + 7));
                    out.push(Value::from(n / 2));
                }
                if it.as_f64().is_some() {
                    out.push(Value::from(it.as_f64().unwrap() * 0.5 + 0.125));
                    out.push(Value::from(it.as_f64().unwrap() + 0.75));
                }
                out
            }
            Value::String(it) => vec![Value::String(format!("{it}x")), Value::String(String::new())],
            Value::Array(items) => {
                let mut out = Vec::new();
                for (index, item) in items.iter().enumerate() {
                    for bumped in perturb(item) {
                        let mut next = items.clone();
                        next[index] = bumped;
                        out.push(Value::Array(next));
                    }
                }
                out
            }
            Value::Null => vec![Value::String("x".into())],
            Value::Object(_) => Vec::new(),
        }
    }

    /// `config.toml` 是 CLI 的默认值表：缺键会自动回退到 `Default`，但写旧/写错的值不会自己修。
    #[test]
    fn cli_config_toml_matches_default() {
        let parsed: RenderConfig =
            toml::from_str(include_str!("../config.toml")).expect("config.toml 解析失败");
        let parsed = serde_json::to_value(&parsed).expect("序列化");
        let default = serde_json::to_value(RenderConfig::default()).expect("序列化");
        let mut diff = Vec::new();
        // CLI 渲染有意与界面默认不同：压掉加载画面、默认开激进谱面
        const CLI_ONLY: &[&str] = &["aggressiveChart", "renderLoading"];
        for (key, value) in parsed.as_object().expect("对象") {
            if let Some(want) = default.get(key) {
                if want != value && !CLI_ONLY.contains(&key.as_str()) {
                    diff.push(format!("{key}: 文件里是 {value}，Default 是 {want}"));
                }
            }
        }
        assert!(
            diff.is_empty(),
            "config.toml 与 RenderConfig::default() 不一致：\n{}",
            diff.join("\n")
        );
    }

    /// 引擎 `Config` 新增字段而 `RenderConfig` 没有对应键时，界面上永远改不到它。
    /// 引擎内部用、不打算露给用户的键写进白名单。
    #[test]
    fn engine_keys_are_all_reachable() {
        const ALLOWED: &[&str] = &[
            // 播放器 / 交互：DPR 不模拟这些
            "audioBufferSize",
            "autoplay",
            "doubleClickToPause",
            "enterAnimation",
            "fullscreenMode",
            "interactive",
            "lowResolutionMode",
            "mods",
            "mpAddress",
            "mpEnabled",
            "offlineMode",
            "rotationMode",
            "showAcc",
            "touchDebug",
            "volumeBgm",
            // 演出：由 assets/chart-animation.toml 经 chart_animation_values 注入
            "baoyingSpMode",
            "jingluanSpMode",
            "messageSpMode",
            "mopemopeSpMode",
            "xuejiangSpMode",
            // 判定偏移：DPR 用界面自己的 judge_offset
            "adjust_time_new",
        ];
        let engine = serde_json::to_value(dps::config::Config::default()).expect("引擎配置序列化");
        let dpr = serde_json::to_value(RenderConfig::default()).expect("渲染配置序列化");
        let engine = engine.as_object().expect("对象");
        let dpr = dpr.as_object().expect("对象");
        let missing: Vec<&str> = engine
            .keys()
            .map(String::as_str)
            .filter(|key| !dpr.contains_key(*key) && !ALLOWED.contains(key))
            .collect();
        assert!(
            missing.is_empty(),
            "这些引擎参数没有对应的渲染配置：{missing:?}"
        );
    }

    /// 前端只存一份默认值：`DPR/src/config/defaults.json`，由这里从 `Default` 生成。
    /// 改了默认值后跑 `DPR_WRITE_DEFAULTS=1 cargo test -p dpr defaults_json_matches_rust_default` 重写。
    #[test]
    fn defaults_json_matches_rust_default() {
        let path = concat!(env!("CARGO_MANIFEST_DIR"), "/../src/config/defaults.json");
        let current = serde_json::to_string_pretty(&RenderConfig::default()).expect("序列化") + "\n";
        if std::env::var("DPR_WRITE_DEFAULTS").is_ok() {
            std::fs::write(path, current).expect("写 defaults.json");
            return;
        }
        let saved = std::fs::read_to_string(path).expect("读 defaults.json");
        assert_eq!(
            saved, current,
            "defaults.json 与 RenderConfig::default() 不一致，跑 DPR_WRITE_DEFAULTS=1 cargo test 重新生成"
        );
    }
}
