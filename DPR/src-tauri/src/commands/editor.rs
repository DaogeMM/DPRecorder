//! 编辑窗口：草稿、媒体、谱面列表、导出。

use crate::*;

/// 编辑窗口的标签：独立于主窗口的一个 webview（`index.html?editor=1`）。
pub(crate) const EDITOR_WINDOW_LABEL: &str = "editor";

/// 主窗口又点了另一张谱面 / 换了草稿时发给编辑窗口的事件：窗口开着就换内容，不另开第二个。
pub(crate) const EDITOR_DRAFT_EVENT: &str = "editor-draft-changed";

/// 编辑窗口当前在编辑的草稿 id。
///
/// 不塞进窗口的 URL：窗口起来之后本来就要读草稿内容，统一从这里取省一次编解码。
pub(crate) static EDITOR_DRAFT: std::sync::Mutex<Option<String>> = std::sync::Mutex::new(None);

/// 切到某个草稿（编辑窗口自己新建 / 切换草稿时调）。
///
/// 记下来是为了「主窗口再点同一张谱面」时能认出这个窗口已经在编辑那个草稿了。
#[tauri::command]
pub(crate) fn set_editor_draft(id: String) -> Result<(), InvokeError> {
    *EDITOR_DRAFT.lock().unwrap() = Some(id);
    Ok(())
}

/// 决定这次要开哪个草稿：给了 id 就用它，只给谱面路径就找一份引用了它的草稿、没有就新建。
pub(crate) async fn resolve_editor_draft(path: Option<String>, draft: Option<String>) -> Result<String> {
    if let Some(id) = draft {
        return Ok(id);
    }
    let Some(path) = path else {
        return Ok(drafts::create(None)?.id);
    };
    if let Some(existing) = drafts::find_by_chart(&path) {
        return Ok(existing.id);
    }

    // 新草稿：只把用户点名的那份谱面挂到「谱面」轨道上，名字先照曲名起
    // （解析不出来就留自动编号的名字）。音乐与曲绘由用户自己往轨道上放。
    // 路径可能是一个摊开的谱面包目录，这时挑出目录里真正的谱面文件。
    let mut created = drafts::create(None)?;
    if let Ok(info) = load_editor_chart_info(Path::new(&path)).await {
        if !info.name.trim().is_empty() {
            created.name = info.name.clone();
        }
    }
    let chart = if Path::new(&path).is_dir() {
        drafts::chart_file_in(Path::new(&path))
    } else {
        Some(Path::new(&path).to_path_buf())
    };
    if let Some(chart) = chart {
        if let Ok(media) = drafts::media_from_path(&chart) {
            created.assign(media);
        }
    }
    Ok(drafts::save(created)?.id)
}

/// 打开编辑窗口 —— 独立窗口，不是主窗口里的一页。
///
/// 三种进法：`draft` 给了就直接开那个草稿；只给 `path`（主窗口「谱面修改」点了一张谱面）
/// 就找引用这份谱面的草稿、没有就新建一个把谱面挂上去；两个都没给就开一个新草稿。
///
/// 已经开着时不再开第二个：把焦点切过去，再发 `editor-draft-changed` 让它换草稿
/// （窗口位置、大小都是用户自己调的，关掉重开就全丢了）。
///
/// **必须是 `async fn`**：同步命令跑在主线程上，而建窗口要等主线程的
/// 事件循环，同步写法会把两边互相等死（界面看起来没反应）。
#[tauri::command]
pub(crate) async fn open_editor_window(
    app: tauri::AppHandle,
    path: Option<String>,
    draft: Option<String>,
) -> Result<(), InvokeError> {
    let id = resolve_editor_draft(path, draft)
        .await
        .map_err(InvokeError::from_anyhow)?;
    *EDITOR_DRAFT.lock().unwrap() = Some(id.clone());

    (|| {
        if let Some(window) = app.get_webview_window(EDITOR_WINDOW_LABEL) {
            window.set_focus()?;
            window.emit(EDITOR_DRAFT_EVENT, id.clone())?;
            return Ok(());
        }

        let window = tauri::WebviewWindowBuilder::new(
            &app,
            EDITOR_WINDOW_LABEL,
            tauri::WebviewUrl::App("index.html?editor=1".into()),
        )
        // 无系统标题栏：和主窗口一样，标题栏由页面自己画（那条 `.editor-titlebar`
        // 同时是拖拽区与窗口按钮），否则会多出一条重复的标题栏。
        .title("DPEditor")
        .decorations(false)
        .inner_size(1600.0, 1000.0)
        .min_inner_size(1100.0, 700.0)
        .build()?;

        // 后建的窗口不一定拿到前台激活，显式抬到前面。
        window.unminimize()?;
        window.show()?;
        window.set_focus()?;

        info!("[编辑窗口] 打开编辑窗口：草稿 {id}");
        Ok(())
    })()
    .map_err(InvokeError::from_anyhow)
}

/// 编辑窗口启动时问「我要编辑哪个草稿」。
#[tauri::command]
pub(crate) fn editor_context() -> Option<String> {
    EDITOR_DRAFT.lock().unwrap().clone()
}

/// 草稿列表（最近改过的排前面），编辑窗口的「草稿」菜单用它。
#[tauri::command]
pub(crate) fn list_editor_drafts() -> Result<Vec<drafts::EditorDraft>, InvokeError> {
    drafts::list().map_err(InvokeError::from_anyhow)
}

/// 读一个草稿。
#[tauri::command]
pub(crate) fn load_editor_draft(id: String) -> Result<drafts::EditorDraft, InvokeError> {
    drafts::load(&id).map_err(InvokeError::from_anyhow)
}

/// 新建一个空草稿（名字缺省时自动编号）。
#[tauri::command]
pub(crate) fn create_editor_draft(name: Option<String>) -> Result<drafts::EditorDraft, InvokeError> {
    drafts::create(name).map_err(InvokeError::from_anyhow)
}

/// 保存草稿（轨道上放了什么、名字改没改都在这里面）。
#[tauri::command]
pub(crate) fn save_editor_draft(draft: drafts::EditorDraft) -> Result<drafts::EditorDraft, InvokeError> {
    drafts::save(draft).map_err(InvokeError::from_anyhow)
}

/// 删掉一个草稿（连同它那个目录）。
#[tauri::command]
pub(crate) fn delete_editor_draft(id: String) -> Result<(), InvokeError> {
    (|| Ok(drafts::remove(&id)?))().map_err(InvokeError::from_anyhow)
}

/// 打开草稿目录：`<程序目录>/dpe/editor/drafts`。
#[tauri::command]
pub(crate) fn open_editor_drafts_folder() -> Result<(), InvokeError> {
    (|| {
        let dir = drafts::drafts_dir()?;
        info!("[编辑窗口] 打开草稿目录 {}", dir.display());
        open_folder(&dir)?;
        Ok(())
    })()
    .map_err(InvokeError::from_anyhow)
}

/// 把用户挑中的文件包成素材项（**不复制文件**，只记路径）。
///
/// 认不出种类的那些跳过：一次挑十个文件里混了一个 `.txt`，不该让整次导入失败；
/// 一个都没认出来才报错，由前端提示支持哪些格式。
///
/// 拖进来的是文件夹时把它里面的素材摊开收进来（往后最多三十一层，跳过以 `.` 开头的项），
/// 但目录本身永远不当成「一张谱面」——谱面轨道只收谱面文件。`.pez` / `.zip` 不按文件收：
/// 解开成一层文件夹，素材库按包名建文件夹装它里面的东西。
#[tauri::command]
pub(crate) fn import_editor_media(paths: Vec<String>) -> Result<Vec<drafts::MediaInDir>, InvokeError> {
    (|| Ok(drafts::media_import(&paths)?))().map_err(InvokeError::from_anyhow)
}

/// 把一个文件夹里认得出的素材全部包成素材项（同样只记路径，不复制）。
///
/// 用给素材库的「导入素材 → 选文件夹」：谱面包目录里那些 json / 音频 / 曲绘一次就都进素材库
/// （往后最多三十一层），另外带回每一项在选中目录下的相对目录，素材库照它建出真实的文件夹层级；
/// 目录里的 `.pez` / `.zip` 解开成一层文件夹，不按压缩包文件出现。
#[tauri::command]
pub(crate) fn import_editor_media_dir(dir: String) -> Result<Vec<drafts::MediaInDir>, InvokeError> {
    (|| Ok(drafts::media_import_in_dir(Path::new(&dir))?))().map_err(InvokeError::from_anyhow)
}

/// 读一个素材文件的原始字节（预览区把音频 / 曲绘塞进播放器，曲绘也用它出缩略图）。
#[tauri::command]
pub(crate) fn read_editor_media(path: String) -> Result<tauri::ipc::Response, InvokeError> {
    (|| {
        let bytes =
            std::fs::read(&path).with_context(|| format!("读取素材失败：{path}"))?;
        Ok(tauri::ipc::Response::new(bytes))
    })()
    .map_err(InvokeError::from_anyhow)
}

/// 解析一份歌词文件（`.srt` / `.lrc` / `.ass` / `.ssa` / `.vtt`）：一句一条，带回起止时间。
///
/// 编辑窗口拿到这些句子后一句一个片段地铺到一条特效轨上（每个片段是一个文字噪域），
/// 所以这里只负责读时间与文字；`.lrc` 没有结束时间，由前端按下一句的起点补。
#[tauri::command]
pub(crate) fn parse_editor_lyrics(path: String) -> Result<Vec<lyrics::LyricLine>, InvokeError> {
    (|| Ok(lyrics::parse(Path::new(&path))?))().map_err(InvokeError::from_anyhow)
}

/// 挑出已经不存在的素材路径（草稿只记路径，原文件被挪走或删掉时要能看出来）。
#[tauri::command]
pub(crate) fn missing_editor_media(paths: Vec<String>) -> Vec<String> {
    paths
        .into_iter()
        .filter(|path| !Path::new(path).exists())
        .collect()
}

/// 编辑窗口列表里的一张谱面：摊开后的目录 + 解析出来的谱面信息。
#[derive(Serialize)]
pub(crate) struct EditorChartEntry {
    path: String,
    info: ChartInfo,
}

/// 扫一遍编辑窗口的谱面目录，`<程序目录>/dpe/editor/charts` 下**每个子目录就是一张谱面**。
///
/// 列表以这个目录为准：重名目录（`名字` 与 `名字 (2)`）各自一张，不按曲名合并；
/// 目录里多出来的（用户自己拷进去的、重新解包的）也照列，少了的由前端去掉卡片。
/// 单个目录解析不了（不是谱面、文件被删了一半）只跳过它，不让整张列表失败。
#[tauri::command]
pub(crate) async fn list_editor_charts() -> Result<Vec<EditorChartEntry>, InvokeError> {
    wrap_async(async move {
        let dir = common::editor_charts_dir()?;
        let mut paths = Vec::new();
        for entry in std::fs::read_dir(&dir)
            .with_context(|| format!("读取谱面列表文件夹失败：{}", dir.display()))?
        {
            let path = entry?.path();
            if path.is_dir() {
                paths.push(path);
            }
        }
        // 目录名的顺序就是默认顺序（前端还会按自己的排序规则再排一次）
        paths.sort();

        let mut charts = Vec::with_capacity(paths.len());
        for path in paths {
            match load_editor_chart_info(&path).await {
                Ok(info) => charts.push(EditorChartEntry {
                    path: path.to_string_lossy().to_string(),
                    info,
                }),
                Err(err) => warn!(
                    "[编辑窗口] 跳过无法解析的谱面 {}：{}",
                    path.display(),
                    common::error_chain(&err)
                ),
            }
        }
        Ok(charts)
    })
    .await
}

/// 网页播放器要的谱面资源清单：谱面里的全部文件，相对路径用 `/` 分隔。
///
/// 谱面既可能是**目录**（摊开的一份），也可能是 `.pez` / `.zip`（草稿直接引用用户那份包），
/// 两种都要能列：目录走递归，包就读 zip 的条目表。从解包缓存里摊出来的谱面包（素材库把压缩包
/// 解开的那些）按**整包**列：谱面轨道只拿了包里的某个 json，播放器却还要包里的曲绘与配置。
///
/// 播放器（`DPS/dps/src/bin/wasm_player.rs` 编出来的 wasm）在浏览器里没有文件系统，谱面
/// 资源由前端读成字节、塞进它的内存文件系统，所以要先把文件名列出来。
#[tauri::command]
pub(crate) async fn list_editor_chart_files(path: String) -> Result<Vec<String>, InvokeError> {
    let root = PathBuf::from(&path);
    let package = if root.is_dir() { Some(root.clone()) } else { editor_unpacked_root(&root) };
    if let Some(package) = package {
        return wrap_async(async move {
            let mut files = Vec::new();
            collect_editor_chart_files(&package, &package, &mut files)?;
            files.sort();
            Ok(files)
        })
        .await;
    }
    (|| {
        let file = std::fs::File::open(&root)
            .with_context(|| format!("打不开谱面包：{}", root.display()))?;
        let mut archive = match zip::ZipArchive::new(file) {
            Ok(archive) => archive,
            // 散装谱面：只有一个 json / pec 文件，没有包可拆。
            Err(_) => {
                let name = root
                    .file_name()
                    .map(|it| it.to_string_lossy().into_owned())
                    .unwrap_or_default();
                if name.is_empty() {
                    bail!("无法识别为谱面：{} 不是有效的谱面包", root.display());
                }
                return Ok(vec![name]);
            }
        };
        let mut files = Vec::with_capacity(archive.len());
        for index in 0..archive.len() {
            let entry = archive.by_index(index)?;
            if entry.is_dir() {
                continue;
            }
            files.push(entry.name().replace('\\', "/"));
        }
        files.sort();
        Ok(files)
    })()
    .map_err(InvokeError::from_anyhow)
}

/// 谱面文件是不是从解包缓存里摊出来的：是就返回那个包解出来的根目录。
///
/// 压缩包解开后谱面轨道拿到的只是包里的某个 json，播放器却要整包（曲绘、`info.txt` 这些），
/// 所以按缓存目录的第一段找回包的根。
pub(crate) fn editor_unpacked_root(path: &Path) -> Option<PathBuf> {
    let cache = common::editor_unpacked_dir().ok()?;
    let rel = path.strip_prefix(&cache).ok()?;
    let root = cache.join(rel.components().next()?);
    root.is_dir().then_some(root)
}

/// 把 `/` 分隔的条目名拼到目录上；空段、`.`、`..` 一律拒绝（不许跳出谱面包）。
pub(crate) fn join_entry(dir: &Path, name: &str) -> Result<PathBuf> {
    let mut full = dir.to_path_buf();
    for seg in name.split('/') {
        if seg.is_empty() || seg == "." || seg == ".." {
            bail!("非法的谱面文件名：{name}");
        }
        full.push(seg);
    }
    Ok(full)
}

/// 递归收集谱面目录里的文件（相对路径用 `/`），读不了的子项跳过。
pub(crate) fn collect_editor_chart_files(root: &Path, dir: &Path, out: &mut Vec<String>) -> Result<()> {
    for entry in
        std::fs::read_dir(dir).with_context(|| format!("读取谱面目录失败：{}", dir.display()))?
    {
        let entry = entry?;
        let path = entry.path();
        if path.is_dir() {
            collect_editor_chart_files(root, &path, out)?;
        } else if let Ok(rel) = path.strip_prefix(root) {
            out.push(rel.to_string_lossy().replace('\\', "/"));
        }
    }
    Ok(())
}

/// 读谱面里的一个文件，按原始字节回给前端（网页播放器把它们塞进 wasm 内存文件系统）。
///
/// 目录与 `.pez` / `.zip` 都认：目录按相对路径拼，包按 zip 条目名取；
/// 散装谱面（单个 `.json`）的条目名就是文件名本身，解包缓存里摊出来的则相对包的根。
#[tauri::command]
pub(crate) fn read_editor_chart_file(path: String, name: String) -> Result<tauri::ipc::Response, InvokeError> {
    (|| {
        let root = PathBuf::from(&path);
        if !root.is_dir() {
            // 解包缓存里的谱面包：条目名相对包根，谱面本身可能就在包里的子目录下
            if let Some(package) = editor_unpacked_root(&root) {
                let full = join_entry(&package, &name)?;
                let bytes = std::fs::read(&full)
                    .with_context(|| format!("读取谱面文件失败：{}", full.display()))?;
                return Ok(tauri::ipc::Response::new(bytes));
            }
            let file = std::fs::File::open(&root)
                .with_context(|| format!("打不开谱面包：{}", root.display()))?;
            let mut archive = match zip::ZipArchive::new(file) {
                Ok(archive) => archive,
                // 散装谱面只有一个文件，条目名就是文件名本身。
                Err(_) => {
                    let single = root
                        .file_name()
                        .map(|it| it.to_string_lossy().into_owned())
                        .unwrap_or_default();
                    if single != name {
                        bail!("{} 里没有 {name}", root.display());
                    }
                    let bytes = std::fs::read(&root)
                        .with_context(|| format!("读取谱面文件失败：{}", root.display()))?;
                    return Ok(tauri::ipc::Response::new(bytes));
                }
            };
            let mut entry = archive
                .by_name(&name)
                .with_context(|| format!("谱面包里没有 {name}"))?;
            let mut bytes = Vec::with_capacity(entry.size() as usize);
            std::io::copy(&mut entry, &mut bytes)
                .with_context(|| format!("读取谱面包条目失败：{name}"))?;
            return Ok(tauri::ipc::Response::new(bytes));
        }

        let full = join_entry(&root, &name)?;
        let bytes = std::fs::read(&full)
            .with_context(|| format!("读取谱面文件失败：{}", full.display()))?;
        Ok(tauri::ipc::Response::new(bytes))
    })()
    .map_err(InvokeError::from_anyhow)
}

/// 导出包里塞的空谱面：谱面轨道空着也得有一张，播放器没有谱面起不来。
///
/// 与预览里塞的那张一致：PGR 格式，一条判定线，没有任何音符。
pub(crate) const EMPTY_EDITOR_CHART: &str = r#"{"formatVersion":3,"offset":0,"judgeLineList":[{"bpm":120,"speedEvents":[],"notesAbove":[],"notesBelow":[],"judgeLineMoveEvents":[],"judgeLineRotateEvents":[],"judgeLineDisappearEvents":[]}]}"#;

/// 导出包里一个条目的来源：磁盘上的文件按路径现读，内存里生成的（`info.txt`、空谱面）直接给字节。
pub(crate) enum ExportEntry {
    File(PathBuf),
    Bytes(Vec<u8>),
}

/// 把草稿导出成 `<dpe>/editor/output/<曲名>_<草稿名>.pez`，返回文件的绝对路径。
///
/// 条件是**放了音乐 + 写了曲名**：播放器没有音乐就起不来（引擎的谱面长度取音乐长度），
/// 没有曲名的包在任何列表里都只能显示成文件名。谱面、曲绘都可以空着 —— 谱面空着就塞一张
/// 空谱面，曲绘空着就黑屏。
///
/// 包里的内容就是「谱面包 + 音乐 + 曲绘 + 一份 `info.txt`」：谱面包按整包带上（目录递归、
/// 压缩包读条目、解包缓存里摊出来的按包根找回整包），音乐与曲绘按原文件名铺在根上，
/// `info.txt` 最后写，盖掉包里自带的那份。
///
/// `block_areas` 是编辑器里特效轨铺出来的噪域方块（谱面顶层 `blockAreaList` 的原生条目）：
/// 引擎只认谱面里的噪域，别的入口都没有，所以在这一步并进谱面字节。只动 `.json` 谱面，
/// `.pec` 没有噪域这个字段，原样带出去。
#[tauri::command]
pub(crate) fn export_editor_draft(
    draft: drafts::EditorDraft,
    block_areas: Option<serde_json::Value>,
) -> Result<String, InvokeError> {
    (|| {
        let title = draft.info.name.trim();
        if title.is_empty() {
            bail!("还没有写曲名，导出不了");
        }
        let music = draft.music.as_ref().context("还没有放音乐，导出不了")?;
        let music_path = PathBuf::from(&music.path);
        if !music_path.is_file() {
            bail!("音乐文件不在了：{}", music_path.display());
        }
        let music_name = file_name_of(&music_path)?;

        let mut entries: Vec<(String, ExportEntry)> = Vec::new();
        // 谱面包：条目名相对包根
        if let Some(chart) = draft.chart.as_ref() {
            let chart_path = PathBuf::from(&chart.path);
            let package = if chart_path.is_dir() {
                Some(chart_path.clone())
            } else {
                editor_unpacked_root(&chart_path)
            };
            match package {
                Some(root) => {
                    let mut files = Vec::new();
                    collect_editor_chart_files(&root, &root, &mut files)?;
                    for name in files {
                        let source = join_entry(&root, &name)?;
                        push_export_entry(&mut entries, name, ExportEntry::File(source));
                    }
                }
                None if chart_path.is_file() => {
                    match std::fs::File::open(&chart_path).map(zip::ZipArchive::new) {
                        // 还没解开过的 `.pez` / `.zip`：条目整份读进内存，谱面包大多只有几 MB
                        Ok(Ok(mut archive)) => {
                            for index in 0..archive.len() {
                                let mut entry = archive.by_index(index)?;
                                if entry.is_dir() {
                                    continue;
                                }
                                let name = entry.name().replace('\\', "/");
                                let mut bytes = Vec::with_capacity(entry.size() as usize);
                                std::io::copy(&mut entry, &mut bytes)
                                    .with_context(|| format!("读取谱面包条目失败：{name}"))?;
                                push_export_entry(&mut entries, name, ExportEntry::Bytes(bytes));
                            }
                        }
                        // 散装谱面（单个 json / pec）：条目名就是文件名本身
                        _ => {
                            push_export_entry(
                                &mut entries,
                                file_name_of(&chart_path)?,
                                ExportEntry::File(chart_path.clone()),
                            );
                        }
                    }
                }
                // 谱面文件已经不在了：当作没放谱面
                None => {}
            }
        }

        // 谱面轨道上挂着的那份，包里没有就按包里的第一个谱面找
        let wanted = draft
            .chart
            .as_ref()
            .map(|it| PathBuf::from(&it.path))
            .and_then(|it| it.file_name().map(|it| it.to_string_lossy().into_owned()))
            .unwrap_or_default();
        let chart_name = entries
            .iter()
            .map(|(name, _)| name.clone())
            .find(|name| !wanted.is_empty() && (*name == wanted || name.ends_with(&format!("/{wanted}"))))
            .or_else(|| {
                entries
                    .iter()
                    .map(|(name, _)| name.clone())
                    .find(|name| is_editor_chart_name(name))
            });
        let chart_name = match chart_name {
            Some(name) => name,
            None => {
                push_export_entry(
                    &mut entries,
                    "editor-empty.json".to_owned(),
                    ExportEntry::Bytes(EMPTY_EDITOR_CHART.as_bytes().to_vec()),
                );
                "editor-empty.json".to_owned()
            }
        };

        // 特效轨铺出来的噪域并进谱面字节：引擎没有别的入口能加噪域（见 `inject_block_areas`）。
        // 材质跟着每条噪域走（条目里的 `material`），不用再往包里塞渲染配置。
        if let Some(areas) = block_areas.as_ref().and_then(|it| it.as_array()) {
            if !areas.is_empty() {
                inject_block_areas(&mut entries, &chart_name, areas)?;
            }
        }

        // 音乐、曲绘铺在包根上，按原文件名
        push_export_entry(&mut entries, music_name.clone(), ExportEntry::File(music_path));
        let mut cover_name = None;
        if let Some(cover) = draft.cover.as_ref() {
            let cover_path = PathBuf::from(&cover.path);
            if cover_path.is_file() {
                let name = file_name_of(&cover_path)?;
                push_export_entry(&mut entries, name.clone(), ExportEntry::File(cover_path));
                cover_name = Some(name);
            }
        }

        // `info.txt` 最后写，盖掉包里自带的那份
        let mut info = String::from("#\n");
        info.push_str(&format!("Name: {title}\n"));
        for (key, value) in [
            ("Level", draft.info.difficulty.trim()),
            ("Charter", draft.info.charter.trim()),
            ("Composer", draft.info.composer.trim()),
        ] {
            if !value.is_empty() {
                info.push_str(&format!("{key}: {value}\n"));
            }
        }
        info.push_str(&format!("Chart: {chart_name}\nMusic: {music_name}\n"));
        if let Some(cover) = cover_name.as_ref() {
            info.push_str(&format!("Image: {cover}\n"));
        }
        push_export_entry(
            &mut entries,
            "info.txt".to_owned(),
            ExportEntry::Bytes(info.into_bytes()),
        );

        let draft_name = match draft.name.trim() {
            "" => "未命名草稿".to_owned(),
            name => common::safe_file_name(name),
        };
        let output = common::editor_output_dir()?
            .join(format!("{}_{draft_name}.pez", common::safe_file_name(title)));

        let mut pack = common::ZipPack::create(&output, 9)?;
        let mut buffer = vec![0u8; 1 << 20];
        for (name, entry) in entries {
            match entry {
                ExportEntry::Bytes(bytes) => pack.bytes(&name, &bytes)?,
                ExportEntry::File(path) => {
                    let mut source = std::fs::File::open(&path)
                        .with_context(|| format!("读取文件失败：{}", path.display()))?;
                    pack.entry(&name, |out| {
                        loop {
                            let read = std::io::Read::read(&mut source, &mut buffer)?;
                            if read == 0 {
                                return Ok(());
                            }
                            std::io::Write::write_all(out, &buffer[..read])?;                        }
                    })?;
                }
            }
        }
        pack.finish()?;
        Ok(output.to_string_lossy().into_owned())
    })()
    .map_err(InvokeError::from_anyhow)
}

/// 导出包里的条目名：重名时后写的盖掉先写的（`info.txt`、音乐、曲绘要压过包里那份）。
pub(crate) fn push_export_entry(entries: &mut Vec<(String, ExportEntry)>, name: String, entry: ExportEntry) {
    match entries.iter_mut().find(|(it, _)| *it == name) {
        Some(slot) => slot.1 = entry,
        None => entries.push((name, entry)),
    }
}

/// 把噪域方块追加到导出谱面的顶层 `blockAreaList`（PGR 与 RPE 都读这个字段）。
///
/// 谱面本来就有噪域时接在它后面：编辑器加的特效叠在谱面自带的上面，跟预览里看到的一致。
/// `.pec` 没有噪域字段、读不动的谱面也不算错 —— 这两种情况原样带出去，别把用户的谱面改坏。
pub(crate) fn inject_block_areas(
    entries: &mut Vec<(String, ExportEntry)>,
    chart_name: &str,
    areas: &[serde_json::Value],
) -> Result<()> {
    if !chart_name.to_ascii_lowercase().ends_with(".json") {
        return Ok(());
    }
    let Some(slot) = entries.iter_mut().find(|(name, _)| name == chart_name) else {
        return Ok(());
    };
    let bytes = match &slot.1 {
        ExportEntry::Bytes(bytes) => bytes.clone(),
        ExportEntry::File(path) => {
            std::fs::read(path).with_context(|| format!("读取谱面文件失败：{}", path.display()))?
        }
    };
    let Ok(mut chart) = serde_json::from_slice::<serde_json::Value>(&bytes) else {
        return Ok(());
    };
    let Some(object) = chart.as_object_mut() else {
        return Ok(());
    };
    let list = object
        .entry("blockAreaList")
        .or_insert_with(|| serde_json::Value::Array(Vec::new()));
    match list.as_array_mut() {
        Some(list) => list.extend(areas.iter().cloned()),
        // 手改过的谱面把 `blockAreaList` 写成了别的东西：整份换成编辑器算出来的那些
        None => *list = serde_json::Value::Array(areas.to_vec()),
    }
    slot.1 = ExportEntry::Bytes(
        serde_json::to_vec(&chart).context("把噪域写进谱面失败")?,
    );
    Ok(())
}

/// 文件名的文本形式；没有文件名（路径以 `..` 结尾之类）就是出错。
pub(crate) fn file_name_of(path: &Path) -> Result<String> {
    path.file_name()
        .map(|it| it.to_string_lossy().into_owned())
        .filter(|it| !it.is_empty())
        .with_context(|| format!("文件没有文件名：{}", path.display()))
}

/// 条目名是不是谱面文件（与 [`drafts::classify`] 同一个口径：`json` / `pec`）。
pub(crate) fn is_editor_chart_name(name: &str) -> bool {
    Path::new(name)
        .extension()
        .map(|it| {
            let extension = it.to_string_lossy().to_ascii_lowercase();
            extension == "json" || extension == "pec"
        })
        .unwrap_or(false)
}

/// 读一张摊开后的谱面的信息（与 `parse_chart` 同一条路，只是不经过命令层）。
pub(crate) async fn load_editor_chart_info(path: &Path) -> Result<ChartInfo> {
    let mut fs: Box<dyn FileSystem + Send + Sync + 'static> = fs::fs_from_file(path)
        .with_context(|| mtl!("read-chart-failed", "path" => path.display().to_string()))?;
    fs::load_info(fs.deref_mut())
        .await
        .with_context(|| mtl!("load-info-failed", "path" => path.display().to_string()))
}

/// DPE「生成谱面」：复制源 `.pez`，把谱面修改写进它的 `config.toml`，落到
/// `<程序目录>/dpe/modify/<原名>.(<修改1>→<修改2>).pez`，返回新文件的绝对路径。
///
/// 修改以 `config.toml` 的形式跟着谱面走：渲染页导入这张谱面时会把它们合并进工作
/// 配置（`chart_config::read`），所以不必改动谱面本体，也就不受「引擎没有谱面写出
/// 能力」的限制。源包里原有的 `config.toml` 先经白名单过滤再与新修改合并，
/// 用户自己写的东西不会丢。
///
/// `labels` 是生效的修改名（按落地顺序，纯配置谱面时就是「纯配置谱面」）：文件名与难度
/// 都由它拼，口径同渲染页的 `chartModMarker`。
#[tauri::command]
pub(crate) async fn dpe_generate_modified(
    source: String,
    labels: Vec<String>,
    entries: serde_json::Map<String, serde_json::Value>,
) -> Result<String, InvokeError> {
    async fn inner(
        source: String,
        labels: Vec<String>,
        entries: serde_json::Map<String, serde_json::Value>,
    ) -> anyhow::Result<String> {
        let source = std::path::PathBuf::from(source);
        if !source.is_file() {
            anyhow::bail!("谱面包不存在：{}", source.display());
        }
        let stem = source
            .file_stem()
            .map(|it| it.to_string_lossy().to_string())
            .filter(|it| !it.is_empty())
            .ok_or_else(|| anyhow::anyhow!("谱面包没有文件名：{}", source.display()))?;

        let labels = labels
            .into_iter()
            .map(|it| it.trim().to_owned())
            .filter(|it| !it.is_empty())
            .collect::<Vec<_>>();

        // 源谱面若已经是「（内容）」式的修改链（这个命令自己生成过的、或融合结果），把内容
        // 当成链首接在后面，而不是再套一层括号。读不出谱面信息也照常生成，只是难度不改。
        let (info, lead) = if labels.is_empty() {
            (None, None)
        } else {
            match fs::fs_from_file(&source) {
                Ok(mut pack) => match fs::load_info(pack.deref_mut()).await {
                    Ok(info) => {
                        let lead = chain_lead(&info);
                        (Some(modified_info(info, lead.as_deref(), &labels)), lead)
                    }
                    Err(_) => (None, None),
                },
                Err(_) => (None, None),
            }
        };

        // 文件名里不允许出现的字符一律抹掉；一个名字都没剩下时用兜底的名字。
        let names = lead
            .iter()
            .map(String::as_str)
            .chain(labels.iter().map(String::as_str))
            .map(|it| {
                it.chars()
                    .filter(|it| !matches!(it, '/' | '\\' | ':' | '*' | '?' | '"' | '<' | '>' | '|'))
                    .collect::<String>()
                    // 链首是难度文本，里面的 ` → ` 带空格；文件名里统一成不带空格的 `→`。
                    .replace(" → ", "→")
            })
            .map(|it| it.trim().to_owned())
            .filter(|it| !it.is_empty())
            .collect::<Vec<_>>();
        // 源文件名若已经带着上一次生成的「(修改链)」尾巴，先裁掉再拼新链；否则会出现
        // `X.SP(陈列按键).(陈列按键→随机位置→长条填充).pez` 这种旧标识叠着的名字。
        let stem = strip_old_marker(&stem, &names);

        let suffix = if names.is_empty() {
            "修改".to_owned()
        } else {
            format!("({})", names.join("→"))
        };

        let dir = common::dpe_output_dir(common::DPE_MODIFY_DIR)?;
        let dest = dir.join(format!("{stem}.{suffix}.pez"));

        let mut merged = match crate::chart_config::read(&source).await {
            Ok(Some(config)) => config,
            // 谱面自带配置坏了不该挡住生成：丢掉它，从空表开始。
            Ok(None) | Err(_) => serde_json::Map::new(),
        };
        for (key, value) in entries {
            merged.insert(key, value);
        }
        crate::chart_config::write_generated(&source, &dest, &merged, info.as_ref())?;
        Ok(dest.to_string_lossy().to_string())
    }

    inner(source, labels, entries)
        .await
        .map_err(InvokeError::from_anyhow)
}

/// 源谱面的难度文本若已经是 `（内容）` 这样的修改链，取出括号里的内容当作链首。
///
/// 三处（`diff` / `level` / `difficulty`）都可能是它，取第一个命中的；内容里还带括号的
/// 不算一条链（那是谱面作者自己写的括号说明），不接。
pub(crate) fn chain_lead(info: &ChartInfo) -> Option<String> {
    [info.diff.trim(), info.level.trim(), info.difficulty.trim()]
        .into_iter()
        .find_map(|it| {
            let inner = it.strip_prefix('（')?.strip_suffix('）')?.trim();
            (!inner.is_empty() && !inner.contains('（') && !inner.contains('）'))
                .then(|| inner.to_owned())
        })
}

/// 把源文件名末尾上一次生成的「(修改链)」裁掉。
///
/// 生成过的谱面包名形如 `曲名.谱师.0.SP.(陈列按键→随机位置)`。在它上面再生成一次时若直接
/// 往后接，同一个标识就会出现两遍：`X.SP.(陈列按键).(陈列按键→随机位置→长条填充)`。
/// 因此只要末尾括号里的内容确实是这次新链的开头（链首或前几段，见 `names`），就把它连同
/// 前面的分隔符一起裁掉；谱面自带的括号说明（`Song (Live).pez` 这类）不动。
pub(crate) fn strip_old_marker(stem: &str, names: &[String]) -> String {
    if names.is_empty() {
        return stem.to_owned();
    }
    let chain = names
        .iter()
        .flat_map(|it| it.split('→'))
        .map(str::trim)
        .filter(|it| !it.is_empty())
        .collect::<Vec<_>>();

    let mut current = stem.to_owned();
    // 旧名字可能叠过几层，只要还对得上就继续往前裁。
    while let Some(open) = current.rfind(|it| it == '(' || it == '（') {
        let tail = &current[open..];
        let inner = tail
            .strip_prefix('(')
            .and_then(|it| it.strip_suffix(')'))
            .or_else(|| tail.strip_prefix('（').and_then(|it| it.strip_suffix('）')))
            .map(str::trim);
        let Some(inner) = inner else { break };
        let segs = inner
            .split('→')
            .map(str::trim)
            .filter(|it| !it.is_empty())
            .collect::<Vec<_>>();
        let shared = segs.len().min(chain.len());
        if shared == 0 || segs[..shared] != chain[..shared] {
            break;
        }
        let head = current[..open]
            .trim_end_matches(|it: char| it == '.' || it == '_' || it == '-' || it.is_whitespace())
            .trim_end()
            .to_owned();
        if head.is_empty() {
            break;
        }
        current = head;
    }
    current
}

/// 生成包的谱面信息：难度标识与难度文本都写成修改链 `（A → B）`，定数照旧。
///
/// `info.yml` 的约定是 `level` 放难度文本、`difficulty` 放定数，`load_info` 拿前者盖后者，
/// 而界面上的难度标识取自 `diff` —— 三处写同一份才不会留下旧难度。`lead` 是源谱面已有的
/// 那一环（见 [`chain_lead`]），摆在链首，与 `chartSide.ts::chartModMarker` 同一口径。
pub(crate) fn modified_info(mut info: ChartInfo, lead: Option<&str>, labels: &[String]) -> ChartInfo {
    let mut parts: Vec<&str> = Vec::with_capacity(labels.len() + 1);
    parts.extend(lead);
    parts.extend(labels.iter().map(String::as_str));
    if parts.is_empty() {
        return info;
    }
    let text = format!("（{}）", parts.join(" → "));
    info.diff = text.clone();
    info.level = text.clone();
    info.difficulty = text;
    info
}
