//! 窗口 / 资源目录 / 用户目录这些平台胶水。

use super::*;

/// 找 `assets/` 目录：从 exe 目录开始逐级向上，取第一个存在 `assets/` 的那一层。
///
/// assets 只有一份，放在仓库根（`<repo>/assets`，DPS 与 DPR 共用，见 README §2）：
/// - dev 与打包后：tauri 按 `bundle.resources` 把资源复制到 exe 同目录（`target\debug\assets`），第一轮就命中；
/// - 从别处启动 exe、或资源没被复制时：沿祖先目录找到 `<repo>\assets`；
/// - 都没有时退回 `<exe 目录>/assets`，与旧行为一致。
pub(crate) fn resolve_asset_dir(exe_dir: &Path) -> PathBuf {
    for dir in exe_dir.ancestors() {
        let candidate = dir.join("assets");
        if candidate.is_dir() {
            return candidate;
        }
    }
    exe_dir.join("assets")
}

pub fn build_conf(headless: bool) -> macroquad::window::Conf {
    // 分屏游玩的两个进程要各自按标题找到自己的窗口（见 `split::place_window`），
    // 所以标题带角色后缀；不分屏时仍是 `DPRecorder`。
    let window_title = match std::env::var("DPR_SPLIT_ROLE").as_deref() {
        Ok("secondary") => split::window_title(true),
        Ok("main") => split::window_title(false),
        _ => "DPRecorder",
    };
    macroquad::window::Conf {
        window_title: window_title.to_string(),
        window_width: 1280,
        window_height: 720,
        icon: Some(macroquad::miniquad::conf::Icon {
            medium: ICON,
            big: BIG_ICON,
            small: SMALL_ICON,
        }),
        headless,
        ..Default::default()
    }
}

#[inline]
pub(crate) async fn wrap_async<R>(f: impl Future<Output = Result<R>>) -> Result<R, InvokeError> {
    f.await.map_err(|e| {
        error!("[命令] 执行失败：{}", common::error_chain(&e));
        InvokeError::from_anyhow(e)
    })
}

pub(crate) fn run_wrapped(f: impl Future<Output = Result<()>> + 'static, headless: bool) {
    macroquad::Window::from_config(build_conf(headless), async {
        if let Err(err) = f.await {
            let chain = common::error_chain(&err);
            error!("[进程] 执行失败：{chain}");
            // 报告由**父进程**（界面那一层）写：它知道用户点了什么、用的是哪份配置；
            // 被任务派生的渲染子进程只把错误打在 stderr 里，由父进程收走后一起写进去。
            if std::env::var_os("DPR_CHILD_OF_TASK").is_none() {
                if let Some(path) = crate::diagnose::write_report("child-crash", &[("错误", &chain)]) {
                    crate::console!(error, "[诊断] 失败报告：{}", path.display());
                }
            }
            exit_program(1);
        }
    });
    exit_program(0);
}

/// 与 `run_wrapped` 相同，但把异步任务返回的退出码原样交给进程（CLI 的 0 / 2 / 3）。
pub(crate) fn run_wrapped_code(f: impl Future<Output = Result<i32>> + 'static, headless: bool) {
    macroquad::Window::from_config(build_conf(headless), async {
        let code = match f.await {
            Ok(code) => code,
            Err(err) => {
                let chain = common::error_chain(&err);
                error!("[进程] 执行失败：{chain}");
                if std::env::var_os("DPR_CHILD_OF_TASK").is_none() {
                    if let Some(path) =
                        crate::diagnose::write_report("child-crash", &[("错误", &chain)])
                    {
                        crate::console!(error, "[诊断] 失败报告：{}", path.display());
                    }
                }
                1
            }
        };
        exit_program(code);
    });
    exit_program(0);
}

pub(crate) fn hide_cmd() {
    #[cfg(all(target_os = "windows", not(debug_assertions)))]
    {
        //unsafe { winapi::um::wincon::FreeConsole() };
        unsafe {
            use std::ptr::null_mut;
            use winapi::um::wincon::GetConsoleWindow;
            use winapi::um::winuser::{ShowWindow, SW_HIDE, SW_MINIMIZE};
            let console_window = GetConsoleWindow();
            if console_window != null_mut() {
                ShowWindow(console_window, SW_MINIMIZE);
            }
        }
    }
}

/// Tauri 在**建窗口前**会把 WebView2 的用户数据目录强制设成 `app_local_data_dir()`
/// （Windows 上就是 `%LOCALAPPDATA%\com.daogemm.dpr`），并且**无条件 `create_dir_all` 它**
/// （`tauri-2.12.2/src/manager/webview.rs:562-577`）——那个目录建不出来就 `?` 直接 panic：
/// `Failed to setup app: 拒绝访问。 (os error 5)`。
///
/// 所以这里在 Builder 之前就用 `WEBVIEW2_USER_DATA_FOLDER` 把 WebView2 引到 **exe 同级的
/// `webview2/`**：程序整目录拷到别处连界面状态（语言、谱面列表、面板位置）一起走，也不依赖
/// `%LOCALAPPDATA%` 的写权限。exe 所在目录写不进去（装进 Program Files 之类）才退回标准目录。
#[cfg(target_os = "windows")]
pub(crate) fn ensure_webview_data_dir(exe_dir: &Path) {
    // 这个函数整个都在日志器注册**之前**跑（tauri-plugin-log 在 Builder::build() 里才装上），
    // 所以诊断信息一律直接走 stderr，跟 resolve_user_dir 一个道理。
    if std::env::var_os("WEBVIEW2_USER_DATA_FOLDER").is_some() {
        return;
    }
    let portable = exe_dir.join("webview2");
    if std::fs::create_dir_all(&portable).is_ok() && common::is_dir_writable(&portable) {
        std::env::set_var("WEBVIEW2_USER_DATA_FOLDER", &portable);
        return;
    }
    // 退路：标准目录。它也建不出来的话 Tauri 那一步会 panic，所以这里先试一次并说明原因。
    if let Some(local) = std::env::var_os("LOCALAPPDATA").map(PathBuf::from) {
        let standard = local.join("com.daogemm.dpr");
        match std::fs::create_dir_all(&standard) {
            Ok(()) => crate::console!(
                warn,
                "[WebView2] {} 不可写，改用 {}",
                portable.display(),
                standard.display()
            ),
            Err(e) => crate::console!(
                error,
                "[WebView2] {} 与 {} 都不可用（{e}），界面可能无法显示",
                portable.display(),
                standard.display()
            ),
        }
    }
}

#[cfg(not(target_os = "windows"))]
pub(crate) fn ensure_webview_data_dir(_exe_dir: &Path) {}

/// 用户目录解析：**便携优先** —— 先用 `preferred`（exe 同级目录，拷走整个文件夹就能在任何
/// 机器上用），只有它写不进去时（装在 `Program Files`、只读介质、受限沙箱……）才退回
/// 系统标准目录 `fallback`，返回真正要用的那个。
///
/// `migrate = true` 时会把 `fallback` 里已有的用户文件搬一份到 `preferred` —— 不搬的话，
/// 换了目录的用户看到的是一个空预设列表，会以为配置丢了（这比写不进去更让人困惑）。
pub(crate) fn resolve_user_dir(preferred: PathBuf, fallback: PathBuf, migrate: bool) -> PathBuf {
    if common::is_dir_writable(&preferred) {
        if migrate && preferred != fallback {
            copy_user_data(&fallback, &preferred);
        }
        return preferred;
    }
    if std::fs::create_dir_all(&fallback).is_ok() && common::is_dir_writable(&fallback) {
        // 这条要在日志器注册**之前**就出来，所以直接走 stderr（正常的目录选择是静默的）
        crate::console!(
            warn,
            "[目录] {} 不可写，改用 {}",
            preferred.display(),
            fallback.display()
        );
        return fallback;
    }
    crate::console!(
        error,
        "[目录] {} 与 {} 都不可写，设置与输出可能失败",
        preferred.display(),
        fallback.display()
    );
    fallback
}

/// 只搬「不搬就会让人以为数据丢了」的东西，且不覆盖目标已有的文件。
pub(crate) fn copy_user_data(from: &Path, to: &Path) {
    if !from.is_dir() {
        return;
    }
    for name in ["config.toml", "presets.toml", "presets.json"] {
        let (src, dst) = (from.join(name), to.join(name));
        if src.is_file() && !dst.exists() {
            let _ = std::fs::copy(&src, &dst);
        }
    }
    copy_dir_if_absent(&from.join("respack"), &respack_dest(to));
}

/// 资源包的落点：**程序目录**下的 respack（见 `common::respack_dir`），不跟着 config 走。
pub(crate) fn respack_dest(config_fallback: &Path) -> PathBuf {
    config_fallback
        .parent()
        .unwrap_or(config_fallback)
        .join("respack")
}

pub(crate) fn copy_dir_if_absent(from: &Path, to: &Path) {
    if !from.is_dir() {
        return;
    }
    let _ = std::fs::create_dir_all(to);
    let Ok(entries) = std::fs::read_dir(from) else {
        return;
    };
    for entry in entries.flatten() {
        let (src, dst) = (entry.path(), to.join(entry.file_name()));
        if src.is_dir() {
            copy_dir_if_absent(&src, &dst);
        } else if !dst.exists() {
            let _ = std::fs::copy(&src, &dst);
        }
    }
}

/// 把整个进程的任务栏标识钉成同一个 `AppUserModelID`。
///
/// 主窗口、编辑器窗口、调试窗口是同一个进程里的三个窗口，任务栏开着「合并按钮」时
/// 它们要归到同一枚图标下面。不显式设置的话，后建的窗口偶尔会被当成另一个程序的窗口
/// 单独占一格；设成同一个 ID 就没有这个问题。
#[cfg(target_os = "windows")]
pub(crate) fn set_taskbar_app_id() {
    #[link(name = "shell32")]
    extern "system" {
        fn SetCurrentProcessExplicitAppUserModelID(app_id: *const u16) -> i32;
    }

    let app_id: Vec<u16> = "DaogeMM.DPRecorder\0".encode_utf16().collect();
    // SAFETY: 传进去的是一段以 0 结尾的 UTF-16 缓冲，调用期间一直有效；
    // 返回值只是 HRESULT，失败（比如系统太老）也不影响程序继续跑。
    unsafe {
        SetCurrentProcessExplicitAppUserModelID(app_id.as_ptr());
    }
}

#[cfg(not(target_os = "windows"))]
pub(crate) fn set_taskbar_app_id() {}

/// 把记忆的窗口尺寸限制在当前显示器内：换到更小的屏幕后，上次在大屏上拉大的
/// 窗口不至于整块落在屏幕外。拿不到显示器信息时只做下限保护。
pub(crate) fn clamp_window_size(window: &tauri::WebviewWindow, width: u32, height: u32) -> (u32, u32) {
    let mut width = width.max(640);
    let mut height = height.max(360);
    if let Ok(Some(monitor)) = window.current_monitor() {
        let scale = window.scale_factor().unwrap_or(1.);
        let screen = monitor.size().to_logical::<f64>(scale);
        width = width.min((screen.width.round() as u32).max(640));
        height = height.min((screen.height.round() as u32).max(360));
    }
    (width, height)
}

/// `Resized` 连续触发时只更新内存；最大化 / 全屏的尺寸不代表「上次大小」，跳过。
pub(crate) fn remember_main_window_size(window: &tauri::Window, size: tauri::PhysicalSize<u32>) {
    if window.is_maximized().unwrap_or(false)
        || window.is_fullscreen().unwrap_or(false)
        || window.is_minimized().unwrap_or(false)
    {
        return;
    }
    let scale = window.scale_factor().unwrap_or(1.);
    let logical = size.to_logical::<f64>(scale);
    let width = logical.width.round() as u32;
    let height = logical.height.round() as u32;
    if width < 320 || height < 200 {
        return;
    }
    if let Ok(mut slot) = MAIN_WINDOW_SIZE.lock() {
        *slot = Some((width, height));
    }
}

/// 关主窗口前把尺寸落盘。最大化时用最后一次非最大化的尺寸，而不是整屏尺寸。
pub(crate) fn save_main_window_size(window: &tauri::Window) {
    let maximized = window.is_maximized().unwrap_or(false);
    let remembered = MAIN_WINDOW_SIZE.lock().ok().and_then(|it| *it);
    let size = remembered.or_else(|| {
        let size = window.inner_size().ok()?;
        let scale = window.scale_factor().unwrap_or(1.);
        let logical = size.to_logical::<f64>(scale);
        Some((logical.width.round() as u32, logical.height.round() as u32))
    });
    let Some((width, height)) = size else {
        return;
    };
    let state = common::WindowState {
        width,
        height,
        maximized,
    };
    if let Err(err) = common::save_window_state(state) {
        warn!("[窗口] 保存窗口大小失败：{}", common::error_chain(&err));
    }
}
