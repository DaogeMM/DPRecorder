//! ffmpeg 可执行文件的查找与隐藏窗口启动。

use super::*;

pub(crate) fn cmd_hidden(program: impl AsRef<OsStr>) -> Command {
    let cmd = Command::new(program);
    #[cfg(target_os = "windows")]
    {
        use std::os::windows::process::CommandExt;
        let mut cmd = cmd;
        cmd.creation_flags(0x08000000);
        cmd
    }
    #[cfg(not(target_os = "windows"))]
    cmd
}

/// `-thread_queue_size` 该不该放在输入段（`-i` 前面）。
///
/// 老版 ffmpeg 把它算作**解复用**选项（`-h full` 里写的是 `from the demuxer`），必须写在 `-i` 前；
/// 新版（近期的 master 构建）改成**复用器**选项（`set the maximum number of queued packets per stream on the muxer`），
/// 留在输入段会让整条命令解析失败、进程直接退出（`Option thread_queue_size … cannot be applied to
/// input url pipe:0` / `Error opening input files: Invalid argument`），而写帧那一侧只会看到
/// `BrokenPipe`，看不出真正的原因。
///
/// 版本号不好判（master 构建是 `N-…`，没有稳定语义），所以直接拿一条最小命令问它吃哪一边：
/// 输入段能过就用输入段（老行为不变），不能过就挪到输出段（新旧版本都接受的位置）。
pub(crate) fn thread_queue_size_is_input(ffmpeg: impl AsRef<OsStr>) -> bool {
    cmd_hidden(ffmpeg)
        .args([
            "-hide_banner",
            "-nostdin",
            "-thread_queue_size",
            "1",
            "-f",
            "lavfi",
            "-i",
            "nullsrc=s=16x16:d=0.05",
            "-f",
            "null",
            "-",
        ])
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status()
        .is_ok_and(|status| status.success())
}

/// 把「FFmpeg 路径」那格的值换算成**可执行文件**。
///
/// 那格填的是 **ffmpeg 所在的目录**（不是 exe 本身），
/// 而渲染管线（`cmd_hidden`）与探测要的都是可执行文件本身，所以读这份配置的地方都先过这一道：
/// **给目录就补上 `ffmpeg.exe`（非 Windows 是 `ffmpeg`）**，给文件就原样用 ——
/// 老配置里存的是 exe 完整路径，照旧能跑。
pub fn resolve_ffmpeg_exe(path: impl AsRef<Path>) -> PathBuf {
    let path = path.as_ref();
    if path.is_dir() {
        let exe = if cfg!(target_os = "windows") {
            "ffmpeg.exe"
        } else {
            "ffmpeg"
        };
        return path.join(exe);
    }
    path.to_path_buf()
}

/// `path` 能不能当 ffmpeg 用（跑一下 `-version`）—— 目录会自动换成里面的 `ffmpeg.exe`。
pub fn test_ffmpeg(path: impl AsRef<Path>) -> bool {
    matches!(cmd_hidden(resolve_ffmpeg_exe(path)).arg("-version").output(), Ok(_))
}

pub fn find_ffmpeg() -> Result<Option<String>> {
    if let Some(ffmpeg_path) = read_config()?.ffmpeg_path {
        // 那格是「exe 所在目录」，先换算成可执行文件再验（老配置的 exe 路径原样可用）
        let ffmpeg_path = resolve_ffmpeg_exe(&ffmpeg_path);
        if test_ffmpeg(&ffmpeg_path) {
            return Ok(Some(ffmpeg_path.display().to_string()));
        }
    }
    let exe_dir = std::env::current_exe()?.parent().unwrap().to_owned();
    let ffmpeg = if cfg!(target_os = "windows") {
        "ffmpeg.exe"
    } else {
        "ffmpeg"
    };
    // 程序目录里的两份排在 PATH 前面：随程序发的那份、程序自己下下来的那份都跟版本绑在一起，
    // 比用户机器上某个全局 ffmpeg 更可预期；顺带也避开「裸名字 `ffmpeg` 被当前目录里的同名
    // 文件夹接住」这种情况（那样返回的是相对路径，换个工作目录就找不到）。
    let downloaded = exe_dir.join("ffmpeg").join(ffmpeg);
    if test_ffmpeg(&downloaded) {
        return Ok(Some(downloaded.display().to_string()));
    }
    let bundled = exe_dir.join(ffmpeg);
    if test_ffmpeg(&bundled) {
        return Ok(Some(bundled.display().to_string()));
    }
    if test_ffmpeg("ffmpeg") {
        return Ok(Some("ffmpeg".to_owned()));
    }
    Ok(None)
}

/// 读 ffmpeg 的版本号：`ffmpeg version 7.1-full_build …` → `(7, 1)`。
///
/// 只认以数字开头的那个词；master 构建是 `N-110123` 这种没有语义版本的写法，
/// 解析不出来就返回 `None`（调用方跳过版本检查，不当成错误）。
pub(crate) fn ffmpeg_version(ffmpeg: impl AsRef<OsStr>) -> Option<(u32, u32)> {
    let program = ffmpeg.as_ref().to_string_lossy().into_owned();
    let text = crate::diagnose::run_capture(&program, &["-version"], Duration::from_secs(5))?;
    let token = text
        .lines()
        .next()?
        .split_whitespace()
        .skip_while(|part| !part.eq_ignore_ascii_case("version"))
        .nth(1)?;
    if !token.starts_with(|c: char| c.is_ascii_digit()) {
        return None;
    }
    let mut numbers = token
        .split(|c: char| !c.is_ascii_digit())
        .filter(|part| !part.is_empty())
        .filter_map(|part| part.parse::<u32>().ok());
    Some((numbers.next()?, numbers.next().unwrap_or(0)))
}

/// 设置页「FFmpeg 路径」那格显示的**目录**（那格写的是 exe 所在的文件夹，不是 exe 本身）。
/// `find_ffmpeg()` 在 PATH 上找到时只会给出裸名字 `ffmpeg`（可执行文件交给系统按 PATH 解析），
/// 裸名字再在各 PATH 目录里查一遍拿到绝对路径，最后取父目录；连绝对路径都查不到就原样返回
/// 裸名字，绝不因为没有目录就报错。
pub fn find_ffmpeg_dir() -> Result<Option<String>> {
    let Some(found) = find_ffmpeg()? else {
        return Ok(None);
    };
    // 已经带目录（用户填的目录算出来的 exe、或 exe 旁边那个）就直接用
    let full = if Path::new(&found).parent().is_some_and(|dir| !dir.as_os_str().is_empty()) {
        found
    } else {
        let file_name = if cfg!(target_os = "windows") {
            format!("{found}.exe")
        } else {
            found.clone()
        };
        let mut absolute = None;
        if let Some(path_var) = std::env::var_os("PATH") {
            for dir in std::env::split_paths(&path_var) {
                let candidate = dir.join(&file_name);
                if candidate.is_file() {
                    absolute = Some(candidate);
                    break;
                }
            }
        }
        absolute
            .map(|path| path.to_string_lossy().to_string())
            .unwrap_or(found)
    };
    // `C:\…\bin\ffmpeg.exe` → `C:\…\bin`；裸名字没有父目录，就原样给它
    Ok(Some(match Path::new(&full).parent().filter(|dir| !dir.as_os_str().is_empty()) {
        Some(dir) => dir.to_string_lossy().to_string(),
        None => full,
    }))
}