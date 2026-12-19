//! 日志、配置、RPE 谱面目录、ffmpeg 与杂项命令。

use crate::*;

/// 程序（exe）所在文件夹的绝对路径 —— 设置页把「自定义输出目录 / 预设配置文件路径」显示成
/// 相对写法（`.\output`、`.\config\presets.toml`）时拿它当基准。
/// 悬停提示里给的仍是完整路径，所以这个基准只影响显示，不影响任何读写。
/// 开发时它是 `target\debug`，打包后就是安装目录 —— `output/` 与 `config/` 都住在那里。
#[tauri::command]
pub(crate) fn get_app_dir() -> Result<String, InvokeError> {
    let exe = std::env::current_exe().map_err(|e| {
        InvokeError::from_anyhow(anyhow::anyhow!("failed to locate the executable: {e}"))
    })?;
    let dir = exe.parent().ok_or_else(|| {
        InvokeError::from_anyhow(anyhow::anyhow!(
            "the executable has no parent directory: {}",
            exe.display()
        ))
    })?;
    Ok(dir.to_string_lossy().to_string())
}

/// 「日志」目录（默认 `<程序目录>/logs`）的绝对路径 —— 设置页那一格拿它显示，
/// 导出日志时当前端选保存位置的默认目录。目录由 `common::logs_dir()` 解析并保证存在。
#[tauri::command]
pub(crate) fn get_log_dir_path() -> Result<String, InvokeError> {
    common::logs_dir()
        .map(|path| path.to_string_lossy().to_string())
        .map_err(InvokeError::from_anyhow)
}

/// 在资源管理器里打开日志目录（日志文件只在启动时写，用户要自己看/拷走）。
#[tauri::command]
pub(crate) fn open_log_folder() -> Result<(), InvokeError> {
    (|| {
        let dir = common::logs_dir()?;
        open_folder(&dir)
    })()
    .map_err(InvokeError::from_anyhow)
}

/// 把一段日志写成纯文本文件（「输出」面板里那份可能带 ANSI 颜色码）。
/// 保存位置由前端 `dialog.save` 选，这里只负责剥掉颜色码再落盘 —— 导出的文件
/// 是给人贴进 issue 的，不该带转义序列。
#[tauri::command]
pub(crate) fn export_log(output_path: String, content: String) -> Result<(), InvokeError> {
    (|| {
        let path = Path::new(&output_path);
        if let Some(parent) = path.parent() {
            if !parent.as_os_str().is_empty() {
                std::fs::create_dir_all(parent)?;
            }
        }
        std::fs::write(path, common::strip_ansi(&content))?;
        info!("[日志] 导出日志 {}", path.display());
        Ok(())
    })()
    .map_err(InvokeError::from_anyhow)
}

/// 「资源包」目录（`<程序目录>/respack`）的绝对路径 —— 设置页那一格拿它显示成相对写法 `.\respack`。
/// 目录本身由 `common::respack_dir()` 解析并保证
/// 存在（启动时的便携布局也会在 exe 旁边建出 `respack/`，见 `setup`），这里只读不写。
#[tauri::command]
pub(crate) fn get_respack_dir_path() -> Result<String, InvokeError> {
    respack_dir()
        .map(|path| path.to_string_lossy().to_string())
        .map_err(InvokeError::from_anyhow)
}

/// 「附带资源包」目录（`<程序目录>/appendant`）的绝对路径 —— 设置页那一格拿它显示成相对写法 `.\appendant`。
/// 目录本身由 `common::appendant_dir()` 解析并保证存在，这里只读不写。
#[tauri::command]
pub(crate) fn get_appendant_dir_path() -> Result<String, InvokeError> {
    appendant_dir()
        .map(|path| path.to_string_lossy().to_string())
        .map_err(InvokeError::from_anyhow)
}

#[tauri::command]
pub(crate) async fn read_config() -> Result<AppConfig, InvokeError> {
    common::read_config().map_err(InvokeError::from_anyhow)
}

#[tauri::command]
pub(crate) async fn save_config(config: AppConfig) -> Result<(), InvokeError> {
    common::save_config(config).map_err(InvokeError::from_anyhow)
}

#[tauri::command]
pub(crate) async fn test_output_dir(dir: PathBuf) -> Result<(), InvokeError> {
    common::test_output_dir(dir).map_err(InvokeError::from_anyhow)
}

#[derive(Serialize)]
pub struct RPEChartInfo {
    name: String,
    id: String,
    path: String,
    illustration: String,
    charter: String,
    #[serde(skip)]
    modified: SystemTime,
}

#[tauri::command]
pub(crate) fn check_rpe_dir(path: PathBuf) -> Result<bool, InvokeError> {
    (|| {
        let valid = common::check_rpe_dir(path);
        Ok(valid)
    })()
    .map_err(InvokeError::from_anyhow)
}

#[tauri::command]
pub(crate) fn set_rpe_dir(path: PathBuf) -> Result<(), InvokeError> {
    (|| {
        common::set_rpe_dir(Some(path))?;
        Ok(())
    })()
    .map_err(InvokeError::from_anyhow)
}

#[tauri::command]
pub(crate) fn unset_rpe_dir() -> Result<(), InvokeError> {
    (|| {
        common::set_rpe_dir(None)?;
        Ok(())
    })()
    .map_err(InvokeError::from_anyhow)
}

#[tauri::command]
pub(crate) fn get_rpe_charts() -> Result<Option<Vec<RPEChartInfo>>, InvokeError> {
    (|| {
        let Ok(dir) = get_rpe_dir() else {
            return Ok(None);
        };
        let mut results = Vec::new();
        let mut name = None;
        let mut id = None;
        let mut chart = None;
        let mut illustration = None;
        let mut charter = None;
        macro_rules! commit {
            () => {
                (|| {
                    let id = id.take()?;
                    let path = dir.join("Resources").join(&id);
                    let metadata = path.join(chart.take()?).metadata().ok();

                    let modified = metadata
                        .and_then(|m| m.modified().ok())
                        .unwrap_or(SystemTime::UNIX_EPOCH);

                    results.push(RPEChartInfo {
                        name: name.take()?,
                        id,
                        path: path.display().to_string(),
                        illustration: path.join(illustration.take()?).display().to_string(),
                        charter: charter.take()?,
                        modified,
                    });
                    Some(())
                })()
            };
        }

        {
            use regex::Regex;
            static ONLY_NUM: OnceLock<Regex> = OnceLock::new();
            let only_num = ONLY_NUM.get_or_init(|| Regex::new(r"^\d+$").unwrap());
            let mut folders = Vec::new();
            let path = dir.join("Resources");
            for entry in std::fs::read_dir(path)? {
                let entry = entry?;
                let path = entry.path();
                if path.is_dir() {
                    if let Some(folder_name) = path.file_name().and_then(|n| n.to_str()) {
                        if only_num.is_match(folder_name) {
                            folders.push(path);
                        }
                    }
                }
            }
            for folder in folders {
                info!(
                    "[谱面] 发现谱面文件夹 {}",
                    folder.file_name().unwrap_or_default().to_string_lossy()
                );
                if !folder.join("info.txt").exists() {
                    let folder_name = folder
                        .file_name()
                        .unwrap_or_default()
                        .to_string_lossy()
                        .to_string();
                    warn!("[谱面] {} 里没有 info.txt", folder_name);
                    results.push(RPEChartInfo {
                        name: folder_name,
                        id: "Empty folder".to_string(),
                        path: folder.display().to_string(),
                        illustration: "".to_string(),
                        charter: "".to_string(),
                        modified: SystemTime::UNIX_EPOCH,
                    });
                    continue;
                }
                for line in BufReader::new(File::open(folder.join("info.txt"))?).lines() {
                    let line = line?;
                    let line = line.trim();
                    if line.is_empty() {
                        continue;
                    }
                    if line == "#" {
                        commit!();
                        continue;
                    }
                    let Some((key, value)) = line.split_once(':') else {
                        continue;
                    };
                    *(match key {
                        "Name" => &mut name,
                        "Path" => &mut id,
                        "Chart" => &mut chart,
                        "Picture" => &mut illustration,
                        "Charter" => &mut charter,
                        _ => continue,
                    }) = Some(value.trim().to_owned());
                }
                commit!();
            }
        }

        results.sort_by(|a, b| b.modified.cmp(&a.modified));

        Ok(Some(results))
    })()
    .map_err(InvokeError::from_anyhow)
}

#[tauri::command]
pub(crate) fn open_app_folder() -> Result<(), InvokeError> {
    (|| {
        let exe_path = std::env::current_exe()?;
        let path = exe_path.parent().unwrap();
        info!("[目录] 打开程序所在文件夹 {}", path.display());
        open_folder(path)?;
        Ok(())
    })()
    .map_err(InvokeError::from_anyhow)
}

#[tauri::command]
pub(crate) fn check_ffmpeg() -> Result<bool, InvokeError> {
    (|| Ok(render::find_ffmpeg()?.is_some()))().map_err(InvokeError::from_anyhow)
}

/// 探测到的 ffmpeg **所在目录**（没探测到就是 `None`）—— 设置页「FFmpeg 路径」那格空着时
/// 拿它当真值显示，跟输出目录、预设文件那两格一个做法。那格写的就是**目录**，
/// 不再是 exe 本身（见 `render::resolve_ffmpeg_exe`）。
#[tauri::command]
pub(crate) fn get_ffmpeg_path() -> Result<Option<String>, InvokeError> {
    (|| Ok(render::find_ffmpeg_dir()?))().map_err(InvokeError::from_anyhow)
}

/// 启动时自动下载 FFmpeg，成功后返回 ffmpeg 的完整路径。
///
/// 进度走 `ffmpeg-download` 事件（见 `ffmpeg_download::Progress`），前端弹窗照着画进度条。
#[tauri::command]
pub(crate) async fn download_ffmpeg(app: tauri::AppHandle) -> Result<String, InvokeError> {
    ffmpeg_download::download_ffmpeg(&app)
        .await
        .map_err(InvokeError::from_anyhow)
}

/// 取消正在进行的自动下载（弹窗上的「取消」）。只置一个开关，下载循环自己收尾。
#[tauri::command]
pub(crate) fn cancel_ffmpeg_download() {
    ffmpeg_download::cancel_download();
}

#[tauri::command]
pub(crate) async fn check_ffmpeg_filter(ffmpeg: Option<String>) -> bool {
    // 设置页那格给的是 **ffmpeg 所在目录**，这里换算成可执行文件再验；
    // 传 exe 路径过来的老调用方也照旧能用。
    let ffmpeg = if let Some(ffmpeg) = ffmpeg {
        render::resolve_ffmpeg_exe(ffmpeg)
    } else if let Ok(Some(ffmpeg)) = render::find_ffmpeg() {
        render::resolve_ffmpeg_exe(ffmpeg)
    } else {
        return false;
    };

    info!("[编码器] ffmpeg 路径：{}", ffmpeg.display());

    if !render::test_ffmpeg(&ffmpeg) {
        return false;
    }

    let output = Command::new(&ffmpeg)
        .arg("-filters")
        .output()
        .await
        .expect("failed get output");

    let stderr = String::from_utf8(output.stderr).unwrap_or_default();
    if !stderr.contains("ffmpeg") {
        error!("[编码器] 找不到 ffmpeg：把 ffmpeg.exe 放到程序目录，或在设置里填它所在的目录");
        return false;
    }

    let stdout = String::from_utf8(output.stdout).unwrap_or_default();
    let filter_required = ["aresample", "alimiter", "acompressor", "volume"];
    let mut complete = true;
    for i in filter_required {
        if !stdout.contains(i) {
            error!("[编码器] 这份 ffmpeg 缺滤镜 {i}：换一份完整版（full build，带 libmp3lame / libx264 的那类）");
            complete = false;
        }
    }
    return complete;
}

#[tauri::command]
pub(crate) async fn get_encoder(hevc: bool) -> Result<Option<String>, InvokeError> {
    (|| {
        let Some(ffmpeg) = render::find_ffmpeg()? else {
            bail!("找不到 FFmpeg：把 ffmpeg.exe 放到程序目录下，或在设置里指定它所在的目录")
        };
        let config = RenderConfig {
            hevc,
            ..RenderConfig::default()
        };
        let encoder_list = if config.hevc {
            ENCODER_LIST_HEVC
        } else {
            ENCODER_LIST_AVC
        };
        Ok(render::get_encoder(&ffmpeg, &config, encoder_list, false))
    })()
    .map_err(InvokeError::from_anyhow)
}

#[tauri::command]
pub(crate) async fn test_encoder(encoder: &str) -> Result<bool, InvokeError> {
    (|| {
        let Some(ffmpeg) = render::find_ffmpeg()? else {
            bail!("找不到 FFmpeg：把 ffmpeg.exe 放到程序目录下，或在设置里指定它所在的目录")
        };
        Ok(render::test_encoder(&ffmpeg, encoder))
    })()
    .map_err(InvokeError::from_anyhow)
}

#[tauri::command]
pub(crate) async fn export_pez(
    chart_path: String,
    output_path: String,
    minify: bool,
) -> Result<(), InvokeError> {
    wrap_async(async move {
        info!("[谱面] 导出谱面包：{} -> {}", chart_path, output_path);
        let chart_path = PathBuf::from(chart_path);
        let output_path = PathBuf::from(output_path);

        if !chart_path.exists() || !chart_path.is_dir() {
            bail!("Not a directory");
        }

        let mut files = collect_chart_files(chart_path.clone(), chart_path.clone())?;
        if minify {
            let mut fs: Box<dyn FileSystem + Send + Sync + 'static> =
                fs::fs_from_file(&chart_path)
                    .with_context(|| mtl!("read-chart-failed", "path" => chart_path.display().to_string()))?;
            let info = fs::load_info(fs.deref_mut())
                .await
                .with_context(|| mtl!("load-info-failed", "path" => chart_path.display().to_string()))?;
            let chart_data = tokio::fs::read_to_string(chart_path.join(&info.chart)).await?;
            let chart_json: dps::parse::RPEChart = serde_json::from_str(&chart_data)?;
            let chart_minified = serde_json::to_string(&chart_json)?;
            let chart_minified_path = chart_path.join("tempfile_minified.json");
            tokio::fs::write(&chart_minified_path, chart_minified).await?;

            if let Err(_) = fs.load_file("info.yml").await {
                let info_path = chart_path.join("tempfile_info.yml");
                let info_yaml = serde_yaml::to_string(&info)?;
                tokio::fs::write(&info_path, info_yaml).await?;
                files.insert(String::from("info.yml"), info_path);
            };

            files.remove(&info.chart);
            files.insert(info.chart, chart_minified_path);
        }

        let res_path = chart_path.parent().unwrap().join("shaders").join("pr");

        let extra_file = chart_path.join("extra.json");
        if extra_file.exists() {
            let mut shaders = Vec::new();
            let extra: Extra = serde_json::from_str(&std::fs::read_to_string(extra_file)?)?;
            for effect in extra.effects {
                if let Some(shader) = effect.shader.strip_prefix("/") {
                    let shader = shader.to_string();
                    if shader.ends_with("_pr.glsl") && !shaders.contains(&shader) {
                        shaders.push(shader);
                    }
                }
            }
            for shader in shaders {
                let shader_path = chart_path.join(&shader);
                let rpe_shader_path = res_path.join(&shader);
                if !shader_path.exists() && rpe_shader_path.exists() {
                    files.insert(shader, rpe_shader_path);
                }
            }
        }
        info!("[输出] 文件：{files:?}");

        create_zip(output_path, files).await?;
        Ok(())
    })
    .await
}

#[tauri::command]
pub(crate) async fn delete_path(path: String) -> Result<(), InvokeError> {
    wrap_async(async move {
        let path = PathBuf::from(path);
        if path.exists() && path.is_dir() {
            info!("[输出] 删除 {}", path.display());
            common::remove_dir_retry(&path).await?;
        } else if path.exists() {
            bail!("Not a directory");
        }
        Ok(())
    })
    .await
}

/// 删掉一个文件（目录不归它管，见 `delete_path`）。
/// 文件本来就不在也算成功 —— 「取消渲染并移除文件」可能遇到还没落盘的输出。
/// 文件被占着（刚取消渲染时 ffmpeg 还没退出、或者播放器开着这个视频）时
/// 会退避重试几秒再报错，见 `common::remove_file_retry`。
#[tauri::command]
pub(crate) async fn delete_file(path: String) -> Result<(), InvokeError> {
    wrap_async(async move {
        let path = PathBuf::from(path);
        if path.is_file() {
            info!("[输出] 删除 {}", path.display());
            remove_file_retry(&path).await?;
        }
        Ok(())
    })
    .await
}

#[tauri::command]
pub(crate) async fn delete_autosave(path: String) -> Result<(), InvokeError> {
    wrap_async(async move {
        let path = PathBuf::from(path);
        if path.exists() && path.is_dir() {
            let mut entries = tokio::fs::read_dir(&path).await?;

            while let Some(entry) = entries.next_entry().await? {
                let file_path = entry.path();
                if let Some(file_name) = file_path.file_name().and_then(|s| s.to_str()) {
                    if file_name.starts_with("AutoSave_") {
                        info!("[输出] 删除 {}", file_path.display());
                        tokio::fs::remove_file(file_path).await?;
                    }
                }
            }
        } else {
            bail!("Not a directory");
        }
        Ok(())
    })
    .await
}

#[tauri::command]
pub(crate) async fn save_info(path: String, info: ChartInfo) -> Result<(), InvokeError> {
    wrap_async(async move {
        let file = PathBuf::from(path);
        info!("[配置] 保存 {}", file.display());
        let string = serde_yaml::to_string(&info)?;
        std::fs::write(file, string)?;
        Ok(())
    })
    .await
}

#[tauri::command]
pub(crate) async fn read_info(path: String) -> Result<ChartInfo, InvokeError> {
    wrap_async(async move {
        let file = PathBuf::from(path);
        info!("[配置] 读取 {}", file.display());
        let info = serde_yaml::from_reader(BufReader::new(std::fs::File::open(file)?))?;
        Ok(info)
    })
    .await
}
