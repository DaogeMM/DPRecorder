// Prevents additional console window on Windows in release, DO NOT REMOVE!!
// #![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

dps::tl_file!("main" mtl);

mod berry_convert;
mod chart_config;
mod color_hex;
mod common;
mod compare;
mod debugger;
mod diagnose;
mod dpe;
mod drafts;
mod ffmpeg_download;
mod icon;
mod ipc;
mod lyrics;
mod malody_convert;
mod merge;
mod noise_player;
mod pjsk_convert;
mod preview;
mod render;
mod rizline_convert;
mod riztime_merge;
mod score_calc;
mod split;
mod task;
mod cli;
mod commands;
mod platform;
mod pez_registry;
mod shell_open;

pub(crate) use commands::*;
pub(crate) use platform::*;
pub(crate) use pez_registry::*;
pub(crate) use shell_open::*;

use anyhow::{bail, Context, Result};
use common::{
    appendant_dir, collect_chart_files, create_zip, ensure_dir, get_output_dir, get_presets_json_file,
    get_presets_toml_file, get_rpe_dir, remove_file_retry, respack_dir, save_presets, AppConfig,
    Extra, CONFIG_DIR, DATA_DIR,
};
use icon::{BIG_ICON, ICON, SMALL_ICON};
use dps::{
    core::appendant,
    fs::{self, FileSystem},
    info::ChartInfo,
    log,
};
use render::{RenderConfig, RenderParams, ENCODER_LIST_AVC, ENCODER_LIST_HEVC};
use serde::Serialize;
use std::{
    collections::HashMap,
    fs::File,
    future::Future,
    io::{BufRead, BufReader},
    ops::DerefMut,
    path::{Path, PathBuf},
    process::Stdio,
    sync::OnceLock,
    time::SystemTime,
};
use task::{TaskQueue, TaskView};
use tauri::{ipc::InvokeError, Emitter, Manager, State, WindowEvent};
use tauri_plugin_prevent_default::Flags;
use tokio::{
    io::{AsyncBufReadExt, AsyncWriteExt},
    process::Command,
};
use tracing::{error, info, warn};

/// 控制台行宏来自 `dps`（与 DPSimulator 共用同一份实现），导出到 crate 根，
/// 让各处 `crate::console!(...)` 的写法照旧能用。
pub use dps::console;

static ASSET_PATH: OnceLock<PathBuf> = OnceLock::new();

/// 主窗口最近一次「非最大化」的尺寸（逻辑像素，宽、高）。
///
/// `Resized` 在拖动窗口时连续触发，这里只记在内存里，关窗时再写 `config/window.toml`，
/// 免得每拖一下都写一次文件。`None` 表示这次启动还没收到过 `Resized`。
static MAIN_WINDOW_SIZE: std::sync::Mutex<Option<(u32, u32)>> = std::sync::Mutex::new(None);


#[cfg_attr(mobile, tauri::mobile_entry_point)]
pub fn run() -> Result<()> {
    // 第一件事：Rust 侧以后再 panic，位置与回溯会落进日志，而不是只留一行容易被忽略的提示。
    diagnose::install_panic_hook();
    common::init_console();
    set_taskbar_app_id();

    // 文案只有简体中文：不让 `sys_locale` 挑（英文系统上会挑到 en-US，提示就成英文了）。
    // 放在最前面 —— 下面任何 `mtl!` / `tl!` 都比这里晚。
    let zh_cn: dps::l10n::LanguageIdentifier = "zh-CN".parse()?;
    dps::l10n::set_prefered_locale(Some(zh_cn));

    // 必须在 tauri::Builder::build() 之前设置
    if let Ok(exe) = std::env::current_exe() {
        if let Some(dir) = exe.parent() {
            ensure_webview_data_dir(dir);
        }
    }

    // 编辑窗口的预览区里，引擎用 cpal 的 WebAudio 后端自己建 AudioContext 出声；没有用户手势时
    // 浏览器的自动播放策略会把刚建的上下文挂成 suspended，听起来就是「一点声音都没有」。
    // 桌面程序自己的窗口不需要这条策略，于是在建 WebView2 环境之前就把它加进启动参数
    // （WebView2 只认环境创建时的那一份，两个窗口各传一份会撞 0x8007139F）。
    // 调试时外部已经用这个变量传了别的参数（比如 --remote-debugging-port），就在后面追加。
    {
        let mut args = std::env::var("WEBVIEW2_ADDITIONAL_BROWSER_ARGUMENTS").unwrap_or_default();
        if !args.contains("autoplay-policy") {
            if !args.is_empty() {
                args.push(' ');
            }
            args.push_str("--autoplay-policy=no-user-gesture-required");
            std::env::set_var("WEBVIEW2_ADDITIONAL_BROWSER_ARGUMENTS", args);
        }
    }

    let rt = tokio::runtime::Builder::new_multi_thread()
        .worker_threads(4)
        .enable_all()
        .build()
        .unwrap();
    let _guard = rt.enter();

    let app =
        tauri::Builder::default()
            .plugin(tauri_plugin_os::init())
            .plugin(tauri_plugin_fs::init())
            .plugin(tauri_plugin_http::init())
            .plugin(tauri_plugin_shell::init())
            .plugin(tauri_plugin_dialog::init())
            .plugin(tauri_plugin_drag::init())
            .plugin(tauri_plugin_opener::init())
            .plugin(
                tauri_plugin_prevent_default::Builder::new()
                    .with_flags(Flags::all().difference(
                        Flags::FIND | Flags::RELOAD | Flags::FOCUS_MOVE | Flags::DEV_TOOLS,
                    ))
                    .build(),
            )
            .manage(TaskQueue::new())
            .setup(|_app| {
                // 安装包只写 ProgID 与文件类型；装完第一次启动把曲绘图标处理器补上，
                // 用户不用再去设置页点「关联到本程序」。
                ensure_pez_icon_handlers();
                Ok(())
            })
            .invoke_handler(tauri::generate_handler![
                exit_program,
                open_output_folder,
                open_dir,
                reveal_in_dir,
                open_external,
                set_pez_default,
                open_default_apps_settings,
                preview_chart,
                preview_tweakoffset,
                preview_play,
                export_frame,
                export_frames,
                check_chart,
                count_notes,
                parse_chart,
                read_chart_asset,
                read_chart_config,
                read_chart_config_engine,
                post_render,
                get_tasks,
                cancel_task,
                pause_task,
                resume_task,
                clear_tasks,
                remove_task,
                move_task,
                get_respacks,
                get_appendants,
                open_respack_folder,
                open_appendant_folder,
                get_presets,
                add_preset,
                remove_preset,
                export_preset,
                import_preset,
                get_presets_path,
                get_output_dir_path,
                get_temp_dir_path,
            get_noise_player_dir_path,
            get_dpe_output_dir_path,
            get_dpe_modify_dir_path,
            stage_chart_to_editor,
            open_editor_folder,
            list_editor_charts,
            list_editor_chart_files,
            read_editor_chart_file,
            open_editor_window,
            editor_context,
            set_editor_draft,
            list_editor_drafts,
            load_editor_draft,
            create_editor_draft,
            save_editor_draft,
            delete_editor_draft,
            open_editor_drafts_folder,
            import_editor_media,
            import_editor_media_dir,
            read_editor_media,
            parse_editor_lyrics,
            missing_editor_media,
            export_editor_draft,
            dpe_preview,
            dpe_generate_modified,
            malody_convert::dpe_malody_probe,
            malody_convert::dpe_malody_convert,
            malody_convert::get_dpe_malody_dir_path,
            score_calc::score_calc_probe,
            score_calc::score_calc_plan,
            score_calc::score_calc_write,
            score_calc::get_dpe_score_dir_path,
            berry_convert::dpe_berry_probe,
            berry_convert::dpe_berry_convert,
            berry_convert::get_dpe_berry_dir_path,
            pjsk_convert::dpe_pjsk_probe,
            pjsk_convert::dpe_pjsk_convert,
            pjsk_convert::get_dpe_pjsk_dir_path,
            rizline_convert::dpe_rizline_probe,
            rizline_convert::dpe_rizline_convert,
            riztime_merge::dpe_riztime_import,
            riztime_merge::dpe_riztime_merge,
            riztime_merge::get_dpe_riztime_dir_path,
            debugger::open_debug_window,
            debugger::debug_context,
            debugger::debug_chart_files,
            debugger::debug_appendant_file,
            debugger::default_skin_pack,
            render::chart_animation_defaults,
            render::save_chart_animation,
            render::debug_preview_config,
                get_app_dir,
                check_update,
                get_respack_dir_path,
                get_appendant_dir_path,
                get_log_dir_path,
                open_log_folder,
                export_log,
                read_config,
                save_config,
                test_output_dir,
                check_rpe_dir,
                set_rpe_dir,
                unset_rpe_dir,
                get_rpe_charts,
                open_app_folder,
                check_ffmpeg,
                get_ffmpeg_path,
                check_ffmpeg_filter,
                download_ffmpeg,
                cancel_ffmpeg_download,
                get_encoder,
                test_encoder,
                get_diagnostics,
                write_diagnostics_report,
                export_feedback_bundle,
                export_pez,
                delete_path,
                delete_file,
                delete_autosave,
                save_info,
                read_info,
                noise_player::noise_player_probe,
                noise_player::noise_player_convert,
                noise_player::noise_player_progress,
                noise_player::noise_player_reveal,
        noise_player::noise_player_outputs,
                merge::merge_charts,
                merge::dpe_merge_charts,
                compare::dpe_compare_charts,
                compare::dpe_compare_outputs,
            ])
            .on_window_event(|window, event| match event {
                // 关主窗口 = 退出整个程序；编辑窗口与调试窗口是独立窗口，关掉它们只关掉自己。
                WindowEvent::CloseRequested { api, .. } => {
                    if window.label() != EDITOR_WINDOW_LABEL
                        && window.label() != debugger::DEBUG_WINDOW_LABEL
                    {
                        // 渲染子进程是另一个本 exe 进程：父进程退掉它不会跟着退，会变成孤儿在后台
                        // 继续渲染、进度却再没人接手。正在渲染时先拦下关闭，让前端确认并取消任务。
                        if task::RENDER_ACTIVE.load(std::sync::atomic::Ordering::SeqCst) {
                            // 尺寸先落盘：用户确认后调 `exit_program` 时已经拿不到关闭回调了
                            save_main_window_size(window);
                            api.prevent_close();
                            let _ = window.emit("close-render-confirm", ());
                            return;
                        }
                        save_main_window_size(window);
                        exit_program(0);
                    }
                }
                // 只记主窗口：编辑 / 调试窗口是固定尺寸的浮动工具窗。
                WindowEvent::Resized(size) => {
                    if window.label() == "main" {
                        remember_main_window_size(window, *size);
                    }
                }
                _ => {}
            })
            .build(tauri::generate_context!())
            .expect("error while running tauri application");

    let resolver = app.path();
    let exe = std::env::current_exe()?;
    let exe_dir = exe.parent().unwrap();

    // 便携优先：**用户会直接看到的目录一律先放在程序所在文件夹**
    // ——`config/`（设置与预设）、`respack/`（资源包）、`output/`（渲染输出）、`tmp/`（临时
    // 文件）都在 exe 旁边，整份文件夹拷到别的机器（或打包成绿色版）就能直接用，用户也看得见、
    // 好清理。只有那里写不进去时（装在 `Program Files`、只读介质、受限沙箱）才退回系统标准
    // 目录（`%APPDATA%` / `%LOCALAPPDATA%`），第一次回退/切换时会把已有的
    // config.toml / presets.* / respack 复制过来，免得看起来像「配置全没了」。
    CONFIG_DIR
        .set(ensure_dir(resolve_user_dir(
            exe_dir.join("config"),
            resolver
                .app_config_dir()
                .unwrap_or_else(|_| exe_dir.to_owned()),
            true,
        )))
        .ok();
    // DATA_DIR 目前只用来放默认输出目录的兜底点，所以它本身就是程序目录（输出落到
    // `<程序目录>/output`）；这里不复制任何东西。
    DATA_DIR
        .set(ensure_dir(resolve_user_dir(
            exe_dir.to_owned(),
            resolver
                .app_data_dir()
                .unwrap_or_else(|_| exe_dir.to_owned()),
            false,
        )))
        .ok();

    // 便携布局：用户会直接看到的几个文件夹都先在 exe 旁边建好（打包后一打开文件夹就能看到
    // 该放什么、该去哪儿找输出）。建不出来（exe 目录不可写）就跳过，后面各自的解析会兜底。
    for name in ["config", "respack", "appendant", "output", "tmp"] {
        let dir = exe_dir.join(name);
        if !dir.is_dir() {
            let _ = std::fs::create_dir_all(&dir);
        }
    }

    // 资源包也从旧的「配置目录/respack」搬到程序目录下（`<程序目录>/respack`，见
    // common.rs::respack_dir）。留着旧的那份不动，只是复制，不覆盖目标已有的文件。
    {
        let new = exe_dir.join("respack");
        let old = CONFIG_DIR.get().unwrap().join("respack");
        if new != old && old.is_dir() && common::is_dir_writable(&new) {
            copy_dir_if_absent(&old, &new);
        }
    }

    // let asset_dir = resolver.resolve("assets", BaseDirectory::Config).unwrap();
    // assets 只有一份（仓库根），解析规则见 resolve_asset_dir。
    let asset_dir = resolve_asset_dir(&exe_dir);
    ASSET_PATH.set(asset_dir.clone()).ok();

    let config = common::read_config()?;
    let is_gui = std::env::args().len() == 1;

    // 主窗口尺寸：记忆上次的（`config/window.toml`），没有记录就用默认小窗口。
    //
    // 恢复动作留到 `RunEvent::Ready` 再做：`build()` 之后、事件循环开始之前对窗口调
    // `set_size` / `maximize`，窗口仍然是 `tauri.conf.json` 里那个 1280×720 的初始状态，
    // 两个调用都不会落到窗口上（实测：记下的 2560×1410 与最大化都恢复不出来，窗口还是
    // 默认小窗）。Ready 之后事件循环已在跑，尺寸与最大化才真的生效。
    let mut restore_window = if is_gui {
        Some(common::read_window_state())
    } else {
        None
    };

    // 上次的队列等配置目录登记好之后再读回：`TaskQueue::new()` 比这里早，那时还没有
    // `CONFIG_DIR`，读不到 tasks.json。只有 GUI 进程管这个队列 —— CLI 的渲染 / 预览进程
    // 不该去读它，更不该把别人的任务标成中断。
    if is_gui {
        app.state::<TaskQueue>().start_restore();
    }

    // 「输出日志到控制台」：渲染子进程的 stderr 是「输出」面板的来源，它必须照打；其余进程
    // （GUI 主进程、预览 / 试玩 / 校准偏移子进程）按设置里的开关来。
    let render_role = matches!(
        std::env::args().nth(1).as_deref(),
        Some("render")
            | Some("--render")
            | Some("-r")
            | Some("batch")
            | Some("--batch")
            | Some("watch")
            | Some("--watch")
            | Some("snapshot")
            | Some("--snapshot")
    );
    common::set_console_log(render_role || config.print_stderr);

    // tempfile（视频落盘、音频混流、封面）以及 ffmpeg 等子进程全都走 std::env::temp_dir()。
    // 根目录：设置里填了临时目录就用它（和 `common::temp_root` 同一处判断），否则用
    // `<exe 目录>/tmp`（和 config/respack/output 一样挨着 exe，用户看得见、好清理，也不会把
    // 几 GB 视频临时文件塞进系统盘）。DPR 这条线的中间产物放根下的 `DPR` 子目录、DPE 用 `DPE`
    // （见 `common::get_temp_dir` / `get_dpe_temp_dir`），所以这里把 `TEMP` 指到 `<根>/DPR`。
    // 写不进去时保留系统临时目录；两者都不可写才警告（一失败就是满屏
    // `拒绝访问。 (os error 5) at path "...\Temp\.tmpXXXXXX"`，视频加载和渲染会直接挂掉）。
    {
        let root = config
            .temp_dir
            .clone()
            .unwrap_or_else(|| exe_dir.join("tmp"));
        // 子进程（渲染进程、以后的预览进程）拿到的 `TMP` 是 `<根>/DPR`，DPE 要的是
        // `<根>/DPE`，所以把根单独交代出去。
        std::env::set_var("DPRECORDER_TEMP_DIR", &root);
        let dir = root.join("DPR");
        let system = std::env::temp_dir();
        if std::fs::create_dir_all(&dir).is_ok() && common::is_dir_writable(&dir) {
            if system != dir {
                std::env::set_var("TMP", &dir);
                std::env::set_var("TEMP", &dir);
                info!("[临时目录] 改用 {}", dir.display());
            }
        } else if !common::is_dir_writable(&system) {
            crate::console!(
                error,
                "[临时目录] {} 与 {} 都不可写，后续临时文件写入会失败",
                dir.display(),
                system.display()
            );
        }
    }

    // GUI 进程始终开订阅：它得把日志写进文件。「显示详细日志」只决定渲染子进程往 stderr
    // 打多细 —— 「输出」面板里看到的就是子进程 stderr。
    if is_gui || config.show_detailed_log {
        // GUI 自己与「输出」面板里的子进程都强制带颜色码：前者常被 .bat 或重定向接走，后者
        // 的 stderr 是管道，按 tty 判断会漏掉颜色（父进程起它时塞了 `DPR_CONSOLE_ANSI`）。
        // CLI 直接跑时交给日志层判断：接终端才上色，重定向到文件就干净。
        if is_gui || std::env::var_os("DPR_CONSOLE_ANSI").is_some() {
            log::register_with_colorize(true);
        } else {
            log::register();
        }
    }

    // 只有 GUI 这个进程写日志文件：渲染子进程与 CLI 渲染只打 stderr，它们的 stderr
    // 由父进程收进「输出」面板，再逐行转写进同一份日志 —— 免得两个进程各写一遍。
    if is_gui {
        match common::init_log_file() {
            Ok(path) => info!("[日志] 日志文件 {}", path.display()),
            Err(err) => warn!("[日志] 日志文件不可用，只输出到终端：{}", common::error_chain(&err)),
        }

        // 启动横幅：一行说清版本和三个别人会去翻的目录。从 .bat 起的时候，控制台里至少能
        // 看出跑的是哪一份程序、配置与输出落在哪儿。它不受「输出日志到控制台」开关管 ——
        // 那个开关默认关着，否则启动时控制台一行都没有，看着像没起来。
        let config_dir = CONFIG_DIR.get().map(|dir| dir.display().to_string()).unwrap_or_default();
        let output = common::default_output_dir().map(|dir| dir.display().to_string()).unwrap_or_default();
        let logs = common::logs_dir().map(|dir| dir.display().to_string()).unwrap_or_default();
        log::startup_banner("DPRecorder", &[("配置", &config_dir), ("输出", &output), ("日志", &logs)]);
    }

    if std::env::args().len() > 1 {
        match std::env::args().nth(1).as_deref().unwrap_or_default() {
            "help" | "--help" | "-help" | "/help" | "-h" | "?" | "--?" | "-?" | "/?" => {
                println!("用法: DPRecorder --render --input <谱面文件> [选项]");
                println!("      DPRecorder --preview --input <谱面文件> [选项]");
                println!("选项:");
                println!("  --input   -i    <文件/路径>   谱面文件");
                println!("  --output  -o    <文件/路径>   输出文件");
                println!("  --config  -c    <文件/JSON>   配置");
                println!("  --info    -ci   <JSON>        谱面信息");
                println!("  --preset        <名字>        渲染预设（可与 --config 叠加）");
                println!("  --frames        <目录>        导出 PNG 帧序列（frame_000000.png…）");
                println!("  --time          <秒>          只导出该时刻的一帧 PNG");
                println!("  --alpha                       帧序列 / 单帧保留透明背景");
                println!("  --json                        结果以一行 JSON 写到 stdout（日志走 stderr）");
                println!("  --skip-existing               输出已存在时跳过（退出码 3）");
                println!("  退出码：0 成功，1 失败，2 参数错误，3 因 --skip-existing 跳过");
                println!("  --version -V                  版本号");
                println!("批量:");
                println!("  --batch   <目录>  渲一遍目录里的谱面后退出（有失败时退出码为 1）");
                println!("  --watch   <目录>  常驻监视目录，有新谱面或谱面改动就渲");
                println!("                    （--output / --config / --info 对每张谱面都生效）");
                exit_program(0);
            }
            "version" | "--version" | "-V" | "-v" => {
                println!("DPRecorder {}", env!("CARGO_PKG_VERSION"));
                exit_program(0);
            }
            "render" => {
                run_wrapped(render::main(false), true);
            }
            "play" => {
                run_wrapped(preview::main(false, false, false), false);
            }
            "preview" => {
                run_wrapped(preview::main(false, false, true), false);
            }
            "tweakoffset" => {
                run_wrapped(preview::main(false, true, true), false);
            }
            "--render" | "-r" => {
                run_wrapped_code(render::cli_main(), true);
            }
            "--play" => {
                run_wrapped(preview::main(true, false, false), false);
            }
            "--preview" | "-p" => {
                run_wrapped(preview::main(true, false, true), false);
            }
            "--tweakoffset" | "-t" => {
                run_wrapped(preview::main(true, true, true), false);
            }
            // 静帧导出：父进程（`export_frame`）从 stdin 逐行给参数，跑到指定时刻存一张 PNG。
            "--snapshot" | "snapshot" => {
                run_wrapped(render::snapshot_main(), true);
            }
            // 谱面测试：父进程把参数从 stdin 递进来，子进程只读谱面、不建窗口。
            "--check" | "check" => {
                commands::check::run_cli();
                exit_program(0);
            }
            // 物量统计：预览 / 渲染前的性能提示用，同样只读谱面、不建窗口。
            "--count" | "count" => {
                commands::check::count_cli();
                exit_program(0);
            }
            // 编辑器那一半的预览窗口：同一个程序、另一个入口（不单独出 exe）。
            "dpe-preview" => {
                dpe::run(std::env::args().skip(2));
            }
            // 批量 / 监视：目录里每张谱面各起一个 `--render` 子进程，`--output` 等参数原样透传。
            "--batch" | "batch" => {
                let Some(dir) = std::env::args().nth(2) else {
                    crate::console!(error, "用法: DPRecorder --batch <谱面目录> [--output <目录>]");
                    exit_program(2);
                    unreachable!("exit_program 不返回")
                };
                let extra: Vec<String> = std::env::args().skip(3).collect();
                exit_program(cli::run(&dir, false, &extra));
            }
            "--watch" | "watch" => {
                let Some(dir) = std::env::args().nth(2) else {
                    crate::console!(error, "用法: DPRecorder --watch <谱面目录> [--output <目录>]");
                    exit_program(2);
                    unreachable!("exit_program 不返回")
                };
                let extra: Vec<String> = std::env::args().skip(3).collect();
                exit_program(cli::run(&dir, true, &extra));
            }
            cmd => {
                info!("[预览] 命令：{cmd:?}");
                let args = std::env::args().nth(1).unwrap_or_default();
                let path = Path::new(&args);
                if path.is_file() || path.is_dir() {
                    info!("[预览] 找到可用路径，开始预览");
                    run_wrapped(preview::main(true, false, true), false);
                    exit_program(0);
                } else {
                    exit_program(1);
                }
            }
        }
    } else {
        hide_cmd();
    }

    app.run(move |app_handle, event| {
        // 上一次退出时的窗口状态：等事件循环真正跑起来（`RunEvent::Ready`）之后再恢复，
        // 这时窗口已经创建并显示，`set_size` / `maximize` 才会落到窗口上。
        if restore_window.is_none() || !matches!(event, tauri::RunEvent::Ready) {
            return;
        }
        let Some(state) = restore_window.take() else {
            return;
        };
        let Some(window) = app_handle.get_webview_window("main") else {
            return;
        };
        let (width, height) = clamp_window_size(&window, state.width, state.height);
        if let Ok(mut slot) = MAIN_WINDOW_SIZE.lock() {
            *slot = Some((width, height));
        }
        if let Err(err) = window.set_size(tauri::LogicalSize::new(width as f64, height as f64)) {
            warn!("[窗口] 恢复窗口大小失败：{}", err);
        }
        if state.maximized {
            if let Err(err) = window.maximize() {
                warn!("[窗口] 恢复最大化状态失败：{}", err);
            }
        }
    });

    Ok(())
}

#[tauri::command]
fn exit_program(code: i32) {
    /*#[cfg(target_os = "windows")]
    {
        use sysinfo::{ProcessExt, System, SystemExt, PidExt};
        let current_exe = std::env::current_exe().unwrap();
        let exe_name = current_exe.file_name().unwrap().to_str().unwrap();
        let mut system = System::new_all();
        system.refresh_processes();
        for (pid, process) in system.processes() {
            if process.name() == exe_name {
                if pid.as_u32() == std::process::id() {
                    continue;
                }
                process.kill();
            }
        }
    }*/
    std::process::exit(code);
}






#[cfg(test)]
mod tests {
    use super::*;

    fn info_with(diff: &str, level: &str, difficulty: &str) -> ChartInfo {
        ChartInfo {
            diff: diff.to_owned(),
            level: level.to_owned(),
            difficulty: difficulty.to_owned(),
            ..Default::default()
        }
    }

    fn labels(items: &[&str]) -> Vec<String> {
        items.iter().map(|it| it.to_string()).collect()
    }

    #[test]
    fn chain_lead_takes_one_parenthesis_layer() {
        // 已经改过一次的谱面：把括号里的整条链接上去，别套两层括号。
        let info = info_with("（随机流速 → 随机按键）", "（随机流速 → 随机按键）", "（随机流速 → 随机按键）");
        assert_eq!(chain_lead(&info).as_deref(), Some("随机流速 → 随机按键"));

        // 融合结果单独占一环。
        let merged = info_with("（谱面融合）", "（谱面融合）", "（谱面融合）");
        assert_eq!(chain_lead(&merged).as_deref(), Some("谱面融合"));

        // 原谱难度、空括号、括号里还嵌括号的，都不算一条链。
        assert_eq!(chain_lead(&info_with("IN", "IN Lv.15", "15")), None);
        assert_eq!(chain_lead(&info_with("（）", "", "")), None);
        assert_eq!(chain_lead(&info_with("（自制（改））", "", "")), None);
    }

    #[test]
    fn modified_info_appends_to_existing_chain() {
        let info = modified_info(
            info_with("（随机流速 → 随机按键）", "（随机流速 → 随机按键）", "（随机流速 → 随机按键）"),
            Some("随机流速 → 随机按键"),
            &labels(&["随机位置"]),
        );
        assert_eq!(info.diff, "（随机流速 → 随机按键 → 随机位置）");
        assert_eq!(info.level, "（随机流速 → 随机按键 → 随机位置）");
        assert_eq!(info.difficulty, "（随机流速 → 随机按键 → 随机位置）");

        // 原谱难度被整串换掉，链首为空时只剩这次开的修改。
        let plain = modified_info(info_with("IN", "IN Lv.15", "15"), None, &labels(&["随机流速", "随机按键"]));
        assert_eq!(plain.diff, "（随机流速 → 随机按键）");
    }

    #[test]
    fn strip_old_marker_drops_previous_chain() {
        let mods = labels(&["陈列按键", "随机位置", "长条填充"]);

        // 上一次生成的结局：括号紧贴难度标识，或前面带一个点。
        assert_eq!(strip_old_marker("Message.くるぶっこちゃん.0.SP(陈列按键)", &mods), "Message.くるぶっこちゃん.0.SP");
        assert_eq!(strip_old_marker("Message.(陈列按键→随机位置)", &mods), "Message");

        // 谱面自带的括号说明（内容对不上修改链）不裁。
        assert_eq!(strip_old_marker("Song (Live)", &mods), "Song (Live)");
        assert_eq!(strip_old_marker("Song", &mods), "Song");
    }

    /// 导出把三条轨道上的东西和一个 `info.txt` 都装进一个 `.pez`：
    /// 谱面按原文件名、音乐与曲绘铺在根上，`info.txt` 写曲名与三条引用。
    #[test]
    fn export_packs_tracks_and_info_txt() {
        let dir = std::env::temp_dir().join(format!("dpr-export-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let chart = dir.join("chart.json");
        let music = dir.join("song.mp3");
        let cover = dir.join("cover.png");
        std::fs::write(&chart, EMPTY_EDITOR_CHART).unwrap();
        std::fs::write(&music, b"fake audio").unwrap();
        std::fs::write(&cover, b"fake image").unwrap();

        let draft = drafts::EditorDraft {
            info: drafts::DraftInfo {
                name: "测试曲".to_owned(),
                difficulty: "IN Lv.15".to_owned(),
                ..Default::default()
            },
            chart: Some(drafts::media_from_path(&chart).unwrap()),
            music: Some(drafts::media_from_path(&music).unwrap()),
            cover: Some(drafts::media_from_path(&cover).unwrap()),
            ..Default::default()
        };
        let saved = export_editor_draft(draft.clone(), None).expect("导出应当成功");
        assert!(saved.ends_with("测试曲_未命名草稿.pez"), "文件名：{saved}");

        let mut archive = zip::ZipArchive::new(std::fs::File::open(&saved).unwrap()).unwrap();
        let mut names = (0..archive.len())
            .map(|index| archive.by_index(index).unwrap().name().to_owned())
            .collect::<Vec<_>>();
        names.sort();
        assert_eq!(names, vec!["chart.json", "cover.png", "info.txt", "song.mp3"]);

        let mut info = String::new();
        std::io::Read::read_to_string(&mut archive.by_name("info.txt").unwrap(), &mut info).unwrap();
        assert!(info.starts_with("#\n"), "info.txt：{info}");
        assert!(info.contains("Name: 测试曲\n"));
        assert!(info.contains("Level: IN Lv.15\n"));
        assert!(info.contains("Chart: chart.json\n"));
        assert!(info.contains("Music: song.mp3\n"));
        assert!(info.contains("Image: cover.png\n"));

        // 没有曲名 / 没有音乐都不许导出
        let mut no_title = draft.clone();
        no_title.info.name = "  ".to_owned();
        assert!(export_editor_draft(no_title, None).is_err());
        let mut no_music = draft;
        no_music.music = None;
        assert!(export_editor_draft(no_music, None).is_err());

        let _ = std::fs::remove_file(&saved);
        let _ = std::fs::remove_dir_all(&dir);
    }
}
