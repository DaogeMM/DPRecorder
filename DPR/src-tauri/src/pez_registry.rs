//! `.pez` 默认打开方式：注册表读写、图标处理器与默认应用兜底。

use super::*;

/// `.pez` 默认打开方式在注册表里的 ProgID。
pub(crate) const PEZ_PROG_ID: &str = "DPRecorder.pez";

/// `.pez` 曲绘图标处理器的 CLSID，必须与 `DPR/pez-icon` 里的
/// `CLSID_PEZ_ICON` 一致。
pub(crate) const PEZ_ICON_CLSID: &str = "{8b2f0c4e-5a6d-4b7e-9c31-2f7d5a8e6b40}";

/// 曲绘图标处理器的 DLL 文件名，随安装包放在 exe 旁边。
pub(crate) const PEZ_ICON_DLL: &str = "pez_icon.dll";

/// 曲绘图标处理器副本在用户目录里的存放处（`%LOCALAPPDATA%\DPRecorder`）。
pub(crate) fn pez_icon_cache_dir() -> Option<PathBuf> {
    if let Some(dir) = std::env::var_os("LOCALAPPDATA") {
        return Some(PathBuf::from(dir).join("DPRecorder"));
    }
    std::env::var_os("USERPROFILE")
        .map(|home| PathBuf::from(home).join("AppData").join("Local").join("DPRecorder"))
}

/// FNV-1a 64 位：只用来给 DLL 副本起一个跟内容绑定的名字。
pub(crate) fn fnv1a(bytes: &[u8]) -> u64 {
    let mut hash = 0xcbf2_9ce4_8422_2325u64;
    for byte in bytes {
        hash ^= *byte as u64;
        hash = hash.wrapping_mul(0x0000_0100_0000_01b3);
    }
    hash
}

/// 把 exe 旁边的 `pez_icon.dll` 部署到用户目录，返回**该注册的那一份**路径。
///
/// 不能直接注册 exe 旁边那份：开发时 exe 在 `target\debug` 里，资源管理器一旦把那里
/// 的 DLL 映射进自己的进程，下一次 `cargo build` 复制资源就会报
/// `另一个程序正在使用此文件。 (os error 32)`，只能杀掉资源管理器才能继续构建。
/// 注册用户目录里的副本之后，构建产物那份只被读、不会被映射。
///
/// 副本名带内容指纹（长度 + FNV-1a 哈希），升级后是**换一个新文件名**而不是覆盖旧文件：
/// 旧副本可能正被资源管理器映射着，覆盖必然失败。认不出来的旧副本删得掉就顺手删。
///
/// 取不到用户目录（或读写失败）时退回 exe 旁边那份，功能优先，构建被占用的问题也就
/// 只在这种极端情况下才会回来。
pub(crate) fn pez_icon_registered_dll() -> Option<PathBuf> {
    let exe = std::env::current_exe().ok()?;
    let source = exe.parent()?.join(PEZ_ICON_DLL);
    let bytes = std::fs::read(&source).ok()?;
    let Some(dir) = pez_icon_cache_dir() else {
        return Some(source);
    };
    let name = format!("pez_icon_{}_{:08x}.dll", bytes.len(), fnv1a(&bytes) as u32);
    let target = dir.join(name);
    if !target.is_file() {
        if std::fs::create_dir_all(&dir).is_err() {
            return Some(source);
        }
        // 先写临时文件再改名：目标名还不存在，改名不会撞上「文件已被映射」。
        let temp = dir.join("pez_icon.tmp");
        if std::fs::write(&temp, &bytes).is_err() || std::fs::rename(&temp, &target).is_err() {
            let _ = std::fs::remove_file(&temp);
            if !target.is_file() {
                return Some(source);
            }
        }
    }
    // 清掉旧版本留下的副本；正被资源管理器映射着的那份删不掉，忽略即可。
    if let Ok(entries) = std::fs::read_dir(&dir) {
        for entry in entries.flatten() {
            let path = entry.path();
            if path == target {
                continue;
            }
            let name = entry.file_name().to_string_lossy().into_owned();
            if name.starts_with("pez_icon_") && name.ends_with(".dll") {
                let _ = std::fs::remove_file(&path);
            }
        }
    }
    Some(target)
}

/// 用 `reg.exe` 写一个字符串值；`name` 为空串表示写键的默认值（`/ve`）。
///
/// 走 `reg.exe` 而不是直接调 `RegSetValueExW`：这里只写几个 `HKCU` 下的键，
/// 命令行够用，也不用把 winapi 的注册表句柄与错误码再包一层。
pub(crate) fn reg_set_string(key: &str, name: &str, value: &str) -> Result<()> {
    let mut cmd = std::process::Command::new("reg");
    cmd.arg("add").arg(key);
    if name.is_empty() {
        cmd.arg("/ve");
    } else {
        cmd.arg("/v").arg(name);
    }
    cmd.arg("/t").arg("REG_SZ").arg("/d").arg(value).arg("/f");
    cmd.stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null());
    #[cfg(target_os = "windows")]
    {
        use std::os::windows::process::CommandExt;
        cmd.creation_flags(0x08000000); // CREATE_NO_WINDOW：不要闪一个黑框
    }
    let status = cmd
        .status()
        .with_context(|| format!("执行 reg.exe 失败：{key}"))?;
    if !status.success() {
        bail!("写注册表失败：{key} 下的 {}", if name.is_empty() { "默认值" } else { name });
    }
    Ok(())
}

/// 删掉某个键下的一个值；`name` 为空串表示默认值（`/ve`）。删不存在的值不算错。
pub(crate) fn reg_delete_value(key: &str, name: &str) {
    let mut cmd = std::process::Command::new("reg");
    cmd.arg("delete").arg(key);
    if name.is_empty() {
        cmd.arg("/ve");
    } else {
        cmd.arg("/v").arg(name);
    }
    cmd.arg("/f");
    cmd.stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null());
    #[cfg(target_os = "windows")]
    {
        use std::os::windows::process::CommandExt;
        cmd.creation_flags(0x08000000);
    }
    // 删不存在的值会返回非 0，这里只是清理旧注册，失败不影响主流程。
    let _ = cmd.status();
}

/// 读某个键下的一个字符串值；`name` 为空串表示默认值。读不到返回 `None`。
pub(crate) fn reg_query_value(key: &str, name: &str) -> Option<String> {
    let mut cmd = std::process::Command::new("reg");
    cmd.arg("query").arg(key);
    if name.is_empty() {
        cmd.arg("/ve");
    } else {
        cmd.arg("/v").arg(name);
    }
    #[cfg(target_os = "windows")]
    {
        use std::os::windows::process::CommandExt;
        cmd.creation_flags(0x08000000);
    }
    let output = cmd.output().ok()?;
    if !output.status.success() {
        return None;
    }
    let text = String::from_utf8_lossy(&output.stdout);
    for line in text.lines() {
        // 形如 `    (Default)    REG_SZ    D:\xxx\DPRecorder.exe,0`
        let Some(index) = line.find("REG_SZ") else {
            continue;
        };
        return Some(line[index + "REG_SZ".len()..].trim().to_string());
    }
    None
}

/// 需要挂曲绘图标处理器的 ProgID：自己的一个，加上「实际生效且指向本程序」的那一个。
///
/// `.pez` 的默认打开方式可能停在旧安装写下的 ProgID 上（`UserChoice` 锁死之后改不动），
/// 只要那个 ProgID 确实指向 DPRecorder.exe，就也给它的 `shellex` 挂一份。
pub(crate) fn pez_icon_progs() -> Vec<String> {
    let mut progs = vec![PEZ_PROG_ID.to_string()];
    if let Some(effective) = reg_query_value(
        r"HKCU\Software\Microsoft\Windows\CurrentVersion\Explorer\FileExts\.pez\UserChoice",
        "ProgId",
    ) {
        let ours = reg_query_value(
            &format!(r"HKCU\Software\Classes\{effective}\DefaultIcon"),
            "",
        )
        .map(|icon| icon.to_ascii_lowercase().contains("dprecorder.exe"))
        .unwrap_or(false);
        if ours && !effective.eq_ignore_ascii_case(PEZ_PROG_ID) {
            progs.push(effective);
        }
    }
    progs
}

/// 把曲绘图标处理器写成 / 清掉。
///
/// `dll` 存在时写 CLSID 的 `InprocServer32` 和各 ProgID 的 `shellex\IconHandler`；
/// 不存在（比如直接从源码目录跑）时删掉 IconHandler，让资源管理器退回静态图标。
pub(crate) fn write_pez_icon_handlers(dll: &Path, progs: &[String]) -> Result<()> {
    let clsid = format!(r"HKCU\Software\Classes\CLSID\{PEZ_ICON_CLSID}");
    for prog in progs {
        let handler = format!(r"HKCU\Software\Classes\{prog}\shellex\IconHandler");
        if dll.is_file() {
            reg_set_string(
                &format!(r"{clsid}\InprocServer32"),
                "",
                &dll.to_string_lossy(),
            )?;
            reg_set_string(
                &format!(r"{clsid}\InprocServer32"),
                "ThreadingModel",
                "Apartment",
            )?;
            reg_set_string(&handler, "", PEZ_ICON_CLSID)?;
        } else {
            reg_delete_value(&handler, "");
        }
    }
    Ok(())
}

/// 启动时补齐曲绘图标处理器。
///
/// 安装包只创建 ProgID 与文件类型，不写 CLSID 和 IconHandler；装完第一次启动补上，
/// 用户不用再去设置页点「关联到本程序」。已经是对的就不重复写注册表，失败只记日志。
pub(crate) fn ensure_pez_icon_handlers() {
    let progs = pez_icon_progs();
    let Some(dll) = pez_icon_registered_dll() else {
        // DLL 不在（比如从源码目录直接跑）：把旧注册清掉，让资源管理器退回静态图标。
        let _ = write_pez_icon_handlers(Path::new(""), &progs);
        return;
    };
    let dll_text = dll.to_string_lossy().into_owned();
    let server_ok = reg_query_value(
        &format!(r"HKCU\Software\Classes\CLSID\{PEZ_ICON_CLSID}\InprocServer32"),
        "",
    )
    .map(|value| value.eq_ignore_ascii_case(&dll_text))
    .unwrap_or(false);
    let handlers_ok = progs.iter().all(|prog| {
        reg_query_value(
            &format!(r"HKCU\Software\Classes\{prog}\shellex\IconHandler"),
            "",
        )
        .map(|value| value.eq_ignore_ascii_case(PEZ_ICON_CLSID))
        .unwrap_or(false)
    });
    if server_ok && handlers_ok {
        return;
    }
    match write_pez_icon_handlers(&dll, &progs) {
        Ok(()) => info!("[图标] 已为 .pez 注册曲绘图标处理器（{}）", dll.display()),
        Err(err) => warn!("[图标] 注册曲绘图标处理器失败：{err:#}"),
    }
}

/// 某个键下有没有指定值（看 `reg query` 的退出码，不解析输出）。
pub(crate) fn reg_has_value(key: &str, name: &str) -> bool {
    let mut cmd = std::process::Command::new("reg");
    cmd.arg("query").arg(key).arg("/v").arg(name);
    cmd.stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null());
    #[cfg(target_os = "windows")]
    {
        use std::os::windows::process::CommandExt;
        cmd.creation_flags(0x08000000);
    }
    cmd.status().map(|status| status.success()).unwrap_or(false)
}

/// 把 `.pez` 的默认打开方式指到当前程序。
///
/// 只写 `HKCU`（不需要管理员权限）：注册 `DPRecorder.pez` 这个 ProgID，把它的图标与
/// `shell\open\command` 指到当前 exe，再把 `.pez` 的 `OpenWithProgids` 补上。
///
/// Windows 10 起「用户选择」（`Explorer\FileExts\.pez\UserChoice`）优先于
/// `Software\Classes\.pez` 的默认值：有它时本函数**不动**默认值，只把候选补上并返回
/// `"blocked"`，由前端把用户引到系统的默认应用页去手选；没有它才顺手把默认值写成
/// 本 ProgID，返回 `"applied"`。
#[tauri::command]
pub(crate) fn set_pez_default() -> Result<String, InvokeError> {
    (|| {
        let exe = std::env::current_exe().context("取当前程序路径失败")?;
        let exe = exe.to_string_lossy().into_owned();
        let prog = format!(r"HKCU\Software\Classes\{PEZ_PROG_ID}");
        reg_set_string(&prog, "", "RPE Chart Bundle")?;
        reg_set_string(&format!(r"{prog}\DefaultIcon"), "", &format!("\"{exe}\",0"))?;
        reg_set_string(
            &format!(r"{prog}\shell\open\command"),
            "",
            &format!("\"{exe}\" \"%1\""),
        )?;
        // 「打开方式」与系统默认应用页里显示的是 `Applications\<exe>` 这一份注册，
        // 名字取 exe 文件名（DPRecorder）；只写 ProgID 的话列表里会显示成类型名
        // 「RPE Chart Bundle」，图标也要单独指一次。
        let exe_name = std::path::Path::new(&exe)
            .file_name()
            .map(|name| name.to_string_lossy().into_owned())
            .context("取 exe 文件名失败")?;
        let app_name = std::path::Path::new(&exe)
            .file_stem()
            .map(|stem| stem.to_string_lossy().into_owned())
            .unwrap_or_else(|| "DPRecorder".to_string());
        let app = format!(r"HKCU\Software\Classes\Applications\{exe_name}");
        reg_set_string(&format!(r"{app}\FriendlyAppName"), "", &app_name)?;
        reg_set_string(&format!(r"{app}\DefaultIcon"), "", &format!("\"{exe}\",0"))?;
        reg_set_string(
            &format!(r"{app}\shell\open\command"),
            "",
            &format!("\"{exe}\" \"%1\""),
        )?;
        reg_set_string(&format!(r"{app}\SupportedTypes"), ".pez", "")?;
        // 候选列表：默认值被 UserChoice 挡住时，右键「打开方式」里仍能看到本程序
        reg_set_string(
            r"HKCU\Software\Classes\.pez\OpenWithProgids",
            PEZ_PROG_ID,
            "",
        )?;

        // 曲绘图标：把 pez-icon crate 编出的 DLL 注册成 ProgID 的 `shellex\IconHandler`，
        // 资源管理器画 `.pez` 图标时会先让这个进程内组件按文件里的曲绘取图。
        // 除了自己的 ProgID，实际生效且指向本程序的那一个也挂一份；DLL 不存在时清掉旧值。
        // 注册的是用户目录里的副本，exe 旁边那份只当素材（见 `pez_icon_registered_dll`）。
        let icon_dll = pez_icon_registered_dll().unwrap_or_else(|| {
            std::path::Path::new(&exe).with_file_name(PEZ_ICON_DLL)
        });
        write_pez_icon_handlers(&icon_dll, &pez_icon_progs())?;

        let blocked = reg_has_value(
            r"HKCU\Software\Microsoft\Windows\CurrentVersion\Explorer\FileExts\.pez\UserChoice",
            "ProgId",
        );
        if !blocked {
            reg_set_string(r"HKCU\Software\Classes\.pez", "", PEZ_PROG_ID)?;
        }

        // 通知外壳关联变了，否则资源管理器会继续用缓存里的旧图标。
        // winapi 0.3.9 没导出 SHChangeNotify，这里按 shell32 的签名自己声明一份。
        #[cfg(target_os = "windows")]
        unsafe {
            #[link(name = "shell32")]
            extern "system" {
                fn SHChangeNotify(
                    w_event_id: i32,
                    u_flags: u32,
                    dw_item1: *const std::ffi::c_void,
                    dw_item2: *const std::ffi::c_void,
                );
            }
            const SHCNE_ASSOCCHANGED: i32 = 0x0800_0000;
            const SHCNF_IDLIST: u32 = 0;
            SHChangeNotify(
                SHCNE_ASSOCCHANGED,
                SHCNF_IDLIST,
                std::ptr::null(),
                std::ptr::null(),
            );
        }
        info!(
            "[关联] .pez -> {}（{}）",
            exe,
            if blocked { "blocked" } else { "applied" }
        );
        Ok(if blocked { "blocked" } else { "applied" }.to_string())
    })()
    .map_err(InvokeError::from_anyhow)
}