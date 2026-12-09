//! 打开文件夹 / 资源管理器定位 / 打开外部链接。

use super::*;

/// 打开 Windows 的「默认应用」设置页，供 `set_pez_default` 被 UserChoice 挡住时兜底。
#[tauri::command]
pub(crate) fn open_default_apps_settings() -> Result<(), InvokeError> {
    (|| {
        start_via_cmd("ms-settings:defaultapps")?;
        Ok(())
    })()
    .map_err(InvokeError::from_anyhow)
}

/// 用资源管理器打开一个**目录**。
///
/// 为什么不用 `open` crate 的 `that_detached`：目录那条路它先试 `shell_open_folder`
/// （`CoInitialize` + `ILCreateFromPathW` + `SHOpenFolderAndSelectItems`）——在 DPR 的
/// 进程里这条 COM 路线是**没反应**的（同一个环境下「打开文件」好用、「在文件夹中
/// 显示」不好用，差别就在这儿），`CoInitialize` 的返回值它也从不检查；那一步失败之后它
/// 退到 `ShellExecuteExW`，而那个调用的 `fMask` 是 0（缺 MSDN 要求的 `SEE_MASK_FLAG_NO_UI`），
/// 于是失败时由 **Windows 自己弹**一个「Windows 无法访问指定设备、路径或文件」的错误框
/// —— 「右键打不开文件夹」就是它（目录明明在、权限也够，只是这一串调用没走通）。
///
/// 实际排下来的顺序（别改动）：
///   1. 自己调 `ShellExecuteExW`，**动词留空**（系统对目录的默认动词就是打开）。这条
///      能开（「打开文件」一直好用也是同一个调用），而且是 **shell 去起进程**，不牵扯我们
///      自己的标准句柄。
///   2. `ShellExecuteExW` 的文件位换成 `explorer.exe`、参数位给目录：再给 shell 一次机会，
///      只是换个入口（万一默认动词被劫持）。
///   3. `cmd /c start "" <目录>`：**只在前两条都失败时才用，而且它可能假成功** ——
///      日志正是 `cmd /c start ok (still running after 1.5s,
///      assumed ok pid=2064)` 而文件夹根本没开，所以它绝不能排在最前面。
///
/// 不再有「自己 spawn 一个 explorer.exe」那条路：GUI 父进程的标准句柄是无效的，子进程继承
/// 过去会直接起不来（会报「explorer.exe - 应用程序无法正常启动(0xc0000142)」）。
/// 要起 explorer 就让 shell 去起（第 2 条）。
pub(crate) fn open_folder(path: &Path) -> Result<()> {
    if !path.is_dir() {
        bail!("not a directory: {}", path.display());
    }

    #[cfg(not(target_os = "windows"))]
    {
        return open::that_detached(path).map_err(|err| anyhow::anyhow!("{err}"));
    }

    #[cfg(target_os = "windows")]
    {
        let mut fails: Vec<String> = Vec::new();

        match shell_execute(None, path.as_os_str(), None) {
            Ok(()) => {
                open_log(&format!(
                    "open_folder: ShellExecuteExW(默认动词) ok {}",
                    path.display()
                ));
                return Ok(());
            }
            Err(err) => {
                let msg = format!("ShellExecuteExW(默认动词) failed: {err}");
                open_log(&format!("open_folder: {msg}"));
                fails.push(msg);
            }
        }

        match shell_execute(None, std::ffi::OsStr::new("explorer.exe"), Some(path.as_os_str())) {
            Ok(()) => {
                open_log(&format!(
                    "open_folder: ShellExecuteExW(explorer.exe) ok {}",
                    path.display()
                ));
                return Ok(());
            }
            Err(err) => {
                let msg = format!("ShellExecuteExW(explorer.exe) failed: {err}");
                open_log(&format!("open_folder: {msg}"));
                fails.push(msg);
            }
        }

        if has_cmd_special(path) {
            open_log(&format!(
                "open_folder: skip `cmd /c start`（特殊字符）{}",
                path.display()
            ));
        } else {
            match start_folder_via_cmd(path) {
                Ok(note) => {
                    // 这一条报「成功」不代表真开了（见函数注释里的日志），只当最后一道保险
                    open_log(&format!(
                        "open_folder: cmd /c start 报告成功（{note}，不代表真开了）{}",
                        path.display()
                    ));
                    return Ok(());
                }
                Err(err) => {
                    let msg = format!("cmd /c start failed: {err}");
                    open_log(&format!("open_folder: {msg}"));
                    fails.push(msg);
                }
            }
        }

        bail!("failed to open {}: {}", path.display(), fails.join(" | "))
    }
}

/// 路径里有没有 cmd 会当分隔符 / 转义符的字符。
/// Rust 给 Windows 参数加引号时只处理空格、制表和引号，裸的 `&` 之类的会被 cmd 当命令
/// 分隔符切开（重则变成注入），所以这类路径不交给 `cmd /c start`，让 `ShellExecuteExW` 去
///（那条路参数由我们自己传，没有命令行解析问题）。
#[cfg(target_os = "windows")]
pub(crate) fn has_cmd_special(path: &Path) -> bool {
    path.as_os_str()
        .to_string_lossy()
        .chars()
        .any(|c| matches!(c, '"' | '&' | '|' | '^' | '<' | '>' | '%' | '\r' | '\n'))
}

/// `cmd /c start "" <目录>`：最后一道保险。写法与 `start_via_cmd` 一致
///（`start` 的第一个参数是窗口标题，必须显式给空串，否则路径会被当成标题吃掉）。
#[cfg(target_os = "windows")]
pub(crate) fn start_folder_via_cmd(path: &Path) -> anyhow::Result<String> {
    use std::os::windows::process::CommandExt;
    let mut cmd = std::process::Command::new("cmd");
    cmd.arg("/c").arg("start").arg("").arg(path);
    cmd.stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null());
    cmd.creation_flags(0x08000000); // CREATE_NO_WINDOW：不要闪一个黑框
    run_briefly(cmd, "cmd")
}

/// 让前端打开任意目录（设置页那几个「右键 / 点文件夹图标」要在资源管理器里打开的路径）。
#[tauri::command]
pub(crate) fn open_dir(path: String) -> Result<(), InvokeError> {
    (|| {
        let path = PathBuf::from(path);
        info!("[目录] 打开文件夹 {}", path.display());
        open_folder(&path)
    })()
    .map_err(InvokeError::from_anyhow)
}

/// 在资源管理器里**选中**一个文件。
///
/// 前端原本用 `@tauri-apps/plugin-opener` 的 `revealItemInDir`：它走 COM 的
/// `ILCreateFromPathW` + `SHOpenFolderAndSelectItems`，在 DPR 的进程里失败
///（「打开文件」好用、「在文件夹中显示」没反应，差别就在这条 COM 路线上）。
/// 这里把 `explorer.exe /select,...` **交给 shell 去起**（`ShellExecuteExW` 的文件位是
/// `explorer.exe`）：进程由资源管理器创建，一点也不继承我们这边的标准句柄，也就没有
/// 0xc0000142 那一类毛病。失败（或没能选中）就退到「至少把所在目录打开」。
pub(crate) fn reveal_path(path: &Path) -> Result<()> {
    if !path.exists() {
        bail!("not found: {}", path.display());
    }

    #[cfg(target_os = "windows")]
    {
        // `/select,"<路径>"` 是资源管理器认的写法；整串塞进 ShellExecuteExW 的参数位，让
        // shell 去按它自己的规矩解释引号（我们自己拼命令行反而会踩转义问题）。
        let params = {
            let mut params = std::ffi::OsString::from("/select,\"");
            params.push(path.as_os_str());
            params.push("\"");
            params
        };
        match shell_execute(None, std::ffi::OsStr::new("explorer.exe"), Some(&params)) {
            Ok(()) => {
                open_log(&format!("reveal_path: select ok {}", path.display()));
                return Ok(());
            }
            Err(err) => {
                open_log(&format!(
                    "reveal_path: select failed ({err}) {}，退到打开所在目录",
                    path.display()
                ));
            }
        }
    }

    match path.parent() {
        Some(parent) => open_folder(parent),
        None => bail!("no parent directory: {}", path.display()),
    }
}

/// 让前端「在文件夹中显示」某个文件（任务页 / 批量页 / 设置页那个文件夹图标）。
#[tauri::command]
pub(crate) fn reveal_in_dir(path: String) -> Result<(), InvokeError> {
    (|| {
        let path = PathBuf::from(path);
        info!("[目录] 在文件夹中定位 {}", path.display());
        reveal_path(&path)
    })()
    .map_err(InvokeError::from_anyhow)
}

#[tauri::command]
pub(crate) fn open_output_folder() -> Result<(), InvokeError> {
    (|| {
        let path = get_output_dir()?;
        // 目录可能还没建出来（配置里指了个还没建的目录，或者程序目录下的 output/ 从来没写过东西）：
        // 先按「输出目录」的规矩建出来，explorer 打不开不存在的目录。
        common::test_output_dir(path.clone())?;
        info!("[输出] 打开输出文件夹 {}", path.display());
        open_folder(&path)?;
        Ok(())
    })()
    .map_err(InvokeError::from_anyhow)
}

/// 用系统默认浏览器打开一个外部链接（`http` / `https` / `mailto`）。
///
/// 为什么不用 `tauri-plugin-opener` 的 `openUrl`：它最终走 `open` crate 的
/// `that_detached`，在 Windows 上用 `ShellExecuteExW` 时 `fMask` 保持 0，缺了 MSDN
/// 要求的 `SEE_MASK_NOASYNC`（「调用线程没有消息循环时必须指定这个 flag」）。
/// Tauri 的命令线程没有消息泵、invoke 又立刻返回，于是启动请求被**静默丢弃**：
/// 不报错、浏览器也不出来（就是「点击链接无法唤醒浏览器」那个毛病）。
/// 对照：同一个 crate 打开**目录**走的是 `shell_open_folder`（`CoInitialize` +
/// `SHOpenFolderAndSelectItems`），所以「打开输出文件夹」一直是好的。
///
/// 直接打开失败后，几条路依次试、每条都记日志：
///   1. `cmd /c start "" <url>`（**主路**，它确实能把请求送到 Edge）；
///   2. 自己调 `ShellExecuteExW` 并显式带上 `SEE_MASK_NOASYNC`（见下）；
///   3. `rundll32 url.dll,FileProtocolHandler <url>`。
/// 三条都起不来才把错误回给前端（红色 toast）。日志写在
/// `<exe 目录>/tmp/dpr-open-external.log`，排查「点了打不开」时先看这个文件。
///
/// **坑**：从 `DPRecorder.exe` 里调 `ShellExecuteExW` 会**返回 TRUE 却什么都
/// 不发生**（日志里连着十来次 `ShellExecuteExW: ok`，而 Edge 的 User Data 一个字节都没动、
/// `msedge.exe` 进程数始终是 0）。所以它只能当兜底，绝不能放在 `cmd /c start` 前面 —— 放前面
/// 时它那句「成功」会直接把后面的路全部吃掉，用户看到的就是「点了没反应」。
#[tauri::command]
pub(crate) fn open_external(url: String) -> Result<(), InvokeError> {
    (|| {
        let lower = url.to_ascii_lowercase();
        let allowed = lower.starts_with("http://")
            || lower.starts_with("https://")
            || lower.starts_with("mailto:");
        // cmd 会解析这些字符，URL 里出现就拒绝，避免命令行注入。
        // `&` 不在其中：带查询参数的链接（GitHub 的 issue 预填）本来就含 `&`，
        // 这类链接改走不走 cmd 的那两条路（见下面的 launchers）。
        let risky = url
            .chars()
            .any(|c| matches!(c, '"' | '|' | '^' | '<' | '>' | '\r' | '\n'));
        if !allowed || risky {
            open_log(&format!("refused url={url}"));
            bail!("refused to open url: {}", url);
        }
        info!("[目录] 打开外部链接 {}", url);
        open_log(&format!("--- open_external url={url}"));

        let mut fails: Vec<String> = Vec::new();

        // `cmd /c start` 是主路，但它会把 URL 里的 `&` 当成命令分隔符 —— 带参数的长链接
        // 直接交给 cmd 只会在第一个 `&` 处断掉。这种链接先用 rundll32（URL 作为独立参数
        // 交给系统），再退到 ShellExecuteExW，两条都不经过 cmd 的解析。
        let launchers: &[&str] = if url.contains('&') {
            &["rundll32", "shell"]
        } else {
            &["cmd", "shell", "rundll32"]
        };
        for launcher in launchers {
            let result: anyhow::Result<String> = match *launcher {
                "cmd" => start_via_cmd(&url),
                "rundll32" => start_via_rundll32(&url),
                _ => shell_execute(None, std::ffi::OsStr::new(&url), None)
                    .map(|()| "ShellExecuteExW ok".to_owned()),
            };
            match result {
                Ok(note) => {
                    open_log(&format!("{launcher}: {note}"));
                    return Ok(());
                }
                Err(err) => {
                    let msg = format!("{launcher} failed: {err}");
                    open_log(&msg);
                    fails.push(msg);
                }
            }
        }

        open_log(&format!("all failed: {}", fails.join(" | ")));
        bail!("failed to open {}: {}", url, fails.join(" | "))
    })()
    .map_err(InvokeError::from_anyhow)
}

/// 自己调 `ShellExecuteExW`，并显式带上 MSDN 要求的 `SEE_MASK_NOASYNC`
///（「调用线程没有消息循环时必须指定这个 flag」）与 `SEE_MASK_FLAG_NO_UI`（失败时别让
/// Windows 自己弹框），这正是 `open` crate 缺的那一步。失败时用 `GetLastError` 拿到原因，
/// 能一路冒到前端的 toast 上。
///
/// `verb` / `params` 都可以留空（空动词 = 系统默认动词，打开目录就是它）。调用方
/// （`open_folder` / `reveal_path` / `open_external`）都把它当**兜底**：它
/// 从 `DPRecorder.exe` 调可能返回 TRUE 却什么都不发生（原因未查明，可能是这个进程/线程没有 shell
/// 需要的 COM 环境），所以每条路里它都排在 `cmd /c start` 后面。
#[cfg(target_os = "windows")]
pub(crate) fn shell_execute(
    verb: Option<&str>,
    file: &std::ffi::OsStr,
    params: Option<&std::ffi::OsStr>,
) -> anyhow::Result<()> {
    use std::os::windows::ffi::OsStrExt;
    use winapi::um::shellapi::{
        ShellExecuteExW, SEE_MASK_FLAG_NO_UI, SEE_MASK_NOASYNC, SHELLEXECUTEINFOW,
    };
    use winapi::um::winuser::SW_SHOWNORMAL;

    let wide = |text: &std::ffi::OsStr| -> Vec<u16> {
        text.encode_wide().chain(std::iter::once(0)).collect()
    };
    let verb_wide = verb.map(|v| wide(std::ffi::OsStr::new(v)));
    let file_wide = wide(file);
    let params_wide = params.map(|p| wide(p));
    // SAFETY：`SHELLEXECUTEINFOW` 全零就是合法初值（cbSize/fMask/lpFile/nShow 随后填齐，
    // 其余句柄字段保持 null），三个宽字符串缓冲区都活到调用结束。
    let mut info: SHELLEXECUTEINFOW = unsafe { std::mem::zeroed() };
    info.cbSize = std::mem::size_of::<SHELLEXECUTEINFOW>() as u32;
    info.fMask = SEE_MASK_NOASYNC | SEE_MASK_FLAG_NO_UI;
    info.lpVerb = verb_wide.as_ref().map_or(std::ptr::null(), |v| v.as_ptr());
    info.lpFile = file_wide.as_ptr();
    info.lpParameters = params_wide.as_ref().map_or(std::ptr::null(), |v| v.as_ptr());
    info.nShow = SW_SHOWNORMAL;
    let ok = unsafe { ShellExecuteExW(&mut info) };
    if ok == 0 {
        bail!("{}", std::io::Error::last_os_error());
    }
    Ok(())
}

/// `cmd /c start "" <url>`：**主路**。cmd 有自己的消息泵，`start` 按系统关联唤起默认浏览器。
/// 命令行照平时那样传参数即可（Rust 会把那个空串转义成 `""`，这条命令确实把请求送到了
/// Edge，别改成 `raw_arg` 手拼——那是没验证过的写法）。
pub(crate) fn start_via_cmd(url: &str) -> anyhow::Result<String> {
    use std::os::windows::process::CommandExt;
    let mut cmd = std::process::Command::new("cmd");
    // `start` 的第一个参数是窗口标题，必须显式给一个空串，否则 URL 会被当成标题
    cmd.arg("/c").arg("start").arg("").arg(url);
    cmd.stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null());
    cmd.creation_flags(0x08000000); // CREATE_NO_WINDOW：不要闪一个黑框
    run_briefly(cmd, "cmd")
}

/// `rundll32 url.dll,FileProtocolHandler <url>`：最老牌的「用系统默认程序打开」路子。
pub(crate) fn start_via_rundll32(url: &str) -> anyhow::Result<String> {
    use std::os::windows::process::CommandExt;
    let mut cmd = std::process::Command::new("rundll32");
    cmd.arg("url.dll,FileProtocolHandler").arg(url);
    cmd.stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null());
    cmd.creation_flags(0x08000000);
    run_briefly(cmd, "rundll32")
}

/// 起一个「只是去把活交给系统」的进程，最多等 1.5 秒看它自己退不退；超时说明它还在
/// 干活（也可能已经把活交出去了），当成成功，别把用户卡在这儿。
pub(crate) fn run_briefly(mut cmd: std::process::Command, what: &str) -> anyhow::Result<String> {
    let mut child = cmd.spawn().with_context(|| format!("spawn {what}"))?;
    let pid = child.id();
    let deadline = std::time::Instant::now() + std::time::Duration::from_millis(1500);
    loop {
        match child.try_wait() {
            Ok(Some(status)) if status.success() => return Ok(format!("exit=0 pid={pid}")),
            Ok(Some(status)) => bail!("exit={:?} pid={pid}", status.code()),
            Ok(None) => {}
            Err(err) => bail!("try_wait: {err} pid={pid}"),
        }
        if std::time::Instant::now() >= deadline {
            let _ = child.kill();
            return Ok(format!("still running after 1.5s, assumed ok pid={pid}"));
        }
        std::thread::sleep(std::time::Duration::from_millis(25));
    }
}

/// 打开链接的排障日志：`<exe 目录>/tmp/dpr-open-external.log`（写不进去就退到系统临时目录）。
/// 只用来排查「点了没反应」，所以失败一律静默。
pub(crate) fn open_log(line: &str) {
    use std::io::Write;
    let stamp = chrono::Local::now().format("%Y-%m-%d %H:%M:%S");
    let dir = std::env::current_exe()
        .ok()
        .and_then(|p| p.parent().map(std::path::Path::to_path_buf))
        .map(|d| d.join("tmp"))
        .filter(|d| std::fs::create_dir_all(d).is_ok())
        .unwrap_or_else(std::env::temp_dir);
    if let Ok(mut file) = std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(dir.join("dpr-open-external.log"))
    {
        let _ = writeln!(file, "[{stamp}] {line}");
    }
}