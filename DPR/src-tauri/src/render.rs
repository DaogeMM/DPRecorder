// Prevents additional console window on Windows in release, DO NOT REMOVE!!
dps::tl_file!("render");

use crate::{
    common::{get_output_dir, parse_args, read_config, test_output_dir},
    ipc::IPCEvent,
    task::generate_filename,
    ASSET_PATH,
};
use anyhow::{bail, Context, Result};
use macroquad::{miniquad::gl::*, prelude::*};
use ndarray::{s, Array1};
use dps::{
    config::{ChallengeModeColor, Config, Mods},
    core::{internal_id, HitSound, MSRenderTarget, Note, NoteKind, ResourcePack},
    ext::{NotNanExt, SafeTexture, BLACK_TEXTURE},
    fs::{self, FileSystem},
    info::ChartInfo,
    scene::{game::WAIT_TIME, BasicPlayer, EndingScene, GameMode, GameScene, LoadingScene},
    time::TimeManager,
    ui::{FontArc, TextPainter},
    Main,
};
use rustc_hash::FxHashMap;
use sasa::AudioClip;
use serde::{Deserialize, Serialize};
use std::{
    cell::RefCell,
    cmp::Ordering,
    io::{BufRead, BufWriter, Write},
    ops::DerefMut,
    path::{Path, PathBuf},
    process::{Command, Stdio},
    rc::Rc,
    sync::atomic::{AtomicBool, AtomicU64, Ordering as AtomicOrdering},
    sync::Arc,
    time::{Duration, Instant},
};
use std::{ffi::OsStr, fmt::Write as _};

/// 交给 ffmpeg 写的临时文件：**只占一个路径，不预先建文件**。
///
/// 为什么不跟别处一样用 `tempfile::NamedTempFile`：这里的文件马上要交给**另一个进程**
/// （ffmpeg）创建并写入。Windows 上「本进程先建好、再让 ffmpeg 带写权限打开」会撞上共享
/// 冲突 / 删除挂起，而 ffmpeg 把 `ERROR_SHARING_VIOLATION` 与 `ERROR_ACCESS_DENIED` 一律
/// 报成 `Permission denied`（就是 `Error opening output file …` 那条）。让 ffmpeg 自己用
/// `-y` 建，就没有这个交接。
///
/// 顺带解决另一个问题：`tmp/` 目录里会堆满历史遗留的 `.tmpXXXXXX`（渲染进程被取消时
/// 来不及析构），这里用 `Drop` 明确删掉自己那份。
struct TempPath {
    path: PathBuf,
}

impl TempPath {
    fn new(label: &str) -> Self {
        static SEQ: AtomicU64 = AtomicU64::new(0);
        let nanos = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_nanos())
            .unwrap_or(0);
        let seq = SEQ.fetch_add(1, AtomicOrdering::Relaxed);
        Self {
            path: std::env::temp_dir().join(format!(
                "dpr-{label}-{}-{seq}-{nanos}.wav",
                std::process::id()
            )),
        }
    }

    fn path(&self) -> &Path {
        &self.path
    }
}

impl Drop for TempPath {
    fn drop(&mut self) {
        let _ = std::fs::remove_file(&self.path);
    }
}

/// 渲染配置：GUI、`config.toml`(CLI)、预设文件共用这一个结构。
///
/// ---------- 新增 / 修改一个渲染参数时按这个顺序改（漏一处就会出现「界面有、渲染不认」或反之） ----------
/// 1. 本结构体加字段（snake_case）+ 一句 `///` 中文注释写清含义与默认值。
///    序列化看下面两个属性：`rename_all = "camelCase"` ⇒ JSON / TOML 里一律用 camelCase；
///    `default` ⇒ 旧预设 / 旧 config.toml 缺这个键时自动取 `impl Default`，不会反序列化失败。
/// 2. `to_config()` 把它透传给 DPS 的 `dps::config::Config`（只有渲染真的要用它时才需要动这里，
///    此时 DPS 侧还要另加字段并在 `DPS/dps/src/core/` 里读取）。
/// 3. `impl Default for RenderConfig` 加默认值 —— **必须和前端 `src/model.ts` 的 `DEFAULT_RENDER_CONFIG` 一致**，
///    否则「界面显示的默认值」和「命令行直接渲染的默认值」会对不上。
///    例外是八套谱面演出动画的参数：它们的默认值只在 `assets/chart-animation.toml` 里写一份，
///    这里与前端都从 `dps::config::Config::default()` 取（前端启动时向后端要一份）。
/// 4. `config.toml` 加一行 `camelCaseKey = 值   # 中文说明`。注意只有 CLI 不带 `--config` 时才读 toml，
///    且 dev 时实际被读的是 exe 同目录那份 `src-tauri/target/debug/config.toml`
///    （见本文件下面 `current_exe()?.parent().unwrap().join("config.toml")` 那段），两份都要同步。
///    GUI 渲染不走 toml：前端 `buildConfig()` 把 JSON 直接发给 `post_render`，所以 GUI 的默认值由 model.ts 决定。
/// 5. 前端三处 + i18n + 上下级 `:disabled` 的写法，见 `src/model.ts` 里 `RenderConfig` 接口上方的注释
///    （`ConfigView.vue` 的 ref / `buildConfig()` / `applyConfig()` / 模板控件 / 两个语言的 config.json /
///    「高级页: 功能之间的先后关系」那段注释里登记层级）。
/// 6. 改完跑 `& .\node_modules\.bin\vue-tsc.CMD --noEmit -p tsconfig.app.json --composite false`
///    （本仓库没有测试套件）。
#[derive(Deserialize, Serialize, Debug, Clone)]
#[serde(rename_all = "camelCase", default)]
pub struct RenderConfig {
    pub resolution: (u32, u32),
    pub ending_length: f64,
    pub render_loading: bool,
    pub hires: bool,
    pub chart_debug_line: f32,
    /// 判定线调试文本里显示哪些项：逗号分隔的名单，由 dps 侧拼文本时读取。
    pub chart_debug_line_fields: String,
    pub chart_debug_note: f32,
    /// 按键调试文本显示哪些项（逗号分隔，见 dps 的 `core::note::debug_note_text`）。
    pub chart_debug_note_fields: String,
    /// 「界面调试」：在界面上叠一行调试文本（目前只有「按键数量」）。
    pub chart_debug_ui: bool,
    /// 界面调试文本的中心锚点：X 以画面半宽为单位、Y 以画面半高为单位，0 为画面中心，1 为边缘，Y 向上为正。
    pub chart_debug_ui_anchor_x: f32,
    pub chart_debug_ui_anchor_y: f32,
    /// 界面调试文本的字号，与 dps 的 `Ui::text` 的 size 同单位。
    pub chart_debug_ui_size: f32,
    /// 界面调试文本的不透明度，0~1。
    pub chart_debug_ui_alpha: f32,
    /// 「按键数量」总开关：`Note: 已判定 / 总数` 那一段。
    pub chart_debug_ui_note_count: bool,
    /// 「按键数量」里各键型的分类计数，拼在 `Note` 那段后面的括号里，顺序 TAP / HOLD / FLICK / DRAG。
    pub chart_debug_ui_tap: bool,
    pub chart_debug_ui_hold: bool,
    pub chart_debug_ui_flick: bool,
    pub chart_debug_ui_drag: bool,
    /// 「实时 BPM」：显示最近一次判定的按键时刻的 BPM，括号里是整张谱面的 BPM 范围。
    pub chart_debug_ui_bpm: bool,
    /// 「实时 BPM 染色」：把 BPM 与全谱主流 BPM 不同的按键染成按 BPM 区分的深色，并在按键下方标出该 BPM。
    /// 不依赖「实时 BPM」的文本开关，两者可以各开各的。
    pub chart_debug_ui_bpm_color: bool,
    /// 「实时 BPM 染色」的 BPM 文本离按键中心向下多少（谱面坐标，1 约等于画面半高）。
    pub chart_debug_ui_bpm_text_offset: f32,
    /// 「实时 BPM 染色」的 BPM 文本字号，与 `Ui::text` 的 size 同单位。
    pub chart_debug_ui_bpm_text_size: f32,
    pub chart_ratio: f32,
    pub effect_chart_input: bool,
    pub all_good: bool,
    pub all_bad: bool,
    /// 「落点模拟」（默认关闭）：AUTOPLAY 下长条按下时把落点钉在按键当时的中心，
    /// 之后判定照着这个固定落点模拟真实手感（落点移出判定范围就会断连），不是无条件 Perfect。
    pub touch_sim: bool,
    /// 「落点宽度」：落点的半径（谱面坐标，画成半透明蓝色球，同时是断连判据）。0 = 跟随判定范围；默认 0.12。
    pub touch_sim_width: f32,
    pub fps: u32,
    pub hardware_accel: bool,
    /// 高性能模式（默认关闭）：让渲染进程尽量把帧数据留在 GPU 侧。
    /// 只影响「怎么跑渲染」，不改画面 —— 所以不进 `to_config()`、引擎侧也不需要对应字段。
    /// 目前做两件事：① Windows 下给进程设高能显卡偏好（`NvOptimusEnablement` /
    /// `AmdPowerXpressRequestHighPerformance`，双显卡机器上让 GL 上下文落在独显而不是核显）；
    /// ② 帧读回时直接在 `glReadPixels` 里上下翻转，省掉 ffmpeg 那一整趟 CPU 的 `-vf vflip`
    ///    （只在硬件编码器下启用，见 `mark_readback_flip`）。关掉时一切与从前逐字节一致。
    ///
    /// **勾选框不在渲染页**：它住在设置页，值存进 app 配置（`common::AppConfig`），
    /// 提交渲染时由 `lib.rs` 的 `post_render` / `preview_play` 现读现注入这个字段。
    /// 这里留着字段是为了 CLI（`dpr --render` + JSON 配置）仍能直接开关它。
    pub high_performance: bool,
    pub hevc: bool,
    pub mpeg4: bool,
    pub custom_encoder: Option<String>,
    pub dynamic_bitrate_control: bool,
    pub bitrate: String,

    pub aggressive_chart: bool,
    pub aggressive_note: bool,
    pub aggressive_particle: bool,
    pub challenge_color: ChallengeModeColor,
    pub challenge_rank: u32,
    pub note_scale: f32,
    //pub offset: f32,
    pub particle: bool,
    pub particle_square: bool,
    /// 打击特效随机反转：按概率把打击特效贴图做中心对称翻转（同时左右 + 上下，等价于把贴图转 180°）
    pub hit_fx_random_flip: bool,
    /// 打击特效随机反转的概率（0~1）：每颗打击特效粒子各自按它决定翻不翻，0 = 永不翻转
    pub hit_fx_random_flip_chance: f32,
    /// 打击特效跟随按键旋转：开启时打击特效贴图跟着按键的判定线旋转角一起转
    pub hit_fx_follow_rotation: bool,
    /// 「正弦轨迹」：按键整体一直上下跳动（纯视觉，不影响判定），轨迹是正弦 `A · sin(ω t + φ)`
    pub note_bounce: bool,
    /// 「正弦轨迹」的 A：幅度，世界单位，1.0 = 屏幕半高
    pub note_bounce_amplitude: f32,
    /// 「正弦轨迹」的 ω：角频率（rad/s）
    pub note_bounce_omega: f32,
    /// 「正弦轨迹」的 φ：相位（弧度）
    pub note_bounce_phase: f32,
    /// 「正弦轨迹」的整体绝对值：打开后取 `|sin|`，只朝一个方向跳
    pub note_bounce_absolute: bool,
    pub player_avatar: Option<String>,
    pub player_name: String,
    pub player_rks: f32,
    pub sample_count: u32,
    pub fxaa: bool,
    pub res_pack_path: Option<String>,
    pub speed: f32,
    pub volume_music: f32,
    pub volume_sfx: f32,
    /// 「声道设定」· 音乐：左/右声道增益（1 = 原样，0 = 该声道静音，可大于 1 放大）。
    pub music_left_gain: f32,
    pub music_right_gain: f32,
    /// 「声道设定」· 按键音：左/右声道增益（含义同上）。
    pub sfx_left_gain: f32,
    pub sfx_right_gain: f32,
    /// 「分离音轨」：音乐（含结尾曲）与按键音各输出一条音轨，不再混成一条。
    /// 成片里音轨 0 = 音乐、1 = 按键音；进水 / 受伤音效跟着按键音那条。
    pub separate_tracks: bool,
    /// 「立体按键」：按按键判定时的横向位置（-1..1）把打击音偏向对应声道。
    /// 居中时两侧增益都是 1（与关闭时一致），贴边时另一侧降到 0；只影响成片。
    pub stereo_hit: bool,
    pub force_limit: bool,
    pub limit_threshold: f32,
    pub loudness_equalization: bool,
    pub audio_mix_optimization: bool,
    pub watermark: String,
    pub notecolor: String,
    /// 「Rr」演出 · 打击特效调试：颜色覆盖（`#RRGGBB`），留空则用 `hitcolor` / 资源包颜色。
    pub rr_hit_fx_color: String,
    /// 「Rr」演出 · 打击特效调试：大小倍率，1.0 为资源包自带值。
    pub rr_hit_fx_scale: f32,
    /// 「Rr」演出 · 打击特效调试：动画速度倍率，1.0 为资源包自带时长。
    pub rr_hit_fx_speed: f32,
    pub hitcolor: String,
    pub linecolor: String,
    pub roman: bool,
    pub chinese: bool,
    pub combo: String,
    pub lvl: f32,
    pub diff: String,
    pub difficulty: String,
    pub judge_offset: f64,
    pub file_name_format: String,

    pub render_line: bool,
    pub render_line_extra: bool,
    pub hide_notes_on_negative_line_alpha: bool,
    pub render_note: bool,
    /// 「噪域按键」：按键本体改用噪域材质渲染（把每个按键的矩形交给噪域那一趟）。
    pub noise_note: bool,
    pub render_double_hint: bool,
    /// 待判按键：把最近一个将要判定的按键染成 `pending_note_color` 再画一遍，画在噪域之上。
    pub render_pending_note: bool,
    /// 待判按键染色用的 rgb（0~1），默认红色
    #[serde(with = "crate::color_hex")]
    pub pending_note_color: [f32; 3],
    pub render_ui_pause: bool,
    pub render_ui_name: bool,
    pub render_ui_level: bool,
    pub render_ui_difficulty: bool,
    pub render_ui_score: bool,
    pub render_ui_combo: bool,
    pub render_ui_bar: bool,
    /// Milthm 界面：只替换游玩界面的 HUD（分数 / 连击 / 曲名 / 难度 / 准确率 / 暂停键 / 顶部细条）。
    pub render_ui_milthm: bool,
    /// 颠倒界面 · 谱面：谱面相对屏幕的水平中线镜像（判定线、按键、噪域、打击特效一起）
    pub flip_chart: bool,
    /// 颠倒界面 · 界面：分数 / 连击 / 曲名 / 难度等界面元素原地转 180°（位置不变）
    pub flip_ui: bool,
    /// 镜像角度：按给定角度（度，自动对 360 取余）镜像谱面；0 表示不镜像。
    /// 叠加在 `flip_chart` / `flip_x` 之后，判定线、按键、噪域、打击特效与触控判定一起镜像。
    pub mirror_angle: f32,
    /// 「报应SP」特殊演出：由输入谱面的文件名强制开启（见 `is_baoying_sp_chart`），
    /// 不是配置项 —— 前端不传，配置里写了也会在 `generate_resource` 里按文件名覆盖。
    /// 开启时界面上的分数、连击数、难度与曲名改用 `RetriSP` 资源包里的手绘贴图。
    pub baoying_sp: bool,
    /// 「报应SP」界面贴图的大小、偏移与间距：左上角 WOW!、左下角曲名、右上角分数、右下角难度
    pub baoying_sp_wow_height: f32,
    pub baoying_sp_wow_offset_x: f32,
    pub baoying_sp_wow_offset_y: f32,
    pub baoying_sp_title_height: f32,
    pub baoying_sp_title_offset_x: f32,
    pub baoying_sp_title_offset_y: f32,
    pub baoying_sp_score_offset_x: f32,
    pub baoying_sp_score_offset_y: f32,
    pub baoying_sp_score_height: f32,
    pub baoying_sp_score_gap: f32,
    pub baoying_sp_score_squeeze: f32,
    pub baoying_sp_combo_offset_x: f32,
    pub baoying_sp_combo_offset_y: f32,
    pub baoying_sp_combo_height: f32,
    pub baoying_sp_combo_gap: f32,
    pub baoying_sp_combo_squeeze: f32,
    pub baoying_sp_combo_label_height: f32,
    pub baoying_sp_combo_label_offset_x: f32,
    pub baoying_sp_combo_label_offset: f32,
    pub baoying_sp_diff_height: f32,
    pub baoying_sp_diff_gap_sp_lv: f32,
    pub baoying_sp_diff_gap_lv_question: f32,
    pub baoying_sp_diff_squeeze: f32,
    pub baoying_sp_diff_offset_x: f32,
    pub baoying_sp_diff_offset_y: f32,
    pub baoying_sp_digits_rtl: bool,
    /// 「报应SP」打击特效：贴图缩放（小于等于 0 表示沿用资源包里的值）、是否随判定线旋转、粒子数（0 表示不画粒子）
    pub baoying_sp_hit_fx_scale: f32,
    pub baoying_sp_hit_fx_rotate: bool,
    pub baoying_sp_particle_count: u32,
    /// 「痉挛SP」演出：由输入谱面的文件名强制开启（见 `is_jingluan_sp_chart`），不是配置项
    /// —— 前端不传，配置文件里写了也会在 `generate_resource` 里按文件名覆盖。
    /// `to_config()` 把它透传成 `dps::config::Config::jingluan_sp_mode`。
    pub jingluan_sp: bool,
    /// 「痉挛SP」演出：第一段（`SpasmodicChan`）插画高度占画面高度的比例
    pub jingluan_sp_chan_height: f32,
    /// 「痉挛SP」演出：第一段插画的上下偏移（正数向下，按画面高度计）
    pub jingluan_sp_chan_offset_y: f32,
    /// 「痉挛SP」演出：第一段插画淡入 / 淡出的秒数
    pub jingluan_sp_chan_fade_in: f32,
    pub jingluan_sp_chan_fade_out: f32,
    /// 「痉挛SP」演出：第二段（「光」）插画高度占画面高度的比例
    pub jingluan_sp_guang_height: f32,
    /// 「痉挛SP」演出：第二段插画的上下偏移（正数向下，按画面高度计）
    pub jingluan_sp_guang_offset_y: f32,
    /// 「痉挛SP」演出：第二段插画淡入 / 淡出的秒数
    pub jingluan_sp_guang_fade_in: f32,
    pub jingluan_sp_guang_fade_out: f32,
    /// 「痉挛SP」演出：第三段（「もぺもぺ」）插画高度占画面高度的比例
    pub jingluan_sp_mopemope_height: f32,
    /// 「痉挛SP」演出：第三段插画的上下偏移（正数向下，按画面高度计）
    pub jingluan_sp_mopemope_offset_y: f32,
    /// 「痉挛SP」演出：第三段插画淡入 / 淡出的秒数
    pub jingluan_sp_mopemope_fade_in: f32,
    pub jingluan_sp_mopemope_fade_out: f32,
    /// 「痉挛SP」演出：插画的压暗程度（0 = 不压暗，1 = 全黑；和背景压暗无关）
    pub jingluan_sp_dim: f32,
    /// 「QZKAGO」演出：由输入谱面的文件名强制开启（见 `is_qzkago_chart`），不是配置项。
    /// `to_config()` 把它透传成 `dps::config::Config::qzkago_sp`。
    pub qzkago_sp: bool,
    /// 「QZKAGO」演出：整段起点（秒）。
    pub qzkago_sp_start: f64,
    /// 「QZKAGO」演出：白屏渐入时长（秒）。
    pub qzkago_sp_white_in: f64,
    /// 「QZKAGO」演出：白屏渐出时长（秒）。
    pub qzkago_sp_white_out: f64,
    /// 「Clock Paradox」演出：由输入谱面的文件名强制开启（见 `is_clock_paradox_chart`），不是配置项。
    /// `to_config()` 把它透传成 `dps::config::Config::clock_paradox_sp`。
    pub clock_paradox_sp: bool,
    /// 「Clock Paradox」演出：表盘大小倍率（1 = 与参考录像一致）。
    pub clock_paradox_sp_scale: f32,
    /// 「Clock Paradox」演出：表盘圆心水平偏移（像素，按 1920×1080 计）。
    pub clock_paradox_sp_offset_x: f32,
    /// 「Clock Paradox」演出：表盘圆心垂直偏移（像素，正值向上）。
    pub clock_paradox_sp_offset_y: f32,
    /// 「Clock Paradox」演出：第 1~4 次出现的亮起时刻（秒）。
    pub clock_paradox_sp_flash1_on: f64,
    pub clock_paradox_sp_flash2_on: f64,
    pub clock_paradox_sp_flash3_on: f64,
    pub clock_paradox_sp_flash4_on: f64,
    /// 「Clock Paradox」演出：第 1~4 次出现的开始淡出时刻（秒）。
    pub clock_paradox_sp_flash1_fade: f64,
    pub clock_paradox_sp_flash2_fade: f64,
    pub clock_paradox_sp_flash3_fade: f64,
    pub clock_paradox_sp_flash4_fade: f64,
    /// 「もぺもぺSP」演出：由输入谱面的文件名强制开启（见 `is_mopemope_sp_chart`），不是配置项。
    /// `to_config()` 把它透传成 `dps::config::Config::mopemope_sp_mode`。
    pub mopemope_sp: bool,
    /// 「Rr」演出：由输入谱面的文件名强制开启（见 `is_rr_chart`），不是配置项。
    /// `to_config()` 把它透传成 `dps::config::Config::rr_sp`；那三项打击特效调试只在它开启时生效。
    pub rr_sp: bool,
    /// 「もぺもぺSP」演出：第一种红（闪）/ 第二种红（长段）的乘算系数 rgb（0~1），乘到背景上
    #[serde(with = "crate::color_hex")]
    pub mopemope_sp_color_a: [f32; 3],
    #[serde(with = "crate::color_hex")]
    pub mopemope_sp_color_b: [f32; 3],
    /// 「Message SP」演出：七趟整屏后处理（万花筒 → 暗角 → 故障 → 光带 → 镜头畸变 → 曝光 → 泛光）+ 方块粒子，
    /// 由输入谱面的文件名强制开启（见 `is_message_chart`），不是配置项。
    /// `to_config()` 把它透传成 `dps::config::Config::message_sp_mode`。
    pub message_sp: bool,
    /// 「Message SP」演出：贴图来自 `appendant/appendant.message.zip`（不随程序分发），缺包时
    /// 万花筒与粒子不画、故障退回程序内生成的噪点，其余几趟照旧。
    /// 「Message SP」随时间变化的量走参考时间轴（关掉就全部用下面的固定值）
    pub message_timeline: bool,
    /// 「Message SP」整体平移的秒数（正值 = 演出比音乐晚出现）
    pub message_time_offset: f64,
    /// 「Message SP」这个时刻之后连背景图一起藏掉（0 表示不藏）
    pub message_bg_hide_time: f64,
    /// 「Message SP」万花筒那一趟
    pub message_pass_kaleido: bool,
    /// 「Message SP」暗角那一趟
    pub message_pass_vignette: bool,
    /// 「Message SP」故障那一趟
    pub message_pass_glitch: bool,
    /// 「Message SP」光带那一趟
    pub message_pass_band: bool,
    /// 「Message SP」镜头畸变那一趟
    pub message_pass_lens: bool,
    /// 「Message SP」曝光 / 饱和度 / 对比度那一趟
    pub message_pass_esc: bool,
    /// 「Message SP」泛光那一趟
    pub message_pass_bloom: bool,
    /// 「Message SP」方块粒子那一层
    pub message_pass_particles: bool,
    /// 「Message SP」暗角：中心到边缘的过渡宽度
    pub message_vignette_smoothness: f32,
    /// 「Message SP」暗角：开始压暗的半径（负值 = 整屏压黑）
    pub message_vignette_radius: f32,
    /// 「Message SP」暗角：压暗强度
    pub message_vignette_darkness: f32,
    /// 「Message SP」暗角：噪点亮度
    pub message_vignette_noise: f32,
    /// 「Message SP」暗角：细横线亮度
    pub message_vignette_line: f32,
    /// 「Message SP」暗角：时间轴模式的整体倍率
    pub message_vignette_strength: f32,
    /// 「Message SP」镜头畸变：缩放半径（越大越弱）
    pub message_lens_size: f32,
    /// 「Message SP」镜头畸变：收敛量（负值向内缩）
    pub message_lens_convergence: f32,
    /// 「Message SP」镜头畸变：边缘羽化宽度
    pub message_lens_edge: f32,
    /// 「Message SP」镜头畸变：横向宽高比
    pub message_lens_aspect: f32,
    /// 「Message SP」故障：位移幅度
    pub message_glitch_range: f32,
    /// 「Message SP」故障：时间轴模式的整体倍率
    pub message_glitch_strength: f32,
    /// 「Message SP」光带：带宽（1 = 整屏反相）
    pub message_band_width: f32,
    /// 「Message SP」光带：带边羽化宽度
    pub message_band_smoothness: f32,
    /// 「Message SP」光带：亮度
    pub message_band_brightness: f32,
    /// 「Message SP」光带：true 时带是竖的
    pub message_band_vertical: bool,
    /// 「Message SP」万花筒：混合比例
    pub message_kaleido_mix: f32,
    /// 「Message SP」万花筒：时间轴模式的整体倍率
    pub message_kaleido_strength: f32,
    /// 「Message SP」万花筒：彩色贴图的对比度
    pub message_kaleido_contrast: f32,
    /// 「Message SP」万花筒：彩色贴图的饱和度
    pub message_kaleido_saturation: f32,
    /// 「Message SP」万花筒：色相偏移（0~1 是一整圈）
    pub message_kaleido_hue: f32,
    /// 「Message SP」万花筒：中心蒙板半径
    pub message_kaleido_center: f32,
    /// 「Message SP」万花筒：中心蒙板羽化宽度
    pub message_kaleido_smoothness: f32,
    /// 「Message SP」曝光：亮度
    pub message_exposure: f32,
    /// 「Message SP」曝光：饱和度
    pub message_saturation: f32,
    /// 「Message SP」曝光：对比度
    pub message_contrast: f32,
    /// 「Message SP」泛光：亮度（0 = 不跑这一趟）
    pub message_bloom_brightness: f32,
    /// 「Message SP」泛光：时间轴模式的整体倍率
    pub message_bloom_strength: f32,
    /// 「Message SP」泛光：合成强度
    pub message_bloom_intensity: f32,
    /// 「Message SP」泛光：亮部提取阈值
    pub message_bloom_threshold: f32,
    /// 「Message SP」泛光：采样半径
    pub message_bloom_radius: f32,
    /// 「Message SP」方块粒子：出场时刻（秒）
    pub message_particle_start: f64,
    /// 「Message SP」方块粒子：每个方块的存活秒数
    pub message_particle_lifetime: f64,
    /// 「Message SP」方块粒子：每层同时存在的个数
    pub message_particle_count: u32,
    /// 「Message SP」方块粒子：边长（按画面高度的一半计）
    pub message_particle_size: f32,
    /// 「Message SP」方块粒子：上飘速度（同上，每秒）
    pub message_particle_speed: f32,
    /// 「Message SP」方块粒子：这个高度以上的部分淡出（0 = 底边、1 = 顶边）
    pub message_particle_hide_y: f32,
    /// 「Message SP」方块粒子：淡出边界的羽化宽度
    pub message_particle_hide_smoothness: f32,
    /// 「Message SP」方块粒子：是否加一圈低透明光晕
    pub message_particle_glow: bool,
    /// 「Message SP」方块粒子：整体透明度
    pub message_particle_opacity: f32,
    /// 「雪降SP」特殊演出：由输入谱面的文件名强制开启（见 `is_xuejiang_sp_chart`），
    /// 不是配置项 —— 前端不传，配置文件里写了也会在 `generate_resource` 里按文件名覆盖。
    /// `to_config()` 把它透传成 `dps::config::Config::xuejiang_sp_mode`。
    pub xuejiang_sp: bool,
    /// 「雪降SP」特殊演出：伪装谱面的音符数（分数按 `combo / 这个数 × 总分` 算）
    pub xuejiang_sp_fake_notes: f64,
    /// 「雪降SP」特殊演出：伪装阶段进度条按音乐时间匀速走满所需的秒数（120 秒时 240 COMBO 处约 0.72）
    pub xuejiang_sp_fake_bar_seconds: f32,
    /// 「雪降SP」特殊演出：揭开伪装的 COMBO 数
    pub xuejiang_sp_burst_combo: u32,
    /// 「雪降SP」特殊演出：分数倒滚窗口的倍率（1 = 滚到下一个音符判定的那一刻）
    pub xuejiang_sp_roll_scale: f32,
    /// 「雪降SP」特殊演出：伪装阶段右下角的难度文本
    pub xuejiang_sp_diff_fake: String,
    /// 「雪降SP」特殊演出：揭开伪装后右下角的难度文本
    pub xuejiang_sp_diff_real: String,
    /// 「雪降SP」特殊演出：音量进度条的归一化分位（0~1）
    pub xuejiang_sp_volume_percentile: f32,
    /// 「雪降SP」特殊演出：音量进度条响应的指数（1 = 线性，2 = 平方）
    pub xuejiang_sp_volume_gamma: f32,
    /// 「雪降SP」特殊演出：音量进度条的平滑时间常数（秒）
    pub xuejiang_sp_volume_smooth: f32,
    /// 「雪降SP」特殊演出：连击数换成表情的第一次判定时刻（秒）
    pub xuejiang_sp_face_hit_start: f64,
    /// 「雪降SP」特殊演出：表情轮次的间隔（秒）
    pub xuejiang_sp_face_period: f64,
    /// 「雪降SP」特殊演出：表情一共几轮（0 = 不显示）
    pub xuejiang_sp_face_rounds: u32,
    /// 「雪降SP」特殊演出：每轮从「展示」到判定提前多少秒开始（3.5897）
    pub xuejiang_sp_face_lead_show: f64,
    /// 「雪降SP」特殊演出：每轮从「开始滚动」到判定提前多少秒开始（2.8205）
    pub xuejiang_sp_face_lead_roll: f64,
    /// 「雪降SP」特殊演出：音符刚出现时连击数位置的表情
    pub xuejiang_sp_face_text_show: String,
    /// 「雪降SP」特殊演出：音符开始滚动时连击数位置的表情
    pub xuejiang_sp_face_text_roll: String,
    /// 「雪降SP」特殊演出：音符被判定时连击数位置的表情
    pub xuejiang_sp_face_text_hit: String,
    pub render_bg: bool,
    pub render_bg_dim: bool,
    /// 「纯色背景」：给了颜色就不画谱面背景贴图，整屏直接铺这一个颜色（rgb，0~1）。
    /// `None`（默认）= 照旧画背景图；界面上留空即关。
    #[serde(default, skip_serializing_if = "Option::is_none", with = "crate::color_hex::option")]
    pub solid_bg: Option<[f32; 3]>,
    /// 「背景暗淡」：黑色遮罩的不透明度（0~1）。作为渲染参数时会**覆盖**谱面信息里的同名值。
    pub background_dim: f32,

    // ---------------------- 谱面侧渲染参数 ----------------------
    // 这些键与 `dps::info::ChartInfo` 同名；谱面信息自身的值存不下来（改一次就随谱面走），
    // 所以在这里单独存一份。现在它们是配置项：`ConfigView` 的 `buildConfig()` 会把它们发出去，`RenderView` 的
    // `buildParams()` 再把它们并进发给后端的 `info`（**配置值优先** ⇒ 导入谱面不再覆盖它们）。
    // 因此这里只负责**存下来**（预设 / config.toml / 渲染页工作配置），Rust 侧不再做覆盖。
    /// 「强制宽高比」：按 `aspect_ratio` 强制画面比例；关闭时只保证画面不超过该比例
    pub force_aspect_ratio: bool,
    /// 「折叠式入场」：按键的入场动画改成折叠式
    pub fold_animation: bool,
    /// 「画面宽高比」：宽 ÷ 高（默认 16:9 ≈ 1.7777778）
    pub aspect_ratio: f32,
    /// 「音符统一缩放」
    pub note_uniform_scale: bool,
    /// 「长按部分遮挡」
    pub hold_partial_cover: bool,
    /// 「长按反向遮挡」（负长度长按）
    pub negative_length_hold: bool,
    /// 「长按打击特效间隔倍率」（默认 1）
    pub hold_particle_interval_ratio: f32,
    /// 「判定线长度」（默认 6）
    pub line_length: f32,
    /// 「总分」（默认 1000000）
    pub score_total: u32,
    /// 「预览开始时间」（秒，默认 0）
    pub preview_start: f64,
    /// 「预览结束时间」（秒，默认 0 = 到谱面结尾）
    pub preview_end: f64,
    /// 「谱面偏移」（**秒**，界面上按毫秒编辑，默认 0）；渲染时与谱面文件自身的偏移相加
    pub offset: f64,

    pub render_block_area: bool,
    pub simplified_block_area: bool,
    /// 「噪域打击光晕」：按键被判中时在噪域上点亮一圈光晕（官方游玩时的触摸 hover 效果）
    pub block_area_hover: bool,
    /// 「噪域打击光晕半径」：光晕作用半径，基准与官方一致（0.5）
    pub block_area_hover_radius: f32,
    /// 「简化噪域文字」：简化噪域时把噪域编号印在每个方块正中心
    pub simplified_block_area_text: bool,
    /// 「噪域优化」：把几何与动画形状相同的噪域条目认成**同一个噪域的多次出现**，编号共享
    pub block_area_reuse: bool,
    /// 「强制定位」：忽略谱面自带的噪域，整屏铺一块噪域，并在每个按键周围挖掉一个矩形
    pub block_area_force_position: bool,
    /// 「强制定位」：按键矩形的高度 = 该值 × 屏幕高度（默认 0.2 = 20% 屏高）
    pub block_area_force_height: f32,
    /// 「强制定位」：按键矩形的半宽 = 该值 × (屏幕高度 / 10)，基准与判定范围一致
    pub block_area_force_width: f32,
    /// 「强制定位」：把矩形本身也着色画出来（默认只挖洞）
    pub block_area_force_show: bool,
    /// 「强制定位」：挖洞的时间窗（秒，默认 3）。只有判定时刻进入本值以内的按键才挖洞
    pub block_area_force_time: f32,
    /// 「强制定位」：判定之后的**延后视窗**（秒，默认 0.3）——判定完洞再停留这么久才被噪域盖回
    pub block_area_force_delay: f32,
    /// 「反向强制定位」：把强制定位的矩形本身当噪域画出来，其余地方不铺噪域（默认关闭）
    pub block_area_force_invert: bool,
    /// 「保留原噪域」：强制定位不再忽略谱面自带的噪域，而是与整屏那块合成噪域叠着画
    ///（原版噪域在上层）；只开启强制定位时才有意义（默认关闭）
    pub block_area_force_keep_noise: bool,
    /// 「岩浆噪域」：把完整噪域的填充换成按屏幕平铺的 MC 贴图 —— 还没生效（appear..enable）
    /// 印 netherrock，生效中与生效结束后印 lava（16 帧、每帧 160ms 循环）。
    /// 只在**没打开**「简化噪域」时生效，且只贴谱面里真实的普通噪域；打开时会把
    /// 「噪声斑点 / 噪域扭曲 / 噪域火花」当成关闭（默认关闭）
    pub block_area_lava: bool,
    /// 「屏幕进水」总开关（高级 → 更多）：整屏盖一层 Minecraft 水的贴图（在噪域图层之后、压在判定线/音符/UI 之上），并启用「按键血量」系统。默认关闭。
    pub water_screen: bool,
    /// 水层的不透明度（0~1）。默认 `0.5`。
    pub water_opacity: f32,
    /// 水贴图向下流动的速度，单位「屏幕高 / 秒」；`0` 表示静止。默认 `0.15`。
    pub water_flow_speed: f32,
    /// 水贴图每格的尺寸：一格高 = 屏幕高 / 这个值（贴图是方形，格宽同格高）。默认 `16.`（1/16 屏高）。
    pub water_cell_scale: f32,
    /// 每个按键的血量（点）。按键只要被画在屏幕里，就会按下面的速度持续掉血，归零即「死亡」。默认 `1.`。
    pub water_hp: f32,
    pub water_drown_delay: f32,
    /// 每次扣血的血量（点）。默认 `1.`。
    pub water_damage: f32,
    /// 两次扣血之间的间隔（秒）。默认 `1.`。
    pub water_damage_interval: f32,
    /// 按键死亡后「常红 + 倾斜 + 淡出」持续多久（秒），之后彻底消失。默认 `0.5`。
    pub water_death_time: f32,
    /// 按键死亡瞬间喷出的白色粒子数量。默认 `8.`。
    pub water_death_particles: f32,
    /// 按键受伤 / 死亡音效的音量（0~1）。默认 `0.5`。
    pub water_sfx_volume: f32,
    /// 受伤 / 死亡音效的并发上限（1~512）。默认 `500.`。
    pub water_sfx_max: f32,
    /// 「谱面进岩浆」总开关（高级 → 更多）：打击按键时在谱面上方留下一块岩浆，岩浆往下蔓延
    /// 并下落，碰到岩浆的按键开始灼烧掉血。默认关闭。
    pub lava_fall: bool,
    /// 岩浆块的不透明度（0~1）。默认 `0.85`。
    pub lava_opacity: f32,
    /// 岩浆往下蔓延 / 下落的速度，单位「屏幕高 / 秒」。默认 `0.12`。
    pub lava_flow_speed: f32,
    /// 岩浆块的半宽（屏幕宽的一半 = `1.`）。默认 `0.12`。
    pub lava_blob_size: f32,
    /// 岩浆块长满之后的长度（屏幕高的几分之几）。默认 `0.35`。
    pub lava_length: f32,
    /// 每个按键的血量（点）。碰到岩浆后按下面的节奏持续掉血，归零即「烧死」。默认 `1.`。
    pub lava_hp: f32,
    /// 碰到岩浆之后要累计灼烧多久才开始掉血（秒）。默认 `1.`。
    pub lava_burn_delay: f32,
    /// 每次灼烧扣血的血量（点）。默认 `1.`。
    pub lava_damage: f32,
    /// 两次灼烧扣血之间的间隔（秒）。默认 `1.`。
    pub lava_damage_interval: f32,
    /// 按键烧死后「常红 + 倾斜 + 淡出」持续多久（秒），之后彻底消失。默认 `0.5`。
    pub lava_death_time: f32,
    /// 按键烧死瞬间喷出的白色粒子数量。默认 `8.`。
    pub lava_death_particles: f32,
    /// 灼烧 / 烧死音效的音量（0~1）。默认 `0.5`。
    pub lava_sfx_volume: f32,
    /// 灼烧音效的并发上限（1~512）。默认 `500.`。
    pub lava_sfx_max: f32,
    /// 「噪域颜色」：简化噪域的颜色，默认 `#E61A1A`
    #[serde(with = "crate::color_hex")]
    pub block_area_color: [f32; 3],
    /// 「噪域颜色」：普通（完整）噪域的颜色，只取它的**色相**去整体旋转官方配色
    ///（饱和度与明度保持官方值）；默认 `#E61A1A` ⇒ 旋转 0 ⇒ 与改动前逐位一致
    #[serde(with = "crate::color_hex")]
    pub block_area_normal_color: [f32; 3],
    #[serde(with = "crate::color_hex")]
    pub simplified_block_area_text_color: [f32; 3],
    #[serde(with = "crate::color_hex")]
    pub simplified_block_area_text_pale_color: [f32; 3],
    pub block_area_alpha: f32,
    pub block_area_reveal: bool,
    pub block_area_reveal_cutouts: bool,
    pub block_area_reveal_outline: bool,
    pub block_area_reveal_alpha: f32,
    /// 「激活性对调」：把噪域「已生效 / 未生效」两种画法互换。
    pub block_area_swap_activation: bool,
    pub block_area_draw_on_top: bool,
    pub block_area_ignore_skin: bool,
    pub block_area_density: f32,
    /// 「噪域火花」：完整噪域里那层火花点阵（默认开）
    pub block_area_spark: bool,
    pub block_area_noise_blotch: bool,
    pub block_area_displace_strength: f32,
    pub block_area_pixel_scale: f32,
    pub block_area_displace_speed: f32,
    pub block_area_noise_radius: f32,
    pub block_area_noise_smoothness: f32,
    pub block_area_edge_noise: f32,
    pub direct_block_hollow: bool,
    /// 「噪域扭曲」：关掉后噪域不扭曲（填充位移与边缘破碎归零），只剩纯色/场景快照 + 透明度
    pub block_area_distort: bool,
    pub render_judge_range: bool,
    /// Tap / Hold 判定范围半宽 = 该值 × (屏幕高度 / 10)
    pub judge_range_width: f32,
    /// Flick / Drag 判定范围半宽 = 该值 × (屏幕高度 / 10)，与 Tap / Hold 的
    /// `judge_range_width` 同一单位（默认 2.1，略宽于 1.9）
    pub judge_range_width_flick: f32,
    pub judge_range_length: f32,
    pub judge_range_time: f64,
    pub judge_range_fade_time: f64,
    pub judge_range_alpha: f32,
    #[serde(with = "crate::color_hex")]
    pub judge_range_color: [f32; 3],
    /// 判定范围与噪域重合的部分是否让给噪域（官方行为 = 开）
    pub judge_range_noise_occlusion: bool,
    /// 「拖影效果」：只保留最近几帧的残影（引擎侧见 `DPS` 的 `Resource::keep_target`）
    pub preserve_framebuffer: bool,
    pub render_extra: bool,
    /// 「纯配置谱面」：解析完谱面后把判定线拍平，只留下按键在屏幕上的横向位置
    /// （见 dps 的 `core::pure_config`）。谱面文件不受影响，默认关闭。
    pub pure_config_chart: bool,
    /// 「纯配置谱面」的判定线高度：`0` 是屏幕底边、`1` 是屏幕顶边、`0.5` 是正中
    pub pure_config_chart_line_y: f32,
    /// 「纯配置谱面」的按键流速：判定线高度与长按尾端都按它算
    pub pure_config_chart_speed: f64,
    /// 「纯配置谱面 · 竖判定线」：判定时刻的角度接近竖直的按键分到屏幕左右两条竖判定线上
    pub pure_config_chart_side_lines: bool,
    /// 「纯配置谱面」竖判定线距最近那条屏幕竖边的距离：`0.5` 是屏幕正中、`0.1` 是离边一成
    pub pure_config_chart_side_x: f32,
    /// 「纯配置谱面」竖直判定的角度阈值：与水平方向相差多少度以内仍算横向按键，默认 45
    pub pure_config_chart_angle: f32,
    /// 「纯配置谱面 · 按键噪域」：判定时刻落在噪域里的按键，渲染时在它周围长出一块噪域矩形
    pub pure_config_chart_noise: bool,
    /// 「纯配置谱面 · 按键噪域」矩形高度：全高 = 该值 × 屏幕高度（默认 0.2 ⇒ 20% 屏高）
    pub pure_config_chart_noise_height: f32,
    /// 「纯配置谱面 · 按键噪域」矩形宽度：半宽 = 该值 × 屏幕高度 / 10（与判定范围同一套基准）
    pub pure_config_chart_noise_width: f32,
    /// 「纯配置谱面 · 按键噪域」时间窗（秒）：判定时刻进入本值以内的按键才长矩形（默认 3）
    pub pure_config_chart_noise_time: f32,
    /// 「纯配置谱面 · 按键噪域」延后视窗（秒）：判定完成后矩形再停留这么久才消失（默认 0.3）
    pub pure_config_chart_noise_delay: f32,
    /// 「定轨谱面」：把所有判定线拍平成一条横向基准线，按键按判定时刻吸附到固定轨道
    /// （见 dps 的 `core::fixed_lane`）。与「纯配置谱面」互不影响，谱面文件不受影响，默认关闭。
    pub fixed_lane_chart: bool,
    /// 「定轨谱面」相邻轨道间隔：屏宽的几成，`0.14` 就是屏宽的 14%
    pub fixed_lane_gap: f32,
    /// 「定轨谱面」按键流速：越大落得越快
    pub fixed_lane_speed: f64,
    /// 「定轨谱面」判定线高度：`0` 是屏幕底边、`1` 是屏幕顶边、`0.5` 是正中
    pub fixed_lane_line_y: f32,
    /// 「定轨谱面」同一轨道上两个按键之间至少留几秒（长按按尾巴算）
    pub fixed_lane_interval: f64,
    /// 「定轨谱面」是否按原谱面画长条（Hold）的长度：关掉只画头部，判定时长不受影响
    pub fixed_lane_hold_length: bool,
    /// 「定轨谱面」是否启用单侧第 3 条轨道：关掉时排不下的按键会叠在最近的轨道上
    pub fixed_lane_third: bool,
    /// 「旋转式谱面」：把所有按键钉在以屏幕中心为圆心的圆周上，一条穿过圆心的判定线以固定角速度扫过按键
    /// （见 dps 的 `core::rotary`）。与其它谱面修改互斥，谱面文件不受影响，默认关闭。
    pub rotary_chart: bool,
    /// 「旋转式谱面」扫描角速度（度/秒）：正数逆时针、负数顺时针
    pub rotary_chart_speed: f64,
    /// 「旋转式谱面」圆半径（世界单位，`1` 是半个屏宽）
    pub rotary_chart_radius: f32,
    /// 「旋转式谱面」是否让同一时刻的按键完全重叠：关掉时沿半径方向按层错开
    pub rotary_chart_overlap: bool,
    /// 「旋转式谱面」沿半径方向的层间距（世界单位）：判定时刻太近的按键靠它错开
    pub rotary_chart_offset: f32,
    /// 长按条身是否贴着圆周画成弧。
    pub rotary_chart_arc: bool,
    /// 「扫线式谱面」：按键留在原横坐标上，一条横贯屏幕的判定线沿纵向来回扫过它们，扫到某颗按键的纵坐标时
    /// 正好是它的判定时刻（见 dps 的 `core::sweep`）。与其它谱面修改互斥，默认关闭。
    pub sweep_chart: bool,
    /// 「扫线式谱面」扫动速度（屏幕高度/秒）：越大扫得越快、屏幕上同时看到的按键越少
    pub sweep_chart_speed: f32,
    /// 「扫线式谱面」安全区：折返处离上下屏幕边的距离（占屏幕高度的比例），两条界线半透明画出来
    pub sweep_chart_safe: f32,
    /// 「扫线式谱面」浮现结束（＝可见范围）：判定前多少趟完全显现，占一趟的比例（0.4 = 四成）
    pub sweep_chart_window: f32,
    /// 「扫线式谱面」浮现开始：判定前多少趟开始从全透明淡入（0.5 = 半趟前）
    pub sweep_chart_fade: f32,
    /// 「扫线式谱面」未轮到这一趟的按键（提前露出、属于另一个扫向的）的不透明度（1 = 不透明，0.5 = 半透明）
    pub sweep_chart_early_alpha: f32,
    /// 「谱面修改 · 按键替换」：按下面四组映射把按键换成另一种键型，四种源键型各自独立，默认关闭
    pub chart_mod_replace: bool,
    /// 按键替换：`TAP` 换成哪种键型（`tap` / `drag` / `hold` / `flick`，换成它自己等于不动）
    pub chart_mod_replace_tap: String,
    /// 按键替换：`DRAG` 换成哪种键型
    pub chart_mod_replace_drag: String,
    /// 按键替换：`HOLD` 换成哪种键型
    pub chart_mod_replace_hold: String,
    /// 按键替换：`FLICK` 换成哪种键型
    pub chart_mod_replace_flick: String,
    /// 「谱面修改 · 随机按键」：每个按键在四种键型里随机挑一个，默认关闭
    pub chart_mod_random: bool,
    /// 「谱面修改 · 随机流速」：每个按键随机乘一个倍率（长按连尾端一起乘，判定时刻不变），默认关闭
    pub chart_mod_random_speed: bool,
    /// 随机流速的倍率下限（`1` 是不变）
    pub chart_mod_random_speed_min: f64,
    /// 随机流速的倍率上限
    pub chart_mod_random_speed_max: f64,
    /// 「谱面修改 · 固定流速」：整张谱面的流速钉成 `chart_mod_fixed_speed_value`，谱面自带的变速事件全部失效，默认关闭
    pub chart_mod_fixed_speed: bool,
    /// 固定流速的流速
    pub chart_mod_fixed_speed_value: f64,
    /// 「谱面修改 · 长条填充」：每个长按拆成一串按键，其余按键换成指定键型，默认关闭
    pub chart_mod_spread_hold: bool,
    /// 长条填充：拆出来的按键换成哪种键型（`tap` / `drag` / `hold` / `flick`）
    pub chart_mod_spread_hold_note_type: String,
    /// 长条填充的间隔，单位是 1/32 拍（谱面修改工具里的一「tick」）
    pub chart_mod_spread_hold_interval: f64,
    /// 「谱面修改 · 长条延长」：每个长按的尾端拖到音乐结束前留白这么久（判定线高度跟着接长），默认关闭
    pub chart_mod_extend_hold: bool,
    /// 长条延长在音乐结尾留的空白（秒）
    pub chart_mod_extend_hold_blank: f64,
    /// 「谱面修改 · 复制音符」：每个按键在同一时刻复制成多份叠在一起，默认关闭
    pub chart_mod_copy: bool,
    /// 复制音符：复制后一共几份（`1` 等于原样）
    pub chart_mod_copy_times: usize,
    /// 复制音符：这几份以原按键的中轴左右对称散开的总跨度（半个屏幕宽是 1；`0` = 全部叠在原位）
    pub chart_mod_copy_offset: f32,
    /// 「谱面修改 · 随机位置」：每个按键的横向位置随机落在 `±chart_mod_random_pos_range`，默认关闭
    pub chart_mod_random_pos: bool,
    /// 随机位置的横向幅度（半个屏幕宽是 1）
    pub chart_mod_random_pos_range: f32,
    /// 「谱面修改 · 陈列按键」：整张谱面的按键按时间收到一条基准线的四条站位上，默认关闭
    pub chart_mod_arrange: bool,
    /// 陈列按键：四条站位的横向间隔（半个屏幕宽是 1，站位移在 `±gap` 与 `±3 * gap`）
    pub chart_mod_arrange_gap: f32,
    /// 陈列按键：基准线钉在屏幕纵向的哪个高度（`0` 屏幕底边、`1` 屏幕顶边）
    pub chart_mod_arrange_line_y: f32,
    /// 陈列按键：基准线的按键流速
    pub chart_mod_arrange_speed: f64,
    /// 「谱面修改」的落地顺序：界面按用户勾选的先后写进来
    /// （`replace` / `random` / `fixed_speed` / `random_pos` / `spread` / `extend` / `copy`），
    /// dps 按这个顺序逐个落地。空表、或表里没提到的功能按界面行序排在后面。
    /// 纯配置谱面 / 定轨谱面 / 隐藏按键 / 陈列按键各自与这一类互斥，不在这张表里。
    pub chart_mod_order: Vec<String>,
    /// 「谱面修改 · 隐藏按键」：按键整颗不画出来，判定照常。与其余谱面修改互斥
    pub chart_mod_hide: bool,
    /// 「游玩分屏」：试玩时开两个窗口，主窗口放原谱面、副窗口放改过的谱面（仅对改谱面的功能生效，
    /// 见 [`RenderConfig::clear_chart_mods`]）。只影响试玩入口，不影响渲染成片。
    pub play_split_view: bool,
    pub bg_blurriness: f32,

    pub max_particles: usize,
    pub play_start_time: f64,
    pub play_end_time: Option<f64>,

    pub fade: f32,
    pub alpha_tint: bool,
}

impl RenderConfig {
    /// 关掉「谱面修改」这一类里的全部功能：纯配置谱面、定轨谱面、陈列按键、隐藏按键与六个按键功能
    /// （它们走 dps 里同一个入口，见 `Chart::apply_chart_mods`）。
    ///
    /// 游玩分屏的副窗口要原样留着，主窗口则要还原成原谱面 —— 判断「哪些配置算改谱面」只在这里
    /// 写一遍，以后再加同类功能就只要往这里补一行。
    pub fn clear_chart_mods(&mut self) {
        self.pure_config_chart = false;
        self.fixed_lane_chart = false;
        self.rotary_chart = false;
        self.rotary_chart_arc = true;
        self.sweep_chart = false;
        self.chart_mod_replace = false;
        self.chart_mod_random = false;
        self.chart_mod_fixed_speed = false;
        self.chart_mod_spread_hold = false;
        self.chart_mod_extend_hold = false;
        self.chart_mod_copy = false;
        self.chart_mod_random_pos = false;
        self.chart_mod_arrange = false;
        self.chart_mod_hide = false;
        self.chart_mod_order.clear();
    }

    pub fn to_config(&self) -> Config {
        Config {
            aggressive_chart: self.aggressive_chart,
            aggressive_note: self.aggressive_note,
            aggressive_particle: self.aggressive_particle,
            challenge_color: self.challenge_color.clone(),
            challenge_rank: self.challenge_rank,
            enter_animation: self.render_loading,
            fxaa: self.fxaa,
            note_scale: self.note_scale,
            //offset: self.offset,
            particle: self.particle,
            particle_square: self.particle_square,
            hit_fx_random_flip: self.hit_fx_random_flip,
            hit_fx_random_flip_chance: self.hit_fx_random_flip_chance,
            hit_fx_follow_rotation: self.hit_fx_follow_rotation,
            note_bounce: self.note_bounce,
            note_bounce_amplitude: self.note_bounce_amplitude,
            note_bounce_omega: self.note_bounce_omega,
            note_bounce_phase: self.note_bounce_phase,
            note_bounce_absolute: self.note_bounce_absolute,
            player_name: self.player_name.clone(),
            player_rks: self.player_rks,
            sample_count: self.sample_count,
            res_pack_path: self.res_pack_path.clone(),
            speed: self.speed,
            volume_music: self.volume_music,
            volume_sfx: self.volume_sfx,
            chart_debug_line: self.chart_debug_line,
            chart_debug_line_fields: self.chart_debug_line_fields.clone(),
            chart_debug_note: self.chart_debug_note,
            chart_debug_note_fields: self.chart_debug_note_fields.clone(),
            chart_debug_ui: self.chart_debug_ui,
            chart_debug_ui_anchor_x: self.chart_debug_ui_anchor_x,
            chart_debug_ui_anchor_y: self.chart_debug_ui_anchor_y,
            chart_debug_ui_size: self.chart_debug_ui_size,
            chart_debug_ui_alpha: self.chart_debug_ui_alpha,
            chart_debug_ui_note_count: self.chart_debug_ui_note_count,
            chart_debug_ui_tap: self.chart_debug_ui_tap,
            chart_debug_ui_hold: self.chart_debug_ui_hold,
            chart_debug_ui_flick: self.chart_debug_ui_flick,
            chart_debug_ui_drag: self.chart_debug_ui_drag,
            chart_debug_ui_bpm: self.chart_debug_ui_bpm,
            chart_debug_ui_bpm_color: self.chart_debug_ui_bpm_color,
            chart_debug_ui_bpm_text_offset: self.chart_debug_ui_bpm_text_offset,
            chart_debug_ui_bpm_text_size: self.chart_debug_ui_bpm_text_size,
            chart_ratio: self.chart_ratio,
            effect_chart_input: self.effect_chart_input,
            all_good: self.all_good,
            all_bad: self.all_bad,
            touch_sim: self.touch_sim,
            touch_sim_width: self.touch_sim_width,
            watermark: self.watermark.clone(),
            notecolor: self.notecolor.clone(),
            rr_hit_fx_color: self.rr_hit_fx_color.clone(),
            rr_hit_fx_scale: self.rr_hit_fx_scale,
            rr_hit_fx_speed: self.rr_hit_fx_speed,
            hitcolor: self.hitcolor.clone(),
            linecolor: self.linecolor.clone(),
            roman: self.roman,
            chinese: self.chinese,
            combo: self.combo.clone(),
            lvl: self.lvl,
            diff: self.diff.clone(),
            difficulty: self.difficulty.clone(),
            judge_offset: self.judge_offset,

            render_line: self.render_line,
            render_line_extra: self.render_line_extra,
            hide_notes_on_negative_line_alpha: self.hide_notes_on_negative_line_alpha,
            render_note: self.render_note,
            noise_note: self.noise_note,
            render_double_hint: self.render_double_hint,
            render_pending_note: self.render_pending_note,
            pending_note_color: self.pending_note_color,
            render_ui_pause: self.render_ui_pause,
            render_ui_name: self.render_ui_name,
            render_ui_level: self.render_ui_level,
            render_ui_difficulty: self.render_ui_difficulty,
            render_ui_score: self.render_ui_score,
            render_ui_combo: self.render_ui_combo,
            render_ui_bar: self.render_ui_bar,
            render_ui_milthm: self.render_ui_milthm,
            flip_chart: self.flip_chart,
            flip_ui: self.flip_ui,
            mirror_angle: self.mirror_angle,
            baoying_sp_mode: self.baoying_sp,
            baoying_sp_wow_height: self.baoying_sp_wow_height,
            baoying_sp_wow_offset_x: self.baoying_sp_wow_offset_x,
            baoying_sp_wow_offset_y: self.baoying_sp_wow_offset_y,
            baoying_sp_title_height: self.baoying_sp_title_height,
            baoying_sp_title_offset_x: self.baoying_sp_title_offset_x,
            baoying_sp_title_offset_y: self.baoying_sp_title_offset_y,
            baoying_sp_score_offset_x: self.baoying_sp_score_offset_x,
            baoying_sp_score_offset_y: self.baoying_sp_score_offset_y,
            baoying_sp_score_height: self.baoying_sp_score_height,
            baoying_sp_score_gap: self.baoying_sp_score_gap,
            baoying_sp_score_squeeze: self.baoying_sp_score_squeeze,
            baoying_sp_combo_offset_x: self.baoying_sp_combo_offset_x,
            baoying_sp_combo_offset_y: self.baoying_sp_combo_offset_y,
            baoying_sp_combo_height: self.baoying_sp_combo_height,
            baoying_sp_combo_gap: self.baoying_sp_combo_gap,
            baoying_sp_combo_squeeze: self.baoying_sp_combo_squeeze,
            baoying_sp_combo_label_height: self.baoying_sp_combo_label_height,
            baoying_sp_combo_label_offset_x: self.baoying_sp_combo_label_offset_x,
            baoying_sp_combo_label_offset: self.baoying_sp_combo_label_offset,
            baoying_sp_diff_height: self.baoying_sp_diff_height,
            baoying_sp_diff_gap_sp_lv: self.baoying_sp_diff_gap_sp_lv,
            baoying_sp_diff_gap_lv_question: self.baoying_sp_diff_gap_lv_question,
            baoying_sp_diff_squeeze: self.baoying_sp_diff_squeeze,
            baoying_sp_diff_offset_x: self.baoying_sp_diff_offset_x,
            baoying_sp_diff_offset_y: self.baoying_sp_diff_offset_y,
            baoying_sp_digits_rtl: self.baoying_sp_digits_rtl,
            baoying_sp_hit_fx_scale: self.baoying_sp_hit_fx_scale,
            baoying_sp_hit_fx_rotate: self.baoying_sp_hit_fx_rotate,
            baoying_sp_particle_count: self.baoying_sp_particle_count,
            jingluan_sp_mode: self.jingluan_sp,
            jingluan_sp_chan_height: self.jingluan_sp_chan_height,
            jingluan_sp_chan_offset_y: self.jingluan_sp_chan_offset_y,
            jingluan_sp_chan_fade_in: self.jingluan_sp_chan_fade_in,
            jingluan_sp_chan_fade_out: self.jingluan_sp_chan_fade_out,
            jingluan_sp_guang_height: self.jingluan_sp_guang_height,
            jingluan_sp_guang_offset_y: self.jingluan_sp_guang_offset_y,
            jingluan_sp_guang_fade_in: self.jingluan_sp_guang_fade_in,
            jingluan_sp_guang_fade_out: self.jingluan_sp_guang_fade_out,
            jingluan_sp_mopemope_height: self.jingluan_sp_mopemope_height,
            jingluan_sp_mopemope_offset_y: self.jingluan_sp_mopemope_offset_y,
            jingluan_sp_mopemope_fade_in: self.jingluan_sp_mopemope_fade_in,
            jingluan_sp_mopemope_fade_out: self.jingluan_sp_mopemope_fade_out,
            jingluan_sp_dim: self.jingluan_sp_dim,
            qzkago_sp: self.qzkago_sp,
            qzkago_sp_start: self.qzkago_sp_start,
            qzkago_sp_white_in: self.qzkago_sp_white_in,
            qzkago_sp_white_out: self.qzkago_sp_white_out,
            clock_paradox_sp: self.clock_paradox_sp,
            clock_paradox_sp_scale: self.clock_paradox_sp_scale,
            clock_paradox_sp_offset_x: self.clock_paradox_sp_offset_x,
            clock_paradox_sp_offset_y: self.clock_paradox_sp_offset_y,
            clock_paradox_sp_flash1_on: self.clock_paradox_sp_flash1_on,
            clock_paradox_sp_flash2_on: self.clock_paradox_sp_flash2_on,
            clock_paradox_sp_flash3_on: self.clock_paradox_sp_flash3_on,
            clock_paradox_sp_flash4_on: self.clock_paradox_sp_flash4_on,
            clock_paradox_sp_flash1_fade: self.clock_paradox_sp_flash1_fade,
            clock_paradox_sp_flash2_fade: self.clock_paradox_sp_flash2_fade,
            clock_paradox_sp_flash3_fade: self.clock_paradox_sp_flash3_fade,
            clock_paradox_sp_flash4_fade: self.clock_paradox_sp_flash4_fade,
            mopemope_sp_mode: self.mopemope_sp,
            rr_sp: self.rr_sp,
            mopemope_sp_color_a: self.mopemope_sp_color_a,
            mopemope_sp_color_b: self.mopemope_sp_color_b,
            message_sp_mode: self.message_sp,
            message_timeline: self.message_timeline,
            message_time_offset: self.message_time_offset,
            message_bg_hide_time: self.message_bg_hide_time,
            message_pass_kaleido: self.message_pass_kaleido,
            message_pass_vignette: self.message_pass_vignette,
            message_pass_glitch: self.message_pass_glitch,
            message_pass_band: self.message_pass_band,
            message_pass_lens: self.message_pass_lens,
            message_pass_esc: self.message_pass_esc,
            message_pass_bloom: self.message_pass_bloom,
            message_pass_particles: self.message_pass_particles,
            message_vignette_smoothness: self.message_vignette_smoothness,
            message_vignette_radius: self.message_vignette_radius,
            message_vignette_darkness: self.message_vignette_darkness,
            message_vignette_noise: self.message_vignette_noise,
            message_vignette_line: self.message_vignette_line,
            message_vignette_strength: self.message_vignette_strength,
            message_lens_size: self.message_lens_size,
            message_lens_convergence: self.message_lens_convergence,
            message_lens_edge: self.message_lens_edge,
            message_lens_aspect: self.message_lens_aspect,
            message_glitch_range: self.message_glitch_range,
            message_glitch_strength: self.message_glitch_strength,
            message_band_width: self.message_band_width,
            message_band_smoothness: self.message_band_smoothness,
            message_band_brightness: self.message_band_brightness,
            message_band_vertical: self.message_band_vertical,
            message_kaleido_mix: self.message_kaleido_mix,
            message_kaleido_strength: self.message_kaleido_strength,
            message_kaleido_contrast: self.message_kaleido_contrast,
            message_kaleido_saturation: self.message_kaleido_saturation,
            message_kaleido_hue: self.message_kaleido_hue,
            message_kaleido_center: self.message_kaleido_center,
            message_kaleido_smoothness: self.message_kaleido_smoothness,
            message_exposure: self.message_exposure,
            message_saturation: self.message_saturation,
            message_contrast: self.message_contrast,
            message_bloom_brightness: self.message_bloom_brightness,
            message_bloom_strength: self.message_bloom_strength,
            message_bloom_intensity: self.message_bloom_intensity,
            message_bloom_threshold: self.message_bloom_threshold,
            message_bloom_radius: self.message_bloom_radius,
            message_particle_start: self.message_particle_start,
            message_particle_lifetime: self.message_particle_lifetime,
            message_particle_count: self.message_particle_count,
            message_particle_size: self.message_particle_size,
            message_particle_speed: self.message_particle_speed,
            message_particle_hide_y: self.message_particle_hide_y,
            message_particle_hide_smoothness: self.message_particle_hide_smoothness,
            message_particle_glow: self.message_particle_glow,
            message_particle_opacity: self.message_particle_opacity,
            xuejiang_sp_mode: self.xuejiang_sp,
            xuejiang_sp_fake_notes: self.xuejiang_sp_fake_notes,
            xuejiang_sp_fake_bar_seconds: self.xuejiang_sp_fake_bar_seconds,
            xuejiang_sp_burst_combo: self.xuejiang_sp_burst_combo,
            xuejiang_sp_roll_scale: self.xuejiang_sp_roll_scale,
            xuejiang_sp_diff_fake: self.xuejiang_sp_diff_fake.clone(),
            xuejiang_sp_diff_real: self.xuejiang_sp_diff_real.clone(),
            xuejiang_sp_volume_percentile: self.xuejiang_sp_volume_percentile,
            xuejiang_sp_volume_gamma: self.xuejiang_sp_volume_gamma,
            xuejiang_sp_volume_smooth: self.xuejiang_sp_volume_smooth,
            xuejiang_sp_face_hit_start: self.xuejiang_sp_face_hit_start,
            xuejiang_sp_face_period: self.xuejiang_sp_face_period,
            xuejiang_sp_face_rounds: self.xuejiang_sp_face_rounds,
            xuejiang_sp_face_lead_show: self.xuejiang_sp_face_lead_show,
            xuejiang_sp_face_lead_roll: self.xuejiang_sp_face_lead_roll,
            xuejiang_sp_face_text_show: self.xuejiang_sp_face_text_show.clone(),
            xuejiang_sp_face_text_roll: self.xuejiang_sp_face_text_roll.clone(),
            xuejiang_sp_face_text_hit: self.xuejiang_sp_face_text_hit.clone(),
            render_bg: self.render_bg,
            render_bg_dim: self.render_bg_dim,
            solid_bg: self.solid_bg,
            render_block_area: self.render_block_area,
            simplified_block_area: self.simplified_block_area,
            block_area_hover: self.block_area_hover,
            block_area_hover_radius: self.block_area_hover_radius,
            simplified_block_area_text: self.simplified_block_area_text,
            block_area_reuse: self.block_area_reuse,
            block_area_force_position: self.block_area_force_position,
            block_area_force_height: self.block_area_force_height,
            block_area_force_width: self.block_area_force_width,
            block_area_force_show: self.block_area_force_show,
            block_area_force_time: self.block_area_force_time,
            block_area_force_delay: self.block_area_force_delay,
            block_area_force_invert: self.block_area_force_invert,
            block_area_force_keep_noise: self.block_area_force_keep_noise,
            block_area_lava: self.block_area_lava,
            water_screen: self.water_screen,
            water_opacity: self.water_opacity,
            water_flow_speed: self.water_flow_speed,
            water_cell_scale: self.water_cell_scale,
            water_hp: self.water_hp,
            water_drown_delay: self.water_drown_delay,
            water_damage: self.water_damage,
            water_damage_interval: self.water_damage_interval,
            water_death_time: self.water_death_time,
            water_death_particles: self.water_death_particles,
            water_sfx_volume: self.water_sfx_volume,
            water_sfx_max: self.water_sfx_max,
            lava_fall: self.lava_fall,
            lava_opacity: self.lava_opacity,
            lava_flow_speed: self.lava_flow_speed,
            lava_blob_size: self.lava_blob_size,
            lava_length: self.lava_length,
            lava_hp: self.lava_hp,
            lava_burn_delay: self.lava_burn_delay,
            lava_damage: self.lava_damage,
            lava_damage_interval: self.lava_damage_interval,
            lava_death_time: self.lava_death_time,
            lava_death_particles: self.lava_death_particles,
            lava_sfx_volume: self.lava_sfx_volume,
            lava_sfx_max: self.lava_sfx_max,
            block_area_color: self.block_area_color,
            block_area_normal_color: self.block_area_normal_color,
            simplified_block_area_text_color: self.simplified_block_area_text_color,
            simplified_block_area_text_pale_color: self.simplified_block_area_text_pale_color,
            block_area_alpha: self.block_area_alpha,
            block_area_reveal: self.block_area_reveal,
            block_area_reveal_cutouts: self.block_area_reveal_cutouts,
            block_area_reveal_outline: self.block_area_reveal_outline,
            block_area_reveal_alpha: self.block_area_reveal_alpha,
            block_area_swap_activation: self.block_area_swap_activation,
            block_area_draw_on_top: self.block_area_draw_on_top,
            block_area_ignore_skin: self.block_area_ignore_skin,
            block_area_density: self.block_area_density,
            block_area_spark: self.block_area_spark,
            block_area_noise_blotch: self.block_area_noise_blotch,
            block_area_displace_strength: self.block_area_displace_strength,
            block_area_pixel_scale: self.block_area_pixel_scale,
        block_area_displace_speed: self.block_area_displace_speed,
        block_area_noise_radius: self.block_area_noise_radius,
        block_area_noise_smoothness: self.block_area_noise_smoothness,
        block_area_edge_noise: self.block_area_edge_noise,
            direct_block_hollow: self.direct_block_hollow,
            block_area_distort: self.block_area_distort,
            render_judge_range: self.render_judge_range,
            judge_range_width: self.judge_range_width,
            judge_range_width_flick: self.judge_range_width_flick,
            judge_range_length: self.judge_range_length,
            judge_range_time: self.judge_range_time,
            judge_range_fade_time: self.judge_range_fade_time,
            judge_range_alpha: self.judge_range_alpha,
            judge_range_color: self.judge_range_color,
            judge_range_noise_occlusion: self.judge_range_noise_occlusion,
            preserve_framebuffer: self.preserve_framebuffer,
            render_extra: self.render_extra,
            pure_config_chart: self.pure_config_chart,
            pure_config_chart_line_y: self.pure_config_chart_line_y,
            pure_config_chart_speed: self.pure_config_chart_speed,
            pure_config_chart_side_lines: self.pure_config_chart_side_lines,
            pure_config_chart_side_x: self.pure_config_chart_side_x,
            pure_config_chart_angle: self.pure_config_chart_angle,
            pure_config_chart_noise: self.pure_config_chart_noise,
            pure_config_chart_noise_height: self.pure_config_chart_noise_height,
            pure_config_chart_noise_width: self.pure_config_chart_noise_width,
            pure_config_chart_noise_time: self.pure_config_chart_noise_time,
            pure_config_chart_noise_delay: self.pure_config_chart_noise_delay,
            fixed_lane_chart: self.fixed_lane_chart,
            fixed_lane_gap: self.fixed_lane_gap,
            fixed_lane_speed: self.fixed_lane_speed,
            fixed_lane_line_y: self.fixed_lane_line_y,
            fixed_lane_interval: self.fixed_lane_interval,
            fixed_lane_hold_length: self.fixed_lane_hold_length,
            fixed_lane_third: self.fixed_lane_third,
            rotary_chart: self.rotary_chart,
            rotary_chart_speed: self.rotary_chart_speed,
            rotary_chart_radius: self.rotary_chart_radius,
            rotary_chart_overlap: self.rotary_chart_overlap,
            rotary_chart_offset: self.rotary_chart_offset,
            rotary_chart_arc: self.rotary_chart_arc,
            sweep_chart: self.sweep_chart,
            sweep_chart_speed: self.sweep_chart_speed,
            sweep_chart_safe: self.sweep_chart_safe,
            sweep_chart_window: self.sweep_chart_window,
            sweep_chart_fade: self.sweep_chart_fade,
            sweep_chart_early_alpha: self.sweep_chart_early_alpha,
            chart_mod_replace: self.chart_mod_replace,
            chart_mod_replace_tap: self.chart_mod_replace_tap.clone(),
            chart_mod_replace_drag: self.chart_mod_replace_drag.clone(),
            chart_mod_replace_hold: self.chart_mod_replace_hold.clone(),
            chart_mod_replace_flick: self.chart_mod_replace_flick.clone(),
            chart_mod_random: self.chart_mod_random,
            chart_mod_random_speed: self.chart_mod_random_speed,
            chart_mod_random_speed_min: self.chart_mod_random_speed_min,
            chart_mod_random_speed_max: self.chart_mod_random_speed_max,
            chart_mod_fixed_speed: self.chart_mod_fixed_speed,
            chart_mod_fixed_speed_value: self.chart_mod_fixed_speed_value,
            chart_mod_spread_hold: self.chart_mod_spread_hold,
            chart_mod_spread_hold_note_type: self.chart_mod_spread_hold_note_type.clone(),
            chart_mod_spread_hold_interval: self.chart_mod_spread_hold_interval,
            chart_mod_extend_hold: self.chart_mod_extend_hold,
            chart_mod_extend_hold_blank: self.chart_mod_extend_hold_blank,
            chart_mod_copy: self.chart_mod_copy,
            chart_mod_copy_times: self.chart_mod_copy_times,
            chart_mod_copy_offset: self.chart_mod_copy_offset,
            chart_mod_random_pos: self.chart_mod_random_pos,
            chart_mod_random_pos_range: self.chart_mod_random_pos_range,
            chart_mod_arrange: self.chart_mod_arrange,
            chart_mod_arrange_gap: self.chart_mod_arrange_gap,
            chart_mod_arrange_line_y: self.chart_mod_arrange_line_y,
            chart_mod_arrange_speed: self.chart_mod_arrange_speed,
            chart_mod_order: self.chart_mod_order.clone(),
            chart_mod_hide: self.chart_mod_hide,
            bg_blurriness: self.bg_blurriness,

            max_particles: self.max_particles,
            play_start_time: self.play_start_time,
            play_end_time: self.play_end_time,

            fade: self.fade,
            alpha_tint: self.alpha_tint,
            ..Default::default()
        }
    }
}

impl Default for RenderConfig {
    fn default() -> Self {
        // 八套演出（雪降 / 报应 / 痉挛 / QZKAGO / Clock Paradox / もぺもぺ / Message / Rr）的参数默认值
        // 以 `assets/chart-animation.toml` 为唯一来源，这里只照抄，不再各写一份。
        let base = dps::config::Config::default();
        Self {
            resolution: (1920, 1080),
            ending_length: 0.0,
            render_loading: false,
            hires: false,
            fps: 60,
            hardware_accel: true,
            // 高性能模式默认关闭：默认渲染流程必须与从前逐字节一致（见字段上的注释）
            high_performance: false,
            hevc: false,
            mpeg4: false,
            custom_encoder: None,
            dynamic_bitrate_control: true,
            bitrate: "28".to_string(),
            // 谱面激进优化：默认关闭（与前端 DEFAULT_RENDER_CONFIG 一致）
            aggressive_chart: false,
            aggressive_note: false,
            aggressive_particle: false,
            challenge_color: ChallengeModeColor::Rainbow,
            challenge_rank: 52,
            fxaa: false,
            note_scale: 1.0,
            particle: true,
            particle_square: true,
            hit_fx_random_flip: false,
            hit_fx_random_flip_chance: 0.5,
            hit_fx_follow_rotation: false,
            note_bounce: false,
            note_bounce_amplitude: 0.05,
            note_bounce_omega: 12.566,
            note_bounce_phase: 0.,
            note_bounce_absolute: false,
            player_name: "DaogeMM".to_string(),
            player_rks: 17.0,
            sample_count: 8,
            res_pack_path: None,
            speed: 1.0,
            volume_music: 0.5,
            volume_sfx: 0.4,
            music_left_gain: 1.0,
            music_right_gain: 1.0,
            sfx_left_gain: 1.0,
            sfx_right_gain: 1.0,
            separate_tracks: false,
            stereo_hit: false,
            force_limit: true,
            limit_threshold: 0.5,
            loudness_equalization: false,
            audio_mix_optimization: true,
            chart_debug_line: 0.0,
            chart_debug_line_fields: "id,parent,height,ulp,z,aui,anchor,kind".to_owned(),
            chart_debug_note: 0.0,
            chart_debug_note_fields: "line,time,height,base,speed,above,fake,angle".to_owned(),
            chart_debug_ui: false,
            chart_debug_ui_anchor_x: 0.0,
            chart_debug_ui_anchor_y: -0.75,
            chart_debug_ui_size: 0.9,
            chart_debug_ui_alpha: 1.0,
            chart_debug_ui_note_count: true,
            chart_debug_ui_tap: false,
            chart_debug_ui_hold: false,
            chart_debug_ui_flick: false,
            chart_debug_ui_drag: false,
            chart_debug_ui_bpm: false,
            chart_debug_ui_bpm_color: false,
            chart_debug_ui_bpm_text_offset: 0.04,
            chart_debug_ui_bpm_text_size: 0.4,
            chart_ratio: 1.0,
            effect_chart_input: false,
            all_good: false,
            all_bad: false,
            touch_sim: false,
            touch_sim_width: 0.12,
            watermark: "".to_string(),
            notecolor: "".to_string(),
            rr_hit_fx_color: base.rr_hit_fx_color.clone(),
            rr_hit_fx_scale: base.rr_hit_fx_scale,
            rr_hit_fx_speed: base.rr_hit_fx_speed,
            hitcolor: "".to_string(),
            linecolor: "".to_string(),
            roman: false,
            chinese: false,
            combo: "AUTOPLAY".to_string(),
            lvl: 1.,
            diff: "".to_string(),
            difficulty: "".to_string(),
            player_avatar: None,
            judge_offset: 0.,
            file_name_format: "%date% %time% %file%".to_string(),

            render_line: true,
            render_line_extra: true,
            hide_notes_on_negative_line_alpha: true,
            render_note: true,
            noise_note: false,
            render_double_hint: true,
            render_pending_note: false,
            pending_note_color: [1., 0.18, 0.18],
            render_ui_pause: true,
            render_ui_name: true,
            render_ui_level: true,
            render_ui_difficulty: true,
            render_ui_score: true,
            render_ui_combo: true,
            render_ui_bar: true,
            render_ui_milthm: false,
            flip_chart: false,
            flip_ui: false,
            mirror_angle: 0.,
            baoying_sp: false,
            baoying_sp_wow_height: base.baoying_sp_wow_height,
            baoying_sp_wow_offset_x: base.baoying_sp_wow_offset_x,
            baoying_sp_wow_offset_y: base.baoying_sp_wow_offset_y,
            baoying_sp_title_height: base.baoying_sp_title_height,
            baoying_sp_title_offset_x: base.baoying_sp_title_offset_x,
            baoying_sp_title_offset_y: base.baoying_sp_title_offset_y,
            baoying_sp_score_offset_x: base.baoying_sp_score_offset_x,
            baoying_sp_score_offset_y: base.baoying_sp_score_offset_y,
            baoying_sp_score_height: base.baoying_sp_score_height,
            baoying_sp_score_gap: base.baoying_sp_score_gap,
            baoying_sp_score_squeeze: base.baoying_sp_score_squeeze,
            baoying_sp_combo_offset_x: base.baoying_sp_combo_offset_x,
            baoying_sp_combo_offset_y: base.baoying_sp_combo_offset_y,
            baoying_sp_combo_height: base.baoying_sp_combo_height,
            baoying_sp_combo_gap: base.baoying_sp_combo_gap,
            baoying_sp_combo_squeeze: base.baoying_sp_combo_squeeze,
            baoying_sp_combo_label_height: base.baoying_sp_combo_label_height,
            baoying_sp_combo_label_offset_x: base.baoying_sp_combo_label_offset_x,
            baoying_sp_combo_label_offset: base.baoying_sp_combo_label_offset,
            baoying_sp_diff_height: base.baoying_sp_diff_height,
            baoying_sp_diff_gap_sp_lv: base.baoying_sp_diff_gap_sp_lv,
            baoying_sp_diff_gap_lv_question: base.baoying_sp_diff_gap_lv_question,
            baoying_sp_diff_squeeze: base.baoying_sp_diff_squeeze,
            baoying_sp_diff_offset_x: base.baoying_sp_diff_offset_x,
            baoying_sp_diff_offset_y: base.baoying_sp_diff_offset_y,
            baoying_sp_digits_rtl: base.baoying_sp_digits_rtl,
            baoying_sp_hit_fx_scale: base.baoying_sp_hit_fx_scale,
            baoying_sp_hit_fx_rotate: base.baoying_sp_hit_fx_rotate,
            baoying_sp_particle_count: base.baoying_sp_particle_count,
            jingluan_sp: false,
            jingluan_sp_chan_height: base.jingluan_sp_chan_height,
            jingluan_sp_chan_offset_y: base.jingluan_sp_chan_offset_y,
            jingluan_sp_chan_fade_in: base.jingluan_sp_chan_fade_in,
            jingluan_sp_chan_fade_out: base.jingluan_sp_chan_fade_out,
            jingluan_sp_guang_height: base.jingluan_sp_guang_height,
            jingluan_sp_guang_offset_y: base.jingluan_sp_guang_offset_y,
            jingluan_sp_guang_fade_in: base.jingluan_sp_guang_fade_in,
            jingluan_sp_guang_fade_out: base.jingluan_sp_guang_fade_out,
            jingluan_sp_mopemope_height: base.jingluan_sp_mopemope_height,
            jingluan_sp_mopemope_offset_y: base.jingluan_sp_mopemope_offset_y,
            jingluan_sp_mopemope_fade_in: base.jingluan_sp_mopemope_fade_in,
            jingluan_sp_mopemope_fade_out: base.jingluan_sp_mopemope_fade_out,
            jingluan_sp_dim: base.jingluan_sp_dim,
            qzkago_sp: false,
            qzkago_sp_start: base.qzkago_sp_start,
            qzkago_sp_white_in: base.qzkago_sp_white_in,
            qzkago_sp_white_out: base.qzkago_sp_white_out,
            clock_paradox_sp: false,
            clock_paradox_sp_scale: base.clock_paradox_sp_scale,
            clock_paradox_sp_offset_x: base.clock_paradox_sp_offset_x,
            clock_paradox_sp_offset_y: base.clock_paradox_sp_offset_y,
            clock_paradox_sp_flash1_on: base.clock_paradox_sp_flash1_on,
            clock_paradox_sp_flash2_on: base.clock_paradox_sp_flash2_on,
            clock_paradox_sp_flash3_on: base.clock_paradox_sp_flash3_on,
            clock_paradox_sp_flash4_on: base.clock_paradox_sp_flash4_on,
            clock_paradox_sp_flash1_fade: base.clock_paradox_sp_flash1_fade,
            clock_paradox_sp_flash2_fade: base.clock_paradox_sp_flash2_fade,
            clock_paradox_sp_flash3_fade: base.clock_paradox_sp_flash3_fade,
            clock_paradox_sp_flash4_fade: base.clock_paradox_sp_flash4_fade,
            mopemope_sp: false,
            rr_sp: false,
            mopemope_sp_color_a: base.mopemope_sp_color_a,
            mopemope_sp_color_b: base.mopemope_sp_color_b,
            message_sp: false,
            message_timeline: base.message_timeline,
            message_time_offset: base.message_time_offset,
            message_bg_hide_time: base.message_bg_hide_time,
            message_pass_kaleido: base.message_pass_kaleido,
            message_pass_vignette: base.message_pass_vignette,
            message_pass_glitch: base.message_pass_glitch,
            message_pass_band: base.message_pass_band,
            message_pass_lens: base.message_pass_lens,
            message_pass_esc: base.message_pass_esc,
            message_pass_bloom: base.message_pass_bloom,
            message_pass_particles: base.message_pass_particles,
            message_vignette_smoothness: base.message_vignette_smoothness,
            message_vignette_radius: base.message_vignette_radius,
            message_vignette_darkness: base.message_vignette_darkness,
            message_vignette_noise: base.message_vignette_noise,
            message_vignette_line: base.message_vignette_line,
            message_vignette_strength: base.message_vignette_strength,
            message_lens_size: base.message_lens_size,
            message_lens_convergence: base.message_lens_convergence,
            message_lens_edge: base.message_lens_edge,
            message_lens_aspect: base.message_lens_aspect,
            message_glitch_range: base.message_glitch_range,
            message_glitch_strength: base.message_glitch_strength,
            message_band_width: base.message_band_width,
            message_band_smoothness: base.message_band_smoothness,
            message_band_brightness: base.message_band_brightness,
            message_band_vertical: base.message_band_vertical,
            message_kaleido_mix: base.message_kaleido_mix,
            message_kaleido_strength: base.message_kaleido_strength,
            message_kaleido_contrast: base.message_kaleido_contrast,
            message_kaleido_saturation: base.message_kaleido_saturation,
            message_kaleido_hue: base.message_kaleido_hue,
            message_kaleido_center: base.message_kaleido_center,
            message_kaleido_smoothness: base.message_kaleido_smoothness,
            message_exposure: base.message_exposure,
            message_saturation: base.message_saturation,
            message_contrast: base.message_contrast,
            message_bloom_brightness: base.message_bloom_brightness,
            message_bloom_strength: base.message_bloom_strength,
            message_bloom_intensity: base.message_bloom_intensity,
            message_bloom_threshold: base.message_bloom_threshold,
            message_bloom_radius: base.message_bloom_radius,
            message_particle_start: base.message_particle_start,
            message_particle_lifetime: base.message_particle_lifetime,
            message_particle_count: base.message_particle_count,
            message_particle_size: base.message_particle_size,
            message_particle_speed: base.message_particle_speed,
            message_particle_hide_y: base.message_particle_hide_y,
            message_particle_hide_smoothness: base.message_particle_hide_smoothness,
            message_particle_glow: base.message_particle_glow,
            message_particle_opacity: base.message_particle_opacity,
            xuejiang_sp: false,
            xuejiang_sp_fake_notes: base.xuejiang_sp_fake_notes,
            xuejiang_sp_fake_bar_seconds: base.xuejiang_sp_fake_bar_seconds,
            xuejiang_sp_burst_combo: base.xuejiang_sp_burst_combo,
            xuejiang_sp_roll_scale: base.xuejiang_sp_roll_scale,
            xuejiang_sp_diff_fake: base.xuejiang_sp_diff_fake.clone(),
            xuejiang_sp_diff_real: base.xuejiang_sp_diff_real.clone(),
            xuejiang_sp_volume_percentile: base.xuejiang_sp_volume_percentile,
            xuejiang_sp_volume_gamma: base.xuejiang_sp_volume_gamma,
            xuejiang_sp_volume_smooth: base.xuejiang_sp_volume_smooth,
            xuejiang_sp_face_hit_start: base.xuejiang_sp_face_hit_start,
            xuejiang_sp_face_period: base.xuejiang_sp_face_period,
            xuejiang_sp_face_rounds: base.xuejiang_sp_face_rounds,
            xuejiang_sp_face_lead_show: base.xuejiang_sp_face_lead_show,
            xuejiang_sp_face_lead_roll: base.xuejiang_sp_face_lead_roll,
            xuejiang_sp_face_text_show: base.xuejiang_sp_face_text_show.clone(),
            xuejiang_sp_face_text_roll: base.xuejiang_sp_face_text_roll.clone(),
            xuejiang_sp_face_text_hit: base.xuejiang_sp_face_text_hit.clone(),
            render_bg: true,
            render_bg_dim: true,
            solid_bg: None,
            background_dim: 0.1,
            // 谱面侧渲染参数：默认值与前端 DEFAULT_RENDER_CONFIG 一致。注意 dps
            // `ChartInfo::default()` 的值与这里不同
            // （force_aspect_ratio / fold_animation 默认 false、negative_length_hold 默认 true），
            // 但配置值优先，所以界面与出片以这里的值为准。
            force_aspect_ratio: true,
            fold_animation: true,
            aspect_ratio: 16. / 9.,
            note_uniform_scale: false,
            hold_partial_cover: false,
            negative_length_hold: false,
            hold_particle_interval_ratio: 1.,
            line_length: 6.,
            score_total: 1_000_000,
            preview_start: 0.,
            preview_end: 0.,
            offset: 0.,
            render_block_area: true,
            simplified_block_area: false,
            block_area_hover: true,
            block_area_hover_radius: 0.5,
            simplified_block_area_text: false,
            block_area_reuse: false,
            block_area_force_position: false,
            block_area_force_height: 0.2,
            block_area_force_width: 1.9,
            block_area_force_show: false,
            block_area_force_time: 3.0,
            block_area_force_delay: 0.3,
            block_area_force_invert: false,
            block_area_force_keep_noise: false,
            block_area_lava: false,
            water_screen: false,
            water_opacity: 0.5,
            water_flow_speed: 0.15,
            water_cell_scale: 16.,
            water_hp: 1.,
            water_drown_delay: 1.,
            water_damage: 1.,
            water_damage_interval: 1.,
            water_death_time: 0.5,
            water_death_particles: 8.,
            water_sfx_volume: 0.5,
            water_sfx_max: 500.,
            lava_fall: false,
            lava_opacity: 0.85,
            lava_flow_speed: 0.12,
            lava_blob_size: 0.12,
            lava_length: 0.35,
            lava_hp: 1.,
            lava_burn_delay: 1.,
            lava_damage: 1.,
            lava_damage_interval: 1.,
            lava_death_time: 0.5,
            lava_death_particles: 8.,
            lava_sfx_volume: 0.5,
            lava_sfx_max: 500.,
            block_area_color: dps::config::hex_color("#E61A1A"),
            block_area_normal_color: dps::config::hex_color("#E61A1A"),
            simplified_block_area_text_color: dps::config::hex_color("#FF6094"),
            simplified_block_area_text_pale_color: dps::config::hex_color("#FFFFFF"),
            block_area_alpha: 0.25,
            block_area_reveal: false,
            block_area_reveal_cutouts: true,
            block_area_reveal_outline: true,
            block_area_reveal_alpha: 0.5,
            block_area_swap_activation: false,
            block_area_draw_on_top: false,
            block_area_ignore_skin: false,
            block_area_density: 2.5,
            block_area_spark: true,
            block_area_noise_blotch: true,
            block_area_displace_strength: 0.15,
            block_area_pixel_scale: 6.0,
            block_area_displace_speed: 1.5,
            block_area_noise_radius: 0.48,
            block_area_noise_smoothness: 1.0,
            block_area_edge_noise: 1.0,
            direct_block_hollow: false,
            block_area_distort: true,
            // 判定范围：默认关闭（与前端 DEFAULT_RENDER_CONFIG、config.toml 一致）
            render_judge_range: false,
            judge_range_width: 1.9,
            // Flick / Drag 的半宽 = 该值 × (屏幕高度 / 10)，与 Tap / Hold 同一单位
            judge_range_width_flick: 2.1,
            judge_range_length: 5.0,
            // 判定范围：显现时间 1.0s、淡入结束时间 0.3s（界面上的「过渡时间」= 1.0 − 0.3 = 0.7）
            judge_range_time: 1.0,
            judge_range_fade_time: 0.3,
            judge_range_alpha: 0.1,
            judge_range_color: [1., 1., 1.],
            // 判定范围被噪域遮蔽：默认开（官方行为，与 config.toml 一致）
            judge_range_noise_occlusion: true,
            preserve_framebuffer: false,
            render_extra: true,
            pure_config_chart: false,
            pure_config_chart_line_y: 0.1,
            pure_config_chart_speed: 2.8,
            pure_config_chart_side_lines: true,
            pure_config_chart_side_x: 0.05,
            pure_config_chart_angle: 45.,
            pure_config_chart_noise: true,
            pure_config_chart_noise_height: 0.1,
            pure_config_chart_noise_width: 1.1,
            pure_config_chart_noise_time: 0.13,
            pure_config_chart_noise_delay: 0.,
            // 定轨谱面：默认关闭（与前端 DEFAULT_RENDER_CONFIG、config.toml 一致）
            fixed_lane_chart: false,
            fixed_lane_gap: 0.14,
            fixed_lane_speed: 2.8,
            fixed_lane_line_y: 0.1,
            fixed_lane_interval: 0.2,
            fixed_lane_hold_length: true,
            fixed_lane_third: false,
            // 旋转式谱面：默认关闭（与前端 DEFAULT_RENDER_CONFIG、config.toml 一致）
            rotary_chart: false,
            rotary_chart_speed: 150.,
            rotary_chart_radius: 0.35,
            rotary_chart_overlap: true,
            rotary_chart_offset: 0.06,
            rotary_chart_arc: true,
            sweep_chart: false,
            sweep_chart_speed: 0.55,
            sweep_chart_safe: 0.28,
            sweep_chart_window: 0.4,
            sweep_chart_fade: 0.5,
            sweep_chart_early_alpha: 1.0,
            // 谱面修改：七个功能默认全关（与前端 DEFAULT_RENDER_CONFIG、config.toml 一致）
            chart_mod_replace: false,
            chart_mod_replace_tap: "tap".to_owned(),
            chart_mod_replace_drag: "drag".to_owned(),
            chart_mod_replace_hold: "hold".to_owned(),
            chart_mod_replace_flick: "flick".to_owned(),
            chart_mod_random: false,
            chart_mod_random_speed: false,
            chart_mod_random_speed_min: 0.2,
            chart_mod_random_speed_max: 2.,
            chart_mod_fixed_speed: false,
            chart_mod_fixed_speed_value: 2.8,
            chart_mod_spread_hold: false,
            chart_mod_spread_hold_note_type: "hold".to_owned(),
            chart_mod_spread_hold_interval: 4.,
            chart_mod_extend_hold: false,
            chart_mod_extend_hold_blank: 1.,
            chart_mod_copy: false,
            chart_mod_copy_times: 2,
            chart_mod_copy_offset: 0.,
            chart_mod_random_pos: false,
            chart_mod_random_pos_range: 0.84,
            chart_mod_arrange: false,
            chart_mod_arrange_gap: 0.169,
            chart_mod_arrange_line_y: 0.1,
            chart_mod_arrange_speed: 2.8,
            chart_mod_order: Vec::new(),
            chart_mod_hide: false,
            play_split_view: false,
            bg_blurriness: 80.,

            max_particles: 5000,
            play_start_time: 0.0,
            play_end_time: None,

            fade: 0.0,
            alpha_tint: false,
        }
    }
}

#[derive(Deserialize, Serialize, Clone)]
#[serde(rename_all = "camelCase")]
pub struct RenderParams {
    pub path: PathBuf,
    pub info: ChartInfo,
    pub config: RenderConfig,
}

/// 高性能模式：让进程优先用高能显卡。
///
/// 这两个环境变量是 NVIDIA / AMD 的官方私有约定（Optimus / PowerXpress 的「应用级显卡偏好」），
/// 驱动在**创建 GL 上下文时**读它们 —— 所以必须在第一次碰 GL 之前调用：本函数在 `render::main()`
/// 里紧跟着读出配置就调，而渲染进程的上下文要到后面 `get_internal_gl()` 才建。
/// 值必须是字面量 `"1"`；只设 `NvOptimusEnablement` 不够，A 卡要另一个名字。
/// 没法验证是否真的切到独显（驱动不告诉我们），所以这里只设变量、不报错，
/// 真正的选卡结果由显卡驱动决定；万一没生效也只是回到核显，不会坏画面。
#[cfg(target_os = "windows")]
fn prefer_high_performance_gpu() {
    use std::os::windows::ffi::OsStrExt;

    // 直接用 kernel32 的 FFI：本 crate 的 winapi 没开 `winbase` feature 里的
    // SetEnvironmentVariableW，为一个函数去动依赖不划算（见 `Cargo.toml` 的 winapi features）。
    #[link(name = "kernel32")]
    extern "system" {
        fn SetEnvironmentVariableW(name: *const u16, value: *const u16) -> i32;
    }

    // 逐字写成 UTF-16 加 NUL；不能用 OsStr 的字节宽度假设（这里全是 ASCII 字面量）
    let wide = |s: &str| -> Vec<u16> { std::ffi::OsStr::new(s).encode_wide().chain(Some(0)).collect() };
    unsafe {
        SetEnvironmentVariableW(
            wide("NvOptimusEnablement").as_ptr(),
            wide("1").as_ptr(),
        );
        SetEnvironmentVariableW(
            wide("AmdPowerXpressRequestHighPerformance").as_ptr(),
            wide("1").as_ptr(),
        );
    }
}

/// 非 Windows 平台没有这套「应用级显卡偏好」约定，什么都不做（保持同一个调用点）。
#[cfg(not(target_os = "windows"))]
fn prefer_high_performance_gpu() {}

/// 帧读回时是否已经在 GL 里做过上下翻转（＝ ffmpeg 那一趟不用再 `-vf vflip`）。
///
/// 全局只写一次、在起 ffmpeg 之前（`mark_readback_flip`），读的地方是每帧的读回；
/// `Relaxed` 足够 —— 值在一个线程里写，读回循环只关心它已经写完了。
static READBACK_FLIP: AtomicBool = AtomicBool::new(false);

/// 高性能模式下，若这次真的让 GPU 参与编码，就把上下翻转挪进 `glReadPixels`
/// （负高度读回），ffmpeg 侧去掉 `-vf vflip` —— 省掉每帧一整趟 CPU 的整帧翻转。
///
/// 只在硬件编码器下这么做：软件编码器（libx264 / libx265）的整条滤镜链都在 CPU 上，
/// 若此时改读回方向而不改 `-vf`，画面会上下颠倒。跨进程（GUI / 我们的子进程）也可能被设过，
/// 所以不用环境变量传状态。
fn mark_readback_flip(enabled: bool) {
    READBACK_FLIP.store(enabled, AtomicOrdering::Relaxed);
    if enabled {
        crate::console!("[高性能模式] 帧读回交由 GPU 翻转，省掉 ffmpeg 的 -vf vflip");
    }
}

pub async fn build_player(config: &RenderConfig) -> Result<BasicPlayer> {
    Ok(BasicPlayer {
        avatar: if let Some(path) = &config.player_avatar {
            Some(
                Texture2D::from_file_with_format(
                    &tokio::fs::read(path)
                        .await
                        .with_context(|| tl!("load-avatar-failed"))?,
                    None,
                )
                .into(),
            )
        } else {
            None
        },
        id: 0,
        rks: config.player_rks,
    })
}

fn cmd_hidden(program: impl AsRef<OsStr>) -> Command {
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
fn thread_queue_size_is_input(ffmpeg: impl AsRef<OsStr>) -> bool {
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

pub const ENCODER_LIST_HEVC: [&str; 4] = ["hevc_nvenc", "hevc_qsv", "hevc_amf", "hevc_vaapi"];
pub const ENCODER_LIST_AVC: [&str; 4] = ["h264_nvenc", "h264_qsv", "h264_amf", "h264_vaapi"];

/// 这个编码器名字是不是「把整条编码都放在显卡上」的预置硬件编码器。
///
/// 只看名字 —— `use_global_config` 分支可能返回全局配置里手填的编码器，
/// 那种情况下**不能**假设它是硬件编码器。
fn is_hardware_encoder_name(encoder: &str) -> bool {
    ENCODER_LIST_HEVC.contains(&encoder) || ENCODER_LIST_AVC.contains(&encoder)
}

/// 这个编码器名字是不是「原生就吃 RGBA」的 NVENC。
///
/// `ffmpeg -h encoder=h264_nvenc` 的 `Supported pixel formats` 里有 `rgba` / `bgr0` /
/// `rgb0` —— 也就是说 RGB→YUV 的转换可以由 **显卡**（NVENC）自己做，不必在 CPU 上过一遍
/// swscale。1080p60 那一趟 swscale 是整条渲染里 CPU 侧最大的一块，所以高性能模式会换成
/// `-pix_fmt rgba` 把它整段省掉。qsv / amf / vaapi / libx* 都没有这个保证，一律不碰。
fn nvenc_native_rgba(encoder: &str) -> bool {
    matches!(encoder, "h264_nvenc" | "hevc_nvenc")
}

/// 真的跑一遍才敢用：拿 lavfi 的小图让这个编码器吃一次 `-pix_fmt rgba`，成功才返回 true。
///
/// 用户可以在设置里手填任意编码器（`customEncoder`），而不同 ffmpeg 构建的 NVENC 支持的
/// 输入格式并不一致；这里失败只是**退回** `-pix_fmt yuv420p`（也就是老行为），不会让渲染挂掉。
fn encoder_accepts_rgba_input(ffmpeg: &String, encoder: &str) -> bool {
    crate::console!("[高性能模式] 探测编码器 {} 能否直接吃 RGBA…", encoder);
    let output = Command::new(ffmpeg)
        .args([
            "-f",
            "lavfi",
            "-i",
            "testsrc=size=1920x1080:rate=5:duration=1",
            "-pix_fmt",
            "rgba",
            "-c:v",
            encoder,
            "-f",
            "null",
            "-",
        ])
        .args(["-loglevel", "warning"])
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .output();
    matches!(output, Ok(output) if output.status.success())
}

/// 把整帧 RGB 打包成 `yuv420p` 字节流的顶点着色器。
///
/// 全屏矩形摆在裁剪空间里（`Camera2D` 的 zoom 取 1、target 取 0 时世界坐标就是裁剪坐标），
/// 这样片元里的 `uv` 正好就是「本片元在打包贴图里的位置」。`color0` 只是为了让 GPU 的
/// 顶点格式（position / texcoord / color0）对得上，片元侧不读它。
const YUV_VERTEX_SHADER: &str = r#"#version 100
attribute vec3 position;
attribute vec2 texcoord;
attribute vec4 color0;

// uv 必须 highp：它要乘上帧宽再取整，`lowp` 只有 8 位，1920 列会被压成 256 段。
varying highp vec2 uv;
varying lowp vec4 color;

uniform mat4 Model;
uniform mat4 Projection;

void main() {
    gl_Position = Projection * Model * vec4(position, 1);
    uv = texcoord;
    color = color0 / 255.0;
}"#;

/// 把整帧 RGB 打包成 `yuv420p` 字节流的片元着色器，见 [`YUV_VERTEX_SHADER`] 与
/// `render` 里创建打包贴图的那段注释。每个片元写 4 个字节，字节流按
/// `[Y: w×h][U: (w/2)×(h/2)][V: (w/2)×(h/2)]` 排，所以贴图行数 = ceil(高 × 3 / 8)。
///
/// 两个必须注意的地方：
/// - **行序**：源贴图是自下而上存的（GL 行 0 是画面最底行），而 `yuv420p` 的字节流自上而下。
///   这里取样时把行号倒过来（`screenSize.y - 1 - y`），ffmpeg 那一侧就不必再挂 `-vf vflip`，
///   连同「先在显存里 blit 翻一遍」也可以省掉。
/// - **精度**：字节位置最大到 `宽 × 高 × 1.5`，`highp float` 能精确表示的整数上限是 2^24
///   （约 1670 万），也就是 4K 以内的分辨率都安全；再大就该改成按行分段传参。
const YUV_FRAGMENT_SHADER: &str = r#"#version 100
#ifdef GL_ES
precision highp float;
#endif

varying highp vec2 uv;

uniform sampler2D screenTexture;
/// 渲染分辨率（打包之前那一帧的宽高）
uniform vec2 screenSize;

/// 取画面自左向上数第 y 行、第 x 列那个像素。`+0.5` 取像素中心（不取会落到四个像素之间）。
vec3 getPixel(float x, float y) {
    return texture2D(
        screenTexture,
        (vec2(x, screenSize.y - 1.0 - y) + 0.5) / screenSize
    ).rgb;
}

/// 2×2 平均后再取色度：与 swscale 把 RGB 转 4:2:0 的做法一致。
vec3 getPixel2x2(float cx, float cy) {
    float x = cx * 2.0;
    float y = cy * 2.0;
    return (getPixel(x, y) + getPixel(x + 1.0, y) + getPixel(x, y + 1.0) + getPixel(x + 1.0, y + 1.0)) * 0.25;
}

// BT.601 + 有限范围（tv range），与 swscale 默认的 RGB→YUV420P 一致。
float rgb2y(vec3 c) {
    return 16.0 / 255.0 + (65.738 * c.r + 129.057 * c.g + 25.064 * c.b) / 256.0;
}
float rgb2u(vec3 c) {
    return 128.0 / 255.0 + (-37.945 * c.r - 74.494 * c.g + 112.439 * c.b) / 256.0;
}
float rgb2v(vec3 c) {
    return 128.0 / 255.0 + (112.439 * c.r - 94.154 * c.g - 18.285 * c.b) / 256.0;
}

/// 字节流里第 b 个字节该填什么。b 落进哪个平面就按哪个平面算坐标。
float byteAt(float b, float w, float h, float yBytes, float cBytes) {
    if (b < yBytes) {
        // Y：一字节一像素，行宽 w
        float y = floor(b / w);
        float x = b - y * w;
        return rgb2y(getPixel(x, y));
    }
    b = b - yBytes;
    if (b < cBytes) {
        // U：一字节一个 2×2 块，行宽 w/2
        float cw = w * 0.5;
        float cy = floor(b / cw);
        return rgb2u(getPixel2x2(b - cy * cw, cy));
    }
    // V：同 U
    b = b - cBytes;
    float cw = w * 0.5;
    float cy = floor(b / cw);
    return rgb2v(getPixel2x2(b - cy * cw, cy));
}

void main() {
    float w = screenSize.x;
    float h = screenSize.y;
    // 打包贴图的行数（宽与高都是整数，除法在这里是精确的）
    float th = ceil(h * 3.0 / 8.0);
    float idx = (floor(uv.y * th) * w + floor(uv.x * w)) * 4.0;

    float yBytes = w * h;
    float cBytes = (w * 0.5) * (h * 0.5);
    if (idx >= yBytes + 2.0 * cBytes) {
        // 打包贴图比字节流多出来的尾巴：写 0，ffmpeg 不读这些字节
        gl_FragColor = vec4(0.0);
        return;
    }
    gl_FragColor = vec4(
        byteAt(idx, w, h, yBytes, cBytes),
        byteAt(idx + 1.0, w, h, yBytes, cBytes),
        byteAt(idx + 2.0, w, h, yBytes, cBytes),
        byteAt(idx + 3.0, w, h, yBytes, cBytes)
    );
}"#;

pub fn get_encoder(
    ffmpeg: &String,
    config: &RenderConfig,
    encoder_list: [&str; 4],
    use_global_config: bool,
) -> Option<String> {
    if let Some(custom_encoder) = &config.custom_encoder {
        return Some(custom_encoder.to_string());
    };

    if config.mpeg4 {
        return Some("mpeg4".to_string());
    };

    if !config.hardware_accel {
        if config.hevc {
            return Some("libx265".to_string());
        } else {
            return Some("libx264".to_string());
        }
    }

    if use_global_config {
        let global_config = read_config().unwrap_or_default();
        if let Some(encoder_avc) = global_config.encoder_avc {
            if !config.hevc && !config.mpeg4 {
                return Some(encoder_avc);
            }
        }
        if let Some(encoder_hevc) = global_config.encoder_hevc {
            if config.hevc && !config.mpeg4 {
                return Some(encoder_hevc);
            }
        }
    }

    for encoder in encoder_list {
        if test_encoder(ffmpeg, encoder) {
            return Some(encoder.to_string());
        } else {
            warn!("[编码器] {} 不可用", encoder);
        }
    }

    None
}

pub fn test_encoder(ffmpeg: &String, encoder: &str) -> bool {
    crate::console!("[编码器] 测试 {}", encoder);
    let output = Command::new(ffmpeg)
        .args([
            "-f",
            "lavfi",
            "-i",
            "testsrc=size=1920x1080:rate=5:duration=1",
            "-pix_fmt",
            "yuv420p",
            "-c:v",
            encoder,
            "-f",
            "null",
            "-",
        ])
        .args(["-loglevel", "warning"])
        // .arg("-hide_banner")
        .stdout(Stdio::inherit())
        .stderr(Stdio::inherit())
        .output()
        .with_context(|| tl!("run-ffmpeg-failed"))
        .expect("failed test encoder");
    output.status.success()
}

fn round_to_step(v: f64, step: f64) -> f64 {
    (v / step).round() * step
}

/// 「雪降SP」特殊演出的谱面名（`.pez` 包去掉扩展名后的文件名，也是解包目录的目录名）。
const XUEJIANG_SP_CHART_STEM: &str = "今年も「雪降り、メリクリ」目指して頑張ります！！.100.SP";

/// 判断输入路径是不是「雪降SP」特殊演出的那一份谱面。
///
/// 只认路径最后一段的名字：输入可以是 `.pez` 包，也可以是解包出来的目录，两种都认
/// （目录名本身就是 `XUEJIANG_SP_CHART_STEM`，而包名多一个 `.pez`，所以两者都要比）。
/// 一致就强制开启该模式，不提供配置项。
fn is_xuejiang_sp_chart(path: &Path) -> bool {
    matches_chart_stem(path, XUEJIANG_SP_CHART_STEM)
}

/// 「报应SP」特殊演出的谱面名（同样既可能是 `.pez`，也可能是解包目录）。
const BAOYING_SP_CHART_STEM: &str = "Retribution~CycleofRedemption~.100.SP";

/// 判断输入路径是不是「报应SP」特殊演出的那一份谱面。判定规则同 `is_xuejiang_sp_chart`。
fn is_baoying_sp_chart(path: &Path) -> bool {
    matches_chart_stem(path, BAOYING_SP_CHART_STEM)
}

/// 「痉挛SP」特殊演出的谱面名（同样既可能是 `.pez`，也可能是解包目录）。
const JINGLUAN_SP_CHART_STEM: &str = "SpasmodicHaocoreMix.100.SP";

/// 判断输入路径是不是「痉挛SP」特殊演出的那一份谱面。判定规则同 `is_xuejiang_sp_chart`。
fn is_jingluan_sp_chart(path: &Path) -> bool {
    matches_chart_stem(path, JINGLUAN_SP_CHART_STEM)
}

/// 「もぺもぺSP」特殊演出的谱面名（同样既可能是 `.pez`，也可能是解包目录）。
const MOPEMOPE_SP_CHART_STEM: &str = "もぺもぺ.LeaF.100.SP";

/// 判断输入路径是不是「もぺもぺSP」特殊演出的那一份谱面。判定规则同 `is_xuejiang_sp_chart`。
fn is_mopemope_sp_chart(path: &Path) -> bool {
    matches_chart_stem(path, MOPEMOPE_SP_CHART_STEM)
}

/// 「Message SP」特殊演出的谱面名（同样既可能是 `.pez`，也可能是解包目录）。
const MESSAGE_SP_CHART_STEM: &str = "Message.くるぶっこちゃん.100.SP";

/// 判断输入路径是不是「Message SP」特殊演出的那一份谱面。判定规则同 `is_xuejiang_sp_chart`。
fn is_message_chart(path: &Path) -> bool {
    matches_chart_stem(path, MESSAGE_SP_CHART_STEM)
}

/// 路径最后一段是否等于 `stem`，或者等于 `stem.pez`。
fn matches_chart_stem(path: &Path, stem: &str) -> bool {
    let Some(name) = path.file_name().and_then(|it| it.to_str()) else {
        return false;
    };
    name == stem || name.strip_suffix(".pez") == Some(stem)
}

/// 「QZKAGO」特殊演出的谱面名。四个难度的文件名都是 `<这段>.<EZ/HD/IN/AT>.pez`，
/// 所以判据是前缀（`matches_chart_stem` 那种整名相等在这里不适用）。
const QZKAGO_CHART_STEM: &str = "QZKagoRequiem.tpazolite.100";

/// 判断输入路径是不是「QZKAGO」特殊演出的谱面：最后一段以谱面名开头（含四个难度与解包目录）。
fn is_qzkago_chart(path: &Path) -> bool {
    // 选的是解包目录本身时，看目录名。
    let name = path.file_name().and_then(|it| it.to_str());
    match name {
        Some(name) => name.starts_with(QZKAGO_CHART_STEM),
        None => false,
    }
}

/// 「Rr」特殊演出的谱面名。四个难度的文件名都是 `<这段>.<EZ/HD/IN/AT>.pez`，判据同样是前缀。
const RR_CHART_STEM: &str = "Rrharil.TeamGrimoire.100";

/// 判断输入路径是不是「Rr」特殊演出的谱面：最后一段以谱面名开头（含四个难度与解包目录）。
fn is_rr_chart(path: &Path) -> bool {
    let name = path.file_name().and_then(|it| it.to_str());
    match name {
        Some(name) => name.starts_with(RR_CHART_STEM),
        None => false,
    }
}

/// 「Clock Paradox」特殊演出的谱面名。三个难度的文件名都是 `<这段>.<EZ/HD/IN>.pez`，判据同样是前缀。
const CLOCK_PARADOX_CHART_STEM: &str = "ClockParadox.WyvernP.100";

/// 判断输入路径是不是「Clock Paradox」特殊演出的谱面。
fn is_clock_paradox_chart(path: &Path) -> bool {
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
fn rr_respack_path() -> Option<String> {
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
fn baoying_sp_respack_path() -> Option<String> {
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
/// 打击特效颜色是「配置里的 `hitcolor` 非空就盖过资源包的 `colorPerfectFx`」，所以这里直接写死，
/// 免得用户自己设过的颜色把演出改掉。
fn apply_rr_chart(config: &mut RenderConfig) {
    apply_rr_look(config);
    config.res_pack_path = rr_respack_path().or_else(crate::common::default_respack_path);
}

/// 「Rr」演出里与皮肤无关的那部分固定配置（皮肤由调用方决定：成片给磁盘路径，调试窗口给内存表目录名）。
fn apply_rr_look(config: &mut RenderConfig) {
    config.rr_sp = true;
    config.render_bg = false;
    config.particle_square = false;
    config.hitcolor = "#FBA373".to_string();
}

/// 按谱面名把八套演出里对应的那一族强开（成片与调试窗口共用同一套判据）。
///
/// 皮肤也跟着钉：「报应」钉 `appendant.retri`、「Rr」钉 `appendant.rr`；缺包退回默认皮肤。
fn apply_chart_animations(config: &mut RenderConfig, path: &Path) {
    config.xuejiang_sp = is_xuejiang_sp_chart(path);
    config.jingluan_sp = is_jingluan_sp_chart(path);
    config.mopemope_sp = is_mopemope_sp_chart(path);
    config.message_sp = is_message_chart(path);
    config.qzkago_sp = is_qzkago_chart(path);
    config.clock_paradox_sp = is_clock_paradox_chart(path);
    if is_baoying_sp_chart(path) {
        config.baoying_sp = true;
        // 缺 `appendant.retri` 时退回默认皮肤，别拿着加载不了的路径去读
        config.res_pack_path = baoying_sp_respack_path().or_else(crate::common::default_respack_path);
    }
    if is_rr_chart(path) {
        apply_rr_chart(config);
    }
}

pub async fn generate_resource(
    is_cli: bool,
    generate_output: bool,
) -> Result<(
    Box<dyn FileSystem + Send + Sync>,
    PathBuf,
    RenderConfig,
    ChartInfo,
)> {
    if is_cli {
        let (args_input, args_output, args_config, args_info) =
            parse_args(std::env::args().collect());

        // 配置文件也按 exe 位置找；错误里带上路径，否则「没有 config.toml」看不出找的是哪
        let read_config_toml = || -> Result<RenderConfig> {
            let path = std::env::current_exe()?
                .parent()
                .unwrap()
                .join("config.toml");
            crate::console!("[配置] 读取 {}", path.display());
            let text = std::fs::read_to_string(&path)
                .with_context(|| format!("读取配置失败：{}", path.display()))?;
            toml::from_str(&text)
                .with_context(|| format!("配置文件不是合法 TOML：{}", path.display()))
        };

        let mut config: RenderConfig = if let Some(config) = &args_config {
            match serde_json::from_str(config) {
                Ok(config_json) => {
                    crate::console!("[配置] 使用传入的 JSON 配置");
                    config_json
                }
                Err(error) => {
                    crate::console!(warn, "[配置] 传入的 JSON 配置解析失败：{error}");
                    crate::console!(warn, "[配置] 改用 {} 里的配置", config);
                    let text = std::fs::read_to_string(config)
                        .with_context(|| format!("读取配置失败：{config}"))?;
                    toml::from_str(&text)
                        .with_context(|| format!("配置文件不是合法 TOML：{config}"))?
                }
            }
        } else {
            read_config_toml()?
        };

        let path = args_input.unwrap();
        apply_chart_animations(&mut config, Path::new(&path));

        let mut fs = fs::fs_from_file(path.as_ref())
            .with_context(|| tl!("load-chart-failed", "path" => path.clone()))?;

        let mut info: ChartInfo = if let Some(info) = args_info {
            serde_json::from_str(&info)?
        } else {
            fs::load_info(fs.deref_mut()).await?
        };
        // 「背景暗淡」现在是渲染参数里的全局设置，覆盖谱面信息里的同名值。
        info.background_dim = config.background_dim;

        let output_path = if generate_output {
            let file_name = generate_filename(&info, &config, Some(Path::new(&path)));

            let output_path = if let Some(output_string) = args_output {
                let output_dir = PathBuf::from(output_string);
                if output_dir.extension().is_some() {
                    output_dir
                } else {
                    test_output_dir(output_dir.clone())?;
                    output_dir.join(file_name)
                }
            } else {
                get_output_dir()?.join(file_name)
            };
            crate::console!("[输出] {}", output_path.display());
            output_path
        } else {
            PathBuf::new()
        };

        Ok((fs, output_path, config, info))
    } else {
        let mut stdin = std::io::stdin().lock();

        let mut line = String::new();
        stdin.read_line(&mut line)?;
        let params: RenderParams = serde_json::from_str(line.trim())?;
        let path = params.path;

        let output_path = if generate_output {
            line.clear();
            stdin.read_line(&mut line)?;
            serde_json::from_str::<PathBuf>(line.trim())?
        } else {
            PathBuf::new()
        };

        let fs = fs::fs_from_file(&path)
            .with_context(|| tl!("load-chart-failed", "path" => path.display().to_string()))?;

        let mut config = params.config;
        apply_chart_animations(&mut config, &path);
        let info = params.info;

        Ok((fs, output_path, config, info))
    }
}

/// 把音频线性重采样到 `target_rate`（保持时长与音高；`Frame` 自带 `interpolate`）。
///
/// 资源包与曲子里的音频不一定是 48kHz（自制材质包常见 44.1kHz），而渲染管线固定按 48000
/// 合成 ⇒ 这里统一就地重采样，采样率对不上时只留一条 `warn`，不让整个渲染
/// 因为这一条音频失败。
fn resample_to(clip: &AudioClip, target_rate: u32, name: &str) -> AudioClip {
    let rate = clip.sample_rate();
    if rate == target_rate || rate == 0 {
        return clip.clone();
    }
    let frames = clip.frames();
    if frames.is_empty() {
        return AudioClip::from_raw(Vec::new(), target_rate);
    }
    warn!(
        "[音频] `{}` 的采样率 {}Hz，已重采样到 {}Hz",
        name, rate, target_rate
    );
    let out_frames =
        ((frames.len() as f64 * target_rate as f64 / rate as f64).ceil() as usize).max(1);
    let mut out = Vec::with_capacity(out_frames);
    for i in 0..out_frames {
        let pos = i as f64 * rate as f64 / target_rate as f64;
        let i0 = (pos.floor() as usize).min(frames.len() - 1);
        let i1 = (i0 + 1).min(frames.len() - 1);
        let frac = (pos - i0 as f64) as f32;
        out.push(frames[i0].interpolate(&frames[i1], frac));
    }
    AudioClip::from_raw(out, target_rate)
}

/// 把「声道设定」编成 ffmpeg 滤镜片段：先统一成立体声，再按增益收放左右声道。
///
/// 单声道素材（按键音就是）先 `aformat` 复制成两个声道，`pan` 的 `c0`/`c1` 才有意义；
/// 两个增益都是 1 时返回空串，成片音轨保持原样、不加多余滤镜。
/// 增益小于 0 没有物理意义，这里按下限 0（静音）处理。
fn channel_gain_filter(left: f32, right: f32) -> String {
    let (left, right) = (left.max(0.), right.max(0.));
    if left == 1. && right == 1. {
        return String::new();
    }
    format!(",aformat=channel_layouts=stereo,pan=stereo|c0={left}*c0|c1={right}*c1")
}

/// 「立体按键」：按按键的横向位置（谱面坐标 -1..1）把打击音分到四个声道分区。
///
/// 最外侧两段（|x| ≥ 0.5）只响靠边的那一侧（对侧完全静音）；中间两段（|x| < 0.5）
/// 保持靠边一侧满增益，另一侧从居中的 1 线性降到 0，走到 ±0.5 时正好接上「单侧响」。
/// 这样居中时左右都是 1（和关闭时听到的一样），越靠边越偏，没有台阶感。
fn stereo_hit_gains(enabled: bool, position: f64) -> (f32, f32) {
    if !enabled {
        return (1., 1.);
    }
    let x = position.clamp(-1., 1.) as f32;
    if x < 0. {
        (1., (1. + 2. * x).clamp(0., 1.))
    } else {
        ((1. - 2. * x).clamp(0., 1.), 1.)
    }
}

pub async fn main(cmd: bool) -> Result<()> {
    // 渲染全程静音：引擎里的实时播放（AUTOPLAY 按键音、进水受击 / 死亡音效、BGM、结尾曲）
    // 只是在跑帧时被听见，成片的音轨全部由这个进程离线合成 / 混流 ⇒ 直接关掉实时播放。
    dps::ext::set_audio_silent(true);
    let loading_time = Instant::now();
    let (mut fs, output_path, mut config, info) = generate_resource(cmd, true).await?;
    // 高性能模式的第一件事：在碰 GL / 建窗口**之前**把高能显卡偏好在进程上设好
    // （后面 `get_internal_gl()` 才会创建 GL 上下文）。见 `prefer_high_performance_gpu`。
    if config.high_performance {
        prefer_high_performance_gpu();
    }

    set_pc_assets_folder(ASSET_PATH.get().unwrap().to_str().unwrap());
    use crate::ipc::client::*;
    let ipc = !cmd;
    let font = FontArc::try_from_vec(load_file("font.ttf").await?)?;
    let mut painter = TextPainter::new(font);
    let volume_music = std::mem::take(&mut config.volume_music);
    let volume_sfx = std::mem::take(&mut config.volume_sfx);
    // 「声道设定」只影响成片：这里先把两组增益编成滤镜片段。
    // 音乐（含结尾曲）在主 ffmpeg 那一趟用；真正的打击音要等帧跑完才知道哪些溺水死亡了，
    // 是在最后那趟 remux 里混进来的，所以按键音的片段留到 remux 再用。
    let music_channel_gain = channel_gain_filter(config.music_left_gain, config.music_right_gain);
    let sfx_channel_gain = channel_gain_filter(config.sfx_left_gain, config.sfx_right_gain);
    let mut prpr_config = config.to_config();
    prpr_config.mods = Mods::AUTOPLAY;
    // 资源包：跟着 config 里选的那份走；没选、或选中的包已被删掉，就用默认皮肤
    // （`appendant.official` 在的话优先，否则用程序自带的那份 `assets/respack`）。
    prpr_config.res_pack_path = crate::common::resolve_respack_path(config.res_pack_path.clone());
    let Some(ffmpeg) = find_ffmpeg()? else {
        bail!("FFmpeg not found")
    };

    let pause_requested = Arc::new(AtomicBool::new(false));
    if !cmd {
        let pause_requested = Arc::clone(&pause_requested);
        let render_thread = std::thread::current();
        std::thread::spawn(move || {
            let stdin = std::io::stdin();
            let mut line = String::new();
            loop {
                line.clear();
                match stdin.read_line(&mut line) {
                    Ok(0) => break,
                    Ok(_) => match line.trim() {
                        "pause" => pause_requested.store(true, AtomicOrdering::SeqCst),
                        "resume" => {
                            pause_requested.store(false, AtomicOrdering::SeqCst);
                            render_thread.unpark();
                        }
                        _ => {}
                    },
                    Err(_) => break,
                }
            }
        });
    }

    let (mut chart, format) = GameScene::load_chart(fs.deref_mut(), &info, &prpr_config)
        .await
        .with_context(|| tl!("load-chart-failed", "path" => info.chart.clone()))?;
    let res_pack = ResourcePack::from_path(prpr_config.res_pack_path.as_ref())
        .await
        .context("Failed to load resource pack")?;
    let sample_rate = 48000;
    let sample_rate_f64 = sample_rate as f64;
    let music: Result<_> = async { AudioClip::new(fs.load_file(&info.music).await?) }.await;
    let music = music.with_context(|| tl!("load-music-failed", "path" => info.music.clone()))?;
    // 采样率不是 48kHz 的音频统一重采样到渲染管线用的 48kHz（见 `resample_to`）。
    let music = resample_to(&music, sample_rate, "music");
    let music_length = music.length();
    let music_sample_rate = music.sample_rate();

    // 谱面修改本来在 `GameScene::new` 里做，但下面这条打击音轨是从 `chart` 的按键音头离线铺出来的 ——
    // 音轨还按原谱面铺、画面却按改过的谱面画，就成了「改谱后按键音和画面对不上」。
    // 所以先把同一批修改落到 `chart` 上，参数与 `GameScene::new` 里那份一致：同一个纵横比、
    // 同一个 `track_length`（`Resource::new` 里也是这么算的）。`GameScene::new` 之后还会按同一份
    // 配置再调一次，那边被 `Chart::chart_mods_applied` 挡掉，不会改两遍。
    let chart_mods = dps::core::chart_mod::Mods::from_config(&prpr_config);
    if !chart_mods.is_empty() {
        let aspect = prpr_config.aspect_ratio.unwrap_or(info.aspect_ratio);
        let track_length = prpr_config.play_end_time.unwrap_or(music_length).min(music_length);
        chart.apply_chart_mods(&chart_mods, aspect, track_length);
    }
    let offset = chart.offset + info.offset;
    // 谱面里可能有写到音乐结束之后的按键（长条尾端尤其常见）：成片长度若仍按音乐长度收尾，
    // 这些按键在录像里会被切断。与 `GameScene::new` 共用同一条规则，保证录像的结束时刻与
    // 场景实际收尾一致。按键时刻是谱面时间，实际响在 `time + offset`，先换算到音频时间再比。
    let track_length = GameScene::track_length_with_note_tail(
        music_length,
        prpr_config.play_end_time,
        chart.last_note_time() + offset,
    );
    let ending_music = resample_to(&res_pack.endings[0], sample_rate, "ending_music");
    let ending_music_sample_rate = ending_music.sample_rate();
    let sfx_click = resample_to(&res_pack.sfx_click, sample_rate, "sfx_click");
    let sfx_drag = resample_to(&res_pack.sfx_drag, sample_rate, "sfx_drag");
    let sfx_flick = resample_to(&res_pack.sfx_flick, sample_rate, "sfx_flick");
    let sfx_protect_time = if let Some(sfx_longest) = chart
        .hitsounds
        .values()
        .max_by_key(|v| v.length().not_nan())
    {
        sfx_longest.length()
    } else {
        sfx_drag.length()
    };

    let music = Array1::from_vec(music.to_vec());
    let ending_music = Array1::from_vec(ending_music.to_vec());
    let sfx_click = Array1::from_vec(sfx_click.to_vec());
    let sfx_drag = Array1::from_vec(sfx_drag.to_vec());
    let sfx_flick = Array1::from_vec(sfx_flick.to_vec());

    let mut gl = unsafe { get_internal_gl() };

    let fps = config.fps;
    let speed = config.speed as f64;
    let speed_time_ratio = 1.0 / speed;

    let before_time: f64 = if config.render_loading {
        LoadingScene::TOTAL_TIME + GameScene::BEFORE_DURATION * speed_time_ratio
    } else {
        0.0
    };
    let before_time_music: f64 = if config.render_loading {
        LoadingScene::TOTAL_TIME * speed + GameScene::BEFORE_DURATION
    } else {
        0.0
    };

    let chart_length = before_time + track_length * speed_time_ratio
        - config.play_start_time * speed_time_ratio
        - offset
        + WAIT_TIME * speed_time_ratio;
    let chart_length_music = before_time_music + track_length
        - config.play_start_time
        - offset
        + WAIT_TIME;
    let chart_length_sfx = track_length - config.play_start_time - offset + WAIT_TIME;
    let video_length = chart_length + config.ending_length;
    let video_length_music = chart_length_music + config.ending_length; // chart_length needs to be divided by speed, but music needs to be rendered at the original speed, which is changed by ffmpeg
    let video_frames = (video_length * fps as f64).ceil() as u64;

    let encoder_list = if config.hevc {
        ENCODER_LIST_HEVC
    } else {
        ENCODER_LIST_AVC
    };

    let ffmpeg_encoder =
        if let Some(ffmpeg_encoder) = get_encoder(&ffmpeg, &config, encoder_list, true) {
            ffmpeg_encoder
        } else {
            bail!(tl!("no-hwacc"))
        };

    crate::console!("[编码器] 选用 {}", ffmpeg_encoder);

    // 高性能模式：把上下翻转挪进 GPU 的帧读回（见 `mark_readback_flip` 上的注释）。
    // 只有硬件编码器才这么做 —— 软件编码器的滤镜链在 CPU 上，改读回方向不改 `-vf` 会颠倒。
    if config.high_performance && is_hardware_encoder_name(&ffmpeg_encoder) {
        mark_readback_flip(true);
    }

    // 各阶段耗时先攒着，收尾时合成一行打出来 —— 逐行打会把控制台刷满，中间还夹着别的日志。
    let mut stages: Vec<(&'static str, Duration)> = Vec::new();
    stages.push(("加载", loading_time.elapsed()));
    crate::console!("[谱面] 时长 {:.2}s，共 {} 帧", video_length, video_frames);

    let render_start_time = Instant::now();

    if ipc {
        send(IPCEvent::Mixing);
    }

    let output_music_len = (video_length_music * music_sample_rate as f64).ceil() as usize * 2;
    let output_sfx_len = ((video_length + sfx_protect_time) * sample_rate_f64).ceil() as usize * 2;
    let output_ending_music_delay =
        chart_length + GameScene::WAIT_AFTER_TIME * speed_time_ratio + EndingScene::BPM_WAIT_TIME;
    let output_ending_music_len =
        ((video_length - output_ending_music_delay).max(0.) * sample_rate_f64).ceil() as usize * 2;
    let output_ending_music_delay_string = output_ending_music_delay * 1000.;
    let output_ending_music_delay_string = format!(
        "{}|{}",
        output_ending_music_delay_string, output_ending_music_delay_string
    );

    let mut output_music = Array1::from_vec(vec![0.0_f32; output_music_len]);
    let mut output_sfx = Array1::from_vec(vec![0.0_f32; output_sfx_len]);
    let mut output_ending_music = Array1::from_vec(vec![0.0_f32; output_ending_music_len]);

    // 「立体按键」：打击音按按键横向位置偏到对应声道；关闭时两个增益都是 1，走原来的整段相加。
    let stereo_hit = config.stereo_hit;
    let mut place_sfx = |pos: f64, clip: &Array1<f32>, position_x: f64| {
        let position = (pos * sample_rate_f64).ceil() as usize * 2;
        let len = clip.len();
        let end = position + len;
        if end > output_sfx_len {
            return;
        }
        let mut slice = output_sfx.slice_mut(s![position..end]);
        let (left, right) = stereo_hit_gains(stereo_hit, position_x);
        if left == 1. && right == 1. {
            slice += clip;
        } else {
            for (i, sample) in clip.iter().enumerate() {
                slice[i] += sample * if i % 2 == 0 { left } else { right };
            }
        }
    };

    if volume_music != 0.0 {
        let music_time = Instant::now();
        let pos = (before_time - offset.min(0.)) * speed;
        let position_wrtie = (pos * music_sample_rate as f64).ceil() as usize * 2;
        let position_read = ((offset.max(0.) + config.play_start_time) * music_sample_rate as f64)
            .ceil() as usize
            * 2;
        let music_len = (chart_length_music * music_sample_rate as f64).ceil() as usize * 2;
        let len = (music.len() - position_read)
            .min(output_music_len - position_wrtie)
            .min(music_len - position_wrtie);
        let clip = music.slice(s![position_read..position_read + len]);
        let mut slice = output_music.slice_mut(s![position_wrtie..position_wrtie + len]);
        slice += &clip;
        stages.push(("混音", music_time.elapsed()));
    }

    type HitSoundMap = FxHashMap<String, Array1<f32>>;
    let mut extra_sfxs: HitSoundMap = HitSoundMap::with_capacity_and_hasher(16, Default::default());

    chart.hitsounds.iter().for_each(|(name, clip)| {
        extra_sfxs.insert(name.clone(), Array1::from_vec(clip.to_vec()));
    });

    let get_hitsound = |note: &Note| match &note.hitsound {
        HitSound::None => None,
        // Berry 的长条不放打击音：音轨也别铺它的音头，否则成片里长条照样响一声。
        // 与游玩侧 `Judge` 同一口径（那边看的是同一份 `berryHold`）。
        _ if info.berry_hold && matches!(note.kind, NoteKind::Hold { .. }) => None,
        HitSound::Click => Some(&sfx_click),
        HitSound::Flick => Some(&sfx_flick),
        HitSound::Drag => Some(&sfx_drag),
        HitSound::Custom(s) => extra_sfxs.get(s),
    };

    // 「立体按键」要按键在判定时刻的横向位置（谱面坐标 -1..1）：把翻译动画拨到按键时刻再读，
    // 静止的谱面（RPE / PEC 的 position_x）直接就是常量。
    let note_position = |note: &Note| {
        let mut translation = note.object.translation.clone();
        translation.set_time(note.time);
        translation.0.now() as f64
    };

    /// 这一遍真正铺进打击音轨的条目：
    /// `(视频内时刻, 素材, 谱面时刻, 类型标签, 纵向高度, 横向位置)`。
    /// 帧循环跑完之后用它把「溺水死亡的按键」对应的条目从缓冲里减掉。
    type SfxEntry<'a> = (f64, &'a Array1<f32>, f64, u8, f64, f64);
    let mut sfx_placed: Vec<SfxEntry> = Vec::new();

    if volume_sfx != 0.0 {
        let sfx_time = Instant::now();
        let judge_offset = config.judge_offset;
        let sfx_start_time = config.play_start_time - config.judge_offset;
        let sfx_end_time = sfx_start_time + chart_length_sfx;
        let mut sfx_list: Vec<SfxEntry> = Vec::with_capacity(
            chart
                .lines
                .iter()
                .map(|line| line.notes.len())
                .sum::<usize>(),
        );

        if config.audio_mix_optimization {
            chart
                .lines
                .iter()
                .flat_map(|line| &line.notes)
                .filter(|note| !note.fake && note.time > sfx_start_time && note.time < sfx_end_time)
                .for_each(|note| {
                    if let Some(sfx) = get_hitsound(&note) {
                        sfx_list.push((
                            before_time + note.time * speed_time_ratio + judge_offset
                                - config.play_start_time * speed_time_ratio,
                            sfx,
                            note.time,
                            dps::core::water::note_kind_tag(&note.kind),
                            note.height,
                            note_position(&note),
                        ));
                    }
                });
            let len = sfx_list.len();

            sfx_list.sort_by(|a, b| {
                let a1 = round_to_step(a.0, 0.005);
                let a2 = round_to_step(b.0, 0.005);
                match a1.partial_cmp(&a2).unwrap_or(Ordering::Equal) {
                    Ordering::Less => Ordering::Less,
                    Ordering::Greater => Ordering::Greater,
                    Ordering::Equal => {
                        let p1 = a.1.as_ptr() as usize;
                        let p2 = b.1.as_ptr() as usize;
                        p1.cmp(&p2)
                    }
                }
            });

            let mut kept_sfx_list: Vec<SfxEntry> = Vec::with_capacity(len);
            let mut last_arr: Option<&Array1<f32>> = None;
            let mut last_t = 0.0;
            let mut count = 0;

            for &(pos, clip, note_time, kind_tag, note_height, position_x) in &sfx_list {
                let pos = round_to_step(pos, 0.005);
                let is_new_group = match last_arr {
                    None => true,
                    Some(prev) => !std::ptr::eq(prev, clip) || pos != last_t,
                };

                if is_new_group {
                    last_arr = Some(clip);
                    last_t = pos;
                    count = 1;
                    kept_sfx_list.push((pos, clip, note_time, kind_tag, note_height, position_x));
                } else {
                    if count < 3 {
                        kept_sfx_list.push((pos, clip, note_time, kind_tag, note_height, position_x));
                        count += 1;
                    }
                }
            }
            drop(sfx_list);

            let num = kept_sfx_list.len();
            if ipc {
                send(IPCEvent::MixingSfx(num as u64));
            }
            for (pos, sfx, note_time, kind_tag, note_height, position_x) in kept_sfx_list {
                place_sfx(pos, sfx, position_x);
                sfx_placed.push((pos, sfx, note_time, kind_tag, note_height, position_x));
                if ipc {
                    send(IPCEvent::Sfx);
                }
            }

            let elapsed = sfx_time.elapsed();
            stages.push(("打击音效", elapsed));
            crate::console!(
                "[谱面] 打击音效 {} 个（等效 {:.2} 个/秒，实际 {:.2} 个/秒）",
                len,
                len as f32 / elapsed.as_secs_f32(),
                num as f32 / elapsed.as_secs_f32()
            )
        } else {
            chart
                .lines
                .iter()
                .flat_map(|line| &line.notes)
                .filter(|note| !note.fake && note.time > sfx_start_time && note.time < sfx_end_time)
                .for_each(|note| {
                    if let Some(sfx) = get_hitsound(&note) {
                        sfx_list.push((
                            before_time + note.time * speed_time_ratio + judge_offset
                                - config.play_start_time * speed_time_ratio,
                            sfx,
                            note.time,
                            dps::core::water::note_kind_tag(&note.kind),
                            note.height,
                            note_position(&note),
                        ));
                    }
                });
            let num = sfx_list.len();
            if ipc {
                send(IPCEvent::MixingSfx(num as u64));
            }
            for (pos, sfx, note_time, kind_tag, note_height, position_x) in sfx_list {
                place_sfx(pos, sfx, position_x);
                sfx_placed.push((pos, sfx, note_time, kind_tag, note_height, position_x));
                if ipc {
                    send(IPCEvent::Sfx);
                }
            }

            let elapsed = sfx_time.elapsed();
            stages.push(("打击音效", elapsed));
            crate::console!(
                "[谱面] 打击音效 {} 个（{:.2} 个/秒）",
                num,
                num as f32 / elapsed.as_secs_f32()
            )
        }
    }

    if volume_music != 0.0 && output_ending_music_len > 0 {
        let ending_time = Instant::now();
        let mut position_wrtie = 0;
        while position_wrtie < output_ending_music_len {
            let len = (ending_music.len()).min(output_ending_music_len - position_wrtie);
            let clip = ending_music.slice(s![..len]);
            let mut slice = output_ending_music.slice_mut(s![position_wrtie..position_wrtie + len]);
            slice += &clip;
            position_wrtie += len;
        }
        stages.push(("结尾", ending_time.elapsed()));
    }

    if ipc {
        send(IPCEvent::Mixing);
    }
    let output_music_temp = TempPath::new("music");
    let output_sfx_temp = TempPath::new("sfx");
    let output_ending_temp = TempPath::new("ending");

    {
        let output_audio_time = Instant::now();

        let output_audio =
            |output: &Path, sample_rate: u32, samples: ndarray::Array1<f32>| -> Result<()> {
                let mut proc = cmd_hidden(&ffmpeg)
                    .args(
                        format!(
                            "-y -f f32le -ar {} -ac 2 -i pipe:0 -c:a pcm_f32le -f wav",
                            sample_rate
                        )
                        .split_whitespace(),
                    )
                    .arg(output)
                    .args(["-loglevel", "warning"])
                    .stdin(Stdio::piped())
                    .stdout(Stdio::piped())
                    .stderr(Stdio::inherit())
                    .spawn()
                    .with_context(|| tl!("run-ffmpeg-failed"))?;
                let input = proc.stdin.as_mut().unwrap();
                let slice = samples.as_slice().unwrap();
                let byte_slice = unsafe {
                    std::slice::from_raw_parts(
                        slice.as_ptr() as *const u8,
                        std::mem::size_of_val(slice),
                    )
                };
                let mut writer = BufWriter::with_capacity(64 * 1024, input);
                writer.write_all(byte_slice)?;
                writer.flush()?;

                drop(writer);
                proc.wait()?;
                Ok(())
            };

        output_audio(output_music_temp.path(), music_sample_rate, output_music)?;
        // 打击音轨在主 ffmpeg 那一趟只给一条**等长静音**（保持滤镜结构不变）：真正的打击音轨
        // 要等帧循环跑完、知道哪些按键溺水死了之后才写得出来，由最后那趟 remux 混进来。
        write_silent_wav(&ffmpeg, output_sfx_temp.path(), sample_rate, output_sfx_len)?;
        output_audio(
            output_ending_temp.path(),
            ending_music_sample_rate,
            output_ending_music,
        )?;

        stages.push(("写音频", output_audio_time.elapsed()));
    }

    if ipc {
        send(IPCEvent::Loading);
    }

    let preparing_render_time = Instant::now();
    let (vw, vh) = config.resolution;
    let mst = Rc::new(MSRenderTarget::new((vw, vh), config.sample_count));

    // 高性能模式的「GPU 翻转」离屏目标：帧先 blit 进它（上下镜像），再从它读回。
    // 见下面帧循环里 `READBACK_FLIP` 分支的注释。没开高性能模式时两个 id 都是 0，一个字节都不碰。
    let mut flip_tex: GLuint = 0;
    let mut flip_fbo: GLuint = 0;
    if READBACK_FLIP.load(AtomicOrdering::Relaxed) {
        unsafe {
            glGenTextures(1, &mut flip_tex);
            glBindTexture(GL_TEXTURE_2D, flip_tex);
            glTexParameteri(GL_TEXTURE_2D, GL_TEXTURE_MIN_FILTER, GL_NEAREST as _);
            glTexParameteri(GL_TEXTURE_2D, GL_TEXTURE_MAG_FILTER, GL_NEAREST as _);
            glTexImage2D(
                GL_TEXTURE_2D,
                0,
                GL_RGB8 as _,
                vw as _,
                vh as _,
                0,
                GL_RGB,
                GL_UNSIGNED_BYTE,
                std::ptr::null(),
            );
            glGenFramebuffers(1, &mut flip_fbo);
            glBindFramebuffer(GL_FRAMEBUFFER, flip_fbo);
            glFramebufferTexture2D(
                GL_FRAMEBUFFER,
                GL_COLOR_ATTACHMENT0,
                GL_TEXTURE_2D,
                flip_tex,
                0,
            );
            let status = glCheckFramebufferStatus(GL_FRAMEBUFFER);
            if status != GL_FRAMEBUFFER_COMPLETE {
                crate::console!(
                    warn,
                    "[高性能模式] 翻转用的离屏 FBO 不完整（status=0x{status:x}），这一遍仍走 ffmpeg 的 vflip"
                );
                glDeleteFramebuffers(1, &flip_fbo);
                glDeleteTextures(1, &flip_tex);
                flip_fbo = 0;
                flip_tex = 0;
                mark_readback_flip(false);
            }
            glBindFramebuffer(GL_FRAMEBUFFER, 0);
        }
    }

    let my_time: Rc<RefCell<f64>> = Rc::new(RefCell::new(0.));
    let tm = TimeManager::manual(Box::new({
        let my_time = Rc::clone(&my_time);
        move || *(*my_time).borrow()
    }));
    static MSAA: AtomicBool = AtomicBool::new(false);
    let player = build_player(&config).await?;
    let mut main = if config.render_loading {
        Main::new(
            Box::new(
                LoadingScene::new(
                    Some((chart, format)),
                    GameMode::Normal,
                    info,
                    &prpr_config,
                    fs,
                    Some(player),
                    None,
                    None,
                )
                .await?,
            ),
            tm,
            {
                let mut cnt = 0;
                let mst = Rc::clone(&mst);
                move || {
                    cnt += 1;
                    if cnt == 1 || cnt == 3 {
                        MSAA.store(true, AtomicOrdering::SeqCst);
                        Some(mst.input())
                    } else {
                        MSAA.store(false, AtomicOrdering::SeqCst);
                        Some(mst.output())
                    }
                }
            },
        )
        .await?
    } else {
        let mut fs: Box<dyn FileSystem> = fs;
        let background =
            match LoadingScene::load_background(&mut fs, &prpr_config, &info.illustration).await {
                Ok((ill, bg)) => Some((ill, bg)),
                Err(err) => {
                    warn!(
                        "[渲染] 背景图加载失败：{}",
                        crate::common::error_chain(&err)
                    );
                    None
                }
            };
        let (illustration, background): (SafeTexture, SafeTexture) = background
            .map(|(ill, back)| (ill.into(), back.into()))
            .unwrap_or_else(|| (BLACK_TEXTURE.clone(), BLACK_TEXTURE.clone()));
        Main::new(
            Box::new(
                GameScene::new(
                    Some((chart, format)),
                    GameMode::Normal,
                    info,
                    prpr_config,
                    fs,
                    Some(player),
                    background,
                    illustration,
                    None,
                    None,
                )
                .await?,
            ),
            tm,
            {
                let mut cnt = 0;
                let mst = Rc::clone(&mst);
                move || {
                    cnt += 1;
                    if cnt == 1 || cnt == 3 {
                        MSAA.store(true, AtomicOrdering::SeqCst);
                        Some(mst.input())
                    } else {
                        MSAA.store(false, AtomicOrdering::SeqCst);
                        Some(mst.output())
                    }
                }
            },
        )
        .await?
    };
    main.top_level = false;
    main.viewport = Some((0, 0, vw as i32, vh as i32));

    let bitrate_control = if config.dynamic_bitrate_control {
        if ffmpeg_encoder == encoder_list[0] && !config.mpeg4 {
            "-cq"
        } else if ffmpeg_encoder == encoder_list[1]
            || config.mpeg4
            || ffmpeg_encoder == encoder_list[3]
        {
            "-q"
        } else if ffmpeg_encoder == encoder_list[2] {
            "-qp_p"
        } else if ffmpeg_encoder == config.custom_encoder.unwrap_or_default() {
            "-q"
        } else {
            "-crf"
        }
    } else {
        "-b:v"
    };

    // 输入段队列长度：位置跟着 ffmpeg 版本走（见 `thread_queue_size_is_input`），
    // 新版要写在输出段，所以这里只决定它属于哪一段，真正拼字符串在下面两处。
    let thread_queue_size_is_input = thread_queue_size_is_input(&ffmpeg);

    // 帧读回来的时候顺手让 GPU 打包成 `yuv420p`（见 `YUV_FRAGMENT_SHADER`）：
    // - 显存→内存每像素从 4 B 降到 1.5 B（1080p 一帧少搬 5.2 MB），而且 `glReadPixels`
    //   每帧只有一次，它搬多少就是多少；
    // - 读回来的字节流 ffmpeg 直接能编码，CPU 侧的 swscale（RGB→YUV）整段省掉。
    // 色度按 2×2 下采样，宽高必须是偶数；奇数分辨率退回原来的 RGBA 读回。
    let gpu_yuv = vw % 2 == 0 && vh % 2 == 0;
    // 打包贴图的行数：一个像素装 4 字节，整帧 1.5 B/px ⇒ 行数 = 高 × 3 / 8（向上取整）。
    let yuv_height = (vh * 3 + 7) / 8;
    // 一帧交给 ffmpeg 的字节数。
    let byte_size = if gpu_yuv {
        (vw * vh * 3 / 2) as usize
    } else {
        (vw * vh * 4) as usize
    };
    // 打包贴图要读回多少字节：最后一行的尾巴可能比 byte_size 长，多出来的丢掉。
    let packed_byte_size = if gpu_yuv {
        (vw * yuv_height * 4) as usize
    } else {
        byte_size
    };

    let mut args = "-probesize 50M -y -f rawvideo -c:v rawvideo".to_owned();
    if ffmpeg_encoder == encoder_list[0] {
        args += " -hwaccel_output_format cuda";
    }
    write!(
        &mut args,
        " -s {vw}x{vh} -r {fps} -pix_fmt {}",
        if gpu_yuv { "yuv420p" } else { "rgba" }
    )?;
    if thread_queue_size_is_input {
        args += " -thread_queue_size 1024";
    }
    args += " -i pipe:0";

    let mut ffmpeg_audio_filter_music = if config.loudness_equalization {
        format!(
            "[2:a]loudnorm=I=-16:LRA=24:TP=-1,aresample={}:resampler=swr",
            sample_rate,
        )
    } else {
        format!("[2:a]aresample={}:resampler=swr", sample_rate,)
    };

    let ffmpeg_audio_filter_music_volume = format!(",volume={}", volume_music);
    ffmpeg_audio_filter_music += &ffmpeg_audio_filter_music_volume;

    let ffmpeg_audio_filter_music_speed = if config.speed != 1.0 {
        format!(",rubberband=tempo={}", config.speed)
    } else {
        String::new()
    };
    ffmpeg_audio_filter_music += &ffmpeg_audio_filter_music_speed;
    // 音乐的左右声道放在最后：音量 / 变速都处理完，再按最终的立体声画面收放两个声道。
    // 按键音这一趟只是静音占位（真正的音轨在最后那趟 remux 里混进来），不在这里加。
    ffmpeg_audio_filter_music += &music_channel_gain;
    ffmpeg_audio_filter_music += "[a2];";

    let mut ffmpeg_audio_filter_sfx = format!("[1:a]volume={}", volume_sfx);

    let ffmpeg_audio_filter_sfx_limit = if config.force_limit {
        format!(
            ",alimiter=limit={}:level=false:attack=0.1:release=1",
            config.limit_threshold
        )
    } else {
        String::new()
    };

    ffmpeg_audio_filter_sfx += &ffmpeg_audio_filter_sfx_limit;
    ffmpeg_audio_filter_sfx += "[a1];";

    // 结尾曲也是音乐，左右声道跟音乐走同一组增益。
    let ffmpeg_audio_filter_ending = format!(
        "[3:a]volume={}{},adelay={}[a3];",
        volume_music, music_channel_gain, output_ending_music_delay_string
    );

    // 「分离音轨」：音乐（含结尾曲）与按键音各出一条轨，不再 amix 到一起。
    // 音轨顺序固定为 0 = 音乐、1 = 按键音；`[a1]` 这一趟只是等长静音占位，
    // 拿它 `asplit` 一份给音乐轨定长（原来 mix 时也是靠它 `duration=first` 对齐视频长度）。
    let (ffmpeg_audio_filter_mix, ffmpeg_audio_map) = if config.separate_tracks {
        let music_track = if config.hires {
            "[a1]asplit=2[a1s][a1m];[a1m][a2][a3]amix=inputs=3:duration=first:normalize=0[am]".to_owned()
        } else {
            "[a1]asplit=2[a1s][a1m];[a1m][a2][a3]amix=inputs=3:duration=first:normalize=0[am0];[am0]alimiter=limit=1.0:level=false:attack=0.1:release=1[am]".to_owned()
        };
        let sfx_track = if config.hires {
            "[a1s]anull[as]".to_owned()
        } else {
            "[a1s]alimiter=limit=1.0:level=false:attack=0.1:release=1[as]".to_owned()
        };
        (
            format!("{music_track};{sfx_track}"),
            // 按键音那条轨在播放器 / 剪辑软件里显示成 `sfx`（mp4/mov 的 stream title 走
            // `handler_name`，别的容器认 `title`，两个都写上）。
            " -map [am] -map [as] -metadata:s:a:1 title=sfx -metadata:s:a:1 handler_name=sfx".to_owned(),
        )
    } else if config.hires {
        (
            "[a1][a2][a3]amix=inputs=3:duration=first:normalize=0[a]".to_owned(),
            " -map [a]".to_owned(),
        )
    } else {
        (
            "[a1][a2][a3]amix=inputs=3:duration=first:normalize=0[aa];[aa]alimiter=limit=1.0:level=false:attack=0.1:release=1[a]".to_owned(),
            " -map [a]".to_owned(),
        )
    };

    let ffmpeg_audio_filter = format!(
        "{}{}{}{}",
        ffmpeg_audio_filter_music,
        ffmpeg_audio_filter_sfx,
        ffmpeg_audio_filter_ending,
        ffmpeg_audio_filter_mix
    );

    // `-vf vflip`：原料是自下而上读回来的，这里整帧翻回来。
    // GPU 打包时行序已经在着色器里翻过了（`gpu_yuv`），高性能模式的读回翻转在显存里做
    // （`READBACK_FLIP`），这两种情况都不能再翻 —— 再翻一次就上下颠倒。
    let vflip_filter = if gpu_yuv || READBACK_FLIP.load(AtomicOrdering::Relaxed) {
        ""
    } else {
        " -vf vflip"
    };

    // 高性能模式的第三件事：连 RGB→YUV 也交给显卡。`-pix_fmt rgba` 让 NVENC 直接吃渲染出来的
    // RGBA 帧（驱动在显卡上转 YUV），这样 ffmpeg 那一侧完全没有 swscale。只有探测通过才用。
    // GPU 已经把帧打包成 yuv420p 时（`gpu_yuv`）不需要它，那条路连显存里那一趟转换都省了。
    let gpu_color_convert = !gpu_yuv
        && READBACK_FLIP.load(AtomicOrdering::Relaxed)
        && nvenc_native_rgba(&ffmpeg_encoder)
        && encoder_accepts_rgba_input(&ffmpeg, &ffmpeg_encoder);
    if gpu_color_convert {
        crate::console!("[高性能模式] RGBA→YUV 交给 NVENC 在显卡上做，省掉 ffmpeg 的 swscale");
    }
    let pixel_format = if gpu_color_convert { "rgba" } else { "yuv420p" };

    let mut args2 = format!(
        "-c:a {} -c:v {} -movflags +faststart -pix_fmt {} {} {} -filter_complex {} -map 0:v:0{}{} -f {}",
        if config.hires {
            "pcm_f32le"
        } else {
            "aac -b:a 320k"
        },
        ffmpeg_encoder,
        pixel_format,
        bitrate_control,
        config.bitrate,
        ffmpeg_audio_filter,
        ffmpeg_audio_map,
        vflip_filter,
        if config.hires { "mov" } else { "mp4" }
    );
    // 新版 ffmpeg 的 `-thread_queue_size` 是输出选项：得排在所有 `-i` 之后、输出文件之前。
    if !thread_queue_size_is_input {
        args2.insert_str(0, "-thread_queue_size 1024 ");
    }

    stages.push(("准备", preparing_render_time.elapsed()));

    crate::console!(
        "[渲染] ffmpeg 命令：{} {} {} {} {} {} {} {} {} {}",
        &ffmpeg,
        args,
        "-i",
        output_sfx_temp.path().display(),
        "-i",
        output_music_temp.path().display(),
        "-i",
        output_ending_temp.path().display(),
        args2,
        output_path.display()
    );

    let mut proc = cmd_hidden(&ffmpeg)
        .args(args.split_whitespace())
        .arg("-i")
        .arg(output_sfx_temp.path())
        .arg("-i")
        .arg(output_music_temp.path())
        .arg("-i")
        .arg(output_ending_temp.path())
        .args(args2.split_whitespace())
        .arg(&output_path)
        .args(["-loglevel", "warning"])
        .stdin(Stdio::piped())
        .stdout(Stdio::inherit())
        .stderr(Stdio::inherit())
        .spawn()
        .with_context(|| tl!("run-ffmpeg-failed"))?;
    let mut input = proc.stdin.take().unwrap();

    // GPU 打包器：一张「宽 × yuv_height」的离屏贴图 + 一个把画面写成 yuv420p 字节的材质。
    // 贴图里每个像素装 4 个字节，所以读回来的字节流就是 ffmpeg 要的原始帧。
    let yuv_pack: Option<(RenderTarget, Material)> = if gpu_yuv {
        let target = render_target(vw, yuv_height);
        let material = load_material(
            YUV_VERTEX_SHADER,
            YUV_FRAGMENT_SHADER,
            MaterialParams {
                uniforms: vec![("screenSize".to_owned(), UniformType::Float2)],
                textures: vec!["screenTexture".to_owned()],
                ..Default::default()
            },
        )
        .map_err(|e| anyhow::anyhow!("load yuv pack material failed: {e}"))?;
        material.set_uniform("screenSize", vec2(vw as f32, vh as f32));
        Some((target, material))
    } else {
        None
    };

    const N: usize = 5; // Buffer Size
    let mut pbos: [GLuint; N] = [0; N];
    unsafe {
        use miniquad::gl::*;
        glGenBuffers(N as _, pbos.as_mut_ptr());
        for pbo in pbos {
            glBindBuffer(GL_PIXEL_PACK_BUFFER, pbo);
            glBufferData(
                GL_PIXEL_PACK_BUFFER,
                packed_byte_size as _,
                std::ptr::null(),
                GL_STREAM_READ,
            );
        }
        glBindBuffer(GL_PIXEL_PACK_BUFFER, 0);
    }

    if ipc {
        send(IPCEvent::RenderFrame(video_frames));
    }
    let render_time = Instant::now();

    let fps = fps as f64;
    let frames_per_10 = (video_frames / 10).max(1);
    let frames = video_frames;
    let mut pause_duration = Duration::ZERO;

    // 进水 / 岩浆音效（受伤/死亡/灼烧）是实时播放的，渲染器只能靠引擎记的事件日志事后补进
    // 音轨；这里先清掉实时播放时攒下的事件，这一遍渲染记到的才是「这段视频里该响哪几下」。
    let _ = dps::core::water::take_sfx_events();
    let _ = dps::core::lava::take_sfx_events();
    let _ = dps::core::lava::take_dead_notes();

    for frame in 0..frames {
        if !cmd && pause_requested.load(AtomicOrdering::SeqCst) {
            crate::console!("[渲染] 已暂停");
            if ipc {
                send(IPCEvent::Paused);
            }
            let pause_begin = Instant::now();
            while pause_requested.load(AtomicOrdering::SeqCst) {
                std::thread::park();
            }
            pause_duration += pause_begin.elapsed();
            crate::console!("[渲染] 继续渲染");
            if ipc {
                send(IPCEvent::Resumed);
            }
        }

        let now = (frame as f64) / fps;
        *my_time.borrow_mut() = now.max(0.);
        gl.quad_gl.render_pass(Some(mst.output().render_pass));
        main.update()?;
        main.render(&mut painter)?;
        if *my_time.borrow() <= LoadingScene::TOTAL_TIME && config.render_loading {
            draw_rectangle(0., 0., 0., 0., Color::default());
        }
        gl.flush();

        if MSAA.load(AtomicOrdering::SeqCst) {
            mst.blit();
        }


        // 命令行直接渲染（`dpr --render`）时人就在终端前面：一行原地刷新，写清百分比、
        // 帧数与已用/预计剩余时间。父进程渲染（`cmd`）这一路不打 —— 它的 stderr 是管道，
        // 往里面塞 `\r` 只会把「输出」面板的文本搞乱，进度由父进程自己按 IPC 打。
        if !cmd && frame % frames_per_10 == 0 {
            let ratio = frame as f64 / video_frames as f64;
            let used = render_time
                .elapsed()
                .saturating_sub(pause_duration)
                .as_secs_f64();
            let progress = round_to_step((ratio * 100.).ceil(), 10.0);
            let estimate = if ratio > 0.01 {
                let total = used / ratio;
                format!("剩余约 {:.0}s", (total - used).max(0.))
            } else {
                "剩余约 --s".to_owned()
            };
            crate::common::console_progress(&format!(
                "[渲染] {:.0}%（{}/{} 帧，已用 {:.1}s，{}）",
                progress, frame, video_frames, used, estimate
            ));
            crate::common::set_console_title(&format!("DPRecorder — 渲染 {:.0}%", progress));
        }

        // 本帧的「显存 → 内存」：GPU 打包时先跑一趟 YUV 着色器，再从打包贴图读回；
        // 否则退回原来的 RGBA 读回（高性能模式下还会先在显存里翻一遍）。
        let readback_fbo;
        let (read_w, read_h);
        if let Some((yuv_target, yuv_material)) = &yuv_pack {
            yuv_material.set_texture("screenTexture", mst.output().texture);
            // zoom 取 1、target/offset 取 0 ⇒ 世界坐标就是裁剪坐标，
            // 所以下面那个 2×2 的矩形正好盖满整个打包贴图。
            set_camera(&Camera2D {
                zoom: vec2(1., 1.),
                render_target: Some(*yuv_target),
                ..Default::default()
            });
            gl_use_material(*yuv_material);
            draw_rectangle(-1., -1., 2., 2., WHITE);
            gl_use_default_material();
            gl.flush();
            readback_fbo = internal_id(*yuv_target);
            read_w = vw;
            read_h = yuv_height;
        } else {
            unsafe {
                // 高性能模式（`READBACK_FLIP`）：先用 `glBlitFramebuffer` 在显存里上下翻一遍再读回，
                // 省掉 ffmpeg 那一趟 CPU 的 `-vf vflip`。
                //
                // 这里**不能**用「`glReadPixels` 传负高度」那套（那样整段视频会全黑）：
                // 规格里 ReadPixels 的 width/height 必须非负，负高度只会得到 `GL_INVALID_VALUE`，
                // PBO 里留着全零 ⇒ 黑帧。`glBlitFramebuffer` 的源/目标矩形则**允许** y0 > y1，
                // 所以镜像交给它做（目标矩形 y 从 vh 到 0 就是上下翻转），全程在 GPU 上。
                if READBACK_FLIP.load(AtomicOrdering::Relaxed) {
                    glBindFramebuffer(GL_READ_FRAMEBUFFER, internal_id(mst.output()));
                    glBindFramebuffer(GL_DRAW_FRAMEBUFFER, flip_fbo);
                    glBlitFramebuffer(
                        0,
                        0,
                        vw as _,
                        vh as _,
                        0,
                        vh as _,
                        vw as _,
                        0,
                        GL_COLOR_BUFFER_BIT,
                        GL_NEAREST,
                    );
                    readback_fbo = flip_fbo;
                } else {
                    readback_fbo = internal_id(mst.output());
                }
            }
            read_w = vw;
            read_h = vh;
        }

        unsafe {
            glBindFramebuffer(GL_READ_FRAMEBUFFER, readback_fbo);
            glBindBuffer(GL_PIXEL_PACK_BUFFER, pbos[frame as usize % N]);
            glReadPixels(
                0,
                0,
                read_w as _,
                read_h as _,
                GL_RGBA,
                GL_UNSIGNED_BYTE,
                std::ptr::null_mut(),
            );
            if frame >= N as u64 - 1 {
                glBindBuffer(GL_PIXEL_PACK_BUFFER, pbos[(frame + 1) as usize % N]);
                let src: *const u8 =
                    glMapBuffer(GL_PIXEL_PACK_BUFFER, 0x88B8 /* GL_READ_ONLY */);
                if !src.is_null() {
                    // 打包贴图比字节流长的那点尾巴（最多 3 字节）不能喂给 ffmpeg
                    input.write_all(&std::slice::from_raw_parts(src, byte_size))?;
                }
                glUnmapBuffer(GL_PIXEL_PACK_BUFFER);
            }
        }

        if ipc {
            send(IPCEvent::Frame);
        }
    }
    unsafe {
        let start = (frames as usize + 1) % N;
        for i in 0..N - 1 {
            glBindBuffer(GL_PIXEL_PACK_BUFFER, pbos[(start + i) % N]);
            let src: *const u8 = glMapBuffer(GL_PIXEL_PACK_BUFFER, 0x88B8 /* GL_READ_ONLY */);
            if !src.is_null() {
                input.write_all(&std::slice::from_raw_parts(src, byte_size))?;
            }
            glUnmapBuffer(GL_PIXEL_PACK_BUFFER);
        }
        glDeleteBuffers(N as _, pbos.as_ptr());
        if flip_fbo != 0 {
            glDeleteFramebuffers(1, &flip_fbo);
            glDeleteTextures(1, &flip_tex);
        }
    }
    drop(input);
    let water_sfx_events = dps::core::water::take_sfx_events();
    let lava_sfx_events = dps::core::lava::take_sfx_events();
    // 「已经溺水死亡 / 被烧死的按键不该再响它自己的打击音效」：把它们的条目从内存里的打击音轨
    // 里减掉（同一位置、同一素材 ⇒ 精确抵消，而且发生在任何滤镜之前，不受 limiter 影响），
    // 写成第二条 wav 交给下面那趟 remux。
    let mut dead_notes = dps::core::water::take_drowned_notes();
    dead_notes.extend(dps::core::lava::take_dead_notes());
    let drowned_notes = dead_notes;
    let mut sfx_wav: Option<TempPath> = None;
    // 注意：主 ffmpeg 那一趟的打击音轨是**静音占位**（见上面的 `write_silent_wav`），
    // 真正的打击音一律由这里写出的 `sfx_wav` 在最后的 remux 里混进去。
    // 因此只要铺过音（`sfx_placed` 非空）就必须写出这条 wav，否则普通渲染会丢掉全部打击音。
    if volume_sfx != 0.0 && !sfx_placed.is_empty() {
        let mut removed = 0usize;
        for (pos, sfx, note_time, kind_tag, note_height, position_x) in sfx_placed.drain(..) {
            let hit = drowned_notes.iter().any(|(t, k, h)| {
                *k == kind_tag && (t - note_time).abs() < 1e-6 && (h - note_height).abs() < 1e-6
            });
            if !hit {
                continue;
            }
            let position = (pos * sample_rate_f64).ceil() as usize * 2;
            let end = position + sfx.len();
            if end > output_sfx_len {
                continue;
            }
            let mut slice = output_sfx.slice_mut(s![position..end]);
            // 必须和 `place_sfx` 用同一组增益：否则「立体按键」开着时减不掉溺水按键那一段。
            let (left, right) = stereo_hit_gains(stereo_hit, position_x);
            if left == 1. && right == 1. {
                slice -= sfx;
            } else {
                for (i, sample) in sfx.iter().enumerate() {
                    slice[i] -= sample * if i % 2 == 0 { left } else { right };
                }
            }
            removed += 1;
        }
        if removed > 0 {
            crate::console!("[进水] 已从打击音轨里去掉 {removed} 个溺水按键的音效");
        }
        let wav = TempPath::new("sfx");
        write_audio_wav(
            &ffmpeg,
            wav.path(),
            sample_rate,
            output_sfx.as_slice().unwrap(),
        )?;
        sfx_wav = Some(wav);
    }
    if cmd {
        crate::console!("[渲染] 完成 {}/{} 帧", video_frames, video_frames);
    }
    crate::common::console_progress_done();
    crate::common::set_console_title("DPRecorder");
    let actual_render_time = render_time.elapsed().saturating_sub(pause_duration);
    stages.push(("渲染", actual_render_time));
    crate::console!(
        "[渲染] 平均 {:.2} 帧/秒",
        frames as f64 / actual_render_time.as_secs_f64()
    );
    proc.wait()?;
    if !water_sfx_events.is_empty() || !lava_sfx_events.is_empty() || sfx_wav.is_some() {
        let water_time = Instant::now();
        match mix_water_sfx(
            &ffmpeg,
            &output_path,
            &water_sfx_events,
            &lava_sfx_events,
            sfx_wav.as_ref().map(|wav| wav.path()),
            volume_sfx,
            sample_rate,
            video_length,
            before_time,
            speed_time_ratio,
            config.play_start_time,
            config.hires,
            config.force_limit,
            config.limit_threshold,
            &sfx_channel_gain,
            config.separate_tracks,
        ) {
            Ok(()) => stages.push(("混音", water_time.elapsed())),
            Err(err) => crate::console!(warn, "[混音] 混入进水 / 打击音轨失败（视频本身正常）：{err}"),
        }
    }
    // 各阶段耗时一行到底：逐行打太占地方，真正要对比的时候又不好一眼看完。
    let total = loading_time.elapsed();
    let detail = stages
        .iter()
        .map(|(name, time)| format!("{name} {:.1}s", time.as_secs_f64()))
        .collect::<Vec<_>>()
        .join(" · ");
    crate::console!("[耗时] {detail} · 总 {:.1}s", total.as_secs_f64());
    if ipc {
        send(IPCEvent::Done(render_start_time.elapsed().as_secs_f64()));
    }
    Ok(())
}

/// 把一段 f32 立体声交错采样写成 wav（交给 ffmpeg 转发）。
///
/// 主 ffmpeg 开跑前就要拿到所有音轨，而「哪些按键溺水死了」只有帧循环跑完才知道，所以打击音轨
/// 分两次写：主 ffmpeg 那一趟先给一条等长静音占位（保持滤镜结构不变），帧循环之后再写真正这条。
fn write_audio_wav(ffmpeg: &str, output: &Path, sample_rate: u32, samples: &[f32]) -> Result<()> {
    let mut proc = cmd_hidden(ffmpeg)
        .args(
            format!(
                "-y -f f32le -ar {} -ac 2 -i pipe:0 -c:a pcm_f32le -f wav",
                sample_rate
            )
            .split_whitespace(),
        )
        .arg(output)
        .args(["-loglevel", "warning"])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::inherit())
        .spawn()
        .with_context(|| tl!("run-ffmpeg-failed"))?;
    {
        let input = proc.stdin.as_mut().unwrap();
        let byte_slice = unsafe {
            std::slice::from_raw_parts(
                samples.as_ptr() as *const u8,
                std::mem::size_of_val(samples),
            )
        };
        let mut writer = BufWriter::with_capacity(64 * 1024, input);
        writer.write_all(byte_slice)?;
        writer.flush()?;
    }
    let status = proc.wait()?;
    if !status.success() {
        bail!("ffmpeg (audio wav) failed: {status}");
    }
    Ok(())
}

/// 写一条指定长度的**静音** wav（分块写，避免再分配一整块静音缓冲）。
fn write_silent_wav(ffmpeg: &str, output: &Path, sample_rate: u32, samples: usize) -> Result<()> {
    let mut proc = cmd_hidden(ffmpeg)
        .args(
            format!(
                "-y -f f32le -ar {} -ac 2 -i pipe:0 -c:a pcm_f32le -f wav",
                sample_rate
            )
            .split_whitespace(),
        )
        .arg(output)
        .args(["-loglevel", "warning"])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::inherit())
        .spawn()
        .with_context(|| tl!("run-ffmpeg-failed"))?;
    {
        let input = proc.stdin.as_mut().unwrap();
        let mut writer = BufWriter::with_capacity(64 * 1024, input);
        let chunk = vec![0u8; 64 * 1024];
        let mut left = samples * std::mem::size_of::<f32>();
        while left > 0 {
            let n = left.min(chunk.len());
            writer.write_all(&chunk[..n])?;
            left -= n;
        }
        writer.flush()?;
    }
    let status = proc.wait()?;
    if !status.success() {
        bail!("ffmpeg (silent wav) failed: {status}");
    }
    Ok(())
}

/// 把这一遍渲染里真正播放过的进水 / 岩浆音效（见 [`dps::core::water::take_sfx_events`] 与
/// [`dps::core::lava::take_sfx_events`]）混进渲染好的视频。
///
/// 这些音效由引擎实时播放（`sasa::Sfx`），而主 ffmpeg 进程在开跑前就要拿到三条 wav 轨，
/// 所以只能等视频写完再补一遍：`-c:v copy` 只重混音频、不重编码画面，代价很小。
/// 素材（[`dps::core::water::hit_sfx_bytes`] / [`dps::core::lava::sfx_bytes`]）是 44.1 kHz 的
/// mp3，这里线性重采样到音轨的 48 kHz；事件时刻是引擎的**谱面时间**，按「音符音效」那套公式
/// 换算成视频里的位置（`before_time + (t - play_start_time) * speed_time_ratio`）。
/// 音量已由引擎按 `water_sfx_volume` / `lava_sfx_volume` 施加在事件里，这里不再乘全局
/// `volume_sfx`（与实时播放一致）。
fn mix_water_sfx(
    ffmpeg: &str,
    output_path: &Path,
    events: &[(f64, usize, f32)],
    lava_events: &[(f64, usize, f32)],
    sfx_wav: Option<&Path>,
    volume_sfx: f32,
    sample_rate: u32,
    video_length: f64,
    before_time: f64,
    speed_time_ratio: f64,
    play_start_time: f64,
    hires: bool,
    force_limit: bool,
    limit_threshold: f32,
    sfx_channel_gain: &str,
    separate_tracks: bool,
) -> Result<()> {
    let sample_rate_f64 = sample_rate as f64;

    // 1) 解码素材，统一成目标采样率的立体声交错样本。
    //    进水与岩浆各自一份素材表，事件下标在**自己那张表里**取模 —— 两边都缺素材时各自
    //    为空即可，互不影响。
    fn decode_source(bytes: &[u8], sample_rate_f64: f64) -> Result<Vec<f32>> {
        let clip = AudioClip::new(bytes.to_vec()).context("decode water / lava sfx")?;
        let rate = clip.sample_rate().max(1) as f64;
        let data = clip.to_vec();
        // `AudioClip` 不给声道字段，用「帧数 = 时长 × 采样率」反推，再夹到 1..=2 声道
        let frames = ((clip.length() as f64 * rate).round() as usize).max(1);
        let channels = (data.len() / frames).clamp(1, 2);
        let out_frames = ((frames as f64 * sample_rate_f64 / rate).ceil() as usize).max(1);
        let mut out = Vec::with_capacity(out_frames * 2);
        for i in 0..out_frames {
            let pos = i as f64 * rate / sample_rate_f64;
            let i0 = pos.floor() as usize;
            let i1 = (i0 + 1).min(frames - 1);
            let frac = (pos - i0 as f64) as f32;
            for c in 0..2 {
                let c = c.min(channels - 1);
                let s0 = data.get(i0 * channels + c).copied().unwrap_or_default();
                let s1 = data.get(i1 * channels + c).copied().unwrap_or_default();
                out.push(s0 + (s1 - s0) * frac);
            }
        }
        Ok(out)
    }
    let mut water_src: Vec<Vec<f32>> = Vec::new();
    for bytes in dps::core::water::hit_sfx_bytes().iter() {
        water_src.push(decode_source(bytes, sample_rate_f64)?);
    }
    let mut lava_src: Vec<Vec<f32>> = Vec::new();
    for bytes in dps::core::lava::sfx_bytes().iter() {
        lava_src.push(decode_source(bytes, sample_rate_f64)?);
    }

    // 2) 铺进一条与视频等长的缓冲区（末尾多留最长素材的长度）
    let longest = water_src
        .iter()
        .chain(lava_src.iter())
        .map(|s| s.len())
        .max()
        .unwrap_or(0);
    let total = ((video_length.max(0.) * sample_rate_f64).ceil() as usize) * 2 + longest;
    let mut water = vec![0f32; total];
    // 谱面时间 -> 视频里的位置（和 `place_sfx` 给音符音效用的是同一套换算）；引擎的实例池是
    // 「素材轮流建」的，下标取模落回素材（`idx` 可能 >= 素材数）。
    fn place_events(
        events: &[(f64, usize, f32)],
        sources: &[Vec<f32>],
        buf: &mut [f32],
        sample_rate_f64: f64,
        before_time: f64,
        speed_time_ratio: f64,
        play_start_time: f64,
    ) -> usize {
        if sources.is_empty() {
            return 0;
        }
        let mut played = 0usize;
        for &(time, idx, volume) in events {
            let position = before_time + (time - play_start_time) * speed_time_ratio;
            if position < 0. {
                continue;
            }
            let Some(src) = sources.get(idx % sources.len()) else {
                continue;
            };
            let start = (position * sample_rate_f64).round() as usize * 2;
            if start >= buf.len() {
                continue;
            }
            for (i, sample) in src.iter().enumerate() {
                let pos = start + i;
                if pos >= buf.len() {
                    break;
                }
                buf[pos] += *sample * volume;
            }
            played += 1;
        }
        played
    }
    let mut played = place_events(
        events,
        &water_src,
        &mut water,
        sample_rate_f64,
        before_time,
        speed_time_ratio,
        play_start_time,
    );
    played += place_events(
        lava_events,
        &lava_src,
        &mut water,
        sample_rate_f64,
        before_time,
        speed_time_ratio,
        play_start_time,
    );
    // 缺 `appendant.water.zip` / `appendant.lavafall.zip` 时这里没有素材，但**不能**因此整体
    // 返回：真正的打击音轨（`sfx_wav`）也靠这趟 remux 混进视频，提前返回就等于把打击音整条
    // 丢掉，成片只剩背景音（主 ffmpeg 那条打击轨是静音占位）。
    if played == 0 && sfx_wav.is_none() {
        return Ok(());
    }

    // 3) 写成采样率与音轨一致的 wav
    // 进水 / 受伤音效单独成一条 wav 交给最后的 remux；文件名也用 `sfx`，
    // 和按键音轨（`sfx`）在日志与临时目录里保持一致。
    let water_wav = TempPath::new("sfx");
    {
        let mut proc = cmd_hidden(ffmpeg)
            .args(
                format!(
                    "-y -f f32le -ar {} -ac 2 -i pipe:0 -c:a pcm_f32le -f wav",
                    sample_rate
                )
                .split_whitespace(),
            )
            .arg(water_wav.path())
            .args(["-loglevel", "warning"])
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::inherit())
            .spawn()
            .with_context(|| tl!("run-ffmpeg-failed"))?;
        {
            let input = proc.stdin.as_mut().unwrap();
            let byte_slice = unsafe {
                std::slice::from_raw_parts(
                    water.as_ptr() as *const u8,
                    std::mem::size_of_val(water.as_slice()),
                )
            };
            let mut writer = BufWriter::with_capacity(64 * 1024, input);
            writer.write_all(byte_slice)?;
            writer.flush()?;
        }
        let status = proc.wait()?;
        if !status.success() {
            bail!("ffmpeg (water wav) failed: {status}");
        }
    }
    drop(water);

    // 4) remux：视频流原样 copy，把进水音轨 / 打击音轨混进原音轨
    let mut chain = String::new();
    if sfx_wav.is_some() {
        // 打击音轨在主 ffmpeg 那一趟只是 `[1:a]volume=<volume_sfx>` 的静音占位，
        // 真正的声音在这里补上音量与左右声道（和音乐那一路同一套「先立体声再 pan」）。
        chain += &format!("[2:a]volume={}{}[s];", volume_sfx, sfx_channel_gain);
    }
    chain += "[1:a]";
    if force_limit {
        chain += &format!(
            "alimiter=limit={}:level=false:attack=0.1:release=1",
            limit_threshold
        );
    } else {
        chain += "anull";
    }
    chain += "[w];";
    let map = if separate_tracks {
        // 分离音轨：音乐那条原样带过，进水与打击音只混进按键音那条（0 = 音乐、1 = 按键音）。
        chain += "[0:a:0]anull[am];[0:a:1][w]";
        if sfx_wav.is_some() {
            chain += "[s]amix=inputs=3:duration=first:normalize=0[as0];";
        } else {
            chain += "amix=inputs=2:duration=first:normalize=0[as0];";
        }
        if hires {
            chain += "[as0]anull[as]";
        } else {
            chain += "[as0]alimiter=limit=1.0:level=false:attack=0.1:release=1[as]";
        }
        " -map [am] -map [as] -metadata:s:a:1 title=sfx -metadata:s:a:1 handler_name=sfx"
    } else {
        chain += "[0:a][w]";
        if sfx_wav.is_some() {
            chain += "[s]amix=inputs=3:duration=first:normalize=0";
        } else {
            chain += "amix=inputs=2:duration=first:normalize=0";
        }
        if hires {
            chain += "[a]";
        } else {
            chain += "[a0];[a0]alimiter=limit=1.0:level=false:attack=0.1:release=1[a]";
        }
        " -map [a]"
    };

    // 第二趟（混轨）先写到旁边一个临时文件，成功后再改名回 `output_path`；
    // 临时文件名用 `sfx` 标出「这是音轨那一步的产物」（按键音轨同样叫 sfx）。
    let mixed_path = output_path.with_extension(if hires {
        "sfx.mov"
    } else {
        "sfx.mp4"
    });
    let args = format!(
        "-c:a {} -c:v copy -movflags +faststart -filter_complex {} -map 0:v:0{} -f {}",
        if hires {
            "pcm_f32le"
        } else {
            "aac -b:a 320k"
        },
        chain,
        map,
        if hires { "mov" } else { "mp4" }
    );
    let mut remux = cmd_hidden(ffmpeg);
    remux
        .args(["-y", "-i"])
        .arg(output_path)
        .args(["-i"])
        .arg(water_wav.path());
    if let Some(path) = sfx_wav {
        remux.args(["-i"]).arg(path);
    }
    let status = remux
        .args(args.split_whitespace())
        .arg(&mixed_path)
        .args(["-loglevel", "warning"])
        .stdin(Stdio::null())
        .stdout(Stdio::inherit())
        .stderr(Stdio::inherit())
        .spawn()
        .with_context(|| tl!("run-ffmpeg-failed"))?
        .wait()?;
    if !status.success() {
        let _ = std::fs::remove_file(&mixed_path);
        bail!("ffmpeg (water remux) failed: {status}");
    }
    std::fs::rename(&mixed_path, output_path).with_context(|| {
        format!(
            "replace {} with {}",
            output_path.display(),
            mixed_path.display()
        )
    })?;
    crate::console!(
        "[混音] 已把 {} 个进水音效{}混入视频音轨：{}",
        played,
        if sfx_wav.is_some() { "与打击音轨" } else { "" },
        output_path.display()
    );
    Ok(())
}

/// 演出动画默认值里属于八套演出的那些键的前缀。
///
/// 只有这些键来自 `assets/chart-animation.toml`：前端 `model.ts` 里那份字面量是
/// 「文件读不到」时的兜底，两边各写各的迟早会不一致，所以启动时按这些前缀整批覆盖。
const CHART_ANIMATION_PREFIXES: [&str; 9] = [
    "xuejiangSp",
    "baoyingSp",
    "jingluanSp",
    "qzkagoSp",
    "clockParadoxSp",
    "mopemopeSp",
    "message",
    "rrSp",
    "rrHitFx",
];

/// 八套演出动画的默认值（扁平的一个 JSON 对象，键名与 `RenderConfig` 的字段同名）。
///
/// 默认值的唯一来源是 `assets/chart-animation.toml`：`RenderConfig::default()` 从
/// `dps::config::Config::default()` 取，后者又读那个文件。前端启动时拉一次，覆盖自己那份。
#[tauri::command]
pub fn chart_animation_defaults() -> serde_json::Value {
    let Ok(serde_json::Value::Object(all)) = serde_json::to_value(RenderConfig::default()) else {
        return serde_json::Value::Object(serde_json::Map::new());
    };
    let picked = all
        .into_iter()
        .filter(|(key, _)| CHART_ANIMATION_PREFIXES.iter().any(|p| key.starts_with(p)))
        .collect::<serde_json::Map<_, _>>();
    serde_json::Value::Object(picked)
}

/// 八套演出在 `assets/chart-animation.toml` 里所属的表：`RenderConfig` 的键名去掉族名、
/// 再摘掉 `Sp` 就是表里的键（`xuejiangSpFakeNotes` → `[xuejiang] fakeNotes`，
/// `rrHitFxColor` → `[rr] hitFxColor`）。
const CHART_ANIMATION_FAMILIES: [(&str, &str); 8] = [
    ("xuejiang", "xuejiang"),
    ("baoying", "baoying"),
    ("jingluan", "jingluan"),
    ("qzkago", "qzkago"),
    ("clockParadox", "clockParadox"),
    ("mopemope", "mopemope"),
    ("message", "message"),
    ("rr", "rr"),
];

/// 把调试窗口调好的八套演出参数写回 `assets/chart-animation.toml`，返回写到的文件。
///
/// 只替换现有键的**值**：文件里每个键上面都有一行说明，整篇重新序列化会把注释全丢掉。
/// 落盘前先按 `dps::chart_animation::ChartAnimation` 反序列化一遍（`deny_unknown_fields`
/// 加上全字段必填），拼坏了当场报错、不覆盖原文件。
///
/// 默认值在引擎里是启动时读一次、之后用缓存，所以写完要重启程序才生效。
#[tauri::command]
pub async fn save_chart_animation(
    config: RenderConfig,
) -> Result<String, tauri::ipc::InvokeError> {
    crate::wrap_async(async move { write_chart_animation(&config) }).await
}

fn write_chart_animation(config: &RenderConfig) -> Result<String> {
    let path = dps::chart_animation::source_path().context("找不到 assets/chart-animation.toml")?;
    let text =
        std::fs::read_to_string(&path).with_context(|| format!("读取 {} 失败", path.display()))?;
    let values = chart_animation_values(config);
    let patched = patch_chart_animation(&text, &values);
    let _: dps::chart_animation::ChartAnimation =
        toml::from_str(&patched).context("改完的 chart-animation.toml 解析不了，没有写盘")?;
    std::fs::write(&path, patched).with_context(|| format!("写入 {} 失败", path.display()))?;
    Ok(path.display().to_string())
}

/// 从渲染配置里挑出八套演出的参数，整理成 `表名 → 键名 → 值`。
fn chart_animation_values(config: &RenderConfig) -> FxHashMap<String, FxHashMap<String, toml::Value>> {
    let mut out: FxHashMap<String, FxHashMap<String, toml::Value>> = FxHashMap::default();
    let Ok(serde_json::Value::Object(all)) = serde_json::to_value(config) else {
        return out;
    };
    for (key, value) in all {
        let Some((table, rest)) = CHART_ANIMATION_FAMILIES.iter().find_map(|(family, table)| {
            key.strip_prefix(family).map(|rest| (*table, rest))
        }) else {
            continue;
        };
        let rest = rest.strip_prefix("Sp").unwrap_or(rest);
        let Some(name) = lower_first(rest) else {
            continue;
        };
        let Some(value) = json_to_toml(&value) else {
            continue;
        };
        out.entry(table.to_string()).or_default().insert(name, value);
    }
    out
}

/// `FakeNotes` → `fakeNotes`；空串（键名就是族名本身）返回 `None`。
fn lower_first(text: &str) -> Option<String> {
    let mut chars = text.chars();
    let first = chars.next()?;
    Some(first.to_lowercase().chain(chars).collect())
}

/// JSON 值转 TOML 值，与全局配置同一套写法：浮点最多三位小数（f32 抬成 f64 会带一长串
/// 尾巴），整数保持整数（`burstCombo = 240` 不该写成 `240.0`），颜色统一成大写 `#RRGGBB`
/// （`colorA` / `colorB` / `hitFxColor` 都按色号存，旧文件里的三浮点数组仍然读得懂）。
fn json_to_toml(value: &serde_json::Value) -> Option<toml::Value> {
    use serde_json::Value as Json;
    Some(match value {
        Json::Bool(it) => toml::Value::Boolean(*it),
        Json::Number(it) => match it.as_i64() {
            Some(int) => toml::Value::Integer(int),
            None => toml::Value::Float(crate::common::round_float(it.as_f64()?)),
        },
        Json::String(it) => match color_text(it) {
            Some(hex) => toml::Value::String(hex),
            None => toml::Value::String(it.clone()),
        },
        Json::Array(items) => toml::Value::Array(items.iter().filter_map(json_to_toml).collect()),
        Json::Null | Json::Object(_) => return None,
    })
}

/// 颜色统一写成大写色号；不像颜色的字符串原样返回。
fn color_text(text: &str) -> Option<String> {
    let rgb = crate::color_hex::from_hex(text)?;
    Some(crate::color_hex::to_hex(&rgb))
}

/// 按 `表名 → 键名 → 新值` 逐行改写 TOML 文本，注释、空行与键的顺序原样保留。
fn patch_chart_animation(
    text: &str,
    values: &FxHashMap<String, FxHashMap<String, toml::Value>>,
) -> String {
    let mut out = String::with_capacity(text.len());
    let mut table = String::new();
    for line in text.split_inclusive('\n') {
        let body = line.strip_suffix('\n').unwrap_or(line);
        let trimmed = body.trim_start();
        let indent = &body[..body.len() - trimmed.len()];
        if let Some(name) = trimmed.strip_prefix('[').and_then(|it| it.split(']').next()) {
            table = name.trim().to_string();
            out.push_str(line);
            continue;
        }
        let replaced = trimmed.split_once('=').and_then(|(key, rest)| {
            let name = key.trim();
            let value = values.get(&table)?.get(name)?;
            let mut line = format!("{indent}{name} = {value}");
            if let Some(comment) = split_comment(rest) {
                line.push(' ');
                line.push_str(comment.trim_end());
            }
            Some(line)
        });
        match replaced {
            Some(mut line) => {
                if line.ends_with('\n') {
                    line.pop();
                }
                out.push_str(&line);
                out.push('\n');
            },
            None => out.push_str(line),
        }
    }
    out
}

/// 从 TOML 一行的「等号后面」里切出注释：只认引号外的 `#`
/// （`hitFxColor = "#FBA373"` 的值里就有一个 `#`，找第一个 `#` 会把值本身切断）。
fn split_comment(rest: &str) -> Option<&str> {
    let mut quoted = false;
    let mut escaped = false;
    for (offset, ch) in rest.char_indices() {
        match ch {
            _ if escaped => escaped = false,
            '\\' if quoted => escaped = true,
            '"' => quoted = !quoted,
            '#' if !quoted => return Some(&rest[offset..]),
            _ => {},
        }
    }
    None
}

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
fn apply_debug_animations(config: &mut RenderConfig, path: &Path) -> Vec<DebugPreviewPack> {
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
    // 没有专属皮肤（普通谱面，或者报应 / Rr 的包不在）时用官方皮肤包：桌面端成片本来就是
    // 这个默认（`default_respack_path` 先找 `appendant.official`），网页版读不到 exe 旁边的
    // `appendant/`，只能由预览把这一份摊进内存表。包不在就退回编进 `assets` 的内置皮肤。
    if skin.is_none() {
        let pack = debug_preview_pack(
            dps::core::appendant::OFFICIAL,
            "respack",
            dps::core::appendant::SKIN_FILES,
        );
        if pack.present {
            skin = Some(dps::core::appendant::OFFICIAL);
            packs.push(pack);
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

#[cfg(test)]
mod tests {
    use super::*;

    /// 改写只换值：键上面的说明、键的顺序、缩进都留着；字符串里的 `#` 不是注释。
    #[test]
    fn chart_animation_patch_keeps_comments() {
        let text = "\
# 雪降 SP
[xuejiang]
# 伪造分数用的音符数
fakeNotes = 1.0
burstCombo = 1
diffFake = \"IN Lv.I2\"

[rr]
# 打击特效颜色
hitFxColor = \"#000000\"
hitFxScale = 1.0
";
        let mut xuejiang = FxHashMap::default();
        xuejiang.insert("fakeNotes".to_string(), toml::Value::Float(305.0));
        xuejiang.insert("burstCombo".to_string(), toml::Value::Integer(240));
        xuejiang.insert("diffFake".to_string(), toml::Value::String("SP Lv.?".into()));
        let mut rr = FxHashMap::default();
        rr.insert("hitFxColor".to_string(), toml::Value::String("#FBA373".into()));
        let mut values: FxHashMap<String, FxHashMap<String, toml::Value>> = FxHashMap::default();
        values.insert("xuejiang".to_string(), xuejiang);
        values.insert("rr".to_string(), rr);

        let patched = patch_chart_animation(text, &values);

        assert!(patched.contains("# 伪造分数用的音符数"));
        assert!(patched.contains("fakeNotes = 305.0"));
        assert!(patched.contains("burstCombo = 240"));
        assert!(patched.contains("diffFake = \"SP Lv.?\""));
        // 值里带 `#` 的颜色不能被当成注释切掉
        assert!(patched.contains("hitFxColor = \"#FBA373\""));
        assert!(patched.contains("# 打击特效颜色"));
        // 没给新值的键原样留着
        assert!(patched.contains("hitFxScale = 1.0"));
        // 行数不变（没有多余的换行被塞进来或吞掉）
        assert_eq!(patched.lines().count(), text.lines().count());
    }

    /// 颜色键在配置里是 `#RRGGBB`，写回文件也按色号（大写），不再变回三浮点数组；
    /// 浮点最多三位小数。
    #[test]
    fn chart_animation_values_write_hex_colors() {
        let values = chart_animation_values(&RenderConfig::default());

        assert!(matches!(
            values.get("mopemope").and_then(|it| it.get("colorA")),
            Some(toml::Value::String(text)) if *text == text.to_uppercase() && text.len() == 7
        ));
        assert!(matches!(
            values.get("rr").and_then(|it| it.get("hitFxColor")),
            Some(toml::Value::String(text)) if text.starts_with('#')
        ));
        for value in values.values().flat_map(|table| table.values()) {
            assert!(
                matches!(value, toml::Value::Float(it) if (*it * 1000.).round() / 1000. == *it),
                "浮点没收到三位小数：{value}"
            );
        }
    }
}
