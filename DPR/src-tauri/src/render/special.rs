//! 特殊演出谱面的识别、资源包路径，以及谱面动画的默认值应用。

use super::*;

pub(crate) fn round_to_step(v: f64, step: f64) -> f64 {
    (v / step).round() * step
}

/// 「雪降SP」特殊演出的谱面名（`.pez` 包去掉扩展名后的文件名，也是解包目录的目录名）。
pub(crate) const XUEJIANG_SP_CHART_STEM: &str = "今年も「雪降り、メリクリ」目指して頑張ります！！.100.SP";

/// 判断输入路径是不是「雪降SP」特殊演出的那一份谱面。
///
/// 只认路径最后一段的名字：输入可以是 `.pez` 包，也可以是解包出来的目录，两种都认
/// （目录名本身就是 `XUEJIANG_SP_CHART_STEM`，而包名多一个 `.pez`，所以两者都要比）。
/// 一致就强制开启该模式，不提供配置项。
pub(crate) fn is_xuejiang_sp_chart(path: &Path) -> bool {
    matches_chart_stem(path, XUEJIANG_SP_CHART_STEM)
}

/// 「报应SP」特殊演出的谱面名（同样既可能是 `.pez`，也可能是解包目录）。
pub(crate) const BAOYING_SP_CHART_STEM: &str = "Retribution~CycleofRedemption~.100.SP";

/// 判断输入路径是不是「报应SP」特殊演出的那一份谱面。判定规则同 `is_xuejiang_sp_chart`。
pub(crate) fn is_baoying_sp_chart(path: &Path) -> bool {
    matches_chart_stem(path, BAOYING_SP_CHART_STEM)
}

/// 「痉挛SP」特殊演出的谱面名（同样既可能是 `.pez`，也可能是解包目录）。
pub(crate) const JINGLUAN_SP_CHART_STEM: &str = "SpasmodicHaocoreMix.100.SP";

/// 判断输入路径是不是「痉挛SP」特殊演出的那一份谱面。判定规则同 `is_xuejiang_sp_chart`。
pub(crate) fn is_jingluan_sp_chart(path: &Path) -> bool {
    matches_chart_stem(path, JINGLUAN_SP_CHART_STEM)
}

/// 「もぺもぺSP」特殊演出的谱面名（同样既可能是 `.pez`，也可能是解包目录）。
pub(crate) const MOPEMOPE_SP_CHART_STEM: &str = "もぺもぺ.LeaF.100.SP";

/// 判断输入路径是不是「もぺもぺSP」特殊演出的那一份谱面。判定规则同 `is_xuejiang_sp_chart`。
pub(crate) fn is_mopemope_sp_chart(path: &Path) -> bool {
    matches_chart_stem(path, MOPEMOPE_SP_CHART_STEM)
}

/// 「Message SP」特殊演出的谱面名（同样既可能是 `.pez`，也可能是解包目录）。
pub(crate) const MESSAGE_SP_CHART_STEM: &str = "Message.くるぶっこちゃん.100.SP";

/// 判断输入路径是不是「Message SP」特殊演出的那一份谱面。判定规则同 `is_xuejiang_sp_chart`。
pub(crate) fn is_message_chart(path: &Path) -> bool {
    matches_chart_stem(path, MESSAGE_SP_CHART_STEM)
}

/// 路径最后一段是否等于 `stem`，或者等于 `stem.pez`。
pub(crate) fn matches_chart_stem(path: &Path, stem: &str) -> bool {
    let Some(name) = path.file_name().and_then(|it| it.to_str()) else {
        return false;
    };
    name == stem || name.strip_suffix(".pez") == Some(stem)
}

/// 「QZKAGO」特殊演出的谱面名。四个难度的文件名都是 `<这段>.<EZ/HD/IN/AT>.pez`，
/// 所以判据是前缀（`matches_chart_stem` 那种整名相等在这里不适用）。
pub(crate) const QZKAGO_CHART_STEM: &str = "QZKagoRequiem.tpazolite.100";

/// 判断输入路径是不是「QZKAGO」特殊演出的谱面：最后一段以谱面名开头（含四个难度与解包目录）。
pub(crate) fn is_qzkago_chart(path: &Path) -> bool {
    // 选的是解包目录本身时，看目录名。
    let name = path.file_name().and_then(|it| it.to_str());
    match name {
        Some(name) => name.starts_with(QZKAGO_CHART_STEM),
        None => false,
    }
}

/// 「Rr」特殊演出的谱面名。四个难度的文件名都是 `<这段>.<EZ/HD/IN/AT>.pez`，判据同样是前缀。
pub(crate) const RR_CHART_STEM: &str = "Rrharil.TeamGrimoire.100";

/// 判断输入路径是不是「Rr」特殊演出的谱面：最后一段以谱面名开头（含四个难度与解包目录）。
pub(crate) fn is_rr_chart(path: &Path) -> bool {
    let name = path.file_name().and_then(|it| it.to_str());
    match name {
        Some(name) => name.starts_with(RR_CHART_STEM),
        None => false,
    }
}

/// 「Clock Paradox」特殊演出的谱面名。三个难度的文件名都是 `<这段>.<EZ/HD/IN>.pez`，判据同样是前缀。
pub(crate) const CLOCK_PARADOX_CHART_STEM: &str = "ClockParadox.WyvernP.100";

/// 判断输入路径是不是「Clock Paradox」特殊演出的谱面。
pub(crate) fn is_clock_paradox_chart(path: &Path) -> bool {
    let name = path.file_name().and_then(|it| it.to_str());
    match name {
        Some(name) => name.starts_with(CLOCK_PARADOX_CHART_STEM),
        None => false,
    }
}

/// 「Rr」谱面要用的资源包路径。
///
/// 这个演出的按键贴图与 AP 打击特效在 `appendant.rr` 包里，跟着配置里选的皮肤走会缺图，所以该
/// 谱面直接钉在它上面；只在附带资源包目录里找（zip 或同名目录），缺包或缺文件就返回 `None`
/// （退回内置默认皮肤）。
pub(crate) fn rr_respack_path() -> Option<String> {
    let dir = crate::common::appendant_dir().ok()?;
    // 缺文件的包按不在处理：不然皮肤只加载到一半，报错的位置离这儿很远
    let pack = dps::core::appendant::pack_in(&dir, dps::core::appendant::RR)?;
    if !dps::core::appendant::has_files(&pack, dps::core::appendant::SKIN_FILES) {
        return None;
    }
    Some(pack.to_string_lossy().into_owned())
}

/// 「报应SP」谱面要用的资源包路径。
///
/// 这个演出的手绘数字、曲名 logo 与按键贴图都在 `appendant.retri` 包里，跟着配置里选的皮肤走会缺图，
/// 所以该谱面直接钉在它上面；优先用附带资源包目录里的 zip（`appendant/appendant.retri.zip`），
/// 其次老的 `assets/respack/RetriSP{,.zip}`，都没有就返回 `None`（退回内置默认皮肤）。
/// 「报应SP」谱面要用的资源包路径。
///
/// 这个演出的手绘数字、曲名 logo 与按键贴图都在 `appendant.retri` 包里，跟着配置里选的皮肤走会缺图，
/// 所以该谱面直接钉在它上面；优先用附带资源包目录里的包（zip 或同名目录），其次老的
/// `assets/respack/RetriSP{,.zip}`，都没有（或里面缺文件）就返回 `None`（退回内置默认皮肤）。
pub(crate) fn baoying_sp_respack_path() -> Option<String> {
    let mut roots = Vec::new();
    if let Ok(dir) = crate::common::appendant_dir() {
        roots.push(dir);
    }
    if let Some(assets) = ASSET_PATH.get() {
        roots.push(assets.join("respack"));
    }
    for root in roots {
        for name in [dps::core::appendant::RETRI, "RetriSP"] {
            // 缺文件的包按不在处理：不然演出资源只加载到一半，报错的位置离这儿很远
            let Some(pack) = dps::core::appendant::pack_in(&root, name) else {
                continue;
            };
            if dps::core::appendant::has_files(&pack, dps::core::appendant::SKIN_FILES) {
                return Some(pack.to_string_lossy().into_owned());
            }
        }
    }
    None
}

/// 「Rr」演出的固定配置：纯黑背景（关掉曲绘）、关掉随机的方形扩散粒子（只留打击特效本身）、
/// 皮肤钉在 `appendant.rr` 上、AP 打击特效染成 `#FBA373`。
///
/// 打击特效染色是「配置里的 `hitcolor` 非空就盖过资源包的 `colorPerfectFx`」，所以这里直接写死，
/// 免得用户自己设过的颜色把演出改掉。
pub(crate) fn apply_rr_chart(config: &mut RenderConfig) {
    apply_rr_look(config);
    let note_outline = config.note_outline;
    config.res_pack_path =
        rr_respack_path().or_else(|| crate::common::default_respack_path(note_outline));
}

/// 「Rr」演出里与皮肤无关的那部分固定配置（皮肤由调用方决定：成片给磁盘路径，调试窗口给内存表目录名）。
pub(crate) fn apply_rr_look(config: &mut RenderConfig) {
    config.rr_sp = true;
    config.render_bg = false;
    config.particle_square = false;
    config.hitcolor = "#FBA373".to_string();
}

/// 按谱面名把八套演出里对应的那一族强开（成片与调试窗口共用同一套判据）。
///
/// 皮肤也跟着钉：「报应」钉 `appendant.retri`、「Rr」钉 `appendant.rr`；缺包退回默认皮肤。
pub(crate) fn apply_chart_animations(config: &mut RenderConfig, path: &Path) {
    config.xuejiang_sp = is_xuejiang_sp_chart(path);
    config.jingluan_sp = is_jingluan_sp_chart(path);
    config.mopemope_sp = is_mopemope_sp_chart(path);
    config.message_sp = is_message_chart(path);
    config.qzkago_sp = is_qzkago_chart(path);
    config.clock_paradox_sp = is_clock_paradox_chart(path);
    if is_baoying_sp_chart(path) {
        config.baoying_sp = true;
        // 缺 `appendant.retri` 时退回默认皮肤，别拿着加载不了的路径去读
        let note_outline = config.note_outline;
        config.res_pack_path =
            baoying_sp_respack_path().or_else(|| crate::common::default_respack_path(note_outline));
    }
    if is_rr_chart(path) {
        apply_rr_chart(config);
    }
}
