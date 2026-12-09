//! 失败诊断：把「这次为什么失败」连同环境信息写成一份能直接发给开发者看的文件。
//!
//! 渲染分两层进程：界面这一层起 `DPRecorder.exe render` 子进程，子进程再起 ffmpeg。
//! 子进程崩在原生层（显卡驱动、OpenGL 上下文、编码器 DLL）时一行错误都留不下，父进程只拿到
//! 一个退出码 —— 用户能贴过来的往往只有 `Child process exited abnormally (-2147024809)` 这一句，
//! 看不出机器、显卡、编码器、ffmpeg 是哪一份。所以两处失败收尾都留一份报告：退出码解释、
//! 系统 / 显卡 / ffmpeg 版本、这次的渲染参数、子进程最后那段输出，全写在同一个文件里。

use std::{
    path::{Path, PathBuf},
    process::Stdio,
    time::{Duration, Instant},
};

/// 常见进程退出码的解释（Windows 的 NTSTATUS / HRESULT 截到低 32 位）。
///
/// 这些码都不是我们自己的 `exit(1)`，而是原生层直接结束进程时留下的：看码能猜到方向
/// （显卡驱动 / 内存 / 缺 DLL / 栈溢出），比只看到一个负数有用。
pub fn describe_exit_code(code: i32) -> Option<&'static str> {
    Some(match code as u32 {
        0x8000_0003 => "BREAKPOINT：断点或主动中断",
        0x8000_0005 => "E_ACCESSDENIED：拒绝访问",
        0x8007_0005 => "HRESULT_FROM_WIN32(拒绝访问)：权限不足",
        0x8007_0057 => "E_INVALIDARG：参数错误，常见于显卡驱动或 OpenGL 上下文创建失败",
        0xC000_0005 => "ACCESS_VIOLATION：访问冲突（空指针或野指针）",
        0xC000_0006 => "IN_PAGE_ERROR：内存页读不出来（内存或显存有问题）",
        0xC000_0008 => "INVALID_HANDLE：句柄无效",
        0xC000_001D => "ILLEGAL_INSTRUCTION：非法指令（CPU 指令集不支持或代码损坏）",
        0xC000_0028 => "BAD_STACK：栈指针越界",
        0xC000_0094 => "INTEGER_DIVIDE_BY_ZERO：整数除以零",
        0xC000_0096 => "PRIVILEGED_INSTRUCTION：执行了特权指令",
        0xC000_00FD => "STACK_OVERFLOW：栈溢出（多半是无限递归）",
        0xC000_0135 => "DLL_NOT_FOUND：缺少依赖的 DLL",
        0xC000_0139 => "ENTRYPOINT_NOT_FOUND：DLL 版本对不上（缺导出函数）",
        0xC000_0142 => "DLL_INIT_FAILED：DLL 初始化失败",
        0xC000_0374 => "HEAP_CORRUPTION：堆被写坏",
        0xC000_0409 => "STACK_BUFFER_OVERRUN：栈缓冲被越界写坏（fail-fast）",
        0xC000_041D => "FATAL_USER_CALLBACK_EXCEPTION：窗口回调里抛出的异常没被接住",
        0xE06D_7363 => "未捕获的 C++ 异常（MSVC throw）",
        0xFFFF_FFFF => "进程以 -1 退出（部分驱动与库用这个值表示失败）",
        _ => return None,
    })
}

/// 把退出码拼成「数字 = 十六进制（解释）」，解释查不到时只给数字与十六进制。
pub fn format_exit_code(code: i32) -> String {
    match describe_exit_code(code) {
        Some(hint) => format!("{code} = 0x{:08X}（{hint}）", code as u32),
        None => format!("{code} = 0x{:08X}", code as u32),
    }
}

/// 从输出里认出来的一条「这大概率是什么问题」。
pub struct LogHint {
    /// 触发这条提示的那一行原文（截到 180 字符，别让一整行太长的命令把面板撑爆）
    pub line: String,
    /// 一句解释 + 该怎么办
    pub hint: &'static str,
}

/// 从渲染进程 / ffmpeg 的输出里认出常见的失败原因。
///
/// ffmpeg 的错误是英文、还常只报一句 `Invalid argument`，用户整段贴过来时没人能一眼看懂；
/// 这里把能认出来的几类（显卡编码器、编码器参数、磁盘、权限、ffmpeg 版本、空输入……）
/// 翻成「为什么会这样 + 怎么办」，在失败面板里顶到最前面。
///
/// 同一条提示只出一次（ffmpeg 常把同一句刷好几遍），最多返回 `RULES` 那么几条。
pub fn explain_log(text: &str) -> Vec<LogHint> {
    const RULES: &[(&[&str], &str)] = &[
        (
            &[
                "cannot load nvcuda.dll",
                "unknown encoder",
                "encoder not found",
                "no such encoder",
                "cannot load libcuda",
            ],
            "显卡编码器不可用：改用 libx264，或更新显卡驱动 / 换完整版 ffmpeg",
        ),
        (
            &[
                "error while opening encoder",
                "initializeencoder failed",
                "error initializing output stream",
            ],
            "编码器拒绝参数：试试 1920x1080 与 yuv420p，或更新显卡驱动",
        ),
        (
            &["no space left on device", "not enough space", "disk full"],
            "磁盘满了：清理输出分区，或换输出目录",
        ),
        (
            &["permission denied", "access is denied"],
            "文件被占用或目录只读：关掉播放器 / 预览后重试",
        ),
        (
            &[
                "no such filter",
                "option not found",
                "unrecognized option",
                "unknown option",
            ],
            "ffmpeg 太旧或非完整版：换 5.0 以上的完整版",
        ),
        (
            &["output file is empty, nothing was encoded"],
            "有输入是空的：多半是结尾曲起点晚于视频，上面几行会点名是哪一路",
        ),
        (
            &["invalid argument", "invalid data found when processing input"],
            "输入文件无效：按命令里的 -i 路径逐个查，0 字节或损坏",
        ),
        (
            &[
                "no such file or directory",
                "cannot open output file",
                "error opening output file",
            ],
            "输出路径不可用：输出目录不存在或不可写",
        ),
        (
            &["moov atom not found", "failed to open segment", "item not found"],
            "文件被截断：上次渲染中途断过，重渲一遍",
        ),
        (
            &["cannot allocate memory", "out of memory"],
            "内存不足：关掉别的程序，或降分辨率 / 帧率",
        ),
        (
            &["broken pipe"],
            "ffmpeg 已退出，程序还在写帧：原因在上面那条 ffmpeg 报错里",
        ),
        (
            &["conversion failed", "error reinitializing filters"],
            "滤镜收到的格式不对，上面几行会点名是哪个",
        ),
    ];

    let mut out: Vec<LogHint> = Vec::new();
    for line in text.lines() {
        let line = line.trim();
        if line.is_empty() {
            continue;
        }
        let lower = line.to_ascii_lowercase();
        for (needles, hint) in RULES {
            if out.iter().any(|item| item.hint == *hint) {
                continue;
            }
            if needles.iter().any(|needle| lower.contains(needle)) {
                out.push(LogHint {
                    line: truncate_chars(line, 180),
                    hint,
                });
                break;
            }
        }
    }
    out
}

/// 截断到 `max` 个字符，超了就补省略号（按字符算，中文与路径都不算错）。
fn truncate_chars(text: &str, max: usize) -> String {
    if text.chars().count() <= max {
        return text.to_owned();
    }
    let mut out: String = text.chars().take(max).collect();
    out.push('…');
    out
}

/// 报告标题里的谱面标识：文件名去掉扩展名、空格换成 `_`，太长就截短。
///
/// 报告文件名形如 `2026-12-09_22-35-00_render-failed_OMG.DopameavsEzEn.0.IN.txt`，
/// 一眼能看出是哪个谱面出的问题，不用打开文件。
pub fn chart_tag(path: &Path) -> String {
    let stem = path
        .file_stem()
        .map(|stem| stem.to_string_lossy().into_owned())
        .unwrap_or_default();
    let mut tag = stem.replace(' ', "_");
    if tag.chars().count() > 60 {
        tag = tag.chars().take(60).collect();
    }
    tag
}

/// 写一份报告，返回文件所在路径；写不出来就返回 `None`。
///
/// 报告写到日志目录（`<程序目录>/logs`），文件名是「日期_时间_内容」：同一秒里父子两个进程
/// 各写一份时加序号，不互相覆盖。写不出来不算错：它只是给人看的附件，不能再把这次的错误盖掉。
pub fn write_report(title: &str, sections: &[(&str, &str)]) -> Option<PathBuf> {
    let dir = crate::common::logs_dir().ok()?;
    let now = chrono::Local::now();
    let stamp = now.format("%Y-%m-%d_%H-%M-%S").to_string();
    let name = sanitize_name(title);
    let mut path = dir.join(format!("{stamp}_{name}.txt"));
    let mut seq = 2;
    while path.exists() {
        path = dir.join(format!("{stamp}_{name}_{seq}.txt"));
        seq += 1;
    }

    let mut text = format!(
        "DPRecorder 报告\n时间：{}\n类型：{title}\n",
        now.format("%Y-%m-%d %H:%M:%S")
    );
    for (key, value) in environment() {
        text.push_str(&format!("{key}：{value}\n"));
    }
    for (key, value) in sections {
        let value = value.trim_end();
        if value.is_empty() {
            continue;
        }
        text.push_str(&format!("\n---- {key} ----\n{value}\n"));
    }
    text.push_str("\n（程序自动写出，整份发给开发者即可）\n");
    std::fs::write(&path, text).ok()?;
    Some(path)
}

/// 把报告标题变成文件名能用的样子：去掉 Windows 不允许的字符，太长就截断。
fn sanitize_name(title: &str) -> String {
    let mut out: String = title
        .chars()
        .map(|c| {
            if matches!(c, '<' | '>' | ':' | '"' | '/' | '\\' | '|' | '?' | '*' | '\n' | '\r') {
                '_'
            } else {
                c
            }
        })
        .collect();
    out = out.trim().to_owned();
    if out.chars().count() > 40 {
        out = out.chars().take(40).collect();
    }
    if out.is_empty() {
        "报告".to_owned()
    } else {
        out
    }
}

/// 报告开头那几行「这台机器是什么样」。诊断页也直接用它，成功时也能导出。
pub(crate) fn environment() -> Vec<(&'static str, String)> {
    let mut out: Vec<(&'static str, String)> = Vec::new();
    out.push(("程序", format!("DPRecorder {}", env!("CARGO_PKG_VERSION"))));
    out.push((
        "程序路径",
        std::env::current_exe()
            .map(|path| path.display().to_string())
            .unwrap_or_default(),
    ));
    out.push(("启动参数", {
        let args = std::env::args().skip(1).collect::<Vec<_>>().join(" ");
        if args.is_empty() { "（无）".to_owned() } else { args }
    }));
    out.push(("系统", system_line()));
    if let Some(cpu) = cpu_info() {
        out.push(("CPU", cpu));
    }
    if let Some(memory) = memory_info() {
        out.push(("内存", memory));
    }
    if let Some(gpu) = gpu_info() {
        out.push(("显卡", gpu));
    }
    if let Some(ffmpeg) = ffmpeg_info() {
        out.push(("ffmpeg", ffmpeg));
    }
    out.push((
        "日志目录",
        crate::common::logs_dir()
            .map(|dir| dir.display().to_string())
            .unwrap_or_default(),
    ));
    out
}

/// 「系统」这一行：`Windows 10.0.19045.5737（64 位）`。版本号取不到时只写系统名。
fn system_line() -> String {
    let version = os_version();
    if version.is_empty() {
        format!("{}（{} 位）", std::env::consts::OS, usize::BITS)
    } else {
        format!("Windows {version}（{} 位）", usize::BITS)
    }
}

/// 系统版本号（`10.0.22631.4317` 这种）。取不到就留空，不值得为它加依赖。
#[cfg(target_os = "windows")]
fn os_version() -> String {
    let Some(text) = run_capture("cmd", &["/C", "ver"], Duration::from_secs(4)) else {
        return String::new();
    };
    version_token(&text)
}

#[cfg(not(target_os = "windows"))]
fn os_version() -> String {
    String::new()
}

/// 从一段随系统语言变化的文本里取出第一个版本号。
///
/// `ver` 的输出形如「Microsoft Windows [版本 10.0.19045.5737]」，按固定英文词去切会在中文系统上
/// 留下整段乱码；版本号本身永远是 ASCII 数字与点，只认这个形状最稳。
fn version_token(text: &str) -> String {
    let mut runs: Vec<String> = Vec::new();
    let mut current = String::new();
    for c in text.chars() {
        if c.is_ascii_digit() || c == '.' {
            current.push(c);
            continue;
        }
        if !current.is_empty() {
            runs.push(std::mem::take(&mut current));
        }
    }
    if !current.is_empty() {
        runs.push(current);
    }
    // 「10.0.19045.5737」有三个点，优先；「5.0」「x64」这类退而求其次
    runs.iter()
        .find(|run| dot_count(run) >= 2 && !run.ends_with('.'))
        .or_else(|| runs.iter().find(|run| dot_count(run) >= 1 && !run.ends_with('.')))
        .cloned()
        .unwrap_or_default()
}

fn dot_count(text: &str) -> usize {
    text.matches('.').count()
}

/// CPU 型号与核心数：崩溃落在「哪颗 CPU、几个核」上时（指令集不支持、线程池打满）能省一轮来回。
#[cfg(target_os = "windows")]
fn cpu_info() -> Option<String> {
    const TIMEOUT: Duration = Duration::from_secs(5);
    let query = "Get-CimInstance Win32_Processor | Select-Object -First 1 | ForEach-Object { $_.Name + '|' + $_.NumberOfCores + '|' + $_.NumberOfLogicalProcessors }";
    if let Some(text) = run_capture(
        "powershell",
        &["-NoProfile", "-NonInteractive", "-Command", query],
        TIMEOUT,
    ) {
        let mut parts = text.lines().next().unwrap_or("").trim().split('|');
        let name = parts.next().map(str::trim).unwrap_or("").to_owned();
        if !name.is_empty() {
            let cores = parts.next().map(str::trim).unwrap_or("");
            let threads = parts.next().map(str::trim).unwrap_or("");
            return Some(if cores.is_empty() {
                name
            } else {
                format!("{name}（{cores} 核 {threads} 线程）")
            });
        }
    }
    let text = run_capture("wmic", &["cpu", "get", "name"], TIMEOUT)?;
    let names: Vec<&str> = text
        .lines()
        .map(str::trim)
        .filter(|line| !line.is_empty() && !line.eq_ignore_ascii_case("name"))
        .collect();
    if names.is_empty() {
        None
    } else {
        Some(names.join(" / "))
    }
}

#[cfg(not(target_os = "windows"))]
fn cpu_info() -> Option<String> {
    None
}

/// 物理内存总量：显存 / 内存不够时 NVENC 与 OpenGL 会以各种看不出原因的方式失败。
#[cfg(target_os = "windows")]
fn memory_info() -> Option<String> {
    let query = "(Get-CimInstance Win32_ComputerSystem).TotalPhysicalMemory";
    let text = run_capture(
        "powershell",
        &["-NoProfile", "-NonInteractive", "-Command", query],
        Duration::from_secs(5),
    )?;
    let bytes: u64 = text.trim().parse().ok()?;
    if bytes == 0 {
        return None;
    }
    Some(format!("{:.1} GB", bytes as f64 / 1024.0 / 1024.0 / 1024.0))
}

#[cfg(not(target_os = "windows"))]
fn memory_info() -> Option<String> {
    None
}

/// 显卡型号与驱动版本：报告里最该有的一行。
///
/// 「Microsoft Basic Display Adapter」说明显卡驱动根本没装，双显卡机器则要知道程序落在哪一块上。
/// `wmic` 在 Win11 24H2 之后被移除，所以先问 PowerShell 的 CIM（顺带拿到驱动版本），
/// 问不到再退回 `wmic`（只要型号）。
#[cfg(target_os = "windows")]
fn gpu_info() -> Option<String> {
    const TIMEOUT: Duration = Duration::from_secs(5);
    let query = "Get-CimInstance Win32_VideoController | ForEach-Object { $_.Name + '|' + $_.DriverVersion }";
    if let Some(text) = run_capture(
        "powershell",
        &["-NoProfile", "-NonInteractive", "-Command", query],
        TIMEOUT,
    ) {
        let adapters: Vec<String> = text
            .lines()
            .filter_map(|line| {
                let (name, driver) = line.split_once('|').unwrap_or((line, ""));
                let name = name.trim();
                if name.is_empty() {
                    return None;
                }
                let driver = driver.trim();
                Some(if driver.is_empty() {
                    name.to_owned()
                } else {
                    format!("{name}（驱动 {driver}）")
                })
            })
            .collect();
        if !adapters.is_empty() {
            return Some(adapters.join(" / "));
        }
    }
    let text = run_capture(
        "wmic",
        &["path", "win32_VideoController", "get", "name"],
        TIMEOUT,
    )?;
    // `wmic` 的表头就是 `Name`，去掉它
    let names: Vec<&str> = text
        .lines()
        .map(str::trim)
        .filter(|line| !line.is_empty() && !line.eq_ignore_ascii_case("name"))
        .collect();
    if names.is_empty() {
        None
    } else {
        Some(names.join(" / "))
    }
}

#[cfg(not(target_os = "windows"))]
fn gpu_info() -> Option<String> {
    None
}

/// ffmpeg 的路径与版本：`-thread_queue_size` 这类选项落在哪一段、`rubberband` 在不在，
/// 都跟着 ffmpeg 版本变；换一份 ffmpeg 就可能换一种表现，所以必须记下来。
fn ffmpeg_info() -> Option<String> {
    let path = crate::render::find_ffmpeg().ok().flatten()?;
    let version = run_capture(&path, &["-version"], Duration::from_secs(5))
        .and_then(|text| text.lines().next().map(|line| line.trim().to_owned()))
        .map(|line| {
            // 「ffmpeg version N-… Copyright (c) …」后面那段版权声明不必留在报告里
            match line.find(" Copyright") {
                Some(cut) => line[..cut].trim_end().to_owned(),
                None => line,
            }
        })
        .unwrap_or_else(|| "读不出 -version 的输出".to_owned());
    Some(format!("{path}\n  {version}"))
}

/// 已安装的 WebView2 运行时版本：界面白屏 / 打不开时最该先看的一条
/// （程序界面就是它渲染的，版本太老或没装，前端代码一行都不会跑）。
#[cfg(target_os = "windows")]
pub fn webview2_version() -> Option<String> {
    const CLIENT: &str = "{F3017226-FE2A-4295-8BDF-00C3A9A7E4C5}";
    for key in [
        format!("HKLM\\SOFTWARE\\WOW6432Node\\Microsoft\\EdgeUpdate\\Clients\\{CLIENT}"),
        format!("HKCU\\Software\\Microsoft\\EdgeUpdate\\Clients\\{CLIENT}"),
    ] {
        let Some(text) = run_capture("reg", &["query", &key, "/v", "pv"], Duration::from_secs(4))
        else {
            continue;
        };
        // 输出形如 `    pv    REG_SZ    120.0.2210.91`，取那个像版本号的词
        if let Some(version) = text.split_whitespace().find(|part| {
            part.starts_with(|c: char| c.is_ascii_digit()) && part.contains('.')
        }) {
            return Some(version.to_owned());
        }
    }
    None
}

#[cfg(not(target_os = "windows"))]
pub fn webview2_version() -> Option<String> {
    None
}

/// 某个路径所在分区的剩余空间（字节）；路径不在本地盘（UNC）/ 问不到时返回 `None`。
#[cfg(target_os = "windows")]
pub fn free_space(path: &Path) -> Option<u64> {
    let text = path.to_string_lossy();
    let mut chars = text.chars();
    let letter = chars.next()?;
    if !letter.is_ascii_alphabetic() || chars.next() != Some(':') {
        return None;
    }
    let query = format!(
        "Get-CimInstance Win32_LogicalDisk -Filter \"DeviceID='{letter}:'\" | Select-Object -ExpandProperty FreeSpace"
    );
    let text = run_capture(
        "powershell",
        &["-NoProfile", "-NonInteractive", "-Command", &query],
        Duration::from_secs(5),
    )?;
    text.trim().lines().next()?.trim().parse::<u64>().ok()
}

#[cfg(not(target_os = "windows"))]
pub fn free_space(_path: &Path) -> Option<u64> {
    None
}

/// 把字节数写成 `1.5 GB` 这种给人看的写法。
pub fn format_bytes(bytes: u64) -> String {
    const UNITS: [&str; 4] = ["B", "KB", "MB", "GB"];
    let mut value = bytes as f64;
    let mut unit = 0;
    while value >= 1024.0 && unit + 1 < UNITS.len() {
        value /= 1024.0;
        unit += 1;
    }
    if unit == 0 {
        format!("{bytes} B")
    } else {
        format!("{value:.1} {}", UNITS[unit])
    }
}

/// 跑一条外部命令并把 stdout 抓回来，最多等 `timeout`。
///
/// 只用在报告 / 诊断上：这些信息全部取自系统，任何一条问不到都只是少一行，不能因为某个
/// 命令卡住把失败收尾也拖住 —— 超时就直接杀掉。`render::ffmpeg_version` 也用它问版本号。
pub(crate) fn run_capture(program: &str, args: &[&str], timeout: Duration) -> Option<String> {
    // 这里用**标准库**的 `Command`：`crate::cmd_hidden` 给的是 tokio 的实现，返回的 stdout
    // 是 `ChildStdout` 而不是 `std::io::Read`；而报告要在同步上下文里写（panic 钩子里不能 await）。
    let mut command = std::process::Command::new(program);
    #[cfg(target_os = "windows")]
    {
        // 与 `cmd_hidden` 同一个标志：别给这些探测命令弹黑框
        use std::os::windows::process::CommandExt;
        command.creation_flags(0x08000000);
    }
    let mut child = command
        .args(args)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .ok()?;
    let mut stdout = child.stdout.take()?;
    // 读管道必须与「等进程退出」并行：命令输出超过管道缓冲时子进程会卡在写上，
    // 这时候还只顾着 try_wait 就会一直等到超时、把本来能拿到的信息白丢掉。
    let reader = std::thread::spawn(move || {
        let mut bytes = Vec::new();
        let _ = std::io::Read::read_to_end(&mut stdout, &mut bytes);
        String::from_utf8_lossy(&bytes).into_owned()
    });
    let started = Instant::now();
    loop {
        match child.try_wait() {
            Ok(Some(_)) => break,
            Ok(None) if started.elapsed() > timeout => {
                let _ = child.kill();
                let _ = child.wait();
                // 杀掉之后读线程会立刻读到 EOF，这个 join 不会卡住
                let _ = reader.join();
                return None;
            }
            Ok(None) => std::thread::sleep(Duration::from_millis(20)),
            Err(_) => {
                let _ = reader.join();
                return None;
            }
        }
    }
    let text = reader.join().ok()?.trim().to_owned();
    if text.is_empty() {
        None
    } else {
        Some(text)
    }
}

/// 取文本末尾的若干行（报告里附子进程输出时用：控制台日志可能有上万行）。
pub fn tail_lines(text: &str, max: usize) -> String {
    let lines: Vec<&str> = text.lines().collect();
    if lines.len() <= max {
        return text.to_owned();
    }
    let skipped = lines.len() - max;
    format!(
        "（前 {skipped} 行省略）\n{}",
        lines[skipped..].join("\n")
    )
}

/// 装一个 panic 钩子：Rust 侧崩溃时留下位置与回溯，并写上「[崩溃]」标记。
///
/// 默认钩子只往 stderr 打一行 `thread 'main' panicked at ...`，在「输出」面板里混在一堆正常
/// 日志中间，很容易被当成普通提示；这里额外带上强制捕获的回溯、并往日志文件里写一份。
/// 不再调默认钩子，否则同一段话会打两遍。
pub fn install_panic_hook() {
    std::panic::set_hook(Box::new(|info| {
        let backtrace = std::backtrace::Backtrace::force_capture();
        crate::console!(error, "[崩溃] {info}");
        crate::console!(error, "{backtrace}");
        crate::common::log_line(&format!("[崩溃] {info}"));
        crate::common::log_line(&backtrace.to_string());
    }));
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 用户实测报过的那段：结尾曲是空 wav，ffmpeg 一路「Output file is empty」退到 -2147024809。
    #[test]
    fn explain_log_recognizes_empty_audio_input() {
        let text = "[af#0:0 @ 000001] No filtered frames for output stream, trying to initialize anyway.\n\
                    [out#0/wav @ 000001] Output file is empty, nothing was encoded(check -ss / -t / -frames parameters if used)";
        let hints = explain_log(text);
        assert!(
            hints.iter().any(|hint| hint.hint.contains("有输入是空的")),
            "empty-input 规则没命中：{}",
            hints
                .iter()
                .map(|hint| hint.hint)
                .collect::<Vec<_>>()
                .join(" | ")
        );
    }

    /// ffmpeg 常把同一句刷好几遍，面板里只该出现一条。
    #[test]
    fn explain_log_dedups_repeated_lines() {
        let text = "Error: no space left on device\nError: no space left on device";
        assert_eq!(explain_log(text).len(), 1);
    }

    /// 干净输出不该硬凑出提示。
    #[test]
    fn explain_log_quiet_on_clean_log() {
        assert!(explain_log("[谱面] 时长 175.47s，共 10528 帧\n[编码器] 选用 libx264").is_empty());
    }

    /// 中文系统的 `ver` 输出里夹着「版本」两个字，只该留下 ASCII 版本号。
    #[test]
    fn version_token_survives_localized_ver() {
        assert_eq!(
            version_token("Microsoft Windows [版本 10.0.19045.5737]"),
            "10.0.19045.5737"
        );
        assert_eq!(version_token("Microsoft Windows [Version 10.0.22631.4317]"), "10.0.22631.4317");
        assert_eq!(version_token("no version here"), "");
    }
}
