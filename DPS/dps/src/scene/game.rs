#![allow(unused)]

crate::tl_file!("game");

use chinese_number::{ChineseCase, ChineseCountMethod, ChineseVariant, NumberToChinese};
use super::{
    draw_background,
    draw_background_alpha,
    ending::RecordUpdateState,
    loading::{BasicPlayer, UpdateFn, UploadFn},
    request_input, return_input, show_message, take_input, EndingScene, NextScene, Scene,
};
use crate::{
    bin::BinaryReader,
    config::{Config, Mods},
    core::{format_bpm, BUFFER_SIZE, BadNote, Chart, ChartExtra, DigitStyle, Effect, MSRenderTarget, Point, Resource, UIElement},
    ext::{RectExt, SafeTexture, ScaleType, draw_text_aligned, draw_text_aligned_opt_width, ease_in_out_quartic, get_latency, parse_time, push_frame_time, screen_aspect, semi_white, validate_combo},
    fs::FileSystem,
    gyro::GYRO,
    info::{ChartFormat, ChartInfo},
    judge::Judge,
    parse::{RPE_WIDTH, parse_extra, parse_pec, parse_phigros, parse_rpe, parse_rizline},
    time::TimeManager,
    ui::{RectButton, TextPainter, Ui}
};
use anyhow::{bail, Context, Result};
use concat_string::concat_string;
use lyon::path::Path;
use macroquad::{prelude::*, window::InternalGlContext};
use sasa::{AudioClip, Music, MusicParams};
use serde::{Deserialize, Serialize};
use std::{
    any::Any,
    cell::RefCell,
    io::Cursor,
    ops::{DerefMut, Range},
    sync::Arc,
};
use tracing::{debug, warn};

const PAUSE_CLICK_INTERVAL: f32 = 0.7;

#[cfg(feature = "closed")]
mod inner;
#[cfg(feature = "closed")]
use inner::*;

pub const WAIT_TIME: f64 = 0.5;
/// 按键写到音乐结束之后时，结束时刻在最后一个按键之后再留的余量（秒）。
pub const NOTE_TAIL_PAD: f64 = 0.5;
const AFTER_TIME: f64 = 0.7;

// 暂停界面（`overlay_ui` 里 `tm.paused()` 那一段）的「控件区」版式。
//
// 这套只给预览（AUTOPLAY）与练习 / 偏移校准用；手动游玩的普通 / 无重开模式走 Phira-Pro 那套
// （整屏压暗 + 正中三个大图标，见 `PHIRA_PAUSE_*` 与 `phira_pause_menu`）。
//
// 右下角一块**没有底色**的控件区，右边贴死，不画背景板：
//   第 1 行  起止时间 ··············· 三个按键
//   第 2 行  进度条（左 `<`、右 `>`、中 `|`，横贯整块）
//   第 3 行  当前时间（左）      倍速滑条（右）
// 时间轴只有练习 / 校准偏移模式有，倍速滑条只有练习模式有，
// 所以普通 / 无重开 / 观赏模式下只会剩下三个按键。
//
// ⚠️ 这套常量是 `overlay_ui` 的坐标空间：相机 `zoom: vec2(1., -asp2_chart)`，
// 16:9 时可见范围 x ∈ [-1, 1]、y ∈ [-0.5625, 0.5625]，即 **960 px/单位**，
// 而且 y **正数朝屏幕下方**，所以「贴着右下角」是 x 大、y 大。
// 常驻的暂停小按钮（`render_ui_pause`）画在 `ui()` 里，那是**另一套**坐标
// （x ∈ [-1.7778, 1.7778]、y ∈ [-1, 1]，540 px/单位），不要拿这里的数去套。
/// 整块的右边缘 / 宽度 / 左边缘 / 内边距。
/// 最下沿保持在 y ≈ 0.47 以内：再往下会压到谱面的 `IN Lv.14` 难度字样（它在 y ≈ 0.50 一带）。
const UI_RIGHT: f32 = 0.97;
/// 整体宽度比原始实现缩窄 30%。
const UI_PANEL_W: f32 = 0.742;
const UI_LEFT: f32 = UI_RIGHT - UI_PANEL_W;
const UI_PAD: f32 = 0.018;
/// 整块横向中心（进度条以它为中心横贯）。
const UI_PANEL_CX: f32 = UI_RIGHT - UI_PANEL_W / 2.;
/// 第 1 行（起止时间 + 三个按键）的中心 y。
const UI_ROW_Y: f32 = 0.255;
/// 暂停菜单三个按键：统一的字形高度、图标间距、点击判定半径，整行右对齐贴面板右内边。
/// 三张素材留白差别很大（`back.png` 41×41 满是内容、`retry.png` 64×64 里图形只占 48×47、
/// `resume.png` 200×200 里只占 113×140），所以下面带上各自的图形包围盒，
/// 画的时候先按包围盒裁掉留白、再等比缩放到同一个高度，这样三个按键看起来才一样大。
const UI_ICON_H: f32 = 0.05;
const UI_ICON_GAP: f32 = 0.022;
const UI_ICON_HIT: f32 = 0.028;
const UI_ICON_RIGHT: f32 = UI_RIGHT - UI_PAD;
const UI_ICON_SRC_BACK: (f32, f32, f32, f32) = (0., 0., 41., 41.);
const UI_ICON_SRC_RETRY: (f32, f32, f32, f32) = (8., 8., 48., 47.);
const UI_ICON_SRC_RESUME: (f32, f32, f32, f32) = (50., 30., 113., 140.);
/// 裁完之后缩到 `UI_ICON_H` 高时的实际宽度。
const UI_ICON_W_BACK: f32 = UI_ICON_H * 41. / 41.;
const UI_ICON_W_RETRY: f32 = UI_ICON_H * 48. / 47.;
const UI_ICON_W_RESUME: f32 = UI_ICON_H * 113. / 140.;
/// 三个按键整行的宽度及其左边。
const UI_ICONS_W: f32 = UI_ICON_W_BACK + UI_ICON_W_RETRY + UI_ICON_W_RESUME + UI_ICON_GAP * 2.;
const UI_ICON_ROW_X: f32 = UI_ICON_RIGHT - UI_ICONS_W;
/// 第 3 行右半：速度控件 = 「速度：1.00」文字 + 一条滑条，两者同一行，**不要** `-` / `+` 按钮。
/// （`Ui::slider` 会把文字画在上方、还自带加减按钮，所以这里不调它，自己画。）
const UI_SPEED_W: f32 = 0.335;
const UI_SPEED_X: f32 = UI_RIGHT - UI_PAD - UI_SPEED_W;
const UI_SPEED_TEXT_W: f32 = 0.15;
const UI_SPEED_TRACK_X: f32 = UI_SPEED_X + UI_SPEED_TEXT_W;
const UI_SPEED_TRACK_W: f32 = UI_SPEED_W - UI_SPEED_TEXT_W;
const UI_SPEED_TRACK_HH: f32 = 0.006;
const UI_SPEED_KNOB_R: f32 = 0.018;
const UI_SPEED_MIN: f32 = 0.1;
const UI_SPEED_MAX: f32 = 2.0;
const UI_SPEED_STEP: f32 = 0.05;
/// 起止时间整组（`HH:MM:SS.mm` ×2 加中间的「至」，实测约 0.35 宽）贴着左内边放。
const UI_TIMES_HALF: f32 = 0.175;
const UI_TIMES_X: f32 = UI_LEFT + UI_PAD + UI_TIMES_HALF;
/// 进度条：中心 y / 半宽（横贯整块）/ 半高 / 两端手柄半高 / 抓取半宽，
/// 以及两端 `<` `>` 实心三角手柄的半宽。
const UI_BAR_Y: f32 = 0.335;
const UI_BAR_HW: f32 = (UI_PANEL_W - UI_PAD * 2.) / 2.;
const UI_BAR_H: f32 = 0.02;
const UI_BAR_HANDLE_H: f32 = 0.03;
const UI_BAR_GRAB_HW: f32 = 0.022;
const UI_BAR_CHEVRON_W: f32 = 0.014;
/// 手柄抓取区伸出条身的高度：起止手柄向上、当前位置手柄向下，错开重叠好按。
const UI_BAR_TAB_H: f32 = 0.022;
/// 当前时间：第 3 行左对齐，和右边的速度控件同高。
const UI_TIME_X: f32 = UI_LEFT + UI_PAD;
const UI_TIME_Y: f32 = 0.415;
/// 第 1 行起止时间的字号。
const UI_TIME_SIZE: f32 = 0.28;
/// 第 3 行「当前时间」和「速度」的字号：两者高度保持一致。
const UI_ROW3_SIZE: f32 = 0.34;

// 游玩模式（没开 AUTOPLAY 的普通游玩）的暂停界面照 Phira-Pro 的版式：
// 整屏压一层半透明黑，正中横排三个大图标（返回 / 重试 / 继续），没有控件区底板、没有时间轴。
// 预览（AUTOPLAY）与练习 / 偏移校准继续用上面那套右下角控件区（进度条、倍速是那些模式要用的）。
// 坐标与上面同一空间（y 正数朝下、960 px/单位），y = 0 即屏幕正中。
const PHIRA_PAUSE_DIM: f32 = 0.6;
const PHIRA_PAUSE_ICON_SIZE: f32 = 0.12;
const PHIRA_PAUSE_ICON_X: [f32; 3] = [-0.17, 0., 0.17];
const PHIRA_PAUSE_ICON_HIT: f32 = 0.07;

/// 按素材里图形实际的包围盒裁出来，再等比缩放到统一高度 `h`**居中**放在 `(cx, cy)`。
/// 留白差别很大，不裁直接塞进同样大小的方框会一大一小；居中是为了让三个键在屏幕上等距。
fn draw_pause_icon_at(
    tex: Texture2D,
    cx: f32,
    cy: f32,
    color: Color,
    src: (f32, f32, f32, f32),
    h: f32,
) {
    let (_, _, sw, sh) = src;
    let k = h / sh;
    draw_pause_icon(tex, cx - sw * k / 2., cy - sh * k / 2., color, src, h);
}

/// 按素材里图形实际的包围盒裁出来，再等比缩放到统一高度 `h`，以 `(x, y)` 为左上角画出去。
/// 暂停菜单三张图的留白差别很大，不裁直接塞进同样大小的方框会一大一小。
fn draw_pause_icon(tex: Texture2D, x: f32, y: f32, color: Color, src: (f32, f32, f32, f32), h: f32) {
    let (sx, sy, sw, sh) = src;
    let k = h / sh;
    draw_texture_ex(
        tex,
        x,
        y,
        color,
        DrawTextureParams {
            dest_size: Some(vec2(sw * k, sh * k)),
            source: Some(Rect::new(sx, sy, sw, sh)),
            ..Default::default()
        },
    );
}

/// 在 `Ui` 当前坐标系里填一个三角形，用来画进度条两端实心的 `<` / `>` 手柄。
fn fill_triangle(ui: &mut Ui, pts: [(f32, f32); 3], color: Color) {
    use lyon::math::point;
    ui.fill_path(
        &{
            let mut p = Path::builder();
            p.begin(point(pts[0].0, pts[0].1));
            p.line_to(point(pts[1].0, pts[1].1));
            p.line_to(point(pts[2].0, pts[2].1));
            p.end(true);
            p.build()
        },
        color,
    );
}

#[derive(Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SimpleRecord {
    pub score: u32,
    pub accuracy: f32,
    pub full_combo: bool,
}

impl SimpleRecord {
    pub fn update(&mut self, other: &SimpleRecord) -> bool {
        let mut changed = false;
        if other.score > self.score {
            self.score = other.score;
            changed = true;
        }
        if other.accuracy > self.accuracy {
            self.accuracy = other.accuracy;
            changed = true;
        }
        if other.full_combo & !self.full_combo {
            self.full_combo = other.full_combo;
            changed = true;
        }
        changed
    }
}

fn fmt_time(t: f64) -> String {
    let f = t < 0.;
    let t = t.abs();
    let secs = t % 60.;
    let mut t = (t / 60.) as u64;
    let mins = t % 60;
    t /= 60;
    let hrs = t % 100;
    format!("{}{hrs:02}:{mins:02}:{secs:05.2}", if f { "-" } else { "" })
}

#[cfg(target_arch = "wasm32")]
#[wasm_bindgen::prelude::wasm_bindgen]
extern "C" {
    fn on_game_start();
}

#[derive(PartialEq, Eq)]
pub enum GameMode {
    Normal,
    TweakOffset,
    Exercise,
    NoRetry,
    View,
}

#[derive(Clone)]
enum State {
    Starting,
    BeforeMusic,
    Playing,
    Ending,
}

pub struct PauseRewind {
    time: Option<f64>,
    duration: Option<f64>,
    dim: bool,
}

/// 「雪降SP」特殊演出：连击数位置这一刻换成哪个表情
#[derive(Clone, Copy)]
enum XuejiangSpFace {
    /// 音符刚出现
    Show,
    /// 音符开始滚动
    Roll,
    /// 音符被判定
    Hit,
}

/// 「雪降SP」特殊演出这一帧要显示的值；`score` 为 `None` 处表示沿用正常谱面的画法。
#[derive(Clone, Copy)]
struct XuejiangSpFrame {
    /// 右下角难度文本用伪装的那一份（`false` = 揭开伪装后的那一份）
    fake_diff: bool,
    /// 分数（`score_total` 域内）；`None` 表示直接用真实判定分数
    score: Option<u32>,
    /// 进度条填充比例（0~1，1 表示填满整条）
    bar: f32,
    /// 连击数位置这一帧要显示的表情；`None` 表示照常显示连击数
    face: Option<XuejiangSpFace>,
}

pub struct GameScene {
    should_exit: bool,
    next_scene: Option<NextScene>,

    pub mode: GameMode,
    pub res: Resource,
    pub chart: Chart,
    /// Rizline 谱面的原生渲染状态：画面整块由它接管，`chart.lines` 只用于判定与进度条。
    /// 「Phi 样式」不改几何，只把按键贴图换成 DPS 的皮肤、并让 DPS 的 HUD 叠上来。
    rizline: Option<crate::rizline::RizlineRender>,
    pub judge: Judge,
    pub gl: InternalGlContext<'static>,
    player: Option<BasicPlayer>,
    info_offset: f64,
    effects: Vec<Effect>,

    first_in: bool,
    exercise_range: Range<f64>,
    exercise_press: Option<(i8, u64)>,
    exercise_btns: (RectButton, RectButton),

    pub music: Music,

    state: State,
    pub last_update_time: f64,
    pause_rewind: PauseRewind,
    pause_first_time: f32,

    pub bad_notes: Vec<BadNote>,

    upload_fn: Option<UploadFn>,
    update_fn: Option<UpdateFn>,

    pub touch_points: Vec<(f32, f32)>,

    /// 「雪降SP」特殊演出：已经跨过揭开伪装的那一刻（只用来给音量条起一次步）
    xuejiang_sp_revealed: bool,
    /// 「雪降SP」特殊演出：全部可判定音符的判定时刻（升序）。
    /// 伪装阶段的进度条按「已判定的音符数 + 到下一个音符的进度」连续推进，
    /// 倒滚窗口也取这里相邻两个音符的间隔，所以只在开这个模式时才收集。
    xuejiang_sp_note_times: Vec<f64>,
    /// 「雪降SP」特殊演出：音量进度条当前的平滑值（0~1）
    xuejiang_sp_volume: f32,
    /// 「雪降SP」特殊演出：上次算音量进度条的游戏时间，用来做与帧率无关的平滑
    xuejiang_sp_volume_time: f64,
    /// 「雪降SP」特殊演出：高响度分位的响度，音量进度条按它归一化
    xuejiang_sp_volume_ref: f32,

    /// 「Milthm UI」HUD 的分数滚动状态：`(起点值, 目标值, 起滚时刻)`，语义照 Milthm 的
    /// `scoreAnim`。放在场景上而不是每帧重算，是因为「从当前显示值接着滚」要记住上一帧的值。
    milthm_score_anim: (f64, f64, f64),
    /// 「Milthm UI」HUD 的连击弹跳状态：`(上次连击值, 起跳时刻)`，语义照 `comboScaleAnim`。
    milthm_combo_anim: (u32, f64),
    /// 「鬼影效果」：累积缓冲里是否已经有一帧可以接到下一帧上。
    /// 重开一局时清掉，第一帧不铺上一帧、直接把累积缓冲刷成透明，免得残留上一局的画面。
    ghost_started: bool,
}

macro_rules! reset {
    ($self:ident, $res:expr, $tm:ident) => {{
        $self.bad_notes.clear();
        $self.judge.reset();
        $self.chart.reset();
        $res.reset();
        $self.music.pause()?;
        $self.music.seek_to(0.)?;
        $tm.speed = $res.config.speed as _;
        $tm.reset();
        $self.last_update_time = $tm.now();
        $self.state = State::Starting;
        $self.xuejiang_sp_revealed = false;
        $self.xuejiang_sp_volume = 0.;
        $self.xuejiang_sp_volume_time = 0.;
        $self.ghost_started = false;
        // 重开时清掉暂停界面控件的按下状态，避免旧触摸 id 一直被当成还按着进度条 / 滑条。
        $self.exercise_press = None;
        // Milthm 版 HUD 的动画状态跟着清零：重开一局从 0 显示，不从上一局的分数滚下来
        $self.milthm_score_anim = (0., 0., f64::NEG_INFINITY);
        $self.milthm_combo_anim = (u32::MAX, f64::NEG_INFINITY);
        $self.pause_rewind = PauseRewind {
            time: None,
            duration: None,
            dim: false
        };
    }};
}

/// 播放头往回跳（`←` 键、拖动进度条、预览副窗口同步时间）之后调用：等同于「从回退处重新开始
/// 游玩」——回退点之后的音符重新变成「还没到来」，之前的已经判定按键原样保留（分数、连击都
/// 不清零）。不复位的话，已经判定完的音符早被 `JudgeLine::update` 从 `update_order` 里永久
/// 剔除，回退后那段按键就再也不画了。
///
/// 补判那一下的打击音效与打击粒子静音 `REWIND_MUTE` 秒。
///
/// `$res` 传 `&mut self.res` 或已经借着 `self.res` 的 `res` 都行：展开后每条语句各借一个字段。
macro_rules! rewind {
    ($self:ident, $res:expr, $tm:ident, $time:expr) => {{
        $self.bad_notes.clear();
        // 先用 `chart` 把回退点之后的音符放回「还没判」，再让判定器把游标挪到它们身上；
        // 顺序反了的话判定器扫的是旧状态。
        $self.chart.rewind_to($time);
        $self.judge.rewind_to(&$self.chart, $time);
        $res.reset();
        $res.disable_hit_fx = true;
        // 回退到揭开伪装之前，再跨过去时音量条要重新起步
        $self.xuejiang_sp_revealed = false;
        $self.pause_rewind = PauseRewind {
            time: Some($tm.now()),
            duration: Some(REWIND_MUTE),
            dim: false,
        };
    }};
}

/// 回退后静音打击音效与打击粒子的时长（秒），用 `pause_rewind` 的倒计时机制自动恢复。
const REWIND_MUTE: f64 = 0.3;

/// 「Milthm UI」里分数滚动与连击弹跳的时长（秒），照 Milthm 的 `scoreAnim` / `comboScaleAnim`。
const MILTHM_HUD_ANIM: f64 = 0.15;

macro_rules! reset_music_speed {
    ($self:ident, $res:expr, $tm:ident) => {{
        debug!("recreate music");
        $self.music = $res.audio.create_music(
            $res.music.clone(),
            MusicParams {
                amplifier: ($res.config.volume_music as f32)
                    * if crate::ext::audio_silent() { 0. } else { 1. },
                playback_rate: $res.config.speed as _,
                ..Default::default()
            },
        ).expect("failed to create music");
        $tm.pause();
        $self.music.pause().ok();
        let now = $tm.now();
        $tm.speed = $res.config.speed as _;
        $tm.seek_to(now);
        $self.music.seek_to(now).ok();
    }};
}


impl GameScene {
    pub const BEFORE_TIME: f64 = 0.7;
    pub const BEFORE_DURATION: f64 = 1.2;
    pub const WAIT_AFTER_TIME: f64 = AFTER_TIME + 0.3;
    pub const FADEOUT_TIME: f64 = WAIT_TIME + Self::WAIT_AFTER_TIME;

    pub async fn load_chart_bytes(fs: &mut dyn FileSystem, info: &ChartInfo) -> Result<Vec<u8>> {
        // 超过上限的谱面整份读进来会在解析前把手机撑爆：直接报错，别让系统杀进程。
        if let Ok(size) = fs.file_size(&info.chart).await {
            if size > crate::fs::MAX_CHART_FILE_SIZE {
                bail!(
                    "Chart file {} is too large to load ({}, limit {})",
                    info.chart,
                    crate::fs::human_size(size),
                    crate::fs::human_size(crate::fs::MAX_CHART_FILE_SIZE)
                );
            }
        }
        if let Ok(bytes) = fs.load_file(&info.chart).await {
            return Ok(bytes);
        }
        if let Some(name) = info.chart.strip_suffix(".pec") {
            if let Ok(bytes) = fs.load_file(&concat_string!(name, ".json")).await {
                return Ok(bytes);
            }
        }
        bail!("Cannot find chart file")
    }

    pub fn int_to_roman(mut num: u32) -> String {
        if num.to_string() == "0" {
            return "-".to_string()
        };
        let mut roman: String = String::new();
        let roman_numerals = [
            (1000000, "M￣"),
            (900000, "CM￣"),
            (500000, "D￣"),
            (400000, "CD￣"),
            (100000, "C￣"),
            (90000, "XC￣"),
            (50000, "L￣"),
            (40000, "XL￣"),
            (10000, "X￣"),
            (1000, "M"),
            (900, "CM"),
            (500, "D"),
            (400, "CD"),
            (100, "C"),
            (90, "XC"),
            (50, "L"),
            (40, "XL"),
            (10, "X"),
            (9, "IX"),
            (5, "V"),
            (4, "IV"),
            (1, "I"),
        ];
    
        for &(value, symbol) in roman_numerals.iter() {
            while num >= value {
                roman.push_str(symbol);
                num -= value;
            }
        }
        roman
        
    }

    pub fn int_to_chinese(num: u32) -> String {
        num.to_chinese(ChineseVariant::Simple, ChineseCase::Lower, ChineseCountMethod::TenThousand).unwrap()
    }

    pub fn float_to_chinese(num: f32) -> String {
        let chinese_digits = ["零", "一", "二", "三", "四", "五", "六", "七", "八", "九"];
        let chinese_units = ["", "十", "百", "千", "万", "十万", "百万", "千万", "亿"];
    
        let integer_part = num.trunc() as u64;
        let decimal_part = (num.fract() * 100.0).round() / 100.0;
    
        let mut result = String::new();
    
        // 整数
        if integer_part == 0 {
            result.push_str(chinese_digits[0]);
        } else {
            let mut n = integer_part;
            let mut unit_index = 0;
            let mut need_zero = false;
    
            while n > 0 {
                let digit = (n % 10) as usize;
                if digit != 0 {
                    if need_zero {
                        result.insert(0, '零');
                        need_zero = false;
                    }
                    result.insert_str(0, chinese_units[unit_index]);
                    result.insert_str(0, chinese_digits[digit]);
                } else {
                    if !result.starts_with("零") {
                        need_zero = true;
                    }
                }
                n /= 10;
                unit_index += 1;
            }
    
            if result.starts_with("一十") {
                result.remove(0);
            }
            if result.ends_with("零") {
                result.pop();
            }
        }
    
        // 小数
        if decimal_part > 0.0 {
            result.push('点');
            let decimal_str = decimal_part.to_string();
            for c in decimal_str.chars().skip(2) { // 跳过"0."
                let digit = c.to_digit(10).unwrap() as usize;
                result.push_str(chinese_digits[digit]);
            }
        }
    
        result
    }
    

    pub async fn load_chart(fs: &mut dyn FileSystem, info: &ChartInfo, config: &Config) -> Result<(Chart, ChartFormat)> {
        Self::load_chart_impl(fs, info, config, true).await
    }

    /// 只解析谱面、不给判定线建贴图：分数计算 / 转谱这类「只要数据」的地方跑在后台线程上，
    /// 没有图形上下文，建贴图会 panic。图片判定线的贴图缺失不影响数按键。
    pub async fn load_chart_no_textures(fs: &mut dyn FileSystem, info: &ChartInfo, config: &Config) -> Result<(Chart, ChartFormat)> {
        Self::load_chart_impl(fs, info, config, false).await
    }

    async fn load_chart_impl(
        fs: &mut dyn FileSystem,
        info: &ChartInfo,
        config: &Config,
        load_textures: bool,
    ) -> Result<(Chart, ChartFormat)> {
        let extra = if config.render_extra {
            if let Some(extra) = fs.load_file("extra.json").await.ok().map(String::from_utf8).transpose()? {
                parse_extra(&extra, fs).await.context("Failed to parse extra")?
            } else if let Some(extra) = fs.load_file("extra1.json").await.ok().map(String::from_utf8).transpose()? {
                parse_extra(&extra, fs).await.context("Failed to parse extra1")?
            } else {
                ChartExtra::default()
            }
        } else {
            ChartExtra::default()
        };
        let bytes = Self::load_chart_bytes(fs, info).await.context("Failed to load chart")?;
        let text = std::str::from_utf8(&bytes);
        let format = info.format.clone().unwrap_or_else(|| {
            if let Ok(text) = text {
                if text.starts_with('{') {
                    if text.contains("\"META\"") {
                        ChartFormat::Rpe
                    } else if text.contains("\"linePoints\"") {
                        ChartFormat::Rizline
                    } else {
                        ChartFormat::Pgr
                    }
                } else {
                    ChartFormat::Pec
                }
            } else {
                ChartFormat::Pbc
            }
        });
        let mut chart = match format {
            ChartFormat::Rpe => parse_rpe(&text?, fs, extra).await,
            ChartFormat::Pgr => parse_phigros(&text?, extra),
            ChartFormat::Pec => parse_pec(&text?, extra),
            ChartFormat::Rizline => parse_rizline(
                &bytes,
                extra,
                crate::parse::RizlineOptions { offset: info.offset, ..Default::default() },
            ),
            ChartFormat::Pbc => {
                let mut r = BinaryReader::new(Cursor::new(bytes));
                r.read()
            }
        }?;
        // 「物量爆炸」谱面：按键数超过上限就直接报错。解析本身已经吃掉一大块内存，
        // 再让每帧把这些按键走一遍，手机上只会卡到被系统杀掉，不如打开时就说清楚放不下。
        let notes = chart.lines.iter().map(|it| it.notes.len()).sum::<usize>();
        if notes > crate::fs::MAX_CHART_NOTES {
            bail!(
                "Chart {} has too many notes ({notes}, limit {})",
                info.chart,
                crate::fs::MAX_CHART_NOTES
            );
        }
        if load_textures {
            chart.load_textures(fs).await?;
        }
        // 「分数策略」：包根上的 `strategy.json`（Editor 的分数计算器写进来）。坏文件只警告、
        // 当成没有策略 —— 一张谱面不该因为附带文件坏了就放不出来。
        if let Ok(bytes) = fs.load_file(crate::score::STRATEGY_FILE).await {
            if let Some(strategy) = std::str::from_utf8(&bytes).ok().and_then(crate::score::ScoreStrategy::parse) {
                chart.score_strategy = Some(strategy);
            } else {
                tracing::warn!("[score] strategy.json 解析失败，已忽略");
            }
        }
        // 「谱面修改」（纯配置谱面 / 定轨谱面 / 按键替换…）不在这里做：其中「长条延长」要把长按尾端钉在
        // 音乐结束前，得先有 `Resource::track_length`，所以统一放到 `GameScene::new` 里、
        // `Resource` 建好之后调 `Chart::apply_chart_mods`。四种谱面格式在那之前也都汇成同一个 `Chart`。
        Ok((chart, format))
    }

    /// 这一局的结束时刻（音频时间）：默认是 `Resource::new` 算出来的区间终点，谱面里存在写到
    /// 音乐结束之后的按键时，放宽到最后一个按键之后 `NOTE_TAIL_PAD` 秒。录制那边算成片长度
    /// 也走这一条，两边的结束时刻必须一致，否则录像会在结算前收尾。
    ///
    /// `last_note_end` 要传换算到音频时间的值（`Chart::last_note_time` 是谱面时间，加 `offset`）。
    /// 基准是音乐长度而不是区间终点：谱面信息里的预览区间比整首还短时，不该把越界按键藏掉。
    pub fn track_length_with_note_tail(
        music_length: f64,
        play_end_time: Option<f64>,
        last_note_end: f64,
    ) -> f64 {
        if last_note_end > music_length {
            last_note_end + NOTE_TAIL_PAD
        } else {
            play_end_time.unwrap_or(music_length).min(music_length)
        }
    }

    pub async fn new(
        preload_chart: Option<(Chart, ChartFormat)>,
        mode: GameMode,
        info: ChartInfo,
        mut config: Config,
        mut fs: Box<dyn FileSystem>,
        player: Option<BasicPlayer>,
        background: SafeTexture,
        illustration: SafeTexture,
        upload_fn: Option<UploadFn>,
        update_fn: Option<UpdateFn>,
    ) -> Result<Self> {
        match mode {
            GameMode::TweakOffset => {
                config.mods.insert(Mods::AUTOPLAY);
                config.volume_music = config.volume_music.max(0.5);
                config.volume_sfx = config.volume_sfx.max(0.5);
            }
            _ => {}
        }
        let (mut chart, format) = if let Some((chart, format)) = preload_chart {
            (chart, format)
        } else {
            Self::load_chart(fs.deref_mut(), &info, &config).await?
        };
        let effects = std::mem::take(&mut chart.extra.global_effects);
        if config.fxaa {
            chart
                .extra
                .effects
                .push(Effect::new(0.0..f64::INFINITY, include_str!("fxaa.glsl"), Vec::new(), false).unwrap());
        }

        let info_offset = info.offset;
        // 「Message」这类整屏演出不靠谱面自带的 effects，但它同样需要离屏缓冲与
        // `!no_effect` 那条渲染分支，所以开着它时这一帧不能按「无特效」处理。
        let screen_effects = config.message_sp_mode;
        let mut res = Resource::new(
            config,
            info,
            fs,
            player.as_ref().and_then(|it| it.avatar.clone()),
            background,
            illustration,
            chart.extra.effects.is_empty() && effects.is_empty() && !screen_effects,
        )
        .await
        .context("Failed to load resources")?;

        if matches!(format, ChartFormat::Rpe) {
            res.info.line_length *= 4000. / RPE_WIDTH / 6.;
        }

        // 「谱面修改」：纯配置谱面 / 定轨谱面 / 按键替换 / 随机按键 / 随机流速 / 长条填充 / 长条延长 /
        // 复制音符 / 随机位置 / 陈列按键（见 `core::chart_mod`）。放在 `Resource` 之后是因为长条延长
        // 要知道这局音乐有多长（`res.track_length`），放在判定表之前是因为 `Judge` 在构造时就把谱面
        // 读进自己的表里。
        let chart_mods = crate::core::chart_mod::Mods::from_config(&res.config);
        if !chart_mods.is_empty() {
            chart.apply_chart_mods(&chart_mods, res.aspect_ratio, res.track_length);
        }

        // 「卡顿变速」：全谱滚动速度的固定节奏，叠在谱面修改之上（它不是谱面修改的一类）。
        // 同样放在判定表之前，`Judge` 建表时拿到的就是改过的按键。
        if res.config.stutter_speed {
            chart.apply_stutter_speed(
                res.config.stutter_speed_interval as f64,
                res.config.stutter_speed_freeze as f64,
                res.track_length,
            );
        }

        let offset = chart.offset + info_offset + res.config.offset;

        // 「谱面倒放」：把整张谱面沿时间轴翻过来，之后照常正向播放（见 `Chart::reverse`）。
        // 镜像轴默认落在半个音乐长度处：`A = L / 2 - offset` 时，翻过的按键正好落在倒过来的
        // 音乐里原来那一下按键音上。谱面里可能有写到音乐结束之后的按键（长条尾端尤其常见），
        // 轴要再往后让到 `max_time / 2`，否则它们翻过来是负时间、整颗消失。
        // 渲染器为了先拿到翻过的按键（离线打击音轨按它铺）已经翻过一遍，由 `chart.reversed` 挡掉。
        if res.config.reverse && !chart.reversed {
            let axis = (res.music.length() / 2. - offset).max(chart.max_time() / 2.);
            chart.reverse(axis.max(0.));
        }

        // 按键（长条尾端尤其常见）可以写到音乐结束之后，而 `Resource::new` 的 `track_length` 封顶在
        // 音乐长度：照它收尾会在按键还没结束时切进结算，预览 / 录制的后半截按键直接看不到。
        // 出现这种按键时把这一局的结束时刻补到最后一个按键之后 `NOTE_TAIL_PAD` 秒。
        res.track_length =
            Self::track_length_with_note_tail(res.music.length(), res.config.play_end_time, chart.last_note_time() + offset);

        let judge = Judge::new(&chart, res.info.berry_hold);

        // Rizline 谱面：画面交给 [`crate::rizline`] 的原生管线，`chart.lines` 只管判定。
        // 管线带状态（已出手的按键、命中特效的余时），所以挂在场景上而不是谱面上。
        let chart_rizline = chart.rizline.take().map(crate::rizline::RizlineRender::new);

        let exercise_range = offset + res.config.play_start_time..res.track_length;
        
        // Prepare extra sfx from chart.hitsounds
        chart.hitsounds.drain().for_each(|(name, clip)| {
            if let Ok(clip) = res.audio.create_sfx(clip, Some(BUFFER_SIZE)) {
                res.extra_sfxs.insert(name, clip);
            }
        });
        res.fonts = std::mem::take(&mut chart.fonts);

        let music = Self::new_music(&mut res)?;

        // 「雪降SP」特殊演出：收一份全曲音符时刻表（伪装阶段的进度条与倒滚窗口都要用），
        // 音量进度条按整曲响度的高分位归一化。没开这个模式就都省掉。
        let (xuejiang_sp_note_times, xuejiang_sp_volume_ref) = if res.config.xuejiang_sp_mode {
            (
                Self::xuejiang_sp_note_times(&chart),
                Self::xuejiang_sp_volume_ref(&res.music, res.config.xuejiang_sp_volume_percentile),
            )
        } else {
            (Vec::new(), 1.)
        };

        // 「报应SP」打击特效：用配置里的值覆盖资源包自带的设置（0 或负数表示沿用资源包）
        if res.config.baoying_sp_mode {
            if res.config.baoying_sp_hit_fx_scale > 0. {
                res.res_pack.info.hit_fx_scale = res.config.baoying_sp_hit_fx_scale;
            }
            res.res_pack.info.hit_fx_rotate = res.config.baoying_sp_hit_fx_rotate;
            res.res_pack.info.hide_particles = res.config.baoying_sp_particle_count == 0;
            res.res_pack.info.particle_count = res.config.baoying_sp_particle_count as usize;
        }

        // 打击特效跟随按键旋转：总开关压过资源包的 `hitFxRotate`。放在「报应SP」那段之后，
        // 于是两处都开时以这里为准（关掉时仍沿用资源包自己的设置，不改旧行为）。
        if res.config.hit_fx_follow_rotation {
            res.res_pack.info.hit_fx_rotate = true;
        }

        Ok(Self {
            should_exit: false,
            next_scene: None,

            mode,
            res,
            chart,
            rizline: chart_rizline,
            judge,
            gl: unsafe { get_internal_gl() },
            player,
            effects,
            info_offset,

            first_in: false,
            exercise_range,
            exercise_press: None,
            exercise_btns: (RectButton::new(), RectButton::new()),

            music,

            state: State::Starting,
            last_update_time: 0.,
            pause_rewind: PauseRewind {
                time: None,
                duration: None,
                dim: false
            },
            pause_first_time: f32::NEG_INFINITY,

            bad_notes: Vec::new(),

            upload_fn,
            update_fn,

            touch_points: Vec::new(),

            xuejiang_sp_revealed: false,
            xuejiang_sp_note_times,
            xuejiang_sp_volume: 0.,
            xuejiang_sp_volume_time: 0.,
            xuejiang_sp_volume_ref,

            milthm_score_anim: (0., 0., f64::NEG_INFINITY),
            milthm_combo_anim: (u32::MAX, f64::NEG_INFINITY),
            ghost_started: false,
        })
    }

    fn new_music(res: &mut Resource) -> Result<Music> {
        res.audio.create_music(
            res.music.clone(),
            MusicParams {
                amplifier: (res.config.volume_music as f32)
                    * if crate::ext::audio_silent() { 0. } else { 1. },
                playback_rate: res.config.speed as _,
                ..Default::default()
            },
        )
    }

    /// 编辑器预览宿主用的播放控制：把播放头放到 `time` 秒处，`playing` 决定之后是否继续走。
    ///
    /// 走的是空格键那几条现成路径：时钟（`TimeManager`）、音乐、判定一起对齐，所以暂停时画面照样
    /// 每帧重绘（不能用 `Main::pause`，那会让整个 `update` / `render` 早退）。
    /// 入场动画与前奏阶段直接跳过：编辑器拖到哪里就该看到哪里，不该先播一遍入场。
    /// 往回拖之后的复位（谱面、判定、粒子）由下一次 `update` 里「时间倒退」那条分支完成。
    pub fn scrub(&mut self, tm: &mut TimeManager, time: f64, playing: bool) -> Result<()> {
        // 先定「走不走」再拨位置：`seek_to` 按当前暂停状态换算基准时刻，顺序反了就差了暂停时长。
        if playing {
            if tm.paused() {
                tm.resume();
            }
        } else if !tm.paused() {
            tm.pause();
        }
        let time = time.max(0.);
        tm.seek_to(time);
        self.music.seek_to(time)?;
        if playing {
            self.music.play()?;
        } else {
            self.music.pause()?;
        }
        self.prepare_at(tm);
        // 拖到哪个位置，判定就补到哪个位置：AUTOPLAY 下连击数 / 分数要跟从头播到同一处一致
        if self.res.config.autoplay() && self.mode != GameMode::View {
            self.judge.catch_up(&mut self.res, &mut self.chart, time);
        }
        Ok(())
    }

    /// 把场景拉回「正在游玩」并记下回退静音窗口，但不碰时钟与音乐。
    ///
    /// 预览暂停时播放头由宿主自己冻着，拖动进度条只能走这里：时钟一停引擎就会把自带的
    /// 暂停菜单画进预览区。另外 `Ending` 阶段的时间被钉在曲末、不再跟时钟走，所以往回拖
    /// 之前必须先把状态拉回 `Playing`，否则画面停在结束帧、什么都重画不出来。
    pub fn prepare_at(&mut self, tm: &TimeManager) {
        if !matches!(self.state, State::Playing) {
            self.state = State::Playing;
            self.res.alpha = 1.;
            self.first_in = false;
        }
        self.pause_rewind = PauseRewind {
            time: Some(tm.now()),
            duration: Some(REWIND_MUTE),
            dim: false,
        };
        self.res.disable_hit_fx = true;
        // 停顿或大幅跳转期间攒下的帧间隔不能留给特效，否则粒子会瞬移
        self.last_update_time = tm.real_time();
    }

    /// 编辑器预览宿主用的「只听声音」开关：把 BGM 对齐到 `time`，`playing` 决定之后是否出声。
    ///
    /// 不动时钟、不动场景状态。预览暂停时播放头由宿主自己冻住（web 那侧是虚拟时钟），
    /// 不能顺手 `tm.pause()` —— 那会让引擎把自带的暂停菜单（返回 / 重试 / 倍速）画进预览区。
    pub fn set_music_playing(&mut self, time: f64, playing: bool) -> Result<()> {
        self.music.seek_to(time.max(0.))?;
        if playing {
            self.music.play()?;
        } else {
            self.music.pause()?;
        }
        Ok(())
    }

    /// 编辑器预览宿主用的音量：音乐走混音器的 `set_amplifier`（当场换音量，不重建曲目），
    /// 音效只改 `config.volume_sfx` —— `Judge::play_sfx` 每次播放都读它，不用再推一遍。
    ///
    /// 两个参数都是 0~1，超出按边界夹住。谱面自带的 `volume_music` / `volume_sfx` 只是初值，
    /// 宿主调过之后以这里为准；倍速换曲目（`reset_music_speed!`）也会沿用新的 `volume_music`。
    pub fn set_volume(&mut self, music: f32, sfx: f32) {
        let music = music.clamp(0., 1.);
        self.res.config.volume_music = music;
        self.res.config.volume_sfx = sfx.clamp(0., 1.);
        let amplifier = music * if crate::ext::audio_silent() { 0. } else { 1. };
        self.music.set_amplifier(amplifier).ok();
    }

    /// 编辑器预览宿主用的热重载：原地换成新解析出来的谱面，不重建窗口、不重建场景。
    ///
    /// 与 `new` 里那套一致（判定重建、特效重建、命中音效重建、字体接回资源），
    /// 之后把谱面与判定一起退回到当前播放头 —— 否则新谱面从 0 开始、而时钟还在原地。
    /// `line_length` 不重算：它在构造时按谱面格式（Rpe 要 ×4000/宽/6）调过，重载同一张谱面不会改格式。
    pub fn reload_chart(&mut self, mut chart: Chart) -> Result<()> {
        let effects = std::mem::take(&mut chart.extra.global_effects);
        if self.res.config.fxaa {
            chart.extra.effects.push(Effect::new(0.0..f64::INFINITY, include_str!("fxaa.glsl"), Vec::new(), false).unwrap());
        }
        let offset = chart.offset + self.info_offset + self.res.config.offset;
        let music_length = self.res.music.length();
        // 谱面修改按「没有越界按键时」的区间终点算：`track_length` 可能已经被上一版谱面放宽过，
        // 拿它当长条延长的基准会越放越长。放宽本身交给 `track_length_with_note_tail`。
        let base_track_length = self.res.config.play_end_time.unwrap_or(music_length).min(music_length);
        let chart_mods = crate::core::chart_mod::Mods::from_config(&self.res.config);
        if !chart_mods.is_empty() {
            chart.apply_chart_mods(&chart_mods, self.res.aspect_ratio, base_track_length);
        }
        self.res.track_length =
            Self::track_length_with_note_tail(music_length, self.res.config.play_end_time, chart.last_note_time() + offset);
        let mut judge = Judge::new(&chart, self.res.info.berry_hold);
        let now = self.res.time;
        chart.rewind_to(now);
        judge.rewind_to(&chart, now);
        self.res.extra_sfxs.clear();
        chart.hitsounds.drain().for_each(|(name, clip)| {
            if let Ok(clip) = self.res.audio.create_sfx(clip, Some(BUFFER_SIZE)) {
                self.res.extra_sfxs.insert(name, clip);
            }
        });
        self.res.fonts = std::mem::take(&mut chart.fonts);
        self.exercise_range = offset + self.res.config.play_start_time..self.res.track_length;
        self.effects = effects;
        self.chart = chart;
        self.judge = judge;
        // 重新载入时把原生渲染状态一起换掉（换谱面 / 改配置后都会走到这里）。
        self.rizline = self.chart.rizline.take().map(crate::rizline::RizlineRender::new);
        self.bad_notes.clear();
        self.res.disable_hit_fx = true;
        Ok(())
    }

    /// 「雪降SP」特殊演出：全曲可判定音符的判定时刻（升序）。
    ///
    /// 伪装阶段的进度条要在两次判定之间连续推进、倒滚窗口要取揭开伪装处相邻两个音符的间隔，
    /// 所以整张谱面的时刻表一次收好（假音符不参与）。
    fn xuejiang_sp_note_times(chart: &Chart) -> Vec<f64> {
        let mut times = Vec::with_capacity(1024);
        for line in &chart.lines {
            for note in &line.notes {
                if !note.fake {
                    times.push(note.time);
                }
            }
        }
        times.sort_by(f64::total_cmp);
        times
    }

    /// 「雪降SP」特殊演出：一段双声道采样的 RMS
    fn xuejiang_sp_rms(frames: &[sasa::Frame]) -> f32 {
        let mut sum = 0f64;
        for it in frames {
            sum += (it.0 as f64) * (it.0 as f64) + (it.1 as f64) * (it.1 as f64);
        }
        ((sum / (frames.len() as f64 * 2.)).sqrt()) as f32
    }

    /// 「雪降SP」特殊演出：整首音乐的高响度分位值，用来把音量进度条归一化到 0~1。
    ///
    /// 按 100 ms 窗、50 ms 步长算 RMS 后取 `percentile` 分位：只有最响的几处能顶到满条，
    /// 其余段落按比例伸缩；分位取低了会让进度条长期贴在满格上，取高了则会一直很细。
    fn xuejiang_sp_volume_ref(music: &AudioClip, percentile: f32) -> f32 {
        let frames = music.frames();
        let sample_rate = music.sample_rate() as usize;
        if frames.is_empty() || sample_rate == 0 {
            return 1.;
        }
        let window = (sample_rate / 10).max(1);
        let hop = (sample_rate / 20).max(1);
        let mut windows = Vec::with_capacity(frames.len() / hop + 1);
        let mut start = 0;
        while start + window <= frames.len() {
            windows.push(Self::xuejiang_sp_rms(&frames[start..start + window]));
            start += hop;
        }
        if windows.is_empty() {
            return 1.;
        }
        windows.sort_by(f32::total_cmp);
        let index = ((windows.len() - 1) as f32 * percentile.clamp(0., 1.)) as usize;
        windows[index].max(1e-4)
    }

    /// 「雪降SP」特殊演出：音乐播放到 `time`（秒）附近 60 ms 的 RMS
    fn xuejiang_sp_loudness(music: &AudioClip, time: f64) -> f32 {
        let frames = music.frames();
        let sample_rate = music.sample_rate() as f64;
        if frames.is_empty() || sample_rate <= 0. {
            return 0.;
        }
        let center = (time * sample_rate).round() as i64;
        let half = (sample_rate * 0.03) as i64;
        let len = frames.len() as i64;
        let mut sum = 0f64;
        let mut count = 0u32;
        for index in (center - half).max(0)..(center + half + 1).min(len) {
            let frame = frames[index as usize];
            sum += (frame.0 as f64) * (frame.0 as f64) + (frame.1 as f64) * (frame.1 as f64);
            count += 1;
        }
        if count == 0 {
            return 0.;
        }
        ((sum / (count as f64 * 2.)).sqrt()) as f32
    }

    /// 「雪降SP」特殊演出：伪装阶段进度条的填充比例。
    ///
    /// 按音乐时间匀速走满：伪装成一张总长 `xuejiang_sp_fake_bar_seconds` 秒的谱面，
    /// 条自己一直往前流，与判定了几个键无关，不是打一个键跳一步。
    fn xuejiang_sp_fake_bar(&self) -> f32 {
        let seconds = self.res.config.xuejiang_sp_fake_bar_seconds.max(1e-3) as f64;
        ((self.res.time / seconds).clamp(0., 1.)) as f32
    }

    /// 「雪降SP」特殊演出：伪装阶段已经过去的音符数（按谱面位置，不看判定）。
    ///
    /// 演出跟着谱面走：拖进度条落到曲子中间时，伪装阶段的分数与揭开伪装的时机都跟从头播
    /// 一模一样。按判定连击数算做不到这点 —— 拖过去之后连击数是从零重新涨起来的。
    fn xuejiang_sp_notes_passed(&self) -> usize {
        let time = self.res.time;
        self.xuejiang_sp_note_times.partition_point(|it| *it <= time)
    }

    /// 「雪降SP」特殊演出：分数倒滚的时长（秒），0 表示直接跳到真实分数。
    ///
    /// 取揭开伪装处相邻两个音符的间隔（即两个 FLICK 到四连 HOLD 之间），
    /// 数字滚完正好接上真实的判定分数。
    fn xuejiang_sp_roll_window(&self, burst_combo: usize) -> f64 {
        let prev = burst_combo.checked_sub(1).and_then(|it| self.xuejiang_sp_note_times.get(it));
        let interval = match (prev, self.xuejiang_sp_note_times.get(burst_combo)) {
            (Some(&prev), Some(&next)) => next - prev,
            _ => 1.,
        };
        (interval * self.res.config.xuejiang_sp_roll_scale.clamp(0., 10.) as f64).max(0.)
    }

    /// 「雪降SP」特殊演出：连击数位置这一帧要显示的表情。
    ///
    /// 每轮都以判定时刻为锚点往前推算：提前 `lead_show` 秒开始展示、提前 `lead_roll` 秒开始滚动、
    /// 判定那一刻换成欢呼，欢呼一直持续到下一轮的展示（`period - lead_show`），
    /// 四轮走完就回到正常连击数。
    fn xuejiang_sp_face(&self) -> Option<XuejiangSpFace> {
        let config = &self.res.config;
        if config.xuejiang_sp_face_rounds == 0 {
            return None;
        }
        let period = config.xuejiang_sp_face_period.max(1e-3);
        let lead_show = config.xuejiang_sp_face_lead_show.clamp(0., period);
        let lead_roll = config.xuejiang_sp_face_lead_roll.clamp(0., lead_show);
        let offset = self.res.time - (config.xuejiang_sp_face_hit_start - lead_show);
        if offset < 0. {
            return None;
        }
        let index = (offset / period).floor();
        if index < 0. || index as u32 >= config.xuejiang_sp_face_rounds {
            return None;
        }
        let local = offset - index * period;
        Some(if local < lead_show - lead_roll {
            XuejiangSpFace::Show
        } else if local < lead_show {
            XuejiangSpFace::Roll
        } else {
            XuejiangSpFace::Hit
        })
    }

    /// 「报应SP」界面：把一段数字按资源包里的手绘数字贴图画出来。
    ///
    /// - `x` / `y` 是整串数字的锚点，`anchor` 的取值与文字绘制一致（1.0 表示右对齐 / 上对齐）
    /// - `height` 是单个数字的高度（界面单位），宽度按各自贴图的比例算
    /// - `gap` 是相邻两个数字之间额外留的间距
    /// - `right_to_left` 为真时从右往左排（实机上这串数字就是倒着写的）
    /// - 只画数字字符，其它字符直接跳过
    fn draw_digit_text(
        ui: &mut Ui,
        style: &DigitStyle,
        text: &str,
        x: f32,
        y: f32,
        anchor: (f32, f32),
        height: f32,
        gap: f32,
        squeeze: f32,
        right_to_left: bool,
        color: Color,
    ) {
        let width_of = |digit: usize| height * style.digits[digit].width() / style.digits[digit].height() * squeeze;
        let digits: Vec<usize> = text.chars().filter_map(|ch| ch.to_digit(10)).map(|it| it as usize).collect();
        let gap = gap.max(0.);
        let mut total = 0.;
        for digit in &digits {
            total += width_of(*digit);
        }
        total += gap * digits.len().saturating_sub(1) as f32;
        let left = x - total * anchor.0;
        let cy = y - height * anchor.1;
        let mut offset = 0.;
        for digit in digits {
            let width = width_of(digit);
            // 倒着写：串首那个数字落在整串的最右边，其余依次向左排
            let gx = match right_to_left {
                true => left + total - offset - width,
                false => left + offset,
            };
            let rect = Rect::new(gx, cy, width, height);
            ui.fill_rect(rect, (*style.digits[digit], rect, ScaleType::Fit, color));
            offset += width + gap;
        }
    }

    /// 「雪降SP」特殊演出这一帧要显示什么；没开这个模式就返回 `None`（一切按正常谱面画）。
    ///
    /// 三个阶段（切点看谱面位置，不看判定）：
    /// - 揭开伪装的 COMBO 之前：分数按伪装音符数折算，难度文本伪装成低难度，
    ///   进度条按音乐时间连续走到 1；
    /// - 揭开伪装那一帧起：难度文本换成另一个，并在倒滚窗口内把分数从伪装值滚回真实判定分数；
    /// - 之后：分数用真实判定分数，进度条改按音乐响度伸缩。
    ///
    /// 切点用「已经过去的音符数」而不是连击数：拖进度条之后判定是从当前位置重新算的，
    /// 连击数不等于谱面走到哪儿，演出就会错位（要再攒够 240 个音符才揭开伪装）。
    fn xuejiang_sp_frame(&mut self) -> Option<XuejiangSpFrame> {
        if !self.res.config.xuejiang_sp_mode {
            return None;
        }
        let face = self.xuejiang_sp_face();
        let total = self.res.info.score_total as f64;
        let fake_notes = self.res.config.xuejiang_sp_fake_notes.max(1.);
        let burst_combo = self.res.config.xuejiang_sp_burst_combo as usize;
        let passed = self.xuejiang_sp_notes_passed();
        if passed < burst_combo {
            let score = (passed as f64 / fake_notes * total).round() as u32;
            let bar = self.xuejiang_sp_fake_bar();
            return Some(XuejiangSpFrame {
                fake_diff: true,
                score: Some(score),
                bar,
                face,
            });
        }

        let now = self.res.time;
        // 揭开伪装的时刻取第 `burst_combo` 个音符的时刻，而不是「这一帧才看见 COMBO 达标」：
        // 拖进度条落到倒滚窗口外面时，数字也要已经滚完，不能整段错位。
        let burst = self
            .xuejiang_sp_note_times
            .get(burst_combo.saturating_sub(1))
            .copied()
            .unwrap_or(now);
        if !self.xuejiang_sp_revealed {
            self.xuejiang_sp_revealed = true;
            // 音量条从伪装进度的当前位置起步，免得揭开伪装那一帧凭空缩回当前音量
            let bar = self.xuejiang_sp_fake_bar();
            self.xuejiang_sp_volume = bar;
            self.xuejiang_sp_volume_time = now;
        }
        let window = self.xuejiang_sp_roll_window(burst_combo);
        let real = self.judge.score() / 1_000_000. * total;
        let score = if window > 0. && now < burst + window {
            let p = ((now - burst) / window).clamp(0., 1.);
            // 先快后缓：数字一路滚下来，正好在下一个音符判定时落到真实分数
            let p = 1. - (1. - p) * (1. - p);
            let start = burst_combo as f64 / fake_notes * total;
            Some((start + (real - start) * p).max(0.).round() as u32)
        } else {
            None
        };

        // 音频播放位置：res.time 是游戏时间，音乐按谱面 offset 提前或延后
        let audio_time = now + self.chart.offset + self.info_offset + self.res.config.offset;
        let loudness = Self::xuejiang_sp_loudness(&self.res.music, audio_time) / self.xuejiang_sp_volume_ref;
        // 响度按指数放大：线性响度的条会长年贴在 0.8 以上，像根没在动的横条
        let target = loudness.clamp(0., 1.).powf(self.res.config.xuejiang_sp_volume_gamma.max(0.01));
        let dt = (now - self.xuejiang_sp_volume_time).clamp(0., 0.2) as f32;
        self.xuejiang_sp_volume_time = now;
        // 指数趋近：时间常数越大越跟手慢，与帧率无关
        let k = 1. - (-dt / self.res.config.xuejiang_sp_volume_smooth.max(1e-3)).exp();
        self.xuejiang_sp_volume += (target - self.xuejiang_sp_volume) * k;
        let bar = self.xuejiang_sp_volume.clamp(0., 1.);
        Some(XuejiangSpFrame {
            fake_diff: false,
            score,
            bar,
            face,
        })
    }

    fn touch_scale(&self) -> f32 {
        (screen_width() / screen_height()) / self.res.aspect_ratio
    }

    /// 用 Milthm 字体画一行字；`size` 与坐标都是引擎的 UI 单位。
    ///
    /// `font` 是 `Resource` 里的可选画笔（开关关闭或字体缺失时是 `None`），此时退回默认字体。
    fn milthm_text(
        ui: &mut Ui,
        font: &RefCell<Option<TextPainter>>,
        text: &str,
        x: f32,
        y: f32,
        anchor: (f32, f32),
        size: f32,
        color: Color,
        max_width: Option<f32>,
    ) -> Rect {
        let mut font = font.borrow_mut();
        let mut draw = ui.text(text).pos(x, y).anchor(anchor.0, anchor.1).size(size).color(color);
        if let Some(max_width) = max_width {
            draw = draw.max_width(max_width);
        }
        draw.draw_with_font(font.as_mut())
    }

    /// 一段 [`MILTHM_HUD_ANIM`] 秒线性过渡的当前值：`(起点值, 目标值, 起滚时刻)`。
    ///
    /// 目标值一变就从「当前显示到哪儿」接着滚（调用方负责换上新起点），所以快速连击时数字
    /// 追着分数跑、不会跳。
    fn anim_value(anim: (f64, f64, f64), now: f64) -> f64 {
        let t = ((now - anim.2) / MILTHM_HUD_ANIM).clamp(0., 1.);
        anim.0 + (anim.1 - anim.0) * t
    }

    /// Milthm 连击数字的弹跳缩放：值一变就重启一段 [`MILTHM_HUD_ANIM`] 秒的
    /// `1 + 0.07·sin(πt)`（起手放大 7%，落到原大）。`(上次连击值, 起跳时刻)` 由调用方持有。
    fn combo_scale(anim: &mut (u32, f64), combo: u32, now: f64) -> f32 {
        if anim.0 != combo {
            *anim = (combo, now);
        }
        let t = ((now - anim.1) / MILTHM_HUD_ANIM).clamp(0., 1.);
        1. + 0.07 * (t * std::f64::consts::PI).sin() as f32
    }

    /// 「Milthm UI」的游玩 HUD。
    ///
    /// 坐标与字号都照 Milthm 1920×1080 的界面清单（`MilCalculatedFrame` 里那些
    /// `Vec2(屏宽) * Vec2{rx, ry}`：两轴都按**宽度**折合，所以 1 单位 = 1 像素当宽 1920）。
    /// 这里 1 单位 = 540 设计像素，y=-1 是屏幕上沿（与默认界面同一套 UI 相机），`fade` 与默认
    /// 界面一致，开场/结束整体上下滑动；字号按 `0.04 * size * 画面高` 换算，1080p 下 1 个 size
    /// 单位 = 43.2 像素。
    fn draw_milthm_ui(
        ui: &mut Ui,
        chart: &Chart,
        judge: &Judge,
        res: &Resource,
        p: f32,
        alpha: f32,
        progress: f32,
        now: f64,
        score_anim: &mut (f64, f64, f64),
        combo_anim: &mut (u32, f64),
    ) {
        let aspect = res.aspect_ratio;
        let fade = (1. - p) * 0.4;
        let px = |v: f32| v / 540.;
        let x_left = |v: f32| -aspect + px(v);
        let x_right = |v: f32| aspect - px(1920. - v);
        let y_top = |v: f32| -1. + px(v) - fade;
        let font = |v: f32| v / 43.2;

        // 顶部细条：Milthm 的 Pro 是一张横向渐隐的白色贴图（128×2，贴图自带渐隐），
        // 贴在最上沿、高 9 像素，按谱面进度截宽。进度条关闭时整条不画，与默认界面的开关语义一致。
        if res.config.render_ui_bar && progress > 0. {
            let y = y_top(0.);
            let rect = Rect::new(-aspect, y, 2. * aspect * progress, px(9.));
            chart.with_element(ui, res, UIElement::Bar, Some((-aspect, y)), Some((-aspect, y)), |ui, color| {
                let c = Color { a: color.a * alpha, ..color };
                match res.milthm_pro.as_ref() {
                    Some(pro) => ui.fill_rect(rect, (**pro, rect, ScaleType::Fit, c)),
                    // 包里没有这张贴图时退成一条纯白细条，位置与高度不变
                    None => ui.fill_rect(rect, c),
                }
            });
        }

        // 暂停键：Milthm 是白色圆底加两条镂空竖杠，78 像素见方、整体 67% 不透明。
        if res.config.render_ui_pause {
            let cx = x_left(95.);
            let cy = y_top(94.);
            let s = px(78.);
            let rect = Rect::new(cx - s / 2., cy - s / 2., s, s);
            chart.with_element(ui, res, UIElement::Pause, Some((cx, cy)), Some((cx, cy)), |ui, color| {
                let c = Color { a: color.a * alpha * 0.67, ..color };
                match res.milthm_pause.as_ref() {
                    Some(pause) => ui.fill_rect(rect, (**pause, rect, ScaleType::Fit, c)),
                    // 包里没有这张贴图时画两根纯白竖杠，位置与粗细照 Milthm 的镂空尺寸
                    None => {
                        let bar = s * 0.15;
                        let h = s * 0.46;
                        ui.fill_rect(Rect::new(cx - s * 0.19 - bar / 2., cy - h / 2., bar, h), c);
                        ui.fill_rect(Rect::new(cx + s * 0.19 - bar / 2., cy - h / 2., bar, h), c);
                    }
                }
            });
        }

        // 曲名与难度：左上角两行，都带一层柔边投影（不是描边）。
        if res.config.render_ui_name {
            let x = x_left(191.);
            let y = y_top(76.26);
            let width = px(536.9);
            chart.with_element(ui, res, UIElement::Name, Some((x, y)), Some((x, y)), |ui, color| {
                let c = Color { a: color.a * alpha, ..color };
                let shadow = Color::new(0., 0., 0., c.a * 0.5);
                Self::milthm_text(ui, &res.milthm_font, &res.info.name, x + 0.002, y + 0.002, (0., 0.5), font(38.66), shadow, Some(width));
                Self::milthm_text(ui, &res.milthm_font, &res.info.name, x, y, (0., 0.5), font(38.66), c, Some(width));
            });
        }
        if res.config.render_ui_difficulty {
            // 与默认界面一致：判定线绑了 Level 就显示含难度名的完整文本，否则显示缩写。
            let level = chart.has_element(UIElement::Level);
            let text = if level || res.config.render_ui_level { &res.info.difficulty } else { &res.info.diff };
            let x = x_left(191.);
            let y = y_top(116.08);
            let width = px(536.5);
            let element = if level { UIElement::Level } else { UIElement::Dif };
            chart.with_element(ui, res, element, Some((x, y)), Some((x, y)), |ui, color| {
                // Milthm 的难度行是同一份白色的 75% 不透明
                let c = Color { a: color.a * alpha * 0.75, ..color };
                let shadow = Color::new(0., 0., 0., c.a * 0.5);
                Self::milthm_text(ui, &res.milthm_font, text, x + 0.002, y + 0.002, (0., 0.5), font(29.08), shadow, Some(width));
                Self::milthm_text(ui, &res.milthm_font, text, x, y, (0., 0.5), font(29.08), c, Some(width));
            });
        }

        // 连击：数字在上、标题在下，都是白色。标题取「连击文本」那个配置（默认 AUTOPLAY；
        // 渲染侧遇到哨兵值或超长文本也换成 AUTOPLAY），取法与默认界面一致。
        // 数字每次变化都按 Milthm 的 `comboScaleAnim` 弹一下（1 → 1.07 → 1）。
        if res.config.render_ui_combo {
            let combo_value = judge.combo();
            let combo = match combo_value {
                0 => "0".to_string(),
                n if res.config.roman => Self::int_to_roman(n),
                n if res.config.chinese => Self::int_to_chinese(n),
                n => n.to_string(),
            };
            // 标题取法与默认界面一致：哨兵值画 COMBO；游玩时真开 AUTOPLAY 才换字，
            // 渲染侧把「冒充 COMBO」或超长文本换成 AUTOPLAY；其余照抄用户文本。
            let autoplay_label = if cfg!(feature = "play") {
                res.config.autoplay()
            } else {
                validate_combo(&res.config.combo) || res.config.combo.len() > 50
            };
            let label = if res.config.combo == "debug.uncovertext.autoplay" {
                "COMBO"
            } else if autoplay_label {
                "AUTOPLAY"
            } else {
                res.config.combo.as_str()
            };
            let scale = Self::combo_scale(combo_anim, combo_value, now);
            let cx = x_left(960.);
            let cy = y_top(130.);
            let tx = x_left(960.);
            let ty = y_top(69.);
            chart.with_element(ui, res, UIElement::ComboNumber, Some((cx, cy)), Some((cx, cy)), |ui, color| {
                let c = Color { a: color.a * alpha, ..color };
                Self::milthm_text(ui, &res.milthm_font, &combo, cx, cy, (0.5, 0.5), font(50.56 * scale), c, Some(px(400.)));
                Self::milthm_text(ui, &res.milthm_font, label, tx, ty, (0.5, 0.5), font(38.66), c, Some(px(400.)));
            });
        }

        // 分数与准确率：右上角右对齐。分数补到 7 位（Milthm 是 `{:07}`），并按 Milthm 的
        // `scoreAnim` 滚动过去：值一变就重启一段 0.15 秒的线性过渡；准确率固定两位小数。
        if res.config.render_ui_score {
            let value = (judge.score() / 1_000_000. * res.info.score_total as f64).round() as u32;
            // 「谱面倒放」：分数改成扣分 —— 从满分开始往下扣，全 Perfect 就一路扣到 0。
            let value = if res.config.reverse { res.info.score_total.saturating_sub(value) } else { value };
            let target = value as f64;
            // 目标值变了就从「当前显示到哪儿」接着滚，快速连击时分数不会跳
            if (target - score_anim.1).abs() > 0.5 {
                *score_anim = (Self::anim_value(*score_anim, now), target, now);
            }
            let shown = Self::anim_value(*score_anim, now).round() as u32;
            let score = if res.config.roman {
                Self::int_to_roman(shown)
            } else if res.config.chinese {
                Self::int_to_chinese(shown)
            } else {
                // Milthm 定死 7 位；谱面总分位数更多时按它的位数补，免得数字被截掉
                let width = res.info.score_total.to_string().len().max(7);
                format!("{:0>width$}", shown, width = width)
            };
            let sx = x_right(1872.46);
            let sy = y_top(76.);
            let ax = x_right(1872.46);
            let ay = y_top(128.34);
            chart.with_element(ui, res, UIElement::Score, Some((sx, sy)), Some((sx, sy)), |ui, color| {
                Self::milthm_text(ui, &res.milthm_font, &score, sx, sy, (1., 0.5), font(51.52), Color { a: color.a * alpha, ..color }, Some(px(360.)));
                let acc = format!("{:.2}%", judge.real_time_accuracy() * 100.);
                Self::milthm_text(ui, &res.milthm_font, &acc, ax, ay, (1., 0.5), font(38.66), Color { a: color.a * alpha * 0.75, ..color }, Some(px(336.)));
            });
        }
    }

    fn ui(&mut self, ui: &mut Ui, tm: &mut TimeManager) -> Result<()> {
        let time = tm.now();
        let p = match self.state {
            State::Starting => {
                if time <= Self::BEFORE_TIME {
                    1. - (1. - time / Self::BEFORE_TIME).clamp(0., 1.).powi(3) as f32
                } else {
                    1.
                }
            }
            State::BeforeMusic => 1.,
            State::Playing => 1.,
            State::Ending => {
                let t = time - self.res.track_length - WAIT_TIME;
                1. - (t / (Self::WAIT_AFTER_TIME)).clamp(0., 1.).powi(2) as f32
            }
        };
        let c = Color::new(1., 1., 1., self.res.alpha);
        // 「雪降SP」特殊演出这一帧的伪装值；必须在借用 `res` 之前算好（它要读 `res` 和 `judge`）
        let xuejiang_sp = self.xuejiang_sp_frame();
        let res = &mut self.res;
        // 「报应SP」界面的手绘贴图；模式没开或资源包里没有这批文件时为 None，回退到普通文字
        let baoying = res.res_pack.digit_style.clone().filter(|_| res.config.baoying_sp_mode);
        let aspect_ratio = res.aspect_ratio;
        let screen_aspect = screen_aspect();
        let scale_ratio = 1.777777;
        let top: f32 = -1.;
        let eps: f32 = 2e-2;
        let margin = 0.0425 * scale_ratio;
        let pause_w = 0.011 * scale_ratio;
        let pause_h = pause_w * 3.5;
        // 常驻的暂停小按钮：默认界面保持 Phira 原来的位置（左上角、分数下面），
        // Milthm UI按它的界面清单放在 (95,94)（设计像素）。
        // 这个不能动：右下角那套是「暂停界面」的菜单按钮，和它无关。
        let pause_center = if res.config.render_ui_milthm {
            Point::new(-aspect_ratio + 95. / 540., -1. + 94. / 540. - (1. - p) * 0.4)
        } else {
            Point::new(-aspect_ratio + 0.0525 * scale_ratio, top + eps * 3.6454 - (1. - p) * 0.4 + pause_h / 2.)
        };
        // 点击判定范围：Milthm 的按钮画得更大（76.8 设计像素），半径跟着放大
        let pause_radius = if res.config.render_ui_milthm { 40. / 540. } else { 0.05 };
        if res.config.interactive
            && !tm.paused()
            && self.pause_rewind.time.is_none()
            && matches!(self.state, State::Playing)
            && Judge::get_touches(res.config.chart_ratio, res.config.render_scale_factor()).iter().any(|touch| {
                touch.phase == TouchPhase::Started && {
                    let p = touch.position;
                    let p = Point::new(p.x * screen_aspect, p.y * screen_aspect);
                    (pause_center - p).norm() < pause_radius
                }
            })
        {
            let t = tm.now() as f32;
            if t - self.pause_first_time > PAUSE_CLICK_INTERVAL && res.config.double_click_to_pause {
                self.pause_first_time = t;
            } else {
                self.pause_first_time = f32::NEG_INFINITY;
                if !self.music.paused() {
                    self.music.pause()?;
                }
                tm.pause();
            }
        }
        if tm.now() as f32 - self.pause_first_time <= PAUSE_CLICK_INTERVAL {
            ui.fill_circle(pause_center.x, pause_center.y, 0.05 * scale_ratio, Color::new(1., 1., 1., 0.5));
        }

        // 「Rizline 谱面」的原生画面：分数、连击、曲名、难度这些 HUD 由 `rizline` 模块按 Rizline
        // 的排版画，DPS 这套不再叠上去。开了「Phi 样式」时 HUD 换回 DPS 的，照旧往下画。
        if self.rizline.is_some() && !res.config.rizline_phi_style {
            return Ok(());
        }

        // 「Milthm UI」整套重画：只换游玩 HUD，不碰判定线、按键皮肤与结算。
        if res.config.render_ui_milthm {
            let offset = self.chart.offset + self.info_offset + res.config.offset;
            let range = self.exercise_range.start..self.exercise_range.end;
            let progress = ((res.time - range.start + offset) / (range.end - range.start)).clamp(0., 1.) as f32;
            // 「谱面倒放」：进度条倒着走
            let progress = if res.config.reverse { 1. - progress } else { progress };
            Self::draw_milthm_ui(
                ui,
                &self.chart,
                &self.judge,
                res,
                p,
                c.a,
                progress,
                time,
                &mut self.milthm_score_anim,
                &mut self.milthm_combo_anim,
            );
            return Ok(());
        }

        let score_value = match xuejiang_sp.and_then(|it| it.score) {
            Some(score) => score,
            None => (self.judge.score() / 1_000_000. * res.info.score_total as f64).round() as u32,
        };
        // 「谱面倒放」：分数改成扣分 —— 从满分开始往下扣，全 Perfect 就一路扣到 0。
        let score_value = if res.config.reverse { res.info.score_total.saturating_sub(score_value) } else { score_value };
        let score = if res.config.roman {
            Self::int_to_roman(score_value)
        } else if res.config.chinese {
            Self::int_to_chinese(score_value)
        }
        else {
            let width = res.info.score_total.to_string().len();
            format!("{:0>width$}", score_value, width = width)
        };
        let score_top = top + eps * 2.8125 - (1. - p) * 0.4;
        let score_right = aspect_ratio - margin + 0.001;
        ui.text("AA").color(Color::new(0., 0., 0., 0.)).draw(); //Fix first text disappear
        let mut text_size = 0.71 * scale_ratio;
        let mut text = ui.text(&score).size(text_size);
        let max_width = 0.55 * aspect_ratio;
        let text_width = text.measure().w;
        if text_width > max_width {
            text_size *= max_width / text_width
        }
        self.chart.with_element(ui, res, UIElement::Score, Some((score_right, score_top)), Some((score_right, score_top)), |ui, color| {
            if res.config.render_ui_score {
                match &baoying {
                    // 「报应SP」：分数用资源包里的手绘数字贴图，位数与文字版本一致（按总分位数补零）
                    Some(style) => {
                        let width = res.info.score_total.to_string().len();
                        let text = format!("{:0>width$}", score_value, width = width);
                        Self::draw_digit_text(
                            ui,
                            style,
                            &text,
                            score_right + res.config.baoying_sp_score_offset_x * scale_ratio,
                            score_top + res.config.baoying_sp_score_offset_y * scale_ratio,
                            (1., 0.),
                            res.config.baoying_sp_score_height * scale_ratio,
                            res.config.baoying_sp_score_gap * scale_ratio,
                            res.config.baoying_sp_score_squeeze,
                            res.config.baoying_sp_digits_rtl,
                            Color { a: color.a * c.a, ..color },
                        );
                    }
                    None => {
                        ui.text(score)
                            .pos(score_right, score_top)
                            .anchor(1., 0.)
                            .size(text_size)
                            .color(Color { a: color.a * c.a, ..color })
                            .draw();
                    }
                }
            }
            if res.config.show_acc {
                ui.text(format!("{:05.2}%", self.judge.real_time_accuracy() * 100.))
                    .pos(aspect_ratio - margin, top + eps * 2.2 - (1. - p) * 0.4 + 0.07 + 0.05)
                    .anchor(1., 0.)
                    .size(0.4 * scale_ratio)
                    .color(Color { a: color.a * c.a * 0.7, ..color })
                    .draw();
            }
        });
        if res.config.render_ui_pause {
            self.chart.with_element(ui, res, UIElement::Pause, Some((pause_center.x - pause_w * 1.5, pause_center.y - pause_h * 0.5)), Some((pause_center.x - pause_w * 1.5, pause_center.y - pause_h * 0.5)), |ui, color| {
                let c = Color { a: color.a * c.a, ..color };
                // 「报应SP」：左上角原本的暂停图标换成手写的 WOW!（这个位置在实机上是这张图）
                if let Some(style) = &baoying {
                    let x = pause_center.x - pause_w * 0.5 + res.config.baoying_sp_wow_offset_x * scale_ratio;
                    let y = pause_center.y - pause_h * 0.5 + res.config.baoying_sp_wow_offset_y * scale_ratio;
                    let h = res.config.baoying_sp_wow_height * scale_ratio;
                    let w = h * style.wow.width() / style.wow.height();
                    let rect = Rect::new(x, y - h * 0.3, w, h);
                    ui.fill_rect(rect, (*style.wow, rect, ScaleType::Fit, c));
                    return;
                }
                let mut r = Rect::new(pause_center.x - pause_w / 2., pause_center.y - pause_h / 2., pause_w, pause_h);
                //let ct = pause_center.coords;
                
                r.x -= pause_w;
                ui.fill_rect(r, c);
                r.x += pause_w * 2.;
                ui.fill_rect(r, c);
            });
        }
        // 「雪降SP」特殊演出：这几轮把连击数换成表情，表情不受「显示连击数」开关影响
        let face = xuejiang_sp.and_then(|it| it.face);
        if (self.judge.combo() >= 3 && res.config.render_ui_combo) || face.is_some() {
            if let Some(style) = &baoying {
                // 「报应SP」：连击数用手绘数字贴图，下面那行字也换成资源包里的贴图。
                // 数字与标签画在同一个 ComboNumber 闭包里，这样两者共用同一份判定线变换
                let combo_number = self.judge.combo();
                let combo_y = top + eps * 5.4 - (1. - p) * 0.4;
                let combo_x = res.config.baoying_sp_combo_offset_x * scale_ratio;
                let combo_y = combo_y + res.config.baoying_sp_combo_offset_y * scale_ratio;
                let digit_h = res.config.baoying_sp_combo_height * scale_ratio;
                let label_h = res.config.baoying_sp_combo_label_height * scale_ratio;
                self.chart.with_element(ui, res, UIElement::ComboNumber, Some((combo_x, combo_y)), Some((combo_x, combo_y)), |ui, color| {
                    let color = Color { a: color.a * c.a, ..color };
                    Self::draw_digit_text(
                        ui,
                        style,
                        &combo_number.to_string(),
                        combo_x,
                        combo_y,
                        (0.5, 0.5),
                        digit_h,
                        res.config.baoying_sp_combo_gap * scale_ratio,
                        res.config.baoying_sp_combo_squeeze,
                        res.config.baoying_sp_digits_rtl,
                        color,
                    );
                    let label_w = label_h * style.combo.width() / style.combo.height();
                    let label_y = combo_y + digit_h * 0.5 + res.config.baoying_sp_combo_label_offset * scale_ratio;
                    let label_x = (combo_x - label_w / 2.) + res.config.baoying_sp_combo_label_offset_x * scale_ratio;
                    let rect = Rect::new(label_x, label_y, label_w, label_h);
                    ui.fill_rect(rect, (*style.combo, rect, ScaleType::Fit, color));
                });
            } else {
                let combo = match face {
                    Some(XuejiangSpFace::Show) => res.config.xuejiang_sp_face_text_show.clone(),
                    Some(XuejiangSpFace::Roll) => res.config.xuejiang_sp_face_text_roll.clone(),
                    Some(XuejiangSpFace::Hit) => res.config.xuejiang_sp_face_text_hit.clone(),
                    None => {
                        if res.config.roman {
                            Self::int_to_roman(self.judge.combo())
                        } else if res.config.chinese {
                            Self::int_to_chinese(self.judge.combo())
                        } else {
                            self.judge.combo().to_string()
                        }
                    }
                };
                let mut text_size = 0.98 * scale_ratio;
                let max_width = 0.55 * aspect_ratio;
                let mut text = ui.text(&combo)
                    .size(text_size)
                    .color(Color::new(0., 0., 0., 0.));
                let ct = text.measure().center();
                let text_width = text.measure().w;
                if text_width > max_width {
                    text_size *= max_width / text_width
                }
                let combo_y = top + eps * 1.55 - (1. - p) * 0.4 + ct.y;
                let btm = text.anchor(0.5, 0.5).pos(0., combo_y).draw().bottom() + 0.015;
                self.chart.with_element(ui, res, UIElement::ComboNumber, Some((0., combo_y)), Some((0., combo_y)), |ui, color| {
                    ui.text(&combo)
                        .pos(0., combo_y)
                        .anchor(0.5, 0.5)
                        .color(Color { a: color.a * c.a, ..color })
                        .size(text_size)
                        .multiline()
                        .draw();
                });
                let mut text = ui.text(&res.config.combo).size(0.34 * scale_ratio);
                let ct = text.measure().center();
                self.chart.with_element(ui, res, UIElement::Combo, Some((0., btm + ct.y)), Some((0., btm + ct.y)), |ui, color| {
                    if res.config.combo == "debug.uncovertext.autoplay" {
                        draw_text_aligned(ui, "COMBO", 0., btm + ct.y, (0.5, 0.5), 0.34 * scale_ratio, Color { a: color.a * c.a, ..color });
                        return;
                    }
                    // 游玩（`play` 特性）只在真开 AUTOPLAY 时才换字；
                    // 渲染侧（DPR 不带 `play`）才把「冒充 COMBO」或超长的文本换成 AUTOPLAY。
                    let autoplay_label = if cfg!(feature = "play") {
                        res.config.autoplay()
                    } else {
                        validate_combo(&res.config.combo) || res.config.combo.len() > 50
                    };
                    if autoplay_label {
                        draw_text_aligned(ui, "AUTOPLAY", 0., btm + ct.y, (0.5, 0.5), 0.34 * scale_ratio, Color { a: color.a * c.a, ..color });
                        return;
                    }
                    draw_text_aligned_opt_width(ui, &res.config.combo, 0., btm + ct.y, (0.5, 0.5), 0.34 * scale_ratio, Color { a: color.a * c.a, ..color }, 0.55 * aspect_ratio);
                });
            }
        }
        let lf = -aspect_ratio + margin;
        let bt = -top - eps * 3.5 + (1. - p) * 0.4;
        #[cfg(feature = "play")]
        if res.config.health_mode.is_some() && matches!(self.mode, GameMode::Normal | GameMode::NoRetry | GameMode::View) {
            let w = aspect_ratio * 0.05;
            let y = -top - eps * 9.;
            let h = top * 2. + eps * 23.;
            let dh = res.health.state.now_health / res.health.config.max_health * h;
            ui.fill_rect(
                Rect::new(lf, y, w, h),
                Color::new(0.4, 0.4, 0.4, c.a),
            );
            ui.fill_rect(
                Rect::new(lf, y, w, dh),
                Color::new(0.6, 0.6, 0.6, c.a),
            );
            draw_text_aligned_opt_width(ui, &format!("{:.0}", &res.health.state.now_health), lf + w * 0.5, y + dh - 0.01, (0.5, 1.), 0.4 * scale_ratio, semi_white(0.8 * c.a), 0.9 * aspect_ratio);
        }
        if res.config.render_ui_name {
            self.chart.with_element(ui, res, UIElement::Name, Some((lf, bt)), Some((lf, bt)), |ui, color| {
                match &baoying {
                    // 「报应SP」：曲名换成资源包里的手绘 logo
                    Some(style) => {
                        let h = res.config.baoying_sp_title_height * scale_ratio;
                        let w = h * style.title.width() / style.title.height();
                        let dx = res.config.baoying_sp_title_offset_x * scale_ratio;
                        let dy = res.config.baoying_sp_title_offset_y * scale_ratio;
                        let rect = Rect::new(lf + dx, bt - h + dy, w, h);
                        ui.fill_rect(rect, (*style.title, rect, ScaleType::Fit, Color { a: color.a * c.a, ..color }));
                    }
                    None => {
                        draw_text_aligned_opt_width(ui, &res.info.name, lf, bt, (0., 1.), 0.505 * scale_ratio, Color { a: color.a * c.a, ..color }, 0.9 * aspect_ratio);
                    }
                }
            });
        }
        // 「雪降SP」特殊演出自己会提供难度文本，所以模式下即使关掉了难度显示也照画
        if res.config.render_ui_difficulty || xuejiang_sp.is_some() {
            // rpe-next 把这一格叫 `level`、画的是完整难度文本（"IN Lv.16"）；官方叫 `dif`，
            // 文本由 `render_ui_level` 决定用完整版还是只留难度名。两者占同一格，绑了哪个画哪个。
            let level_bound = self.chart.has_element(UIElement::Level);
            let element = if level_bound { UIElement::Level } else { UIElement::Dif };
            let diff_text = match xuejiang_sp {
                Some(it) => match it.fake_diff {
                    true => res.config.xuejiang_sp_diff_fake.as_str(),
                    false => res.config.xuejiang_sp_diff_real.as_str(),
                },
                None => {
                    if level_bound || res.config.render_ui_level {
                        res.info.difficulty.as_str()
                    } else {
                        res.info.diff.as_str()
                    }
                }
            };
            self.chart.with_element(ui, res, element, Some((-lf, bt)), Some((-lf, bt)), |ui, color| {
                match &baoying {
                    // 「报应SP」：难度换成「SP  LV.?」的手绘贴图，从右往左排
                    Some(style) => {
                        let h = res.config.baoying_sp_diff_height * scale_ratio;
                        let squeeze = res.config.baoying_sp_diff_squeeze;
                        let gap_sp_lv = res.config.baoying_sp_diff_gap_sp_lv * scale_ratio;
                        let gap_lv_question = res.config.baoying_sp_diff_gap_lv_question * scale_ratio;
                        let sp_w = h * style.sp.width() / style.sp.height() * squeeze;
                        let lv_w = h * style.lv.width() / style.lv.height() * squeeze;
                        let question_w = h * style.question.width() / style.question.height() * squeeze;
                        let y = bt - h + res.config.baoying_sp_diff_offset_y * scale_ratio;
                        let x = -lf - (sp_w + gap_sp_lv + lv_w + gap_lv_question + question_w)
                            + res.config.baoying_sp_diff_offset_x * scale_ratio;
                        let color = Color { a: color.a * c.a, ..color };
                        let sp = Rect::new(x, y, sp_w, h);
                        let lv = Rect::new(sp.right() + gap_sp_lv, y, lv_w, h);
                        let question = Rect::new(lv.right() + gap_lv_question, y, question_w, h);
                        ui.fill_rect(sp, (*style.sp, sp, ScaleType::Fit, color));
                        ui.fill_rect(lv, (*style.lv, lv, ScaleType::Fit, color));
                        ui.fill_rect(question, (*style.question, question, ScaleType::Fit, color));
                    }
                    None => {
                        draw_text_aligned_opt_width(ui, diff_text, -lf, bt, (1., 1.), 0.505 * scale_ratio, Color { a: color.a * c.a, ..color }, 0.9 * aspect_ratio);
                    }
                }
            });
        }
        if !res.config.watermark.is_empty() {
            draw_text_aligned_opt_width(ui, &res.config.watermark, 0., -top * 0.98 + (1. - p) * 0.4, (0.5, 1.), 0.25 * scale_ratio, semi_white(0.5 * c.a), 2.0 * aspect_ratio);
            if res.config.chart_ratio <= 0.95 {
                draw_text_aligned_opt_width(ui, &res.config.watermark, 0., (-top * 0.98 + (1. - p) * 0.4) / res.config.chart_ratio, (0.5, 1.), 0.25 * scale_ratio / res.config.chart_ratio, semi_white(0.5 * c.a), 2.0 * aspect_ratio);
            }
        };
        let hw = 0.003;
        let height = eps * 1.0;
        let offset = self.chart.offset + self.info_offset + res.config.offset;
        let dest = match xuejiang_sp {
            // 「雪降SP」特殊演出：进度条不再表示谱面进度，改按音乐响度伸缩
            Some(it) => aspect_ratio * 2. * it.bar,
            None => {
                let dest = (res.time - self.exercise_range.start + offset) / (self.exercise_range.end - self.exercise_range.start);
                let dest = (aspect_ratio * 2. * dest as f32).max(0.).min(aspect_ratio * 2.);
                // 「谱面倒放」：进度条倒着走 —— 从右往左退，和倒放的谱面同一个方向。
                if res.config.reverse {
                    aspect_ratio * 2. - dest
                } else {
                    dest
                }
            }
        };
        // 同上：模式下的进度条是演出的一部分，关掉也照画
        if res.config.render_ui_bar || xuejiang_sp.is_some() {
            self.chart.with_element_transform(ui, res, UIElement::Bar, Some((-aspect_ratio, top + height / 2.)), Some((-aspect_ratio, top + height / 2.)), |ui, color, transform| {
                ui.fill_rect(
                    Rect::new(-aspect_ratio, top, dest, height),
                    Color{ a: color.a * c.a, ..color },
                );
                if let Some(head) = transform.rigid_at(-aspect_ratio + dest, top + height / 2.) {
                    ui.with(head, |ui| {
                        ui.fill_rect(Rect::new(-hw, -height / 2., hw * 2., height), Color::new(0.95, 0.95, 0.95, color.a * c.a));
                    });
                }
            });
        }
        Ok(())
    }

    fn render_debug_ui(&self, ui: &mut Ui) {
        let res = &self.res;
        let aspect_ratio = res.aspect_ratio;
        if res.config.chart_debug_ui {
            // 「界面调试」的浮层：按键数量与实时 BPM 各占一行，整块按锚点居中。
            let mut lines: Vec<String> = Vec::new();

            // 按键数量：已判定过的 / 参与判定的总数，四种键型的分类计数按开关拼在后面的括号里
            // （顺序 TAP / HOLD / FLICK / DRAG）。已判定数取四种判定之和 —— 长条按下那一刻
            // 记一次 Perfect/Good/Bad/Miss，松开不再另计。
            let switches = [
                (res.config.chart_debug_ui_tap, "TAP", 0),
                (res.config.chart_debug_ui_hold, "HOLD", 1),
                (res.config.chart_debug_ui_flick, "FLICK", 2),
                (res.config.chart_debug_ui_drag, "DRAG", 3),
            ];
            if res.config.chart_debug_ui_note_count || switches.iter().any(|(on, ..)| *on) {
                let mut text = String::new();
                if res.config.chart_debug_ui_note_count {
                    let judged = self.judge.counts().iter().sum::<u32>();
                    let total = self.judge.num_of_notes();
                    text.push_str(&format!("Note: {judged} / {total}"));
                }
                if switches.iter().any(|(on, ..)| *on) {
                    let judged_by_kind = self.judge.counts_by_kind(&self.chart);
                    let total_by_kind = self.judge.num_of_notes_by_kind(&self.chart);
                    let kinds: Vec<String> = switches
                        .iter()
                        .filter(|(on, ..)| *on)
                        .map(|(_, name, index)| format!("{name}: {} / {}", judged_by_kind[*index], total_by_kind[*index]))
                        .collect();
                    if text.is_empty() {
                        text = kinds.join(", ");
                    } else {
                        text.push('（');
                        text.push_str(&kinds.join(", "));
                        text.push('）');
                    }
                }
                lines.push(text);
            }

            // 实时 BPM：取最近一次判定到的按键所在判定线的 BPM（官方 PGR 格式的 BPM 表按判定线
            // 下标存放，`bpm_at` 会自己分流；RPE 等全局表则按按键时刻查），括号里是整张谱面的
            // BPM 范围，只有一个 BPM 时不写括号。
            if res.config.chart_debug_ui_bpm {
                if let Some((line_id, note_id)) = self.judge.last_judged() {
                    if let Some(note) = self.chart.lines.get(line_id).and_then(|it| it.notes.get(note_id)) {
                        let bpm = self.chart.bpm_list.borrow_mut().bpm_at(note.time, line_id);
                        let range = self.chart.bpm_list.borrow().bpm_range();
                        lines.push(match range {
                            Some((lo, hi)) if hi - lo > 1e-6 => format!("BPM: {} ({}~{})", format_bpm(bpm), format_bpm(lo), format_bpm(hi)),
                            _ => format!("BPM: {}", format_bpm(bpm)),
                        });
                    }
                }
            }

            if !lines.is_empty() {
                // 逐行画、每行各自按锚点居中 —— `centered_multiline` 在没有 max_width 时按无限宽排版，
                // 行会挤到左边缘去，不能用来做「整块居中」。
                let size = res.config.chart_debug_ui_size.max(0.);
                let color = Color::new(1., 1., 1., res.config.chart_debug_ui_alpha.clamp(0., 1.) * res.alpha);
                let x = aspect_ratio * res.config.chart_debug_ui_anchor_x;
                let y = -res.config.chart_debug_ui_anchor_y;
                let line_height = ui.text("Ag").size(size).measure().h * 1.05;
                let count = lines.len() as f32;
                for (i, line) in lines.iter().enumerate() {
                    let offset = (i as f32 - (count - 1.) / 2.) * line_height;
                    ui.text(line.as_str()).pos(x, y + offset).anchor(0.5, 0.5).size(size).color(color).draw();
                }
            }
        }
    }

    /// 暂停界面用哪一套：手动游玩（普通 / 无重开）用 Phira-Pro 那套，
    /// 其余（AUTOPLAY 预览、练习、偏移校准）继续用右下角控件区 —— 练习的进度条与倍速只在那边才有。
    fn use_phira_pause_menu(&self) -> bool {
        !self.res.config.autoplay() && matches!(self.mode, GameMode::Normal | GameMode::NoRetry)
    }

    /// 游玩模式的暂停界面（照 Phira-Pro）：整屏压一层半透明黑，正中横排三个大图标。
    /// 没有底板、没有时间轴，也不画帧率这些调试信息。
    fn phira_pause_menu(&mut self, ui: &mut Ui, tm: &mut TimeManager) -> Result<()> {
        let alpha = self.res.alpha;
        let no_retry = self.mode == GameMode::NoRetry;
        let c = semi_white(alpha);

        let screen = ui.screen_rect();
        ui.fill_rect(screen, Color::new(0., 0., 0., PHIRA_PAUSE_DIM * alpha));

        // 三张图留白差别很大（重试那张左右各多 8px、继续那张竖条很窄），
        // 按素材包围盒裁出来、统一缩到同一图形高度，再各自居中放到 -0.17 / 0 / 0.17 上。
        let icons = [
            (*self.res.icon_back, UI_ICON_SRC_BACK, c),
            (*self.res.icon_retry, UI_ICON_SRC_RETRY, if no_retry { semi_white(alpha * 0.6) } else { c }),
            (*self.res.icon_resume, UI_ICON_SRC_RESUME, c),
        ];
        for (i, (tex, src, color)) in icons.into_iter().enumerate() {
            draw_pause_icon_at(tex, PHIRA_PAUSE_ICON_X[i], 0., color, src, PHIRA_PAUSE_ICON_SIZE);
        }

        if !self.res.config.interactive {
            return Ok(());
        }
        let mut clicked = None;
        for touch in Judge::get_touches(1.0, self.res.config.render_scale_factor()) {
            if touch.phase != TouchPhase::Started {
                continue;
            }
            let p = touch.position;
            for (i, x) in PHIRA_PAUSE_ICON_X.iter().enumerate() {
                if (p.x - x).abs() <= PHIRA_PAUSE_ICON_HIT && p.y.abs() <= PHIRA_PAUSE_ICON_HIT {
                    clicked = Some(i as i32 - 1);
                    break;
                }
            }
        }
        if no_retry && clicked == Some(0) {
            clicked = None;
        }
        if clicked.is_some_and(|it| it != -1) && (tm.speed - self.res.config.speed as f64).abs() > 1e-3 {
            reset_music_speed!(self, self.res, tm);
        }
        match clicked {
            Some(-1) => {
                self.should_exit = true;
            }
            Some(0) => {
                reset!(self, self.res, tm);
                self.pause_rewind = PauseRewind {
                    time: Some(tm.now()),
                    duration: Some(0.1),
                    dim: false,
                };
                self.res.disable_hit_fx = true;
            }
            Some(1) => {
                self.music.play()?;
                let now = tm.now();
                tm.speed = self.res.config.speed as _;
                tm.resume();
                tm.seek_to(now - 3.);
                self.music.seek_to(now - 3.)?;
                self.pause_rewind = PauseRewind {
                    time: Some(tm.now() - 0.2),
                    duration: Some(3.0),
                    dim: true,
                };
                self.res.disable_hit_fx = true;
            }
            _ => {}
        }
        Ok(())
    }

    fn overlay_ui(&mut self, ui: &mut Ui, tm: &mut TimeManager) -> Result<()> {
        // 暂停界面分两套：手动游玩用 Phira-Pro 的版式，其余（AUTOPLAY 预览 / 练习 / 偏移校准）
        // 仍走下面那段右下角控件区。抖动暂停要自己显示「摇晃以继续」的提示，不套暂停菜单
        // （那个字段只在 `play` 特性下存在）。
        #[cfg(feature = "play")]
        let shake_paused = self.res.shake_play_paused;
        #[cfg(not(feature = "play"))]
        let shake_paused = false;
        if tm.paused() && !shake_paused && self.use_phira_pause_menu() {
            return self.phira_pause_menu(ui, tm);
        }
        let c = semi_white(self.res.alpha);
        let res = &mut self.res;
        for pos in &self.touch_points {
            ui.fill_circle(pos.0, pos.1, 0.04, Color { a: 0.4, ..BLUE });
        }
        #[cfg(feature = "play")]
        if res.config.shake_play_mode && matches!(self.state, State::Playing) {
            let acc = GYRO.lock().unwrap().get_current_acceleration().abs();
            res.shake_play_mode_deque.push_back((tm.real_time(), acc));
            while res.shake_play_mode_deque.front().is_some_and(|it| tm.real_time() - it.0 > 1.0) {
                res.shake_play_mode_deque.pop_front();
            }
            let none_gt_1 = res.shake_play_mode_deque.iter().all(|(_, a)| *a <= 1.0);
            if none_gt_1 && !is_key_down(KeyCode::Enter) {
                res.shake_play_paused = true;
                if !tm.paused() {
                    tm.pause();
                    self.music.pause()?;
                    debug!("Shake Mode: Paused");
                }
                ui.text(tl!("shake-to-resume"))
                    .pos(0., 0.)
                    .anchor(0.5, 0.5)
                    .size(1.0)
                    .color(semi_white(1.0))
                    .draw();
                return Ok(());
            } else if tm.paused() && res.shake_play_paused {
                res.shake_play_paused = false;
                tm.resume();
                self.music.play()?;
                debug!("Shake Mode: Resumed");
            }
        }
        if !tm.paused() {
            self.exercise_press = None;
        }
        if tm.paused() {
            // 暂停界面 = 右下角一块控件区，右边贴死，**不画底色板**：
            //   第 1 行  起止时间（左） + 三个按键（右）
            //   第 2 行  进度条（横贯整块，左 `<` 右 `>` 中 `|`）
            //   第 3 行  当前时间（左） + 倍速滑条（右）
            // 没有时间轴的模式只剩三个按键。
            let exercise = matches!(self.mode, GameMode::Exercise);
            let has_timeline = matches!(self.mode, GameMode::Exercise | GameMode::TweakOffset);

            // 第 1 行右半：三个按键，整行右对齐、字形高度统一（见 `draw_pause_icon`）。
            let no_retry = self.mode == GameMode::NoRetry;
            let ix0 = UI_ICON_ROW_X;
            let ix1 = ix0 + UI_ICON_W_BACK + UI_ICON_GAP;
            let ix2 = ix1 + UI_ICON_W_RETRY + UI_ICON_GAP;
            let iy = UI_ROW_Y - UI_ICON_H / 2.;
            draw_pause_icon(*res.icon_back, ix0, iy, c, UI_ICON_SRC_BACK, UI_ICON_H);
            draw_pause_icon(*res.icon_retry, ix1, iy, if no_retry { semi_white(res.alpha * 0.6) } else { c }, UI_ICON_SRC_RETRY, UI_ICON_H);
            draw_pause_icon(*res.icon_resume, ix2, iy, c, UI_ICON_SRC_RESUME, UI_ICON_H);
            let mut pause_icon_used = false;
            if res.config.interactive {
                let mut clicked = None;
                let centers = [
                    (Point::new(ix0 + UI_ICON_W_BACK / 2., UI_ROW_Y), -1),
                    (Point::new(ix1 + UI_ICON_W_RETRY / 2., UI_ROW_Y), 0),
                    (Point::new(ix2 + UI_ICON_W_RESUME / 2., UI_ROW_Y), 1),
                ];
                for touch in Judge::get_touches(1.0, res.config.render_scale_factor()) {
                    if touch.phase != TouchPhase::Started {
                        continue;
                    }
                    let p = touch.position;
                    let p = Point::new(p.x, p.y);
                    for (ct, i) in centers {
                        let d = p - ct;
                        if d.x.abs() <= UI_ICON_HIT && d.y.abs() <= UI_ICON_HIT {
                            clicked = Some(i);
                            break;
                        }
                    }
                }
                if no_retry && clicked == Some(0) {
                    clicked = None;
                }
                if clicked.map_or(false, |it| it != -1) && (tm.speed - res.config.speed as f64).abs() > 1e-3 {
                    reset_music_speed!(self, res, tm);
                }
                match clicked {
                    Some(-1) => {
                        self.should_exit = true;
                    }
                    Some(0) => {
                        reset!(self, res, tm);
                        self.pause_rewind = PauseRewind {
                            time: Some(tm.now()),
                            duration: Some(0.1),
                            dim: false,
                        };
                        res.disable_hit_fx = true;
                    }
                    Some(1) => {
                        if self.mode == GameMode::Exercise && tm.now() > self.exercise_range.end as f64 && self.exercise_range.end - 0.1 < res.track_length {
                            tm.seek_to(self.exercise_range.start as f64);
                            self.music.seek_to(self.exercise_range.start as f64)?;
                        }
                        self.music.play()?;
                        let now = tm.now();
                        tm.speed = res.config.speed as _;
                        tm.resume();
                        tm.seek_to(now - 1.);
                        self.music.seek_to(now - 1.)?;
                        self.pause_rewind = PauseRewind {
                            time: Some(tm.now()),
                            duration: Some(1.0),
                            dim: true
                        };
                        self.res.disable_hit_fx = true;
                    }
                    _ => {}
                }
                pause_icon_used = clicked.is_some();
            }
            if pause_icon_used {
                self.exercise_press = None;
            }
            if has_timeline {
                let asp = self.touch_scale();
                let track_length = self.res.track_length as f32;
                for touch in ui.ensure_touches() {
                    touch.position *= asp;
                }
                // 第 1 行左半：起止时间整组贴着左内边；两个时间块本身还是可点的按钮（点开输入框改时间），
                // 但不再垫白色背景，文字直接用默认的白色（免得白底上还要写黑字）。
                let to = ui
                    .text(tl!("to"))
                    .pos(UI_TIMES_X, UI_ROW_Y)
                    .anchor(0.5, 0.5)
                    .size(UI_TIME_SIZE)
                    .draw();
                let mut tx = ui
                    .text(fmt_time(self.exercise_range.start))
                    .pos(to.x - 0.012, UI_ROW_Y)
                    .anchor(1., 0.5)
                    .size(UI_TIME_SIZE);
                let re = tx.measure();
                self.exercise_btns.0.set(tx.ui, re);
                tx.draw();

                let mut tx = ui
                    .text(fmt_time(self.exercise_range.end))
                    .pos(to.right() + 0.012, UI_ROW_Y)
                    .anchor(0., 0.5)
                    .size(UI_TIME_SIZE);
                let re = tx.measure();
                self.exercise_btns.1.set(tx.ui, re);
                tx.draw();

                // 第 3 行左半：当前时间（字号和第 3 行的速度文字一致）。
                ui.text(fmt_time(tm.now()))
                    .pos(UI_TIME_X, UI_TIME_Y)
                    .anchor(0., 0.5)
                    .size(UI_ROW3_SIZE)
                    .draw();

                // 第 3 行右半：速度（只有练习模式有）= 文字 + 一条自己画的滑条，不要 `-`/`+` 按钮。
                if exercise {
                    let cy = UI_TIME_Y;
                    let p = ((self.res.config.speed - UI_SPEED_MIN) / (UI_SPEED_MAX - UI_SPEED_MIN)).clamp(0., 1.);
                    ui.text(format!("{}: {:.2}", tl!("speed"), self.res.config.speed))
                        .pos(UI_SPEED_X, cy)
                        .anchor(0., 0.5)
                        .size(UI_ROW3_SIZE)
                        .draw();
                    ui.fill_rect(
                        Rect::new(UI_SPEED_TRACK_X, cy - UI_SPEED_TRACK_HH, UI_SPEED_TRACK_W, UI_SPEED_TRACK_HH * 2.),
                        Color::new(1., 1., 1., 0.85),
                    );
                    ui.fill_circle(UI_SPEED_TRACK_X + UI_SPEED_TRACK_W * p, cy, UI_SPEED_KNOB_R, Color::new(1., 1., 1., 1.));
                    if !pause_icon_used && self.exercise_press.is_none() {
                        let r = ui.rect_to_global(Rect::new(
                            UI_SPEED_TRACK_X - UI_SPEED_KNOB_R,
                            cy - UI_SPEED_KNOB_R,
                            UI_SPEED_TRACK_W + UI_SPEED_KNOB_R * 2.,
                            UI_SPEED_KNOB_R * 2.,
                        ));
                        self.exercise_press = Judge::get_touches(1.0, self.res.config.render_scale_factor())
                            .iter()
                            .find(|it| it.phase == TouchPhase::Started && r.contains(it.position))
                            .map(|it| (2, it.id));
                    }
                }
                // 第 2 行：进度条。
                ui.scope_result(|ui| {
                ui.dx(UI_PANEL_CX);
                ui.dy(UI_BAR_Y);
                let hw = UI_BAR_HW;
                let h = UI_BAR_H;
                let eh = UI_BAR_HANDLE_H;
                let grab = UI_BAR_GRAB_HW;
                let sp = self.offset().min(0.);
                ui.fill_rect(Rect::new(-hw, -h, hw * 2., h * 2.), Color::new(0.4, 0.4, 0.4, 1.));
                let st = -hw + (self.exercise_range.start - sp) as f32 / (self.res.track_length - sp) as f32 * hw * 2.;
                let en = -hw + (self.exercise_range.end - sp) as f32 / (self.res.track_length - sp) as f32 * hw * 2.;
                let t = tm.now();
                let cur = -hw + (t - sp) as f32 / (self.res.track_length - sp) as f32 * hw * 2.;
                ui.fill_rect(Rect::new(st, -h, en - st, h * 2.), Color::new(0.6, 0.6, 0.6, 1.));
                // 左端手柄是实心 `<`（起点），右端是实心 `>`（终点），中间当前位置是一条 `|`。
                fill_triangle(
                    ui,
                    [
                        (st - UI_BAR_CHEVRON_W, 0.),
                        (st + UI_BAR_CHEVRON_W, -eh),
                        (st + UI_BAR_CHEVRON_W, eh),
                    ],
                    Color::new(0.66, 0.78, 0.98, 1.),
                );
                // 起点 / 终点手柄的抓取区向上突出条身，画成一小块半透明手柄帽。
                ui.fill_rect(
                    Rect::new(st - grab, -eh - UI_BAR_TAB_H, grab * 2., UI_BAR_TAB_H),
                    Color::new(0.66, 0.78, 0.98, 0.55),
                );
                if !pause_icon_used && self.exercise_press.is_none() {
                    let r = ui.rect_to_global(Rect::new(
                        st - grab,
                        -eh - UI_BAR_TAB_H,
                        grab * 2.,
                        eh * 2. + UI_BAR_TAB_H,
                    ));
                    self.exercise_press = Judge::get_touches(1.0, self.res.config.render_scale_factor())
                        .iter()
                        .find(|it| it.phase == TouchPhase::Started && r.contains(it.position))
                        .map(|it| (-1, it.id));
                }
                fill_triangle(
                    ui,
                    [
                        (en + UI_BAR_CHEVRON_W, 0.),
                        (en - UI_BAR_CHEVRON_W, -eh),
                        (en - UI_BAR_CHEVRON_W, eh),
                    ],
                    Color::new(1., 0.34, 0.54, 1.),
                );
                ui.fill_rect(
                    Rect::new(en - grab, -eh - UI_BAR_TAB_H, grab * 2., UI_BAR_TAB_H),
                    Color::new(1., 0.34, 0.54, 0.55),
                );
                if !pause_icon_used && self.exercise_press.is_none() {
                    let r = ui.rect_to_global(Rect::new(
                        en - grab,
                        -eh - UI_BAR_TAB_H,
                        grab * 2.,
                        eh * 2. + UI_BAR_TAB_H,
                    ));
                    self.exercise_press = Judge::get_touches(1.0, self.res.config.render_scale_factor())
                        .iter()
                        .find(|it| it.phase == TouchPhase::Started && r.contains(it.position))
                        .map(|it| (1, it.id));
                }
                // 当前位置：一条 `|`，比条身略高一点，夹在 `<` `>` 中间好认。
                ui.fill_rect(Rect::new(cur - 0.004, -eh, 0.008, eh * 2.), Color::new(1., 1., 1., 1.));
                // 当前位置的抓取区向下突出条身，和上面两个起止手柄分开。
                ui.fill_rect(
                    Rect::new(cur - grab, eh, grab * 2., UI_BAR_TAB_H),
                    Color::new(1., 1., 1., 0.55),
                );
                if !pause_icon_used && self.exercise_press.is_none() {
                    let r = ui.rect_to_global(Rect::new(
                        cur - grab,
                        -eh,
                        grab * 2.,
                        eh * 2. + UI_BAR_TAB_H,
                    ));
                    self.exercise_press = Judge::get_touches(1.0, self.res.config.render_scale_factor())
                        .iter()
                        .find(|it| it.phase == TouchPhase::Started && r.contains(it.position))
                        .map(|it| (0, it.id));
                }
                // 整条进度条都能按：点哪跳哪（两端手柄已经先一步拦走拖范围的手势）。
                if !pause_icon_used && self.exercise_press.is_none() {
                    let r = ui.rect_to_global(Rect::new(-hw, -eh, hw * 2., eh * 2.));
                    self.exercise_press = Judge::get_touches(1.0, self.res.config.render_scale_factor())
                        .iter()
                        .find(|it| it.phase == TouchPhase::Started && r.contains(it.position))
                        .map(|it| (0, it.id));
                }
                if let Some((ctrl, id)) = self.exercise_press {
                    if let Some(touch) = Judge::get_touches(1.0, self.res.config.render_scale_factor()).iter().rfind(|it| it.id == id) {
                        // ⚠️ 进度条整体被 `ui.dx(UI_PANEL_CX)` 平移过，而 `touch.position` 是屏幕坐标
                        // （`overlay_ui` 空间），这里必须先减掉平移量，否则算出来的时间会直接顶到值域
                        // 两端，看起来就像「进度条拉不动」。
                        let x = touch.position.x - UI_PANEL_CX;
                        let p = (x + hw) / (hw * 2.) * (self.res.track_length - sp) as f32 + sp as f32;
                        let lo = sp as f32;
                        let hi = track_length;
                        let p = match ctrl {
                            // 当前播放位置：整条进度条都能点，只受时间轴两端限制。
                            0 => p.clamp(lo, hi),
                            // 起点 / 终点：两者保持 3 秒间隔、不能交叉；时间轴不足 3 秒时退回可用边界。
                            -1 => p.clamp(lo, (self.exercise_range.end as f32 - 3.).max(lo)),
                            1 => p.clamp((self.exercise_range.start as f32 + 3.).min(hi), hi),
                            // 速度滑条不按时间轴取上限，这里只保留兜底。
                            _ => p.clamp(lo, hi),
                        };
                        if ctrl == 2 {
                            // 速度滑条（`ctrl == 2`）：把触摸点横坐标直接映射回 `UI_SPEED_MIN..UI_SPEED_MAX`。
                            let q = ((touch.position.x - UI_SPEED_TRACK_X) / UI_SPEED_TRACK_W).clamp(0., 1.);
                            let v = UI_SPEED_MIN + q * (UI_SPEED_MAX - UI_SPEED_MIN);
                            self.res.config.speed = (v / UI_SPEED_STEP).round() * UI_SPEED_STEP;
                            crate::scene::LAST_PLAY_SPEED.store(self.res.config.speed.to_bits(), std::sync::atomic::Ordering::Relaxed);
                        } else if ctrl == 0 {
                            // 手没动时不重复定位：拖动时每帧都发一次 seek 会刷新判定与音乐。
                            if (tm.now() - p as f64).abs() > 1e-4 {
                                tm.seek_to(p as f64);
                                self.music.seek_to(p as f64)?;
                            }
                        } else {
                            *(if ctrl == -1 {
                                &mut self.exercise_range.start
                            } else {
                                &mut self.exercise_range.end
                            }) = p as f64;
                        }
                        if matches!(touch.phase, TouchPhase::Cancelled | TouchPhase::Ended) {
                            self.exercise_press = None;
                        }
                    } else {
                        // 手指已经不在了却没收到 Ended 时也别一直占着进度条。
                        self.exercise_press = None;
                    }
                }
                Ok(())
                })?;
                for touch in ui.ensure_touches() {
                    touch.position /= asp;
                }
            }
        }
        if let PauseRewind {
            time: Some(time),
            duration: Some(duration),
            dim
        } = self.pause_rewind {
            let dt = tm.now() - time;
            let t = duration - dt;
            if t <= 0. {
                self.pause_rewind = PauseRewind {
                    time: None,
                    duration: None,
                    dim: false
                };
                self.res.disable_hit_fx = false;
            } else if dim && self.use_phira_pause_menu() {
                // 照 Phira-Pro：继续时回退 3 秒，倒计时期间压暗全屏并在正中显示剩余秒数。
                let alpha = (t / duration).clamp(0., 1.) as f32;
                let screen = ui.screen_rect();
                ui.fill_rect(screen, Color::new(0., 0., 0., alpha * self.res.alpha));
                ui.text(t.ceil().to_string())
                    .pos(0., 0.)
                    .anchor(0.5, 0.5)
                    .size(1.0)
                    .color(semi_white(self.res.alpha))
                    .draw();
            }
        }
        Ok(())
    }

    fn interactive(res: &Resource, state: &State) -> bool {
        res.config.interactive && matches!(state, State::Playing)
    }

    fn offset(&self) -> f64 {
        self.chart.offset + self.info_offset + self.res.config.offset
    }

    fn offset_chart(&self) -> f64 {
        self.chart.offset + self.info_offset
    }

    fn tweak_offset(&mut self, ui: &mut Ui, ita: bool, tm: &mut TimeManager) {
        let width = 0.55;
        let height = 0.3;
        ui.scope(|ui| {
            ui.dx(1. - width - 0.02);
            ui.dy(ui.top - height - 0.02);
            ui.fill_rect(Rect::new(0., 0., width, height), Color { r: 0.13, g: 0.13, b: 0.13, a: 0.5 });
            ui.dy(0.02);
            ui.text(tl!("adjust-offset")).pos(width / 2., 0.).anchor(0.5, 0.).size(0.7).draw();

            ui.dx(width / 1.22);
            if ui.button("cancel", Rect::new(0.02, 0., 0.06, 0.06), "×") {
                self.next_scene = Some(NextScene::PopWithResult(Box::new(Some(self.info_offset))));
            }
            ui.dx(-width / 1.22);

            ui.dy(0.20);
            let r = ui
                .text(format!("{}ms", (self.info_offset * 1000.).round() as i32))
                .pos(width / 2., 0.)
                .anchor(0.5, 0.)
                .size(0.6)
                .no_baseline()
                .draw();
            let d = 0.14;
            let mut bpm_list = self.chart.bpm_list.borrow_mut();
            let beat = (15. / bpm_list.now_bpm(tm.now())).clamp(0.020, 0.500);
            if ui.button("lg_sub", Rect::new(d, r.center().y, 0., 0.).feather(0.026), "-") && ita {
                self.info_offset -= beat;
            }
            if ui.button("lg_add", Rect::new(width - d, r.center().y, 0., 0.).feather(0.026), "+") && ita {
                self.info_offset += beat;
            }
            let d = 0.080;
            if ui.button("sm_sub", Rect::new(d, r.center().y, 0., 0.).feather(0.022), "-") && ita {
                self.info_offset -= 0.010;
            }
            if ui.button("sm_add", Rect::new(width - d, r.center().y, 0., 0.).feather(0.022), "+") && ita {
                self.info_offset += 0.010;
            }
            let d = 0.03;
            if ui.button("ti_sub", Rect::new(d, r.center().y, 0., 0.).feather(0.017), "-") && ita {
                self.info_offset -= 0.001;
            }
            if ui.button("ti_add", Rect::new(width - d, r.center().y, 0., 0.).feather(0.017), "+") && ita {
                self.info_offset += 0.001;
            }
            /*ui.dy(0.10);
            let pad = 0.02;
            let spacing = 0.01;
            let mut r = Rect::new(pad, 0., (width - pad * 2. - spacing * 2.) / 3., 0.06);
            if ui.button("cancel", r, tl!("offset-cancel")) {
                self.next_scene = Some(NextScene::PopWithResult(Box::new(None::<f32>)));
            }
            r.x += r.w + spacing;
            if ui.button("reset", r, tl!("offset-reset")) {
                self.info_offset = 0.;
            }
            r.x += r.w + spacing;
            if ui.button("save", r, tl!("offset-save")) {
                //self.res.info.offset = self.info_offset;
                self.next_scene = Some(NextScene::PopWithResult(Box::new(Some(self.info_offset))));
            }*/
        });
        ui.scope(|ui| {
            ui.dx(1. - width * 0.97);
            ui.dy(ui.top - height * 0.75);
            ui.slider(tl!("speed"), 0.1..2.0, 0.05, &mut self.res.config.speed, Some(0.36));
            if (tm.speed - self.res.config.speed as f64).abs() > 1e-3 {
                reset_music_speed!(self, self.res, tm);
                tm.resume();
                self.music.play().ok();
            }
        });
    }
}

fn hex_to_color(hex: &str, fallback: Color) -> Color {
    let hex = hex.strip_prefix('#').unwrap_or(hex);
    if hex.len() != 6 {
        return fallback;
    }
    match u8::from_str_radix(&hex[0..2], 16) {
        Ok(r) => {
            let g = u8::from_str_radix(&hex[2..4], 16).unwrap_or(fallback.g as u8 * 255);
            let b = u8::from_str_radix(&hex[4..6], 16).unwrap_or(fallback.b as u8 * 255);
            Color::new(r as f32 / 255., g as f32 / 255., b as f32 / 255., 1.0)
        }
        Err(_) => fallback,
    }
}

impl Scene for GameScene {
    /// 桌面端输入框确认后走这里（见 `Scene::take_input`）。练习模式的开始/结束时间
    /// 原本是 `request_input` + `take_input()` 的轮询，这里把值按原样塞回 `INPUT_TEXT`，
    /// 让 `update` 里既有那段解析逻辑照旧生效，不必重复一遍。
    fn take_input(&mut self, _tm: &mut TimeManager, text: Option<String>) -> Result<bool> {
        if let Some(text) = text {
            if let Some(id) = crate::scene::pending_input_id() {
                if matches!(id.as_str(), "exercise_start" | "exercise_end") {
                    return_input(id, text);
                    return Ok(true);
                }
            }
        }
        Ok(false)
    }

    fn enter(&mut self, tm: &mut TimeManager, target: Option<RenderTarget>) -> Result<()> {
        #[cfg(target_arch = "wasm32")]
        on_game_start();
        self.music = Self::new_music(&mut self.res)?;
        self.res.camera.render_target = target;
        tm.speed = self.res.config.speed as _;
        tm.adjust_time = self.res.config.auto_tweak_offset;
        reset!(self, self.res, tm);
        set_camera(&self.res.camera);
        self.first_in = true;
        self.pause_rewind = PauseRewind {
            time: Some(tm.now()),
            duration: Some(0.1),
            dim: false,
        };
        self.res.disable_hit_fx = true;
        Ok(())
    }

    fn pause(&mut self, tm: &mut TimeManager) -> Result<()> {
        if !tm.paused() {
            self.pause_rewind = PauseRewind {
                time: None,
                duration: None,
                dim: false
            };
            self.music.pause()?;
            tm.pause();
        }
        Ok(())
    }

    fn resume(&mut self, tm: &mut TimeManager) -> Result<()> {
        if tm.paused() && !matches!(self.state, State::Playing) {
            tm.resume();
        }
        Ok(())
    }

    /// 预览宿主靠它拿到本场景，才能热重载与拨播放头（见 `GameScene::scrub`）。
    fn as_any_mut(&mut self) -> Option<&mut dyn Any> {
        Some(self)
    }

    fn foucus_pause(&mut self, tm: &mut TimeManager) -> Result<()> {
        if !tm.paused() {
            self.pause_rewind = PauseRewind {
                time: None,
                duration: None,
                dim: false
            };
            self.music.pause()?;
            tm.pause();
        }
        Ok(())
    }

    fn foucus_resume(&mut self, tm: &mut TimeManager) -> Result<()> {
        if tm.paused() && !matches!(self.state, State::Playing) {
            tm.resume();
        }
        Ok(())
    }

    fn update(&mut self, tm: &mut TimeManager) -> Result<()> {
        let time = tm.now();
        self.res.audio.recover_if_needed()?;
        if matches!(self.state, State::Playing) && time < self.res.track_length {
            // 音乐播完后 `position` 会停在结尾：结束时刻被补到音乐之后的谱面，正是靠时间继续
            // 往前走才播得完最后那几个按键；这时若还按停住的位置纠偏，时间会被反复拽回音乐结尾，
            // 结算永远触发不了。只在音乐真正还在播时纠偏。
            let music_position = self.music.position() as f64;
            if music_position + 1e-3 < self.res.music.length() {
                tm.update(music_position);
            }
        }
        if self.mode == GameMode::Exercise && tm.now() > self.exercise_range.end as f64 && self.exercise_range.end < self.res.track_length - 0.1 && !tm.paused() {
            let state = self.state.clone();
            reset!(self, self.res, tm);
            self.state = state;
            tm.seek_to(self.exercise_range.start as f64);
            tm.pause();
            self.music.pause()?;
        }
        if tm.paused() && self.res.config.rotation_mode {
            GYRO.lock().unwrap().reset_gyroscope();
        }
        let time = match self.state {
            State::Starting => {
                #[cfg(target_os = "windows")]
                { // wtf bro. why must particles exist on Windows?
                    let emitter_config = self.res.emitter.emitter.config.clone();
                    let emitter_square_config = self.res.emitter.emitter_square.config.clone();
                    self.res.emitter.emitter_square.config.rng = None;
                    self.res.emitter.emitter.config.size = 0.0;
                    self.res.emitter.emitter_square.config.size = 0.0;
                    self.res.emitter.emitter.emit(vec2(0.0, 0.0), 1);
                    self.res.emitter.emitter_square.emit(vec2(0.0, 0.0), 1);
                    self.res.emitter.emitter.config = emitter_config;
                    self.res.emitter.emitter_square.config = emitter_square_config;
                }
                if time >= Self::BEFORE_DURATION || !self.res.config.enter_animation { // wait for animation
                    self.res.alpha = 1.;
                    self.state = State::BeforeMusic;
                    tm.reset();
                    tm.seek_to(self.exercise_range.start as f64);
                    self.last_update_time = tm.real_time();
                    if self.first_in && self.mode == GameMode::Exercise {
                        //tm.pause();
                        //self.music.pause()?;
                        self.first_in = false;
                    }
                    tm.now()
                } else {
                    if self.res.config.rotation_mode {
                        GYRO.lock().unwrap().reset_gyroscope();
                    }
                    if self.res.config.enter_animation {
                        self.res.alpha = 1. - (1. - time / Self::BEFORE_TIME).clamp(0., 1.).powi(3) as f32;
                    } else {
                        self.res.alpha = 1.;
                    };
                    self.exercise_range.start
                }
            }
            State::BeforeMusic => {
                if time >= 0.0 {
                    self.music.seek_to(time as f64)?;
                    self.music.play()?;
                    self.state = State::Playing;
                }
                time
            }
            State::Playing => {
                let is_ending = time >= self.res.track_length + WAIT_TIME;
                #[cfg(feature = "play")]
                let is_ending = is_ending || self.res.health.state.track_failed;
                if is_ending {
                    self.music.pause()?;
                    self.state = State::Ending;
                }
                time
            }
            State::Ending => {
                let t = time - self.res.track_length - WAIT_TIME;
                let is_ending = t >= Self::WAIT_AFTER_TIME;
                #[cfg(feature = "play")]
                let is_ending = is_ending || self.res.health.state.track_failed;
                if is_ending {
                    if self.res.config.autoplay() {
                        self.judge.commit_all(&mut self.chart);
                    }
                    let mut record_data = None;
                    // TODO strengthen the protection
                    #[cfg(feature = "closed")]
                    if let Some(upload_fn) = &self.upload_fn {
                        if !self.res.config.offline_mode && !self.res.config.autoplay() && self.res.config.speed >= 1.0 - 1e-3 {
                            if let Some(player) = &self.player {
                                if let Some(chart) = &self.res.info.id {
                                    record_data = Some(encode_record(self, player.id, *chart));
                                }
                            }
                        }
                    }
                    let result = self.judge.result();
                    let record = if self.res.config.autoplay() || self.res.config.speed < 1.0 - 1e-3 {
                        None
                    } else {
                        Some(SimpleRecord {
                            score: result.score as _,
                            accuracy: result.accuracy as _,
                            full_combo: result.max_combo == result.num_of_notes,
                        })
                    };
                    self.next_scene = match self.mode {
                        GameMode::Normal | GameMode::Exercise | GameMode::NoRetry | GameMode::View => Some(NextScene::Overlay(Box::new(EndingScene::new(
                            self.res.background.clone(),
                            self.res.illustration.clone(),
                            self.res.player.clone(),
                            self.res.icons.clone(),
                            self.res.icon_retry.clone(),
                            self.res.icon_proceed.clone(),
                            self.res.info.clone(),
                            self.judge.result(),
                            self.res.challenge_icons[self.res.config.challenge_color.clone() as usize].clone(),
                            &self.res.config,
                            self.res.res_pack.endings.clone(),
                            self.upload_fn.as_ref().map(Arc::clone),
                            self.player.as_ref().and_then(|it| it.rks),
                            record_data,
                            record,
                        )?))),
                        GameMode::TweakOffset => Some(NextScene::PopWithResult(Box::new(None::<f32>))),
                    };
                }
                self.res.alpha = 1. - (t / AFTER_TIME).clamp(0., 1.).powi(2) as f32;
                self.res.track_length + WAIT_TIME
            }
        };

        let time = if self.mode == GameMode::TweakOffset {
            time.max(0.) - self.offset_chart()
        } else if self.res.config.auto_tweak_offset {
            (time - self.offset() - get_latency(&self.res.audio, &self.res.frame_times)).max(0.)
        } else {
            (time - self.offset()).max(0.)
        };
        let previous_time = self.res.time;
        self.res.time = time;
        // 播放头被往回拖（进度条、预览副窗口同步都会直接跳时间）等于「从回退处重新开始游玩」：
        // 判定（分数 / 连击 / 准确率）与谱面一起复位。不复位的话，已经判定完的音符早被
        // `JudgeLine::update` 从 `update_order` 里永久剔除，回退后那段按键再也不画了。
        // 键盘的 `←` 不走这里（它在后面直接改 `res.time`），单独调 `rewind!`。
        if time + 1e-3 < previous_time {
            rewind!(self, self.res, tm, time);
            // AUTOPLAY 下回退也要把判定补回来：否则回退点之后的连击数要从零重新涨
            if self.res.config.autoplay() && self.mode != GameMode::View {
                self.judge.catch_up(&mut self.res, &mut self.chart, time);
            }
        }
        if !tm.paused() && (self.res.config.autoplay() || self.pause_rewind.time.is_none()) && self.mode != GameMode::View {
            self.gl.quad_gl.viewport(self.res.camera.viewport);

            let angle = if self.res.config.rotation_mode {
                GYRO.lock().unwrap().get_angle()
            } else {
                0.
            };

            self.judge.update(&mut self.res, &mut self.chart, &mut self.bad_notes, -angle);
            #[cfg(feature = "play")]
            if self.res.config.health_mode.is_some() && matches!(self.state, State::Playing) && matches!(self.mode, GameMode::Normal | GameMode::NoRetry | GameMode::View) {
                self.res.health.update(time as f32);
            }
            self.gl.quad_gl.viewport(None);
        } else {
            // 暂停 / 回放 / 离线渲染时不判定：噪域上的 hover 光晕也要跟着停，
            // 否则会一直亮在最后一帧的位置上。
            self.chart.blocked_touches.clear();
            self.judge.clear_blocked_fingers();
        }
        if let Some(update) = &mut self.update_fn {
            update(self.res.time, &mut self.res, &mut self.judge);
        }
        let counts = self.judge.counts();
        let hex_str = &self.res.config.linecolor;
        let global_default_color = hex_to_color(hex_str,self.res.res_pack.info.line_perfect());
        self.res.judge_line_color = if counts[2] + counts[3] == 0 {
            if counts[1] == 0 {
                global_default_color
            } else {
                self.res.res_pack.info.line_good()
            }
        } else {
            WHITE
        };
        self.chart.update(&mut self.res);
        let res = &mut self.res;
        if res.config.interactive && is_key_pressed(KeyCode::Space) {
            if tm.paused() {
                if matches!(self.state, State::Playing) {
                    let now = tm.now();
                    if (tm.speed - res.config.speed as f64).abs() > 1e-3 {
                        reset_music_speed!(self, res, tm);
                    }
                    self.music.seek_to(now)?;
                    self.music.play()?;
                    tm.seek_to(now);
                    tm.resume();
                    self.pause_rewind = PauseRewind {
                        time: Some(now),
                        duration: Some(0.1),
                        dim: false
                    };
                    res.disable_hit_fx = true;
                }
            } else if matches!(self.state, State::Playing) && !self.pause_rewind.dim { // State::BeforeMusic
                if !self.music.paused() {
                    self.music.pause()?;
                }
                self.pause_rewind = PauseRewind {
                    time: None,
                    duration: None,
                    dim: false
                };
                tm.pause();
            }
        }
        if Self::interactive(res, &self.state) {
            if is_key_pressed(KeyCode::Left) {
                res.time -= 2.;
                let dst = (self.music.position() - 2.).max(0.);
                self.music.seek_to(dst)?;
                tm.seek_to(dst as f64);
                // 这条路径直接改 `res.time`，主更新里那处「往回跳」判断看不见它，所以在跳完
                // 这里自己复位一次（`res` 已经借着 `self.res`，和其余字段互不冲突）。
                let now = res.time;
                rewind!(self, res, tm, now);
            }
            if is_key_pressed(KeyCode::Right) {
                res.time += 5.;
                let dst = (self.music.position() + 5.).min(res.track_length as f64);
                self.music.seek_to(dst)?;
                tm.seek_to(dst as f64);

                self.pause_rewind = PauseRewind {
                    time: Some(tm.now()),
                    duration: Some(0.1),
                    dim: false
                };
                res.disable_hit_fx = true;
            }
            if is_key_pressed(KeyCode::Q) {
                self.should_exit = true;
            }
        }
        for effect in &mut self.effects {
            effect.update(&self.res);
        }
        if let Some((id, text)) = take_input() {
            let offset = self.offset().min(0.);
            match id.as_str() {
                "exercise_start" => {
                    if let Some(t) = parse_time(&text) {
                        if !(offset..self.res.track_length.min(self.exercise_range.end - 3.).max(offset)).contains(&t) {
                            show_message(tl!("ex-time-out-of-range")).error();
                        } else {
                            self.exercise_range.start = t;
                            show_message(tl!("ex-time-set")).ok();
                        }
                    } else {
                        show_message(tl!("ex-invalid-format")).error();
                    }
                }
                "exercise_end" => {
                    if let Some(t) = parse_time(&text) {
                        if !((self.exercise_range.start + 3.).max(offset).min(self.res.track_length)..self.res.track_length).contains(&t) {
                            show_message(tl!("ex-time-out-of-range")).error();
                        } else {
                            self.exercise_range.end = t;
                            show_message(tl!("ex-time-set")).ok();
                        }
                    } else {
                        show_message(tl!("ex-invalid-format")).error();
                    }
                }
                _ => return_input(id, text),
            }
        }
        Ok(())
    }

    fn touch(&mut self, tm: &mut TimeManager, touch: &Touch) -> Result<bool> {
        if self.mode == GameMode::Exercise && tm.paused() {
            let touch = Touch {
                position: touch.position * self.touch_scale(),
                ..touch.clone()
            };
            if self.exercise_btns.0.touch(&touch) {
                request_input("exercise_start", &fmt_time(self.exercise_range.start), tl!("ex-time-start"));
                return Ok(true);
            }
            if self.exercise_btns.1.touch(&touch) {
                request_input("exercise_end", &fmt_time(self.exercise_range.end), tl!("ex-time-end"));
                return Ok(true);
            }
        }
        Ok(false)
    }

    fn render(&mut self, tm: &mut TimeManager, ui: &mut Ui) -> Result<()> {
        let res = &mut self.res;
        // 「颠倒界面」的界面开关整帧不变，先存一份：后面几段会轮流借用 `self.res`，
        // 直接在 UI 那两处读 `res.config` 会把这次可变借用拖到帧尾。
        let flip_ui = res.config.flip_ui;

        let time = tm.now();
        let p = match self.state {
            State::Starting => {
                if time < Self::BEFORE_DURATION {
                    1. - (1. - time / Self::BEFORE_DURATION)
                } else {
                    1.
                }
            }
            State::BeforeMusic => 1.,
            State::Ending | State::Playing => {
                let t = time - res.track_length;
                1. - (t / Self::BEFORE_DURATION).clamp(0., 1.)
            }
        };
        let ratio = if res.config.chart_ratio != 1. && res.config.enter_animation {
            1. + (res.config.chart_ratio - 1.) * ease_in_out_quartic(p as f32)
        } else {
            res.config.chart_ratio
        };

        let has_noise_skin = self.chart.has_noise_skin() && res.config.render_block_area;
        if res.has_noise_skin != has_noise_skin {
            res.has_noise_skin = has_noise_skin;
            res.last_vp = (0, 0, 0, 0);
        }
        if res.update_size(ui.viewport) || self.mode == GameMode::View {
            set_camera(&res.camera);
        }

        // 拖影与鬼影都要保留上一帧的累积画面，抗锯齿既拿不到残影又要多算一遍，
        // 所以这两种模式下 `sample_count` 一律当 1 用（`Resource::update_size` 也不再建
        // 多重采样那张 `chart_target`）。
        let trail = res.config.preserve_framebuffer;
        let ghost = res.config.ghost_effect;
        let accumulate = trail || ghost;
        // 「透明背景」只保留当前帧；「鬼影效果」和它一样不画背景，但故意保留旧帧累积。
        let blank_bg = res.config.transparent_bg || ghost;
        if !ghost {
            self.ghost_started = false;
        }
        let msaa = res.config.sample_count > 1 && !accumulate;

        // camera setup
        let ui_viewport = {
            let render_scale = res.config.render_scale_factor();
            if render_scale < 1. {
                let scale = |v: i32| (v as f32 * render_scale).round() as i32;
                (scale(ui.viewport.0), scale(ui.viewport.1), scale(ui.viewport.2), scale(ui.viewport.3))
            } else {
                ui.viewport
            }
        };
        let vp = res.camera.viewport.unwrap_or(ui_viewport);
        // 拖影 / 鬼影：准备一张离屏累积缓冲（按窗口那一块建，与 `chart_target` 同尺寸）。
        // 不能直接靠屏幕——窗口的缓冲是交换链，macroquad 每帧开头还会清默认帧缓冲，
        // 上一帧的内容留不住。
        if accumulate {
            res.ensure_keep_target((ui_viewport.2 as u32, ui_viewport.3 as u32));
        } else if res.keep_target.is_some() {
            // 关掉拖影 / 鬼影就把那两张整屏缓冲还回去，别一直占着显存。
            res.keep_target = None;
        }
        // 谱面这一帧是否走离屏目标（而不是直接画在屏幕上）。
        let offscreen = accumulate || res.chart_target.is_some();
        let viewport_window = Some(ui_viewport);
        let viewport_chart = if offscreen {
            Some((vp.0 - ui_viewport.0, vp.1 - ui_viewport.1, vp.2, vp.3))
        } else {
            res.camera.viewport
        };

        let asp2_window = ui_viewport.2 as f32 / ui_viewport.3 as f32;
        let asp2_chart = vp.2 as f32 / vp.3 as f32;
        let asp2_ui = vp.3 as f32 / vp.2 as f32;
        let asp2_ui_window = ui_viewport.3 as f32 / ui_viewport.2 as f32;

        // 拖影 / 鬼影画进累积缓冲（单采样纹理），不走 `chart_target` 那张多重采样 FBO。
        let chart_onto = if accumulate {
            res.keep_target.as_ref().map(|it| it.output())
        } else {
            res.chart_target
                .as_ref()
                .map(|it| if msaa { it.input() } else { it.output() })
                .or(res.camera.render_target)
        };

        let h = 1. / res.aspect_ratio;
        // 鬼影重新开始时不要接上重新开始前的旧帧；拖影保持一直累积。
        let preserve_previous = !ghost || self.ghost_started;
        // 累积缓冲不会自己留住内容（实测不显式拷贝的话每帧都是空的），
        // 所以「不清除帧缓冲」只能靠每帧把上一帧显式铺回来。
        let last_frame = if accumulate && preserve_previous {
            res.keep_target.as_ref().and_then(|it| it.old_opt())
        } else {
            None
        };
        if accumulate {
            set_camera(&Camera2D {
                zoom: vec2(1., 1.),
                render_target: chart_onto,
                ..Default::default()
            });
            // 累积缓冲里可能还留着更早一帧的内容，先整张清掉再铺上一帧，
            // 免得透明像素每帧重复混合、越叠越实。
            clear_background(if blank_bg { BLANK } else { BLACK });
            // 上一帧直接走显存 blit 搬过来，不走纹理绘制：绘制会按源 alpha 再混合一次，
            // 半透明像素每帧都被乘一遍 alpha，几帧后旧画面就暗没了。
            if let (Some(last), Some(current)) = (last_frame, chart_onto) {
                let dim = res.keep_target.as_ref().map(|it| it.dim()).unwrap_or_default();
                crate::core::copy_fbo(crate::core::internal_id(last), crate::core::internal_id(current), dim);
            }
        }

        set_camera(&Camera2D {
            zoom: vec2(1., -asp2_window),
            viewport: if offscreen { None } else { viewport_window },
            render_target: chart_onto,
            ..Default::default()
        });
        // 清屏只发生在普通模式：累积模式上面已经清过并把上一帧铺回来了，
        // 这里再清一下就等于把要保留的历史帧扔掉。
        if !accumulate {
            clear_background(if blank_bg { BLANK } else { BLACK });
        }
        // 纯色背景优先：填了颜色就整屏铺这一种颜色，既不画谱面背景贴图、也不叠
        // `draw_background` 里那层 0.5 黑色压暗 —— 要的就是这个颜色本身。
        // 它不看 `render_bg`：噪域谱面自带的 `config.toml` 会把 `render_bg` 关掉，
        // 要是跟着一起关，用户填的底色就永远不出来了。
        // 非 Riztime 时段铺主题底色；关闭时退回谱面原背景，Riztime 色圆仍由谱面层画在上面。
        let riztime_base = self
            .chart
            .riztime
            .as_ref()
            .is_some_and(|riztime| riztime.non_riztime_bg);
        if blank_bg {
            // 透明背景：背景图、纯色、压暗都不画，保留透明底。
        } else if let Some(c) = res.config.solid_bg {
            let top = 1. / screen_aspect();
            draw_rectangle(-1., -top, 2., top * 2., Color::new(c[0], c[1], c[2], res.alpha));
        } else if let Some(riztime) = self
            .chart
            .riztime
            .as_ref()
            .filter(|riztime| riztime.non_riztime_bg)
        {
            // 带 Riztime 的谱面不显示曲绘：默认用谱面的主题底色铺满，背景圆由谱面层画在上面。
            let c = riztime.background_color();
            let top = 1. / screen_aspect();
            draw_rectangle(-1., -top, 2., top * 2., Color::new(c.r, c.g, c.b, c.a * res.alpha));
        } else if res.config.render_bg && !crate::core::message_sp::background_hidden(res) {
            if res.config.render_ui_milthm {
                // Milthm 的打歌背景：曲绘在加载时就按 `(宽 + 高) / 20` 糊过一遍（见
                // `LoadingScene::load_background`），这里只压自己的 `backgroundDim` 0.6 ——
                // 比 Phigros 那套 0.5 黑 + 谱面 `background_dim` 更暗，且不再叠第二层。
                draw_background_alpha(*res.background, 0.6 * res.alpha);
            } else {
                draw_background(*res.background, res.config.render_bg_dim);
            }
        }

        if res.config.render_bg_dim && !blank_bg && !riztime_base && res.config.chart_ratio >= 1. {
            let dim_alpha = 0.7;
            //let alpha = res.alpha * (1. - dim_alpha) + dim_alpha;    
            let dim = Color::new(0.1, 0.1, 0.1, dim_alpha * res.alpha);
            let x_range = vp.0 as f32 / ui_viewport.2 as f32;
            let y_range =  vp.1 as f32 / vp.3 as f32;
            draw_rectangle(-1., -h,x_range * 2., h * 2., dim); // Left
            draw_rectangle(1., -h,-x_range * 2., h * 2., dim); // Right
            draw_rectangle(-1., -h,2., -y_range * 2., dim); // Top
            draw_rectangle(-1., h,2., y_range * 2., dim); // Bottom
            // 「背景暗淡」压的是谱面背景图；纯色背景底下没有图，再压一层就不是用户填的颜色了。
            // Milthm UI已按 0.6 压过一次，这里不再叠第二层。
            if res.config.solid_bg.is_none() && !res.config.render_ui_milthm {
                draw_rectangle(x_range * 2. - 1., -h, (1. - x_range * 2.) * 2., h * 2., Color::new(0., 0., 0., res.alpha * res.info.background_dim));
            }
        }

        let chart_zoom = if res.config.chart_ratio < 1. { vec2(asp2_chart / asp2_window * ratio, -asp2_chart * ratio) } else { vec2(1. * ratio, -asp2_chart * ratio) };
        let chart_viewport = if res.config.chart_ratio < 1. { viewport_window } else { viewport_chart };
        let effect_chart_rect = {
            let (x, y, w, h) = if res.config.chart_ratio < 1. {
                (0, 0, ui_viewport.2, ui_viewport.3)
            } else {
                viewport_chart.unwrap_or(ui_viewport)
            };
            let half_w = w as f32 * chart_zoom.x.abs().min(1.) * 0.5;
            let half_h = h as f32 * (chart_zoom.y.abs() / res.aspect_ratio).min(1.) * 0.5;
            let center_x = x as f32 + w as f32 * 0.5;
            let center_y = y as f32 + h as f32 * 0.5;
            let left = (center_x - half_w).round() as i32;
            let bottom = (center_y - half_h).round() as i32;
            (left, bottom, (center_x + half_w).round() as i32 - left, (center_y + half_h).round() as i32 - bottom)
        };
        // 噪域图层用的是它自己那台相机的投影矩阵反解（见 `shader.rs::draw_layer_at`），
        // 于是谱面按 `chartRatio` 放大/缩小时噪域纹丝不动。这里把谱面相机相对噪域相机的
        // 缩放比（`ratio` × 两侧视口尺寸比）记下来，噪域图层再乘回去就跟谱面同步了。
        // `chartRatio == 1.` 时两个视口相同、`ratio` 也是 1.`，结果恒为 `[1., 1.]`。
        {
            let vp_chart_eff = chart_viewport.unwrap_or(ui.viewport);
            res.block_area_chart_scale = [ratio * vp_chart_eff.2 as f32 / ui.viewport.2 as f32, ratio * vp_chart_eff.3 as f32 / ui.viewport.3 as f32];
        }

        if res.config.render_bg_dim && !blank_bg && !riztime_base && res.config.chart_ratio < 1. {
            set_camera( &Camera2D {
                zoom: chart_zoom,
                viewport: chart_viewport,
                ..Default::default()
            });
            self.gl.quad_gl.render_pass(chart_onto.map(|it| it.render_pass));
            // 同上：纯色背景不叠这层压暗（谱面底色由用户填的那个颜色决定）；Milthm 也已压过。
            if res.config.solid_bg.is_none() && !res.config.render_ui_milthm {
                draw_rectangle(-1., -h, 2., h * 2., Color::new(0., 0., 0., res.alpha * res.info.background_dim));
            }
        }

        let angle = if res.config.rotation_mode {
            GYRO.lock().unwrap().get_angle()
        } else {
            0.
        };
        let chart_camera = Camera2D {
            zoom: chart_zoom,
            viewport: chart_viewport.map(|(x, y, w, h)| {
                if res.info.fold_animation && matches!(self.state, State::Starting) {
                    let scale_x = (1. - (1. - time / Self::BEFORE_TIME).clamp(0., 1.).powi(3)).powf(2.0) as f32;
                    let new_w = (w as f32 * scale_x).round() as i32;
                    let dx = (w - new_w) / 2;
                    (x + dx, y, new_w, h)
                } else if res.info.fold_animation && matches!(self.state, State::Ending) {
                    let t = time - res.track_length - WAIT_TIME;
                    let scale_x = (1. - (t / (Self::WAIT_AFTER_TIME)).clamp(0., 1.).powi(2)).powf(2.0) as f32;
                    let new_w = (w as f32 * scale_x).round() as i32;
                    let dx = (w - new_w) / 2;
                    (x + dx, y, new_w, h)
                } else {
                    (x, y, w, h)
                }
            }),
            rotation: angle.to_degrees(),
            ..Default::default()
        };
        set_camera(&chart_camera);
        self.gl.quad_gl.render_pass(chart_onto.map(|it| it.render_pass));
        res.line_debug_labels.clear();
        // Rizline 谱面的画面整块交给移植来的渲染器（判定线、轨道、演出、镜头缩放都按谱面原样）。
        // 「Phi 样式」把按键贴图与打击特效换成 DPS 资源包里那套，位置、大小、下落与缩放全不动。
        if let Some(rizline) = self.rizline.as_ref() {
            let vp = chart_camera.viewport.unwrap_or((0, 0, ui.viewport.2, ui.viewport.3));
            let skin = res.config.rizline_phi_style.then_some(&res.res_pack.note_style);
            // 「Phi 样式」的背景由 Rizline 相机自己重铺一遍：引擎那层背景写在离屏 FBO 上，
            // 从那台相机看过去是空的。
            let background = skin.filter(|_| !blank_bg).map(|_| crate::rizline::PhiBackground {
                solid: res.config.solid_bg,
                texture: res.config.render_bg.then_some(&res.background),
                dim: res.config.render_bg_dim,
            });
            // 打击特效：引擎粒子挂在谱面相机上，Rizline 这里换了自己的相机，坐标对不上，
            // 所以把资源包里的 `hit_fx` 图集交给 Rizline 的渲染器自己放（图与时长同源）。
            let hit_fx = skin.map(|_| crate::rizline::PhiHitFx {
                texture: &res.res_pack.hit_fx,
                cols: res.res_pack.info.hit_fx.0,
                rows: res.res_pack.info.hit_fx.1,
                duration: res.res_pack.info.hit_fx_duration,
                scale: res.res_pack.info.hit_fx_scale,
                // 颜色直接问 Phigros 那一侧要，别在这里再写一份配色。
                color: crate::core::Note::hit_fx_color(&*res, true, &crate::core::NoteKind::Click),
            });
            rizline.render(
                &mut self.gl,
                res.chart_onto(),
                vp,
                res.time,
                skin,
                background,
                hit_fx,
                blank_bg,
            );
        } else {
            let mut ranges: Vec<(f32, f32)> = Vec::new();
            for effect in &self.chart.extra.effects {
                if effect.is_active() && effect.targets_chart() {
                    if let Some(range) = effect.target_range {
                        if !ranges.contains(&range) {
                            ranges.push(range);
                        }
                    }
                }
            }
            // 被 targetRange 覆盖的对象先从底图排除，各自渲染到透明层，跑完效果再叠回。
            res.depth_exclude.borrow_mut().clear();
            for &range in &ranges {
                res.depth_exclude.borrow_mut().push(range);
            }
            self.chart.render(ui, res);
            res.depth_exclude.borrow_mut().clear();

            if !ranges.is_empty() && res.chart_target.is_some() {
                let mut boundaries: Vec<f32> = Vec::new();
                for &(min, max) in &ranges {
                    boundaries.push(min);
                    boundaries.push(max);
                }
                boundaries.sort_by(|a, b| a.partial_cmp(b).unwrap_or(std::cmp::Ordering::Equal));
                boundaries.dedup_by(|a, b| (*a - *b).abs() < f32::EPSILON);
                let object_depths = self.chart.object_depths();
                let mut segments: Vec<(f32, f32, Vec<usize>)> = Vec::new();
                for pair in boundaries.windows(2) {
                    let (min, max) = (pair[0], pair[1]);
                    if max <= min || !object_depths.iter().any(|d| *d >= min && *d < max) {
                        continue;
                    }
                    let effects: Vec<usize> = self
                        .chart
                        .extra
                        .effects
                        .iter()
                        .enumerate()
                        .filter(|(_, effect)| {
                            effect.is_active()
                                && effect.targets_chart()
                                && effect.target_range.is_some_and(|(a, b)| a < max && b > min)
                        })
                        .map(|(index, _)| index)
                        .collect();
                    if !effects.is_empty() {
                        segments.push((min, max, effects));
                    }
                }
                if !segments.is_empty() {
                    let dim = res.chart_target.as_ref().unwrap().dim();
                    let mut pool = std::mem::take(&mut res.effect_layers);
                    pool.retain(|target| target.dim() == dim);
                    while pool.len() < segments.len() {
                        pool.push(MSRenderTarget::new(dim, 1));
                    }
                    res.ensure_layer_compositor();
                    for (min, max, effects) in &segments {
                        let mut layer = pool.pop().unwrap();
                        {
                            let mut layer_camera = chart_camera.clone();
                            layer_camera.render_target = Some(layer.output());
                            unsafe { get_internal_gl() }.flush();
                            set_camera(&layer_camera);
                            clear_background(BLANK);
                            res.depth_filter.set(Some((*min, *max)));
                            res.depth_exclude.borrow_mut().clear();
                            self.chart.render_masked_objects(ui, res);
                            res.depth_filter.set(None);
                            unsafe { get_internal_gl() }.flush();
                        }
                        // `Effect::render` 始终操作 `res.chart_target`，这里临时把对象层放进这个槽位。
                        let main_target = res.chart_target.take().unwrap();
                        res.chart_target = Some(layer);
                        // 图层是用谱面相机（y 轴向下）画进离屏纹理的，跑效果时换成
                        // 和全局效果相同的 y 轴向上全屏相机；否则全屏四边形会上下翻转，
                        // 整个目标层里的按键都会倒过来。
                        set_camera(&Camera2D {
                            zoom: vec2(1., asp2_chart),
                            ..Default::default()
                        });
                        for &effect_index in effects {
                            self.chart.extra.effects[effect_index].render_unmasked(res, effect_chart_rect);
                        }
                        layer = res.chart_target.take().unwrap();
                        res.chart_target = Some(main_target);
                        set_camera(&Camera2D {
                            zoom: vec2(1., asp2_chart),
                            ..Default::default()
                        });
                        let texture = layer.output().texture;
                        res.composite_layer(texture);
                        pool.push(layer);
                    }
                    res.effect_layers = pool;
                    set_camera(&chart_camera);
                    self.gl.quad_gl.render_pass(chart_onto.map(|it| it.render_pass));
                }
            }
            res.force_position_quads.borrow_mut().clear();
            res.note_noise_quads.borrow_mut().clear();
            res.line_noise_quads.borrow_mut().clear();
            res.note_pos_map.clear();
        }
        // 打击特效（`emitter`）与坏键标记跟谱面同一层：拖影下必须画进累积缓冲。
        // 若这里回落到默认 framebuffer（拖影没有 `chart_target`，旧写法就会回落到屏幕），
        // 它们画在屏幕上、随后被整块拷屏的累积画面盖掉 —— 拖影下看不到打击特效就是这个原因。
        self.gl.quad_gl.render_pass(res.chart_onto().map(|it| it.render_pass));

        self.bad_notes.retain(|dummy| dummy.render(res));
        let t = tm.real_time();
        let dt = (t - std::mem::replace(&mut self.last_update_time, t)) as f32;
        if res.config.particle && self.rizline.is_none() {
            res.emitter.draw(dt);
            // 「Milthm UI」的散射细条与命中圈同一层（拖影下一起进累积缓冲）。
            res.draw_milthm_scatter(dt);
        }

        if !res.no_effect {
            set_camera(&Camera2D {
                zoom: vec2(1., asp2_chart),
                ..Default::default()
            });
            for effect in &self.chart.extra.effects {
                if effect.targets_chart() && effect.target_range.is_none() {
                    effect.render(res, effect_chart_rect);
                }
            }
            // 「Message SP」：整套演出盖在谱面自带 effects 之后、界面之前 ——
            // 它压的是背景与谱面（判定线、音符、粒子），界面不该跟着一起反相或白掉。
            crate::core::message_sp::render(res);
        }

        // 只作用在界面层（`targetRange` 与 `8..16` 相交）的效果：
        // 把界面单独画进一张透明缓冲，先在缓冲上跑效果，再按预乘 alpha 混回谱面画面。
        let ui_effect_active = !res.no_effect
            && res.chart_target.is_some()
            && self.chart.extra.effects.iter().any(|effect| effect.is_active() && effect.targets_ui());
        let mut ui_target = None;
        if ui_effect_active {
            let dim = res.chart_target.as_ref().unwrap().dim();
            res.ensure_ui_layer(dim);
            ui_target = res.ui_layer_target();
        }
        if let Some(target) = ui_target {
            self.gl.quad_gl.render_pass(Some(target.render_pass));
            clear_background(BLANK);
        }

        {
            set_camera(&Camera2D {
                zoom: if res.config.chart_ratio < 1. { vec2(asp2_ui_window * ratio, -1. * ratio) } else { vec2(asp2_ui * ratio, -1. * ratio) },
                viewport: chart_viewport,
                render_target: ui_target.or_else(|| self.res.chart_onto()),
                ..Default::default()
            });
            // 「颠倒界面」：屏幕上的界面整体转 180° —— 每个元素绕自身包围盒中心转，
            // 位置照旧（分数仍在右上角，只是倒过来）。画完立刻关掉，判定线文字、
            // 待判染色那些走 `Chart` 模型的绘制只跟谱面镜像走。
            ui.flip_ui = flip_ui;
            self.ui(ui, tm)?;
            ui.flip_ui = false;
        }
        if ui_target.is_some() {
            self.gl.flush();
            set_camera(&Camera2D {
                zoom: vec2(1., asp2_chart),
                ..Default::default()
            });
            let effects = &self.chart.extra.effects;
            self.res.apply_ui_effects_and_composite(effects, effect_chart_rect);
        }

        // 方块图层：放在最高层 —— 压在分数 / 连击 / 暂停键（`renderUiPause` 等）以及
        // 判定线、音符之上。必须在上面那次 MSAA `blit()` 之后，所以直接写已解析的
        // `chart_target.output()`（见 `Chart::render_block_area`）。
        //
        // 相机单独设一趟：噪域图层画的是「一个全屏四边形 + 逐像素掩码」，四边形经
        // `chart_to_base` 变换后的 clip 范围就是它真正铺满的区域。若沿用上面那台 UI 相机
        // （`zoom = vec2(asp2_ui * ratio, -ratio)`），`chart_to_base` 里的 `k = ratio` 会把
        // 复合矩阵变成 `diag(k, k * aspect)` ⇒ 四边形只盖住屏幕中央 `k × k` 那块，
        // `chartRatio < 1` 时噪域就被生生切在一个居中矩形里（1280x720、ratio=0.53 时正好
        // 678x381，证据 `out\ba\scheck\hate_cr053_2.png`）。这里改成 `zoom = vec2(1., -aspect)`
        // 并让 `chart_to_base` 取单位阵：四边形 `draw_rectangle(-1., -1./aspect, 2., 2./aspect)`
        // 的 clip 就是 `±1`，铺满整屏；谱面缩放整条交给掩码（`render_displaced` 按
        // `block_area_chart_scale` 缩放方块几何），于是原本落在可视区外的方块也能画出来。
        // 拖影下噪域不能画进累积缓冲：它每帧都是一层半透明叠加（方块材质是
        // `One / OneMinusSrcAlpha`，禁用层更是纯加算），叠进累积缓冲就等于每帧再叠一次，
        // 几帧就烧成一片白。这两种模式改成等累积画面拷到屏幕之后再画 —— 那时它采样到的
        // 是当帧（含残影）的画面，画完即弃，不会回头污染累积缓冲。
        {
            set_camera(&Camera2D {
                zoom: vec2(1., self.res.aspect_ratio),
                render_target: self.res.chart_onto(),
                ..Default::default()
            });
            // 视口放开成「整张目标」（`apply_viewport(0, 0, pass_w, pass_h)`）。
            self.gl.quad_gl.viewport(None);
            // 噪域是加算混合的整屏后处理，叠进累积缓冲会逐帧加亮、几帧就糊成一片白，
            // 所以两种模式都只在拷屏之后画一次（见下面 `noise_on_screen`）。
            if !accumulate {
                self.chart.render_block_area(&mut self.res);
            }
        }

        if !self.res.no_effect && !self.effects.is_empty() {
            set_camera(&Camera2D {
                zoom: vec2(1., asp2_window),
                ..Default::default()
            });
            for effect in &self.effects {
                effect.render(&mut self.res, effect_chart_rect);
            }
        }

        // 游玩模式的暂停压暗画在 `overlay_ui` 的 `phira_pause_menu` 里（跟着界面一起缩放），
        // 这里不再整屏压一层：预览模式的暂停界面本来就不压暗。

        {
            set_camera(&Camera2D {
                zoom: vec2(1., -asp2_window),
                viewport: viewport_window,
            render_target: self.res.chart_onto(),
                ..Default::default()
            });
            if self.mode == GameMode::TweakOffset {
                self.tweak_offset(ui, Self::interactive(&self.res, &self.state), tm);
            }
            if self.res.config.touch_debug {
                for touch in Judge::get_touches(1.0, self.res.config.render_scale_factor()) {
                    ui.fill_circle(touch.position.x, touch.position.y, 0.04, Color { a: 0.4, ..RED });
                }
            }
        }
        
        {
            set_camera(&Camera2D {
                zoom: vec2(1., -asp2_chart),
                viewport: viewport_chart,
                render_target: self.res.chart_onto(),
                ..Default::default()
            });
            // 「颠倒界面」：暂停菜单等覆盖层同属屏幕界面，一起转（见上面 HUD 那处）。
            ui.flip_ui = flip_ui;
            self.overlay_ui(ui, tm)?;
            ui.flip_ui = false;
        }

        // 「待判按键」染色：噪域之后单独走一小趟，相机与**谱面那一趟**完全一致
        //（同一台 `chart_zoom` + `chart_viewport`、同一张 `chart_target.output()`），
        // 而且这一趟是让按键用**自己的**绘制代码再画一遍（旋转 / 移动时间 / 长条头尾 /
        // 双押贴图全都天然一致），所以不会被噪域糊住。
        {
            set_camera(&Camera2D {
                zoom: chart_zoom,
                viewport: chart_viewport,
                render_target: self.res.chart_onto(),
                ..Default::default()
            });
            self.chart.render_pending_tint(ui, &mut self.res);
        }

        // 「噪域画在着色器上层」：方块/描边是加算混合的，被全局双色着色器压过一遍之后
        // 就只剩浅灰，看不出噪域在动哪儿。开关打开时在着色器**之后**再把噪域图层铺一遍 ——
        // 这一层不覆写任何材质参数，纯粹是同一份噪域再画一次，叠在着色器成品之上。
        if self.res.config.block_area_reveal && !accumulate {
            set_camera(&Camera2D {
                zoom: vec2(1., self.res.aspect_ratio),
                render_target: self.res.chart_onto(),
                ..Default::default()
            });
            self.gl.quad_gl.viewport(None);
            self.chart.render_noise_reveal(&self.res);
        } else if !self.res.no_effect && self.effects.iter().any(|effect| effect.is_active())
            && self.res.config.render_block_area && self.res.config.block_area_draw_on_top
        {
            set_camera(&Camera2D {
                zoom: vec2(1., self.res.aspect_ratio),
                render_target: self.res.chart_onto(),
                ..Default::default()
            });
            self.gl.quad_gl.viewport(None);
            self.chart.render_block_area(&mut self.res);
        }

        // 「QZKAGO」：整屏异象闪现。素材是游戏自己的整屏截图，因此画在整帧的最后，
        // 连判定线、按键与界面一起盖住（相机会话与最后拷屏那一趟一致）。
        {
            set_camera(&Camera2D {
                zoom: vec2(1., asp2_window),
                viewport: viewport_window,
                render_target: self.res.chart_onto(),
                ..Default::default()
            });
            crate::core::qzkago_sp::render(&mut self.res);
        }

        if !self.res.line_debug_labels.is_empty() {
            set_camera(&Camera2D { render_target: self.res.chart_onto(), ..chart_camera });
            for label in self.res.line_debug_labels.drain(..) {
                self.gl.quad_gl.push_model_matrix(crate::ext::nalgebra_to_glm(&label.model));
                ui.text(label.text)
                    .pos(0., -label.size * 0.1)
                    .anchor(0.5, 1.)
                    .size(label.size)
                    .color(label.color)
                    .draw();
                self.gl.quad_gl.pop_model_matrix();
            }
        }

        if self.res.config.chart_debug_ui {
            set_camera(&Camera2D {
                zoom: if self.res.config.chart_ratio < 1. {
                    vec2(asp2_ui_window * ratio, -ratio)
                } else {
                    vec2(asp2_ui * ratio, -ratio)
                },
                viewport: chart_viewport,
                render_target: self.res.chart_onto(),
                ..Default::default()
            });
            ui.flip_ui = flip_ui;
            self.render_debug_ui(ui);
            ui.flip_ui = false;
        }

        // 拖影 / 鬼影的噪域补画在拷屏之后（累积缓冲不能被它们污染），画完即弃。
        let noise_on_screen = accumulate;

        // 拖影 / 鬼影要把累积缓冲整块拷到屏幕。
        let copy_target = if accumulate {
            self.res.keep_target.as_ref().map(|it| it.output())
        } else {
            self.res.chart_target.as_ref().map(|it| it.output())
        };
        if copy_target.is_some()
            && (accumulate
                || !self.res.no_effect
                || self.res.has_noise_skin
                || msaa
                || self.res.config.render_scale_factor() < 1.)
        {
            if let Some(target) = copy_target {
                self.gl.flush();
                self.gl.quad_gl.viewport(None);
                set_camera(&Camera2D {
                    zoom: vec2(1., asp2_window),
                    render_target: self.res.camera.render_target,
                    viewport: Some(ui.viewport),
                    ..Default::default()
                });
                // 透明背景要「只剩当前帧」，鬼影 / 拖影的累积结果也要整块替换外层画面：
                // 外层先清掉，免得半透明像素和上一帧再次混合。
                if accumulate {
                    clear_background(if blank_bg { BLANK } else { BLACK });
                } else if self.res.config.transparent_bg && !ghost {
                    clear_background(BLANK);
                }
                draw_texture_ex(
                    target.texture,
                    -1.,
                    -ui.top,
                    WHITE,
                    DrawTextureParams {
                        dest_size: Some(vec2(2., ui.top * 2.)),
                        ..Default::default()
                    },
                );
                if noise_on_screen {
                    // 与常规模式那趟完全一样的相机与视口：整张默认 framebuffer。
                    set_camera(&Camera2D {
                        zoom: vec2(1., self.res.aspect_ratio),
                        render_target: self.res.camera.render_target,
                        ..Default::default()
                    });
                    self.gl.quad_gl.viewport(None);
                    self.chart.render_block_area(&mut self.res);
                    if self.res.config.block_area_reveal {
                        self.chart.render_noise_reveal(&self.res);
                    }
                }
            }
        } else {
            self.gl.flush();
        }

        // 把本帧的成品定格成下一帧要铺回来的「上一帧」。
        if ghost {
            self.ghost_started = true;
        }
        if accumulate {
            self.gl.flush();
            if let Some(target) = &mut self.res.keep_target {
                target.swap();
            }
        }

        if self.res.config.auto_tweak_offset {
            push_frame_time(&mut self.res.frame_times, tm.real_time());
        }
        
        Ok(())
    }

    fn next_scene(&mut self, tm: &mut TimeManager) -> NextScene {
        // 没动过速度滑条时也要记下这次用的速度（「记住谱面速度」读这个值）。
        crate::scene::LAST_PLAY_SPEED.store(self.res.config.speed.to_bits(), std::sync::atomic::Ordering::Relaxed);
        if self.should_exit {
            if tm.paused() {
                tm.resume();
            }
            tm.speed = 1.0;
            tm.adjust_time = false;
            match self.mode {
                GameMode::Normal | GameMode::Exercise | GameMode::NoRetry | GameMode::View => NextScene::Pop,
                GameMode::TweakOffset => NextScene::PopWithResult(Box::new(None::<f32>)),
            }
        } else if let Some(next_scene) = self.next_scene.take() {
            tm.speed = 1.0;
            tm.adjust_time = false;
            next_scene
        } else {
            NextScene::None
        }
    }
}
