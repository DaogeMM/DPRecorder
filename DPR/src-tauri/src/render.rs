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
    common::{get_output_dir, parse_args, read_config, test_output_dir},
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

pub async fn build_player(config: &RenderConfig) -> Result<BasicPlayer> {
    Ok(BasicPlayer {
        avatar: if let Some(path) = &config.player_avatar {
            Some(
                Texture2D::from_file_with_format(
                    &tokio::fs::read(path)
                        .await
                        .with_context(|| tl!("load-avatar-failed"))?,
                    None,
                )
                .into(),
            )
        } else {
            None
        },
        id: 0,
        rks: config.player_rks,
    })
}



pub async fn generate_resource(
    is_cli: bool,
    generate_output: bool,
) -> Result<(
    Box<dyn FileSystem + Send + Sync>,
    PathBuf,
    RenderConfig,
    ChartInfo,
)> {
    if is_cli {
        let (args_input, args_output, args_config, args_info) =
            parse_args(std::env::args().collect());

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

        let mut config: RenderConfig = if let Some(config) = &args_config {
            match serde_json::from_str(config) {
                Ok(config_json) => {
                    crate::console!("[配置] 使用传入的 JSON 配置");
                    config_json
                }
                Err(error) => {
                    crate::console!(warn, "[配置] 传入的 JSON 配置解析失败：{error}");
                    crate::console!(warn, "[配置] 改用 {} 里的配置", config);
                    let text = std::fs::read_to_string(config)
                        .with_context(|| format!("读取配置失败：{config}"))?;
                    toml::from_str(&text)
                        .with_context(|| format!("配置文件不是合法 TOML：{config}"))?
                }
            }
        } else {
            read_config_toml()?
        };

        let path = args_input.unwrap();
        apply_chart_animations(&mut config, Path::new(&path));

        let mut fs = fs::fs_from_file(path.as_ref())
            .with_context(|| tl!("load-chart-failed", "path" => path.clone()))?;

        let mut info: ChartInfo = if let Some(info) = args_info {
            serde_json::from_str(&info)?
        } else {
            fs::load_info(fs.deref_mut()).await?
        };
        // 「背景暗淡」现在是渲染参数里的全局设置，覆盖谱面信息里的同名值。
        info.background_dim = config.background_dim;

        let output_path = if generate_output {
            let file_name = generate_filename(&info, &config, Some(Path::new(&path)));

            let output_path = if let Some(output_string) = args_output {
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

        Ok((fs, output_path, config, info))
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

        Ok((fs, output_path, config, info))
    }
}


pub async fn main(cmd: bool) -> Result<()> {
    // 渲染全程静音：引擎里的实时播放（AUTOPLAY 按键音、进水受击 / 死亡音效、BGM、结尾曲）
    // 只是在跑帧时被听见，成片的音轨全部由这个进程离线合成 / 混流 ⇒ 直接关掉实时播放。
    dps::ext::set_audio_silent(true);
    // 长谱面渲染期间别让系统睡过去：渲染一停，ffmpeg 子进程与帧读回都会一起卡住
    let _awake = SleepGuard::new();
    let loading_time = Instant::now();
    let (mut fs, output_path, mut config, info) = generate_resource(cmd, true).await?;
    // 高性能模式的第一件事：在碰 GL / 建窗口**之前**把高能显卡偏好在进程上设好
    // （后面 `get_internal_gl()` 才会创建 GL 上下文）。见 `prefer_high_performance_gpu`。
    if config.high_performance {
        prefer_high_performance_gpu();
    }

    set_pc_assets_folder(ASSET_PATH.get().unwrap().to_str().unwrap());
    use crate::ipc::client::*;
    let ipc = !cmd;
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
    // 资源包：跟着 config 里选的那份走；没选、或选中的包已被删掉，就用默认皮肤
    // （`appendant.official` 在的话优先，否则用程序自带的那份 `assets/respack`）。
    prpr_config.res_pack_path = crate::common::resolve_respack_path(config.res_pack_path.clone());
    let Some(ffmpeg) = find_ffmpeg()? else {
        bail!("FFmpeg not found")
    };

    let pause_requested = Arc::new(AtomicBool::new(false));
    if !cmd {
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
    let sfx_click = resample_to(&res_pack.sfx_click, sample_rate, "sfx_click");
    let sfx_drag = resample_to(&res_pack.sfx_drag, sample_rate, "sfx_drag");
    let sfx_flick = resample_to(&res_pack.sfx_flick, sample_rate, "sfx_flick");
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

    let ffmpeg_encoder =
        if let Some(ffmpeg_encoder) = get_encoder(&ffmpeg, &config, encoder_list, true) {
            ffmpeg_encoder
        } else {
            bail!(tl!("no-hwacc"))
        };

    crate::console!("[编码器] 选用 {}", ffmpeg_encoder);

    // 高性能模式：把上下翻转挪进 GPU 的帧读回（见 `mark_readback_flip` 上的注释）。
    // 只有硬件编码器才这么做 —— 软件编码器的滤镜链在 CPU 上，改读回方向不改 `-vf` 会颠倒。
    if config.high_performance && is_hardware_encoder_name(&ffmpeg_encoder) {
        mark_readback_flip(true);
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
                proc.wait()?;
                Ok(())
            };

        output_audio(output_music_temp.path(), music_sample_rate, output_music)?;
        // 打击音轨在主 ffmpeg 那一趟只给一条**等长静音**（保持滤镜结构不变）：真正的打击音轨
        // 要等帧循环跑完、知道哪些按键溺水死了之后才写得出来，由最后那趟 remux 混进来。
        write_silent_wav(&ffmpeg, output_sfx_temp.path(), sample_rate, output_sfx_len)?;
        output_audio(
            output_ending_temp.path(),
            ending_music_sample_rate,
            output_ending_music,
        )?;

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
        } else if ffmpeg_encoder == config.custom_encoder.unwrap_or_default() {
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

    // 结尾曲也是音乐，左右声道跟音乐走同一组增益。
    let ffmpeg_audio_filter_ending = format!(
        "[3:a]volume={}{},adelay={}[a3];",
        volume_music, music_channel_gain, output_ending_music_delay_string
    );

    // 「分离音轨」：音乐（含结尾曲）与按键音各出一条轨，不再 amix 到一起。
    // 音轨顺序固定为 0 = 音乐、1 = 按键音；`[a1]` 这一趟只是等长静音占位，
    // 拿它 `asplit` 一份给音乐轨定长（原来 mix 时也是靠它 `duration=first` 对齐视频长度）。
    let (ffmpeg_audio_filter_mix, ffmpeg_audio_map) = if config.separate_tracks {
        let music_track = if config.hires {
            "[a1]asplit=2[a1s][a1m];[a1m][a2][a3]amix=inputs=3:duration=first:normalize=0[am]".to_owned()
        } else {
            "[a1]asplit=2[a1s][a1m];[a1m][a2][a3]amix=inputs=3:duration=first:normalize=0[am0];[am0]alimiter=limit=1.0:level=false:attack=0.1:release=1[am]".to_owned()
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
            "[a1][a2][a3]amix=inputs=3:duration=first:normalize=0[a]".to_owned(),
            " -map [a]".to_owned(),
        )
    } else {
        (
            "[a1][a2][a3]amix=inputs=3:duration=first:normalize=0[aa];[aa]alimiter=limit=1.0:level=false:attack=0.1:release=1[a]".to_owned(),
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
    let gpu_color_convert = !gpu_yuv
        && READBACK_FLIP.load(AtomicOrdering::Relaxed)
        && nvenc_native_rgba(&ffmpeg_encoder)
        && encoder_accepts_rgba_input(&ffmpeg, &ffmpeg_encoder);
    if gpu_color_convert {
        crate::console!("[高性能模式] RGBA→YUV 交给 NVENC 在显卡上做，省掉 ffmpeg 的 swscale");
    }
    let pixel_format = if gpu_color_convert { "rgba" } else { "yuv420p" };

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

    crate::console!(
        "[渲染] ffmpeg 命令：{} {} {} {} {} {} {} {} {} {}",
        &ffmpeg,
        args,
        "-i",
        output_sfx_temp.path().display(),
        "-i",
        output_music_temp.path().display(),
        "-i",
        output_ending_temp.path().display(),
        args2,
        output_path.display()
    );

    let mut proc = cmd_hidden(&ffmpeg)
        .args(args.split_whitespace())
        .arg("-i")
        .arg(output_sfx_temp.path())
        .arg("-i")
        .arg(output_music_temp.path())
        .arg("-i")
        .arg(output_ending_temp.path())
        .args(args2.split_whitespace())
        .arg(&output_path)
        .args(["-loglevel", "warning"])
        .stdin(Stdio::piped())
        .stdout(Stdio::inherit())
        .stderr(Stdio::inherit())
        .spawn()
        .with_context(|| tl!("run-ffmpeg-failed"))?;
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
            &ffmpeg,
            wav.path(),
            sample_rate,
            output_sfx.as_slice().unwrap(),
        )?;
        sfx_wav = Some(wav);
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
    proc.wait()?;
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
    if ipc {
        send(IPCEvent::Done(render_start_time.elapsed().as_secs_f64()));
    }
    Ok(())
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
