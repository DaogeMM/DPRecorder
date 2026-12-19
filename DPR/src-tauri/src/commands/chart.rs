//! 谱面读取、预览、播放，以及渲染队列的增删改。

use crate::*;

#[tauri::command]
pub(crate) async fn parse_chart(path: &Path) -> Result<ChartInfo, InvokeError> {
    wrap_async(async move {
        let mut fs: Box<dyn FileSystem + Send + Sync + 'static> = fs::fs_from_file(path)
            .with_context(|| mtl!("read-chart-failed", "path" => path.display().to_string()))?;
        let info = fs::load_info(fs.deref_mut())
            .await
            .with_context(|| mtl!("load-info-failed", "path" => path.display().to_string()))?;
        // `load_info` 找不到谱面文件时会退回默认 `ChartInfo`（曲名、谱师都是 UK），
        // 单文件路径又会把任意文件包成 `SingleFileSystem` —— 不在这里拦一道，
        // 拖入一张图片 / 音频也会被当成谱面导入。只认谱面文件后缀，目录与压缩包看包根。
        let has_chart = fs
            .list_root()
            .map(|names| {
                names.iter().any(|name| {
                    let ext = name
                        .rsplit_once('.')
                        .map(|(_, it)| it.to_ascii_lowercase())
                        .unwrap_or_default();
                    matches!(ext.as_str(), "json" | "pec" | "pgr" | "rizline" | "mc" | "yaml" | "yml")
                })
            })
            .unwrap_or(false);
        if !has_chart {
            anyhow::bail!(mtl!("not-a-chart", "path" => path.display().to_string()));
        }
        //let info_display = format!("{}\n", serde_json::to_string(&info)?);
        //info_display!("{:?}", info);
        Ok(info)
    })
    .await
}

/// 读谱面根上的 `config.toml`（只有 DPR 认它，引擎不读）：谱面自带的强制渲染配置。
///
/// 没有这个文件返回 `null`；文件在但读不出来则报错，由前端提示 —— 静默忽略会让
/// 写错键名的谱面看起来「配置没生效」，用户查不出原因。
#[tauri::command]
pub(crate) async fn read_chart_config(
    path: std::path::PathBuf,
) -> Result<Option<serde_json::Map<String, serde_json::Value>>, InvokeError> {
    wrap_async(chart_config::read(&path)).await
}

/// 谱面自带的 `config.toml`，**转成引擎口径的差值**（编辑窗口的预览用）。
///
/// 编辑窗口的预览跑的是网页版引擎，它只认引擎配置，所以这里交引擎写法、且只留谱面真改过
/// 的键（理由见 [`chart_config::engine_overrides`]）。谱面轨可能是素材库解出来的缓存路径，
/// 那时 `config.toml` 在包根上，往后找一层。
///
/// 读不出来就当没有：谱面配置写坏了不该让编辑窗口连带黑屏。
#[tauri::command]
pub(crate) async fn read_chart_config_engine(
    path: std::path::PathBuf,
) -> Result<serde_json::Map<String, serde_json::Value>, InvokeError> {
    wrap_async(async move {
        let mut forced = match chart_config::read(&path).await {
            Ok(forced) => forced,
            Err(err) => {
                warn!("[配置] 读不到谱面配置：{err:#}");
                None
            }
        };
        if forced.is_none() {
            if let Some(root) = editor_unpacked_root(&path) {
                forced = match chart_config::read(&root).await {
                    Ok(forced) => forced,
                    Err(err) => {
                        warn!("[配置] 读不到谱面配置：{err:#}");
                        None
                    }
                };
            }
        }
        Ok(forced.map(chart_config::engine_overrides).unwrap_or_default())
    })
    .await
}

pub fn cmd_hidden(program: impl AsRef<std::ffi::OsStr>) -> Command {
    let cmd = tokio::process::Command::new(program);
    /*#[cfg(target_os = "windows")] // Without terminal, there is no log
    {
        let mut cmd = cmd;
        #[cfg(not(debug_assertions))]
        cmd.creation_flags(0x08000000);
        cmd
    }
    #[cfg(not(target_os = "windows"))]*/
    cmd
}

/// 读取谱面包里的一个资源（曲绘等），返回**原始字节**。
///
/// 为什么不能走 `convertFileSrc`：`ChartInfo.illustration` 是**谱面包内的相对路径**
/// （RPE 的 `Picture: illustration.png`，默认值是 `background.png`），不是磁盘绝对路径。
/// 直接喂给 `convertFileSrc` 只会得到一个指向不存在文件的坏 URL（界面表现为裂图）。
/// 谱面既可能是文件夹也可能是 `.pez` 压缩包，所以这里统一按谱面自己的 `FileSystem`
/// 把字节读出来，前端再包成 Blob URL。
///
/// 返回 `tauri::ipc::Response` ⇒ 走 IPC 的裸字节通道，前端 `invoke` 直接拿到 `ArrayBuffer`。
/// 没有曲绘（`name` 为空）时返回**长度 0** 的字节，前端按「没曲绘」处理。
#[tauri::command]
pub(crate) async fn read_chart_asset(path: String, name: String) -> Result<tauri::ipc::Response, InvokeError> {
    wrap_async(async move {
        if name.is_empty() {
            return Ok(tauri::ipc::Response::new(Vec::<u8>::new()));
        }
        let mut fs: Box<dyn FileSystem + Send + Sync + 'static> =
            fs::fs_from_file(Path::new(&path))
                .with_context(|| mtl!("read-chart-failed", "path" => path.clone()))?;
        let bytes = fs
            .load_file(&name)
            .await
            .with_context(|| mtl!("read-asset-failed", "path" => format!("{path} / {name}")))?;
        Ok(tauri::ipc::Response::new(bytes))
    })
    .await
}

/// 用主程序的预览入口起一个窗口看生成的谱面（Editor 的输出列表上「预览」按这个走）。
///
/// 预览是同一个程序的另一个入口（`DPRecorder dpe-preview`），不单独出 exe；窗口仍要独立进程，
/// 因为一个进程只开一个窗口。`--standalone` 让它别读 stdin —— 这里的 stdin 给的是 null，
/// 预览进程一读就是 EOF，会当成「父进程没了」立刻退出。
///
/// **配置一律取「默认值 + 谱面包自带的那份」**：DPE 这边的预览不跟着界面上的渲染配置走
/// （预览是给修改 / 导入结果做检查用的，画面应当与「拿默认配置直接渲染这张谱面」一致），
/// 谱面包里的 `config.toml` 再盖在默认值上 —— 纯配置谱面（改动全写在 `config.toml` 里）
/// 不带上它就显示成原谱。
#[tauri::command]
pub(crate) async fn dpe_preview(path: String) -> Result<(), InvokeError> {
    wrap_async(async move {
        let exe = std::env::current_exe()?;
        let config =
            with_chart_config(render::RenderConfig::default(), Path::new(&path)).await?;
        // 整份交给预览进程（`dpe-preview --config`），进程起来就直接用这份，不再读界面状态。
        let mut prpr_config = config.to_config();
        prpr_config.res_pack_path =
            common::resolve_respack_path(config.res_pack_path.clone(), config.note_outline);
        prpr_config.volume_bgm = prpr_config.volume_music;
        prpr_config.interactive = false;
        let config_path = common::get_dpe_temp_dir()?.join("preview-config.json");
        std::fs::write(&config_path, serde_json::to_vec(&prpr_config)?)
            .with_context(|| format!("写入预览配置失败：{}", config_path.display()))?;

        let mut cmd = cmd_hidden(exe);
        cmd.arg("dpe-preview")
            .arg("--input")
            .arg(&path)
            .arg("--play")
            .arg("--standalone");
        cmd.arg("--config").arg(&config_path);
        // 与 DPR 自己的预览同一条设置：全屏谱面预览开着就全屏起窗
        if common::read_config().map(|it| it.preview_fullscreen).unwrap_or(false) {
            cmd.arg("--fullscreen");
        }
        cmd.stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::inherit())
            .spawn()?;
        Ok(())
    })
    .await
}

/// 把谱面包自带的 `config.toml`（经白名单过滤）盖到一份渲染配置上。
///
/// 语义与前端 `withChartConfig` 一致：谱面写明的键优先，其余仍按传进来的那份配置走。
pub(crate) async fn with_chart_config(
    config: render::RenderConfig,
    path: &Path,
) -> Result<render::RenderConfig> {
    let Some(forced) = chart_config::read(path).await? else {
        return Ok(config);
    };
    let mut merged = serde_json::to_value(&config)?;
    if let (serde_json::Value::Object(base), serde_json::Value::Object(forced)) =
        (&mut merged, serde_json::Value::Object(forced))
    {
        for (key, value) in forced {
            base.insert(key, value);
        }
    }
    Ok(serde_json::from_value(merged)?)
}

#[tauri::command]
pub(crate) async fn preview_chart(params: RenderParams) -> Result<(), InvokeError> {
    wrap_async(async move {
        let mut child = cmd_hidden(std::env::current_exe()?)
            .arg("preview")
            .stdin(Stdio::piped())
            .stdout(Stdio::inherit())
            .stderr(Stdio::inherit())
            .spawn()?;

        let mut stdin = child.stdin.take().unwrap();
        let info = format!("{}\n", serde_json::to_string(&params)?);
        info!("[预览] 参数：{}", info);
        stdin.write_all(info.as_bytes()).await?;

        Ok(())
    })
    .await
}

/// 静帧导出：起一个 `--snapshot` 子进程，跑到指定时间点后把那一帧存成 PNG。
///
/// 等子进程退出才返回，前端据此提示结果；三个参数走 stdin 的三行 JSON
/// （`RenderParams`、时间点秒数、输出路径），与 `render::snapshot_main` 的读取顺序一一对应。
///
/// 返回**实际**截到的时间点：请求的时间点落在谱面之外时子进程会把它夹到范围内，
/// 并把用到的值打在 stdout 上，前端拿它做提示。
#[tauri::command]
pub(crate) async fn export_frame(
    params: RenderParams,
    time: f64,
    output: String,
) -> Result<f64, InvokeError> {
    wrap_async(async move {
        if !time.is_finite() || time < 0. {
            anyhow::bail!("截图时间点无效");
        }
        let mut child = cmd_hidden(std::env::current_exe()?)
            .arg("--snapshot")
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::inherit())
            .spawn()?;

        let mut stdin = child.stdin.take().unwrap();
        for line in [
            serde_json::to_string(&params)?,
            serde_json::to_string(&time)?,
            serde_json::to_string(&output)?,
        ] {
            stdin.write_all(format!("{line}\n").as_bytes()).await?;
        }
        drop(stdin);

        // 截图要等子进程把帧跑完，可能几十秒；`tokio::process::Child::wait_with_output`
        // 同样异步，等它不占住线程。渲完之前 stdin 已关，子进程能读到 EOF。
        let out = child.wait_with_output().await?;
        if !out.status.success() {
            anyhow::bail!("截图失败（退出码 {}）", out.status);
        }
        // 子进程最后往 stdout 打一行时间点；没读到就按请求的值算。
        let used = std::str::from_utf8(&out.stdout)
            .ok()
            .and_then(|text| text.trim().parse::<f64>().ok())
            .unwrap_or(time);
        Ok(used)
    })
    .await
}

/// 逐帧导出：排进与成片渲染同一条任务队列，返回任务 id；帧序列与音频写进输出目录下的同名文件夹。
#[tauri::command]
pub(crate) async fn export_frames(
    queue: State<'_, TaskQueue>,
    mut params: RenderParams,
) -> Result<u32, InvokeError> {
    // 与正式渲染同一条设置：界面上的「高性能模式」由 app 配置决定。
    if let Ok(app_config) = crate::common::read_config() {
        params.config.high_performance = app_config.high_performance;
    }
    wrap_async(async move { Ok(queue.post_frames(params).await?) }).await
}

#[tauri::command]
pub(crate) async fn preview_tweakoffset(params: RenderParams) -> Result<Option<f32>, InvokeError> {
    wrap_async(async move {
        let mut child = cmd_hidden(std::env::current_exe()?)
            .arg("tweakoffset")
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::inherit())
            .spawn()?;

        let mut stdin = child.stdin.take().unwrap();
        let info = format!("{}\n", serde_json::to_string(&params)?);
        info!("[预览] 校准偏移参数：{}", info);
        stdin.write_all(info.as_bytes()).await?;

        // Read and process stdout to get the offset value
        let stdout = child.stdout.take().unwrap();
        let mut stdout_lines = tokio::io::BufReader::new(stdout).lines();
        let mut offset = None;

        loop {
            if let Some(stdout_result) = stdout_lines.next_line().await? {
                if let Ok(result) = serde_json::from_str::<f32>(&stdout_result) {
                    offset = Some(result)
                }
            } else {
                break;
            }
        }

        let status = child.wait().await?;
        if !status.success() {
            error!("[预览] 子进程退出：{}", status);
        }

        Ok(offset)
    })
    .await
}

#[tauri::command]
pub(crate) async fn preview_play(mut params: RenderParams) -> Result<(), InvokeError> {
    // 同 `post_render`：试玩窗口也跟着设置页的「高性能模式」走（勾了就用独显玩）。
    if let Ok(app) = common::read_config() {
        params.config.high_performance = app.high_performance;
    }
    wrap_async(async move {
        // 临时排查用：把这次试玩的开关状态记到 exe 旁的 tmp/split-debug.txt。
        if let Ok(exe) = std::env::current_exe() {
            if let Some(dir) = exe.parent() {
                let tmp = dir.join("tmp");
                let _ = std::fs::create_dir_all(&tmp);
                let _ = std::fs::write(
                    tmp.join("split-debug.txt"),
                    format!(
                        "playSplitView={} pure={} fixed={}\n",
                        params.config.play_split_view,
                        params.config.pure_config_chart,
                        params.config.fixed_lane_chart
                    ),
                );
            }
        }
        // 「游玩分屏」：主窗口放原谱面，副窗口放改过的谱面。
        // 两个窗口必须是两个进程（macroquad 一个进程只能开一个窗口）。
        // 不看「谱面修改」里有没有功能打开：开关打开就分屏，两个窗口显示不同内容由配置决定。
        if !params.config.play_split_view {
            spawn_play_child(&params, None).await?;
            return Ok(());
        }

        // 端口由父进程挑：绑 0 让系统分配，拿到号就放掉，两个子进程谁先起都能重试着连上。
        let port = {
            let listener = std::net::TcpListener::bind(("127.0.0.1", 0))?;
            listener.local_addr()?.port()
        };
        let mut plain = params.clone();
        plain.config.clear_chart_mods();
        plain.config.play_split_view = false;
        let mut changed = params;
        changed.config.play_split_view = false;

        spawn_play_child(&plain, Some(("main", port))).await?;
        spawn_play_child(&changed, Some(("secondary", port))).await?;
        Ok(())
    })
    .await
}

/// 起一个试玩进程，把谱面信息与配置 JSON 从 stdin 递进去。
///
/// `split` 是 `(角色, 端口)`：分屏时两个子进程靠这两个环境变量认出自己的角色，
/// 主进程监听端口发播放时刻，副进程连上去跟时刻（见 `split` 模块）。
pub(crate) async fn spawn_play_child(params: &RenderParams, split: Option<(&str, u16)>) -> Result<()> {
    let mut command = cmd_hidden(std::env::current_exe()?);
    command
        .arg("play")
        .stdin(Stdio::piped())
        .stdout(Stdio::inherit())
        .stderr(Stdio::inherit());
    if let Some((role, port)) = split {
        command
            .env("DPR_SPLIT_ROLE", role)
            .env("DPR_SPLIT_PORT", port.to_string());
    }
    let mut child = command.spawn()?;

    let mut stdin = child.stdin.take().unwrap();
    let info = format!("{}\n", serde_json::to_string(params)?);
    info!("[预览] 播放参数：{}", info);
    stdin.write_all(info.as_bytes()).await?;
    Ok(())
}

#[tauri::command]
pub(crate) async fn post_render(queue: State<'_, TaskQueue>, mut params: RenderParams) -> Result<(), InvokeError> {
    // 「高性能模式」住在 app 配置（设置页）里，而渲染时它得落到这个渲染进程的
    // `RenderConfig` 上：在这里注入，渲染页 / 批量页两条路都吃得到，前端零改动，
    // CLI（`dpr --render -c` / 直接喂 JSON）也不受影响。
    if let Ok(app) = common::read_config() {
        params.config.high_performance = app.high_performance;
    }
    wrap_async(async move {
        queue.post(params).await?;
        Ok(())
    })
    .await
}

#[tauri::command]
pub(crate) async fn get_tasks(queue: State<'_, TaskQueue>) -> Result<Vec<TaskView>, InvokeError> {
    wrap_async(async move { Ok(queue.tasks().await) }).await
}

#[tauri::command]
pub(crate) async fn cancel_task(queue: State<'_, TaskQueue>, id: u32) -> Result<(), InvokeError> {
    queue.cancel(id).await;
    Ok(())
}

#[tauri::command]
pub(crate) async fn pause_task(queue: State<'_, TaskQueue>, id: u32) -> Result<(), InvokeError> {
    queue.pause(id).await;
    Ok(())
}

#[tauri::command]
pub(crate) async fn resume_task(queue: State<'_, TaskQueue>, id: u32) -> Result<(), InvokeError> {
    queue.resume(id).await;
    Ok(())
}

#[tauri::command]
pub(crate) async fn clear_tasks(queue: State<'_, TaskQueue>) -> Result<(), InvokeError> {
    queue.clear().await;
    Ok(())
}

/// 删除一条任务。参数用 `id` 而不是显示下标（任务列表可以拖动，下标会同时取决于显示顺序，
/// 所以全线按 id 走；`id` 只增不减，见 `task.rs` 的 `TaskQueue`）。
#[tauri::command]
pub(crate) async fn remove_task(
    queue: State<'_, TaskQueue>,
    id: u32,
    remove_file: bool,
) -> Result<(), InvokeError> {
    wrap_async(async move {
        queue.remove_with_output(id, remove_file).await?;
        Ok(())
    })
    .await
}

/// 调整任务在列表里的位置，`index` 是**移动之后**的下标（0 = 下一个渲染）。
/// 渲染顺序就是任务列表从上到下，所以拖动任务条就能调整顺序 —— 只有还在等待渲染的
/// 任务允许拖，前端会拦住，后端只改顺序。
#[tauri::command]
pub(crate) async fn move_task(queue: State<'_, TaskQueue>, id: u32, index: usize) -> Result<(), InvokeError> {
    queue.move_task(id, index).await;
    Ok(())
}
