//! 附带包 / 资源包、渲染预设与各类目录路径。

use crate::*;

/// 程序认得的附带包：包名（`appendant/` 下的 zip 或同名目录）、界面显示的文件名、必需文件表。
///
/// `appendant/` 里的皮肤不进资源包下拉框 —— 那是一组程序自己按场合挑的包（official 当默认、
/// retri 给「报应SP」、spas 给「痉挛SP」、qzk 给「QZKAGO」、rr 给「Rr」、cp 给「Clock Paradox」、
/// message 给「MessageSP」），不是给用户选的。
pub(crate) const APPENDANT_PACKS: [(&str, &str, &[&str]); 11] = [
    (appendant::OFFICIAL, "appendant.official.zip", appendant::SKIN_FILES),
    (appendant::OLD, "appendant.old.zip", appendant::SKIN_FILES),
    (appendant::RETRI, "appendant.retri.zip", appendant::SKIN_FILES),
    (appendant::LAVA, "appendant.lava.zip", appendant::LAVA_FILES),
    (appendant::WATER, "appendant.water.zip", appendant::WATER_FILES),
    (appendant::LAVAFALL, "appendant.lavafall.zip", appendant::LAVAFALL_FILES),
    (appendant::SPAS, "appendant.spas.zip", appendant::SPAS_FILES),
    (appendant::QZK, "appendant.qzk.zip", appendant::QZK_FILES),
    (appendant::RR, "appendant.rr.zip", appendant::SKIN_FILES),
    (appendant::CP, "appendant.cp.zip", appendant::CP_FILES),
    (appendant::MESSAGE, "appendant.message.zip", appendant::MESSAGE_FILES),
];

#[derive(Serialize)]
pub(crate) struct RespackInfo {
    name: String,
    path: String,
    /// 能不能用：zip 在、且必需文件齐全。缺文件的包照样列出来（用户得能选中它去修），
    /// 只是 `present` 为 false，界面据此标红并提示重新下载。
    present: bool,
    /// 包里缺哪些文件（齐全时为空）。
    missing: Vec<String>,
    /// 包里带不带按键皮肤（`SKIN_FILES` 齐全）：界面用它在资源包那一栏点一个按键图标，
    /// 有就亮到原色、没有就压成淡色。内置的「默认」项自带按键贴图，所以恒为 true。
    keys: bool,
    /// 包里带不带完整的噪域皮肤（`noise_on.*` 与 `noise_off.*` 两档齐全）：带了就用它当噪域
    /// 皮肤，缺一档就整包当没带（照旧用官方噪域）。界面拿它标个图标，不拦选择。
    noise: bool,
}

/// `respack/` 里的皮肤包候选（zip 文件，或装着一个包的目录）。
pub(crate) fn pack_candidates(dir: &Path) -> Vec<(String, PathBuf)> {
    let Ok(entries) = dir.read_dir() else {
        return Vec::new();
    };
    let mut list: Vec<(String, PathBuf)> = entries
        .flatten()
        .filter_map(|entry| {
            let path = entry.path();
            let is_zip = path
                .extension()
                .and_then(|ext| ext.to_str())
                .is_some_and(|ext| ext.eq_ignore_ascii_case("zip"));
            let is_pack_dir = path.is_dir() && path.join("info.yml").is_file();
            (is_pack_dir || (path.is_file() && is_zip)).then(|| (entry.file_name().to_string_lossy().into_owned(), path))
        })
        .collect();
    list.sort_by(|x, y| x.0.cmp(&y.0));
    list
}

/// 资源包下拉框的候选：`respack/` 里的 zip 与**同名的皮肤目录**（用户自己做的皮肤包），再加上
/// 前端的「默认」项。
#[tauri::command]
pub(crate) fn get_respacks() -> Result<Vec<RespackInfo>, InvokeError> {
    (|| {
        let dir = respack_dir()?;
        let mut candidates = pack_candidates(&dir);
        // Milthm 皮肤体积大、放在 `appendant/` 里（不随安装包），但它是给用户挑的界面皮肤，
        // 所以也列进下拉框；zip 优先、其次同名目录，判据与 `appendant::pack_in` 一致。
        if let Some(path) = appendant::dir().and_then(|dir| appendant::pack_in(&dir, appendant::MILTHM)) {
            candidates.push(("Milthm".to_owned(), path));
        }
        Ok(candidates
            .into_iter()
            .map(|(name, path)| {
                let missing: Vec<String> = appendant::missing_files(&path, appendant::SKIN_FILES)
                    .into_iter()
                    .map(str::to_owned)
                    .collect();
                RespackInfo {
                    name,
                    path: path.display().to_string(),
                    present: missing.is_empty(),
                    keys: missing.is_empty(),
                    missing,
                    noise: appendant::has_noise_skin(&path),
                }
            })
            .collect())
    })()
    .map_err(InvokeError::from_anyhow)
}

/// 附带资源包的状态：目录 + 每个已知包在不在、缺不缺文件。
#[derive(Serialize)]
pub(crate) struct AppendantInfo {
    /// 包文件名（`appendant.official.zip` / `appendant.lava.zip` …）。
    file: String,
    /// 包所在位置（zip 或同名目录）；缺包时给出「该放哪儿」的 zip 路径。
    path: String,
    /// 包在不在（`<包名>.zip` 或同名目录都算在）。
    found: bool,
    /// 能不能用：包在且必需文件齐全。缺文件的包按缺包处理 —— 加载到一半失败比提前提示更难查。
    present: bool,
    /// 包里缺哪些文件；包整个不在时就是整张必需文件表。
    missing: Vec<String>,
}

#[derive(Serialize)]
pub(crate) struct AppendantStatus {
    /// `<程序目录>/appendant` 的绝对路径。
    dir: String,
    items: Vec<AppendantInfo>,
}

#[tauri::command]
pub(crate) fn get_appendants() -> Result<AppendantStatus, InvokeError> {
    (|| {
        let dir = appendant_dir()?;
        let items = APPENDANT_PACKS
            .iter()
            .map(|(name, file, required)| {
                let pack = appendant::pack_in(&dir, name);
                let missing: Vec<String> = match &pack {
                    Some(pack) => appendant::missing_files(pack, required).into_iter().map(str::to_owned).collect(),
                    None => required.iter().map(|it| (*it).to_owned()).collect(),
                };
                AppendantInfo {
                    file: (*file).to_owned(),
                    path: pack
                        .as_ref()
                        .map(|it| it.display().to_string())
                        .unwrap_or_else(|| dir.join(file).display().to_string()),
                    found: pack.is_some(),
                    present: missing.is_empty(),
                    missing,
                }
            })
            .collect();
        Ok(AppendantStatus {
            dir: dir.display().to_string(),
            items,
        })
    })()
    .map_err(InvokeError::from_anyhow)
}

#[tauri::command]
pub(crate) fn open_respack_folder() -> Result<(), InvokeError> {
    (|| {
        let path = respack_dir()?;
        info!("[目录] 打开资源包文件夹 {}", path.display());
        // 从来没放过资源包时这个目录可能还不存在，先建出来再打开
        std::fs::create_dir_all(&path)
            .with_context(|| format!("failed to create {}", path.display()))?;
        open_folder(&path)?;
        Ok(())
    })()
    .map_err(InvokeError::from_anyhow)
}

#[tauri::command]
pub(crate) fn open_appendant_folder() -> Result<(), InvokeError> {
    (|| {
        let path = appendant_dir()?;
        info!("[目录] 打开附加包文件夹 {}", path.display());
        // 缺包检查 / 设置页都可能先于任何下载来开这个目录：不存在就先建出来
        std::fs::create_dir_all(&path)
            .with_context(|| format!("failed to create {}", path.display()))?;
        open_folder(&path)?;
        Ok(())
    })()
    .map_err(InvokeError::from_anyhow)
}

#[tauri::command]
pub(crate) async fn get_presets() -> Result<HashMap<String, RenderConfig>, InvokeError> {
    (|| {
        let toml_file = get_presets_toml_file()?;
        if toml_file.exists() {
            let presets: HashMap<String, RenderConfig> =
                toml::from_str(&std::fs::read_to_string(toml_file)?)?;
            return Ok(presets);
        }

        // Compatible with old versions
        let json_file = get_presets_json_file()?;
        if json_file.exists() {
            let presets: HashMap<String, RenderConfig> =
                serde_json::from_reader(BufReader::new(File::open(json_file)?))?;
            return Ok(presets);
        }

        Ok(HashMap::new())
    })()
    .map_err(InvokeError::from_anyhow)
}

#[tauri::command]
pub(crate) async fn add_preset(name: String, config: RenderConfig) -> Result<(), InvokeError> {
    let mut presets = get_presets().await?;
    wrap_async(async move {
        if presets.insert(name, config).is_some() {
            bail!(mtl!("preset-exists"));
        }
        save_presets(&presets).await?;
        Ok(())
    })
    .await
}

#[tauri::command]
pub(crate) async fn remove_preset(name: String) -> Result<(), InvokeError> {
    let mut presets = get_presets().await?;
    wrap_async(async move {
        if presets.remove(&name).is_none() {
            bail!(mtl!("preset-not-found"));
        }
        save_presets(&presets).await?;
        Ok(())
    })
    .await
}

/// 「预设配置」文件（`config/presets.toml`）的绝对路径 —— 设置页里显示 / 在资源管理器里定位用。
/// 前端只拿它显示，不直接读写这个文件（写入仍然走 `add_preset` / `remove_preset`）。
#[tauri::command]
pub(crate) fn get_presets_path() -> Result<String, InvokeError> {
    // 直接 map / map_err，不要包成 `(|| Ok(x?))`：那样闭包的返回类型推断不出来
    // （报 `no method named map_err found for closure`）
    get_presets_toml_file()
        .map(|path| path.to_string_lossy().to_string())
        .map_err(InvokeError::from_anyhow)
}

/// 把一个预设导出成 JSON 文本：前端直接放进剪贴板，或让用户存成 `.json` 发给别人。
///
/// 外层带 `format` / `version`，以后预设结构变了可以按版本做兼容；
/// `config` 就是 `RenderConfig` 的 snake_case JSON（与 `presets.toml` 里那份同构）。
#[tauri::command]
pub(crate) async fn export_preset(name: String) -> Result<String, InvokeError> {
    let presets = get_presets().await?;
    let Some(config) = presets.get(&name) else {
        return Err(InvokeError::from_anyhow(anyhow::anyhow!(
            "{}",
            mtl!("preset-not-found")
        )));
    };
    let payload = serde_json::json!({
        "format": "dpr-preset",
        "version": 1,
        "name": name,
        "config": config,
    });
    serde_json::to_string_pretty(&payload).map_err(|err| InvokeError::from_anyhow(err.into()))
}

/// 导入一份预设 JSON（`export_preset` 的产物，或直接是一份配置对象）。
///
/// 重名不报错，自动改成「原名 (2)」「原名 (3)」…… 返回最终落盘的名字：
/// 这样连续导入同一个人的预设不会互相覆盖，也不用前端再弹一次改名框。
#[tauri::command]
pub(crate) async fn import_preset(json: String) -> Result<String, InvokeError> {
    let value: serde_json::Value =
        serde_json::from_str(&json).map_err(|err| InvokeError::from_anyhow(err.into()))?;

    // 两种写法都收：带 `name` + `config` 的外层信封，或者整份就是一个配置对象。
    let (name, config_value) = match value.get("config") {
        Some(config) => (
            value
                .get("name")
                .and_then(|name| name.as_str())
                .unwrap_or("导入的预设")
                .to_owned(),
            config.clone(),
        ),
        None => ("导入的预设".to_owned(), value),
    };
    let config: RenderConfig = serde_json::from_value(config_value)
        .map_err(|err| InvokeError::from_anyhow(err.into()))?;

    let mut presets = get_presets().await?;
    let mut unique = name.clone();
    let mut suffix = 2;
    while presets.contains_key(&unique) {
        unique = format!("{name} ({suffix})");
        suffix += 1;
    }
    presets.insert(unique.clone(), config);
    wrap_async(async move {
        save_presets(&presets).await?;
        Ok(unique)
    })
    .await
}

/// 输出目录的**有效路径**（设置里没填就是默认那个「程序目录下的 output/」）——
/// 设置页「自定义输出目录」那格空着时拿它当占位提示，这样默认也看得到完整路径。
#[tauri::command]
pub(crate) fn get_output_dir_path() -> Result<String, InvokeError> {
    common::get_output_dir()
        .map(|path| path.to_string_lossy().to_string())
        .map_err(InvokeError::from_anyhow)
}

/// 临时目录根的有效路径：设置里没填就是系统临时目录（`<程序目录>/tmp`）。
/// 设置页那格空着时拿它当占位提示 —— 默认值也看得见、也能一键打开。
#[tauri::command]
pub(crate) fn get_temp_dir_path() -> Result<String, InvokeError> {
    common::temp_root()
        .map(|path| path.to_string_lossy().to_string())
        .map_err(InvokeError::from_anyhow)
}

/// 工具页「噪域播放器」的输出目录：`<程序目录>/dpe/noisePlayer`（DPE 的产物目录）。
/// 工具页那格空着时拿它当占位提示 —— 默认值看得见、也能一键打开。
#[tauri::command]
pub(crate) fn get_noise_player_dir_path() -> Result<String, InvokeError> {
    common::noise_player_dir()
        .map(|path| path.to_string_lossy().to_string())
        .map_err(InvokeError::from_anyhow)
}

/// DPE 的输出根：`<程序目录>/dpe`。路径固定，设置页只显示不给改。
#[tauri::command]
pub(crate) fn get_dpe_output_dir_path() -> Result<String, InvokeError> {
    common::dpe_output_root()
        .map(|path| path.to_string_lossy().to_string())
        .map_err(InvokeError::from_anyhow)
}

/// 谱面修改的输出目录：`<程序目录>/dpe/modify`。
#[tauri::command]
pub(crate) fn get_dpe_modify_dir_path() -> Result<String, InvokeError> {
    common::dpe_output_dir(common::DPE_MODIFY_DIR)
        .map(|path| path.to_string_lossy().to_string())
        .map_err(InvokeError::from_anyhow)
}

/// 编辑窗口加载谱面：把源谱面复制/解包进 `<程序目录>/dpe/editor/charts`，返回**解包后目录**的路径。
///
/// 编辑窗口只动这份副本，用户拖进来的原文件不受影响；重名时由
/// [`common::stage_chart_in_editor`] 另起名字，覆盖不到已有的目录。
#[tauri::command]
pub(crate) fn stage_chart_to_editor(path: String) -> Result<String, InvokeError> {
    (|| {
        let dest = common::stage_chart_in_editor(Path::new(&path))?;
        info!("[编辑窗口] 摊开谱面 {} → {}", path, dest.display());
        Ok(dest.to_string_lossy().to_string())
    })()
    .map_err(InvokeError::from_anyhow)
}

/// 编辑窗口的谱面目录：`<程序目录>/dpe/editor/charts`，打开它（没有就先建）。
#[tauri::command]
pub(crate) fn open_editor_folder() -> Result<(), InvokeError> {
    (|| {
        let dir = common::editor_charts_dir()?;
        info!("[编辑窗口] 打开谱面列表文件夹 {}", dir.display());
        open_folder(&dir)?;
        Ok(())
    })()
    .map_err(InvokeError::from_anyhow)
}