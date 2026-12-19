//! 调试图层的预览配置：`DebugPreview` 与其命令。

use super::*;

/// 调试窗口预览要额外灌进网页版引擎的一个附带资源包。
///
/// 网页版引擎读不到磁盘（`appendant::entry`、`ResourcePack::from_path` 在 wasm 上都改查
/// wasm 的内存文件表），所以特殊演出的贴图与皮肤得由调试窗口先读成字节、按
/// `<prefix>/<name>/<包内路径>` 挂到 `__dprw_files` 上。
#[derive(Serialize)]
pub struct DebugPreviewPack {
    /// 包名（`appendant.spas` 这类）
    pub name: String,
    /// 内存文件表里的目录：演出包是 `appendant`，皮肤包是 `respack`
    pub prefix: String,
    /// 包里的文件（`/` 分隔的包内路径）
    pub files: Vec<String>,
    /// 磁盘上包在不在、必需的文件齐不齐；不齐时引擎只会看到「没素材」，界面据此提示
    pub present: bool,
}

/// 调试窗口左侧预览要用的东西。
#[derive(Serialize)]
pub struct DebugPreview {
    /// 引擎配置 JSON（`RenderConfig::to_config` 再序列化），交给播放页的 `wm_set_config`
    pub config: String,
    /// 强开族开关之后的 `RenderConfig`：调试窗口拿它替换本地配置，之后每次推参数都带着
    /// 正确的族开关与演出皮肤，不必再按谱面名算一遍。
    pub render: serde_json::Value,
    /// 要摊进网页版引擎的附带资源包（没给谱面路径时是空的）
    pub packs: Vec<DebugPreviewPack>,
}

/// 把渲染配置翻成引擎配置的 JSON，给 DPDebugger 左侧那个网页版播放器（`wm_set_config`）用。
///
/// 走的是渲染同一条 `to_config()`：调试窗口里看到的画面必须和成片一致，
/// 在调试窗口里另拼一份配置会让「调好了但渲染出来不一样」。
///
/// 成片那两条路径（CLI 与 stdin）会按输入文件名强开特殊演出，这里同样按 `path` 强开 ——
/// 不然调试窗口里那八套演出全是关着的，什么都看不到。`path` 为空（后面推参数时）就只做
/// 序列化与资源包之外的换算。
#[tauri::command]
pub fn debug_preview_config(config: RenderConfig, path: Option<String>) -> DebugPreview {
    let mut config = config;
    let packs = path
        .as_deref()
        .map(|path| apply_debug_animations(&mut config, Path::new(path)))
        .unwrap_or_default();
    let render = serde_json::to_value(&config).unwrap_or_else(|err| {
        error!("[调试窗口] 配置序列化失败：{err}");
        serde_json::Value::Null
    });
    let config = serde_json::to_string(&config.to_config()).unwrap_or_else(|err| {
        error!("[调试窗口] 配置序列化失败：{err}");
        "{}".to_owned()
    });
    DebugPreview { config, render, packs }
}

/// 调试窗口版的族开关：判据与成片一样，但**演出皮肤钉的是内存文件表里的目录名**。
///
/// 网页版引擎读不到磁盘上的包，报应 / Rr 那份皮肤只能由前端把包摊进内存表；包不在就退回
/// 内置默认皮肤 —— `Resource::new` 加载皮肤失败是硬错误，整个场景会建不起来。
/// 返回这一族要摊的包，`files` 由调用方按 `<prefix>/<name>/<file>` 拼成键名。
pub(crate) fn apply_debug_animations(config: &mut RenderConfig, path: &Path) -> Vec<DebugPreviewPack> {
    config.xuejiang_sp = is_xuejiang_sp_chart(path);
    config.jingluan_sp = is_jingluan_sp_chart(path);
    config.mopemope_sp = is_mopemope_sp_chart(path);
    config.message_sp = is_message_chart(path);
    config.qzkago_sp = is_qzkago_chart(path);
    config.clock_paradox_sp = is_clock_paradox_chart(path);
    config.baoying_sp = is_baoying_sp_chart(path);
    config.rr_sp = is_rr_chart(path);
    let mut packs = Vec::new();
    let mut skin: Option<&str> = None;
    if config.baoying_sp {
        let pack = debug_preview_pack(dps::core::appendant::RETRI, "respack", dps::core::appendant::SKIN_FILES);
        skin = pack.present.then_some(dps::core::appendant::RETRI);
        packs.push(pack);
    }
    if config.rr_sp {
        // 背景、方形粒子、打击特效色与成片一致，只有皮肤换成内存表里的那份
        apply_rr_look(config);
        let pack = debug_preview_pack(dps::core::appendant::RR, "respack", dps::core::appendant::SKIN_FILES);
        skin = pack.present.then_some(dps::core::appendant::RR);
        packs.push(pack);
    }
    if config.jingluan_sp {
        packs.push(debug_preview_pack(dps::core::appendant::SPAS, "appendant", dps::core::appendant::SPAS_FILES));
    }
    if config.qzkago_sp {
        packs.push(debug_preview_pack(dps::core::appendant::QZK, "appendant", dps::core::appendant::QZK_FILES));
    }
    if config.clock_paradox_sp {
        packs.push(debug_preview_pack(dps::core::appendant::CP, "appendant", dps::core::appendant::CP_FILES));
    }

    if config.message_sp {
        packs.push(debug_preview_pack(dps::core::appendant::MESSAGE, "appendant", dps::core::appendant::MESSAGE_FILES));
    }
    // 没有专属皮肤（普通谱面，或者报应 / Rr 的包不在）时用默认皮肤包：桌面端成片本来就是
    // 这个默认（`default_respack_path` 描边版优先、其次 official），网页版读不到 exe 旁边的
    // `appendant/`，只能由预览把这一份摊进内存表。包不在就退回编进 `assets` 的内置皮肤。
    if skin.is_none() {
        let skins: &[&str] = if config.note_outline {
            dps::core::appendant::DEFAULT_SKINS
        } else {
            &[dps::core::appendant::OFFICIAL]
        };
        for name in skins {
            let pack = debug_preview_pack(name, "respack", dps::core::appendant::SKIN_FILES);
            if pack.present {
                skin = Some(*name);
                packs.push(pack);
                break;
            }
        }
    }
    config.res_pack_path = skin.map(|name| format!("respack/{name}"));
    packs
}

/// 一个要在预览里摊进内存文件表的包：列出它的文件，并标出磁盘上齐不齐。
pub(crate) fn debug_preview_pack(name: &str, prefix: &str, required: &[&'static str]) -> DebugPreviewPack {
    let pack = crate::common::appendant_dir()
        .ok()
        .and_then(|dir| dps::core::appendant::pack_in(&dir, name));
    let present = pack
        .as_deref()
        .is_some_and(|pack| dps::core::appendant::has_files(pack, required));
    let files = pack
        .as_deref()
        .map(dps::core::appendant::entry_names)
        .unwrap_or_default();
    DebugPreviewPack {
        name: name.to_owned(),
        prefix: prefix.to_owned(),
        files,
        present,
    }
}
