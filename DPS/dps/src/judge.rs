use crate::{
    config::Config,
    core::{BadNote, Chart, NOTE_WIDTH_RATIO_BASE, Note, NoteKind, Point, Resource, Vector, block_touch_blocked, touch_inset_world},
    ext::{NotNanExt, get_viewport},
    score::{plan_lead, PlanJudgement},
};
use macroquad::prelude::{
    utils::{register_input_subscriber, repeat_all_miniquad_input},
    *,
};
use miniquad::{EventHandler, MouseButton};
use once_cell::sync::Lazy;
use rustc_hash::{FxHashMap, FxHashSet};
use sasa::{PlaySfxParams, Sfx};
use serde::Serialize;
use std::{cell::RefCell, collections::HashMap, num::FpCategory};

/// 「宽判」的时间范围（秒，开区间）：蓝键 / 长条头部的 Perfect / Good / Bad。
pub const LIMIT_PERFECT: f64 = 0.08;
pub const LIMIT_GOOD: f64 = 0.18;
pub const LIMIT_BAD: f64 = 0.22;

/// 黄键的时间范围：宽判严判一致，而且是闭区间（可以取到 100ms）。
pub const LIMIT_DRAG: f64 = 0.1;

/// 红键的时间范围 = 蓝键 Perfect 的 1.75 倍。
const FLICK_TIME_RATIO: f64 = 1.75;

/// 垂直判定半宽（world unit，1 world unit = 屏幕高度 / 10）。
///
/// 蓝键 / 长条 ±1.9，黄键 / 红键 ±2.1 —— 官方就是两套宽度，黄红键比蓝键宽一圈。
const CLICK_RANGE: f64 = 1.9;
const SLIDE_RANGE: f64 = 2.1;

/// 长条在尾部之前多久结算（结算后可以提前松手），以及超过尾部多久才补判 Miss。
const HOLD_TAIL_EARLY: f64 = 0.22;
const HOLD_TAIL_LATE: f64 = 0.25;

/// 黄键 / 红键都要等到判定线附近才真正结算。
const SLIDE_SETTLE: f64 = 0.005;

/// 「抬手保护」：允许手指连续离开长条的帧数（初值就是允许的帧数，再超一帧就 Miss）。
const HOLD_SAFE_FRAMES: i8 = 2;

/// 划动触发的速度阈值系数：`u = 0.06 / 380 * dpi`（单位是「每 1/60 秒的 world unit 位移」）。
const FLICK_TRIGGER_RATIO: f32 = 0.06;
const FLICK_DPI_BASE: f32 = 380.;

/// 一帧生效的判定时间窗（秒）。
///
/// 宽判直接取常量；严判（课题模式）是 `0.04 / 0.09 / 0.14` 再加上「最近最多 10 帧平均帧时间
/// 的一半」，帧率越高补偿越小。红键始终是 Perfect 的 1.75 倍，黄键固定在 0.1 不随严判变。
#[derive(Clone, Copy, Debug)]
pub struct JudgeWindows {
    pub perfect: f64,
    pub good: f64,
    pub bad: f64,
    pub flick: f64,
    pub drag: f64,
}

impl JudgeWindows {
    pub const WIDE: Self = Self {
        perfect: LIMIT_PERFECT,
        good: LIMIT_GOOD,
        bad: LIMIT_BAD,
        flick: LIMIT_PERFECT * FLICK_TIME_RATIO,
        drag: LIMIT_DRAG,
    };

    /// 严判（课题模式）：`frame_time` 是最近若干帧的平均帧时间（秒）。
    pub fn strict(frame_time: f64) -> Self {
        let pad = frame_time.max(0.) * 0.5;
        let perfect = 0.04 + pad;
        Self {
            perfect,
            good: 0.09 + pad,
            bad: 0.14 + pad,
            flick: perfect * FLICK_TIME_RATIO,
            drag: LIMIT_DRAG,
        }
    }
}

pub fn play_sfx(sfx: &mut Sfx, config: &Config) {
    if config.volume_sfx <= 1e-2 {
        return;
    }
    // 渲染期间不实时出声（见 `crate::ext::audio_silent`）：成片里的按键音轨由渲染器按谱面
    // 音头离线合成，跟这里的实时播放无关。
    if crate::ext::audio_silent() {
        return;
    }
    let _ = sfx.play(PlaySfxParams {
        amplifier: config.volume_sfx,
    });
}

/// wasm 侧没有可用的音频后端（`sasa` 在浏览器里是空实现），按键音效改成排队交给页面：
/// 每次该出声时把音效名投进队列，页面用 WebAudio 播 `assets/<名字>.ogg`。
#[cfg(target_arch = "wasm32")]
pub mod wasm_sfx {
    use std::sync::Mutex;

    static QUEUE: Mutex<Vec<&'static str>> = Mutex::new(Vec::new());

    pub fn push(name: &'static str) {
        if let Ok(mut q) = QUEUE.lock() {
            q.push(name);
        }
    }

    /// 取走排队的音效名，用逗号拼起来（一次调用把队列清空）。
    pub fn take() -> String {
        match QUEUE.lock() {
            Ok(mut q) => {
                if q.is_empty() {
                    String::new()
                } else {
                    let s = q.join(",");
                    q.clear();
                    s
                }
            },
            Err(_) => String::new(),
        }
    }
}

/// 队列化的按键音效：条件与 `play_sfx` 一致，只是把名字交给页面。
#[cfg(target_arch = "wasm32")]
fn queue_sfx(name: &'static str, config: &Config) {
    // 引擎自己能用 WebAudio 出声时就不用记名字了，否则页面那份音效桥会再把同一个音播一遍。
    if config.volume_sfx > 1e-2
        && !crate::ext::audio_silent()
        && !crate::ext::wasm_audio_native()
    {
        wasm_sfx::push(name);
    }
}

#[cfg(not(target_arch = "wasm32"))]
fn queue_sfx(_name: &'static str, _config: &Config) {}

#[cfg(target_arch = "wasm32")]
fn get_uptime() -> f64 {
    web_sys::window()
        .and_then(|it| it.performance())
        .map(|it| it.now() * 1e-3)
        .unwrap_or(0.)
}

#[cfg(all(not(target_os = "windows"), not(target_os = "ios"), not(target_arch = "wasm32")))]
fn get_uptime() -> f64 {
    let mut time = libc::timespec { tv_sec: 0, tv_nsec: 0 };
    let ret = unsafe { libc::clock_gettime(libc::CLOCK_MONOTONIC, &mut time) };
    assert!(ret == 0);
    time.tv_sec as f64 + time.tv_nsec as f64 * 1e-9
}

#[cfg(target_os = "ios")]
fn get_uptime() -> f64 {
    use crate::objc::*;
    unsafe {
        let process_info: ObjcId = msg_send![class!(NSProcessInfo), processInfo];
        msg_send![process_info, systemUptime]
    }
}

#[cfg(target_os = "windows")]
fn get_uptime() -> f64 {
    miniquad::native::windows::get_uptime()
}

#[derive(Debug, Clone)]
pub enum HitSound {
    None,
    Click,
    Flick,
    Drag,
    Custom(String),
}

impl HitSound {
    pub fn play(&self, res: &mut Resource) {
        match self {
            HitSound::None => {}
            HitSound::Click => {
                if check_hitsound(&mut res.played_hitsounds_count, "click") {
                    queue_sfx("click", &res.config);
                    play_sfx(&mut res.sfx_click, &res.config)
                }
            },
            HitSound::Flick => {
                if check_hitsound(&mut res.played_hitsounds_count, "flick") {
                    queue_sfx("flick", &res.config);
                    play_sfx(&mut res.sfx_flick, &res.config)
                }
            },
            HitSound::Drag => {
                if check_hitsound(&mut res.played_hitsounds_count, "drag") {
                    queue_sfx("drag", &res.config);
                    play_sfx(&mut res.sfx_drag, &res.config)
                }
            },
            HitSound::Custom(s) => {
                if let Some(sfx) = res.extra_sfxs.get_mut(s) {
                    if check_hitsound(&mut res.played_hitsounds_count, s) {
                        play_sfx(sfx, &res.config)
                    }
                }
            }
        }
    }

    pub fn default_from_kind(kind: &NoteKind) -> Self {
        match kind {
            NoteKind::Click => HitSound::Click,
            NoteKind::Flick => HitSound::Flick,
            NoteKind::Drag => HitSound::Drag,
            NoteKind::Hold { .. } => HitSound::Click,
        }
    }
}

fn check_hitsound(map: &mut HashMap<String, u8, rustc_hash::FxBuildHasher>, sfx: &str) -> bool {
    let count = map.entry(sfx.to_string()).or_insert(0);
    if *count < 5 {
        *count += 1;
        true
    } else {
        false
    }
}

/// 划动手势的识别（官方的「划动触发」）。
///
/// 位置一律用 world unit（`1 = 屏幕高度 / 10`），位移按「每 1/60 秒」折算，所以 60 帧与
/// 120 帧下的手感差异只来自帧内位移本身，而不是帧率。
///
/// 两帧位移 `d0`（上一帧）与 `d1`（这一帧）：先算 `d1` 在 `d0` 方向上的投影速度（`|d0|` 太小时
/// 按 0 算，这就是「红键 Phira 化」的入口）；投影速度够大说明还在同一次划动里，不动标记；
/// 投影速度变小（或本来就没在划）时才拿 `|d1|` 判断这一帧算不算一次新的划动。
pub struct FlickTracker {
    /// `u = 0.06 / 380 * dpi`
    threshold: f32,
    last_point: Point,
    last_delta: Option<Vector>,
    last_time: f32,
    /// 官方的 `isNewFlick`：被红键匹配取走后置 false，所以一次划动最多判一个红键。
    flicked: bool,
    stopped: bool,
}

impl FlickTracker {
    pub fn new(dpi: u32, time: f32, point: Point) -> Self {
        Self {
            threshold: FLICK_TRIGGER_RATIO * dpi as f32 / FLICK_DPI_BASE,
            last_point: point,
            last_delta: None,
            last_time: time,
            flicked: false,
            stopped: true,
        }
    }

    pub fn push(&mut self, time: f32, position: Point) {
        let d1 = position - self.last_point;
        self.last_point = position;
        let dt = time - self.last_time;
        self.last_time = time;
        if !(dt > 0.) {
            self.last_delta = Some(d1);
            return;
        }
        let scale = 60. * dt;
        let mut v_rel = 0.;
        if let Some(d0) = self.last_delta {
            let len = d0.magnitude();
            if len > 0.1 {
                v_rel = d0.dot(&d1) / len / scale;
            }
        }
        if v_rel < self.threshold || self.stopped {
            if d1.magnitude() / scale >= self.threshold * 5. {
                self.flicked = true;
                self.stopped = false;
            } else {
                self.flicked = false;
                self.stopped = true;
            }
        }
        self.last_delta = Some(d1);
    }
}

#[derive(Debug, Clone)]
pub enum JudgeStatus {
    NotJudged,
    /// 黄键 / 红键已经匹配到、正等判定线（也可能是一个被提前点到的长条在等 Good）。
    PreJudge,
    Judged,
    /// 正在按住的长条：头部判定是否 Perfect、头部判定时刻、头部时间差、剩余抬手保护帧数、
    /// 分数是否已经结算（见 [`JudgeStatus::is_scored`]）。
    Hold(bool, f64, f64, i8, bool),
}

impl JudgeStatus {
    /// 分数是否已经结算完：`Judged`，或「已经结算、但还按着到真实尾部」的长条
    /// （`Hold(.., true)`）。
    ///
    /// 长条在尾部前 `HOLD_TAIL_EARLY` 秒就结算，而 `Judged` 同时是 **miss 的渲染状态**
    /// （`note.rs` 里 `Judged` 的按键按 0.5 透明画）和溺水 / 岩浆的「已判定」判据，所以
    /// 结算之后不能马上改成 `Judged`，要一直保持 `Hold` 到真实尾部。判断「分数已经拿过」
    /// 的地方走这里，而不是只认 `Judged`。
    pub fn is_scored(&self) -> bool {
        match self {
            JudgeStatus::Judged => true,
            JudgeStatus::Hold(_, _, _, _, scored) => *scored,
            _ => false,
        }
    }
}

#[repr(u8)]
#[derive(Debug, Copy, Clone, Serialize)]
pub enum Judgement {
    Perfect,
    Good,
    Bad,
    Miss,
}

#[cfg(not(feature = "closed"))]
#[derive(Default)]
pub(crate) struct JudgeInner {
    diffs: Vec<f64>,

    combo: u32,
    max_combo: u32,
    counts: [u32; 4],
    num_of_notes: u32,
}

#[cfg(not(feature = "closed"))]
impl JudgeInner {
    pub fn new(num_of_notes: u32) -> Self {
        Self {
            diffs: Vec::new(),

            combo: 0,
            max_combo: 0,
            counts: [0; 4],
            num_of_notes,
        }
    }

    pub fn commit(&mut self, what: Judgement, diff: f64) {
        use Judgement::*;
        if matches!(what, Judgement::Good) {
            self.diffs.push(diff);
        }
        self.counts[what as usize] += 1;
        match what {
            Perfect | Good => {
                self.combo += 1;
                if self.combo > self.max_combo {
                    self.max_combo = self.combo;
                }
            }
            _ => {
                self.combo = 0;
            }
        }
    }

    pub fn reset(&mut self) {
        self.combo = 0;
        self.max_combo = 0;
        self.counts = [0; 4];
        self.diffs.clear();
    }

    pub fn accuracy(&self) -> f64 {
        (self.counts[0] as f64 + self.counts[1] as f64 * 0.65) / self.num_of_notes as f64
    }

    pub fn real_time_accuracy(&self) -> f64 {
        let cnt = self.counts.iter().sum::<u32>();
        if cnt == 0 {
            return 1.;
        }
        (self.counts[0] as f64 + self.counts[1] as f64 * 0.65) / cnt as f64
    }

    pub fn score(&self) -> f64 {
        if self.counts[0] == self.num_of_notes {
            1_000_000.0
        } else {
            (0.9 * self.accuracy() + self.max_combo as f64 / self.num_of_notes as f64 * 0.1) * 1_000_000.
        }
    }

    pub fn result(&self) -> PlayResult {
        let early = self.diffs.iter().filter(|it| **it < 0.).count() as u32;
        PlayResult {
            score: self.score(),
            accuracy: self.accuracy(),
            max_combo: self.max_combo,
            num_of_notes: self.num_of_notes,
            counts: self.counts,
            early,
            late: self.diffs.len() as u32 - early,
            std: 0.,
        }
    }

    pub fn combo(&self) -> u32 {
        self.combo
    }

    pub fn counts(&self) -> [u32; 4] {
        self.counts
    }

    pub fn num_of_notes(&self) -> u32 {
        self.num_of_notes
    }
}

#[cfg(feature = "closed")]
mod inner;
#[cfg(feature = "closed")]
use inner::*;

/// 「噪域吞触摸」的挡标记维护：返回这根手指这一帧是否算被噪域挡着。
///
/// 官方的语义是「按下时在噪域里 → 一直挡到松手」：中途滑出噪域也不解除，
/// 抬起 / 取消才清掉。所以除了 `inside`（这一帧真的落在噪域里）之外还要看历史。
fn finger_blocked(blocked_finger_ids: &mut FxHashSet<u64>, id: u64, phase: TouchPhase, inside: bool) -> bool {
    if matches!(phase, TouchPhase::Started | TouchPhase::Ended | TouchPhase::Cancelled) {
        // 手指 id 会被系统立刻复用，上一次触摸的挡标记不能跨生命周期带过来
        blocked_finger_ids.remove(&id);
    }
    if matches!(phase, TouchPhase::Ended | TouchPhase::Cancelled) {
        return false;
    }
    if inside {
        blocked_finger_ids.insert(id);
    }
    blocked_finger_ids.contains(&id)
}

#[repr(C)]
pub struct Judge {
    // notes of each line in order
    // LinkedList::drain_filter is unstable...
    pub notes: Vec<(Vec<u32>, usize)>,
    pub trackers: FxHashMap<u64, FlickTracker>,
    pub last_time: f64,
    /// 「噪域吞触摸」：当前被噪域挡住的触点 id（按下时落在噪域里 → 挡到松手）。
    blocked_finger_ids: FxHashSet<u64>,

    /// 全谱按真实时间排序的 `(判定线, 按键)`。
    ///
    /// 点击匹配与红键匹配都是「先在这条序列上截一段区间，再在里面挑一个」，所以需要一份跨判定线
    /// 的全局顺序（官方的 `chartNoteSortByTime`）。判定线内部另有 `notes` 的游标顺序。
    order: Vec<(u32, u32)>,

    /// 这一帧生效的判定时间窗（严判会按帧时间补偿，见 [`JudgeWindows`]）。
    windows: JudgeWindows,
    /// 最近最多 10 帧的帧时间（秒）。
    frame_times: [f64; 10],
    frame_count: u32,
    last_uptime: f64,
    /// 已经被「点击匹配」标过的按键 —— 官方的 `note.isJudged`。
    ///
    /// 黄键被点击匹配一次之后再也不会被匹配到，所以「黄键保护」只触发一次；红键永远不进这个
    /// 集合，所以「红键保护」可以反复触发。
    click_matched: FxHashSet<(u32, u32)>,

    key_down_count: u32,

    /// Berry 长按兼容（`ChartInfo::berry_hold`）：长条在「按键总数」里算两个（头、尾各一）。
    ///
    /// 只影响计数与按下时的判定，画不画头、放不放打击音由 `core/note.rs` 与下面两处直接看
    /// `res.info.berry_hold`。
    berry_hold: bool,

    /// 「落点模拟」（`config.touch_sim`）：AUTOPLAY 的替代驱动 —— 每帧为到点的按键合成一根
    /// 「自动点击的手指」，判定走真实游玩那条链路。
    sim_fingers: Vec<SimFinger>,
    /// 已经替它按过的按键 `(判定线 id, 按键 id)`，防止同一颗按键被按第二下。
    sim_pressed: FxHashSet<(u32, u32)>,
    /// 合成手指的 id 序号（加在 `SIM_FINGER_ID_BASE` 上，跟真实触点 id 分开）。
    sim_finger_seq: u64,

    /// 「分数策略」（`crate::score`）点名的按键：`(判定线, 按键) -> 目标判定`。
    ///
    /// 只在 AUTOPLAY 下生效：点名的按键按 Good / Miss 演（Good 提前点、Miss 不点，Bad 也当
    /// Miss），打击粒子与音效照常；没点名的照旧 Perfect。为空表示这张谱面没有策略。
    plan: FxHashMap<(u32, u32), PlanJudgement>,

    pub(crate) inner: JudgeInner,
    pub judgements: RefCell<Vec<(f64, u32, u32, Result<Judgement, bool>)>>,
}

/// 合成触点的 id 基址：跟真实触点的 id 拉开，免得撞号。
const SIM_FINGER_ID_BASE: u64 = 0x5349_4d00_0000_0000;

/// 一颗「落点模拟」合成出来的手指。
///
/// 按下那一刻把落点钉在按键中心，之后就定在屏幕上不动 —— 判定完全走真实游玩那条链路，
/// 所以判定线把按键带走时它就跟不上，而别的按键被带到这根手指底下时也能被它接住。
struct SimFinger {
    /// 合成触点的 id（走 `Touch::id` 那条路）。
    id: u64,
    /// 钉住的落点，判定空间（`Touch::position` 的约定：y 轴与谱面相反）。
    pos: Vec2,
    /// 渲染用的谱面坐标 `(x, y)` 与判定半宽 —— 也就是判定线走多远会断连的那个范围。
    chart: (f32, f32, f32),
    /// 它代按的按键，用来判断是否已经判成 Miss（落点转红）。
    anchor: (u32, u32),
    /// 什么时候抬手指（谱面时刻）。
    release: f64,
    /// 这一帧的触点相位。
    phase: TouchPhase,
    /// 已经发过 `Ended`，下一帧摘掉。
    retired: bool,
}

static SUBSCRIBER_ID: Lazy<usize> = Lazy::new(register_input_subscriber);
thread_local! {
    static TOUCHES: RefCell<(Vec<Touch>, i32, u32)> = RefCell::default();
}

/// 参与判定的按键总数（不含 `fake`）。
///
/// `berry_hold` 为真时一条长条算两个：Berry Melody 的头、尾各计一个物量。
fn count_notes(chart: &Chart, berry_hold: bool) -> u32 {
    count_notes_by_kind(chart, berry_hold).iter().sum()
}

/// 同 [`count_notes`]，按 TAP / HOLD / FLICK / DRAG 分开数。
fn count_notes_by_kind(chart: &Chart, berry_hold: bool) -> [u32; 4] {
    let mut counts = [0; 4];
    for note in chart.lines.iter().flat_map(|it| it.notes.iter()).filter(|it| !it.fake) {
        let index = note.kind.kind_index();
        counts[index] += 1;
        if berry_hold && matches!(note.kind, NoteKind::Hold { .. }) {
            counts[index] += 1;
        }
    }
    counts
}

/// 待提交的判定：`(判定, 判定线, 按键, 头部时刻)`。
type PendingJudgement = (Judgement, usize, u32, Option<f64>);

/// 点击匹配（官方的 `CheckNote`）命中的目标。
enum ClickTarget {
    /// 这个按键被这次点击判到。
    Note(usize, u32),
    /// 点击被黄键 / 红键吃掉了：不再判到任何蓝键上。
    Slide,
}

/// 一次判定用的垂直判定半宽（判定空间 x 单位，屏幕宽 = 2）。
#[derive(Clone, Copy)]
struct Ranges {
    click: f64,
    slide: f64,
    sim: Option<f64>,
}

impl Ranges {
    fn new(res: &Resource) -> Self {
        let (click, slide) = if res.config.full_scrrn_judge() {
            let half = 2. / res.config.chart_ratio as f64;
            (half, half)
        } else {
            // 1 world unit = 屏幕高度 / 10，而判定空间里屏幕宽是 2，所以 1 个 x 单位
            // = 5 * 宽高比 个 world unit。官方按 world unit 给范围，非 16:9 也能对上。
            let world = 5. * res.aspect_ratio as f64;
            (CLICK_RANGE / world, SLIDE_RANGE / world)
        };
        Self {
            click,
            slide,
            sim: res.config.touch_sim_half(),
        }
    }

    /// 这个按键的垂直判定半宽：黄红键固定 ±2.1，蓝键 / 长条按 `judge_scale` 缩放
    /// （RPE 的 `judgeScale`，改了判定线宽度时要跟着变）。
    ///
    /// `stretch` 是谱面给这颗按键写的横向拉伸倍率（[`Note::judge_stretch`]，PEC 的 `&`）。
    /// 蓝键 / 长条只放大「条身」那一段（`NOTE_WIDTH_RATIO_BASE * judge_scale`），两侧的固定
    /// 余量（`self.click - NOTE_WIDTH_RATIO_BASE`）不跟着变；黄红键的范围本来就是按按键宽度
    /// 算的，整段跟着拉伸。
    fn half(&self, kind: &NoteKind, judge_scale: f64, stretch: f64) -> f64 {
        if let Some(sim) = self.sim {
            return sim;
        }
        match kind {
            NoteKind::Click | NoteKind::Hold { .. } => {
                (self.click - NOTE_WIDTH_RATIO_BASE) + NOTE_WIDTH_RATIO_BASE * judge_scale * stretch
            }
            NoteKind::Drag | NoteKind::Flick => self.slide * stretch,
        }
    }
}

/// 长条头部被打中：置 `Hold` 状态、放打击音，并把「头部命中」记进持续粒子用的记录。
#[allow(clippy::too_many_arguments)]
fn begin_hold(
    res: &mut Resource,
    note: &mut Note,
    records: &RefCell<Vec<(f64, u32, u32, Result<Judgement, bool>)>>,
    line_id: usize,
    id: u32,
    perfect: bool,
    sfx: bool,
    t: f64,
    judgements: &mut Vec<PendingJudgement>,
) {
    if res.info.berry_hold {
        // Berry 的长条按下去不放打击音；头单独算一个按键，尾在结算时再算一个。
        let judge = if perfect {
            Judgement::Perfect
        } else {
            Judgement::Good
        };
        judgements.push((judge, line_id, id, Some(t)));
    } else if sfx {
        play_sfx(&mut res.sfx_click, &res.config);
    }
    records.borrow_mut().push((t, line_id as _, id, Err(perfect)));
    let diff = (t - note.time) / res.config.speed as f64;
    note.judge = JudgeStatus::Hold(perfect, t, diff, HOLD_SAFE_FRAMES, false);
    // 「谱面进岩浆」：判中的按键在谱面上方留一块岩浆
    note.lava.hit = true;
}

/// 补判一个「没打到」的按键：`touch_sim` 且按键在渲染窗口开始（`play_start_time`）之前时按
/// AUTOPLAY 的惯例记 Perfect，否则记 Miss；`berry_hold` 的长条头尾各算一个。
fn finish_miss(res: &mut Resource, note: &mut Note, line_id: usize, id: u32, judgements: &mut Vec<PendingJudgement>) {
    let grace = res.config.touch_sim && note.time <= res.config.play_start_time;
    let what = if grace {
        Judgement::Perfect
    } else {
        Judgement::Miss
    };
    note.judge = JudgeStatus::Judged;
    judgements.push((what, line_id, id, None));
    if res.info.berry_hold && matches!(note.kind, NoteKind::Hold { .. }) {
        judgements.push((what, line_id, id, None));
    }
    #[cfg(feature = "play")]
    if res.config.health_mode.is_some() {
        res.health.on_judge(what);
    }
}

/// 点击匹配（官方的 `CheckNote`）。
///
/// 在全局时间序上截一段区间：末尾是「最后一个早于 now + Bad 的按键」，开头再从末尾往前收
/// 到「最后一个晚于 now - Good 的按键」。若开头之前没有落在 Good 里的按键，开头就等于末尾，
/// 于是末尾那个已经过了 Good 的按键也会被选中 —— 这就是官方的「late Bad」。
#[allow(clippy::too_many_arguments)]
fn check_note(
    order: &[(u32, u32)],
    w: JudgeWindows,
    click_matched: &mut FxHashSet<(u32, u32)>,
    chart: &mut Chart,
    pos: &[Vec<Option<Point>>],
    touch: usize,
    t: f64,
    spd: f64,
    ranges: &Ranges,
) -> Option<ClickTarget> {
    let end = order.partition_point(|&(line, id)| {
        ((chart.lines[line as usize].notes[id as usize].time - t) / spd) < w.bad
    });
    if end == 0 {
        return None;
    }
    let end = end - 1;
    let mut start = end;
    while start > 0 {
        let (line, id) = order[start - 1];
        if ((chart.lines[line as usize].notes[id as usize].time - t) / spd) <= -w.good {
            break;
        }
        start -= 1;
    }
    // (判定线, 按键, |Δt|, |Δx|)
    let mut best: Option<(usize, u32, f64, f64)> = None;
    for index in start..=end {
        let (line_id, id) = order[index];
        let line_id = line_id as usize;
        let Some(p) = pos.get(line_id).and_then(|it| it.get(touch)).copied().flatten() else {
            continue;
        };
        let (kind, status, judge_scale, stretch, note_time, note_x) = {
            let note = &mut chart.lines[line_id].notes[id as usize];
            note.object.translation.0.set_time(t);
            let note_x = note.object.translation.0.now();
            (
                note.kind.clone(),
                note.judge.clone(),
                note.judge_scale,
                note.judge_stretch(),
                note.time,
                note_x,
            )
        };
        // 已经判完的不再参与（含已结算、但还按着到真实尾部的长条，免得重复计分）；
        // 顺序键被点击匹配过之后，第二次点击直接跳过（黄键保护只触发一次）
        if status.is_scored() {
            continue;
        }
        if matches!(status, JudgeStatus::PreJudge) && matches!(kind, NoteKind::Click | NoteKind::Hold { .. }) {
            continue;
        }
        if click_matched.contains(&(line_id as u32, id)) {
            continue;
        }
        let dx = (note_x - p.x).abs() as f64;
        if dx >= ranges.half(&kind, judge_scale, stretch) {
            continue;
        }
        let dt = (note_time - t) / spd;
        if let Some((_, _, best_abs, _)) = best {
            // 比最好的那个还晚 10ms 以上的不再考虑（往未来走 dt 单调递增，可以直接剪掉）
            if dt >= best_abs + 0.01 {
                continue;
            }
        }
        // 点得越偏，能算 Bad 的时间范围越窄（垂直判定边缘刚好缩成 0）
        let mut bad_limit = w.bad;
        if dx > 0.9 {
            bad_limit = w.bad - (dx - 0.9) * w.perfect * 0.5;
        }
        if dt > bad_limit {
            continue;
        }
        if let Some((best_line, best_id, _, best_dx)) = best {
            let best_kind = chart.lines[best_line].notes[best_id as usize].kind.clone();
            if !matches!(best_kind, NoteKind::Drag | NoteKind::Flick) {
                // 已有 best 且它是个蓝键 / 长条时，只让「几乎同时」的蓝键 / 长条来竞争：
                // 比的是加权曼哈顿距离 `|Δx| + |y|/2.2`，同一根手指下 |y| 相同，等价于比 |Δx|
                if !matches!(kind, NoteKind::Click | NoteKind::Hold { .. }) {
                    continue;
                }
                let best_time = chart.lines[best_line].notes[best_id as usize].time;
                if ((best_time - note_time) / spd).abs() > 0.01 {
                    continue;
                }
                if dx >= best_dx {
                    continue;
                }
            }
        }
        best = Some((line_id, id, dt.abs(), dx));
    }
    let (line_id, id, ..) = best?;
    match chart.lines[line_id].notes[id as usize].kind.clone() {
        // 红键只会被「划动匹配」判到：点击被它吃掉但不标记，所以红键保护可以反复触发
        NoteKind::Flick => Some(ClickTarget::Slide),
        NoteKind::Drag => {
            click_matched.insert((line_id as u32, id));
            Some(ClickTarget::Slide)
        }
        _ => {
            click_matched.insert((line_id as u32, id));
            Some(ClickTarget::Note(line_id, id))
        }
    }
}

/// 划动匹配（官方的 `CheckFlick`）：时间窗 ±1.75 * Perfect，垂直 ±2.1，没有 Bad 缩减。
#[allow(clippy::too_many_arguments)]
fn check_flick(
    order: &[(u32, u32)],
    w: JudgeWindows,
    chart: &mut Chart,
    pos: &[Vec<Option<Point>>],
    touch: usize,
    t: f64,
    spd: f64,
    ranges: &Ranges,
) -> Option<(usize, u32)> {
    let end = order.partition_point(|&(line, id)| {
        ((chart.lines[line as usize].notes[id as usize].time - t) / spd) < w.flick
    });
    if end == 0 {
        return None;
    }
    let end = end - 1;
    let mut start = end;
    while start > 0 {
        let (line, id) = order[start - 1];
        if ((chart.lines[line as usize].notes[id as usize].time - t) / spd) <= -w.flick {
            break;
        }
        start -= 1;
    }
    // (判定线, 按键, |Δt|, |Δx|)
    let mut best: Option<(usize, u32, f64, f64)> = None;
    for index in start..=end {
        let (line_id, id) = order[index];
        let line_id = line_id as usize;
        let (kind, status, judge_scale, stretch, note_time, note_x) = {
            let note = &mut chart.lines[line_id].notes[id as usize];
            note.object.translation.0.set_time(t);
            let note_x = note.object.translation.0.now();
            (
                note.kind.clone(),
                note.judge.clone(),
                note.judge_scale,
                note.judge_stretch(),
                note.time,
                note_x,
            )
        };
        if !matches!(kind, NoteKind::Flick) || !matches!(status, JudgeStatus::NotJudged) {
            continue;
        }
        let Some(p) = pos.get(line_id).and_then(|it| it.get(touch)).copied().flatten() else {
            continue;
        };
        let dx = (note_x - p.x).abs() as f64;
        if dx >= ranges.half(&kind, judge_scale, stretch) {
            continue;
        }
        let dt = (note_time - t) / spd;
        if let Some((best_line, best_id, best_abs, best_dx)) = best {
            if dt >= best_abs + 0.01 {
                continue;
            }
            let best_time = chart.lines[best_line].notes[best_id as usize].time;
            if ((best_time - note_time) / spd).abs() > 0.01 {
                continue;
            }
            if dx >= best_dx {
                continue;
            }
        }
        best = Some((line_id, id, dt.abs(), dx));
    }
    best.map(|(line_id, id, ..)| (line_id, id))
}

impl Judge {
    pub fn new(chart: &Chart, berry_hold: bool) -> Self {
        let notes = chart
            .lines
            .iter()
            .map(|line| {
                let mut idx: Vec<u32> = (0..(line.notes.len() as u32)).filter(|it| !line.notes[*it as usize].fake).collect();
                idx.sort_unstable_by_key(|id| line.notes[*id as usize].time.not_nan());
                (idx, 0)
            })
            .collect();
        // 跨判定线的时间顺序：匹配时要在整条序列上二分出区间，所以排序键与 `notes` 里一致。
        let mut order: Vec<(u32, u32)> = chart
            .lines
            .iter()
            .enumerate()
            .flat_map(|(line_id, line)| {
                line.notes
                    .iter()
                    .enumerate()
                    .filter(|(_, note)| !note.fake)
                    .map(move |(id, _)| (line_id as u32, id as u32))
            })
            .collect();
        order.sort_unstable_by(|a, b| {
            let time = |(line, id): (u32, u32)| chart.lines[line as usize].notes[id as usize].time.not_nan();
            time(*a).total_cmp(&time(*b))
        });
        Self {
            notes,
            trackers: FxHashMap::with_capacity_and_hasher(16, Default::default()),
            blocked_finger_ids: FxHashSet::default(),
            last_time: 0.,

            order,
            windows: JudgeWindows::WIDE,
            frame_times: [0.; 10],
            frame_count: 0,
            last_uptime: 0.,
            click_matched: FxHashSet::default(),

            key_down_count: 0,
            berry_hold,

            sim_fingers: Vec::new(),
            sim_pressed: FxHashSet::default(),
            sim_finger_seq: 0,
            plan: chart.score_strategy.as_ref().map(|it| it.plan_map(chart)).unwrap_or_default(),

            inner: JudgeInner::new(count_notes(chart, berry_hold)),
            judgements: RefCell::new(Vec::new()),
        }
    }

    pub fn reset(&mut self) {
        self.notes.iter_mut().for_each(|it| it.1 = 0);
        self.trackers.clear();
        self.blocked_finger_ids.clear();
        self.sim_fingers.clear();
        self.sim_pressed.clear();
        self.click_matched.clear();
        self.frame_count = 0;
        self.last_uptime = 0.;
        self.inner.reset();
        self.judgements.borrow_mut().clear();
    }

    /// 暂停 / 回放时调用：忘掉「哪些手指正被噪域挡着」，恢复播放后重新按当前位置判定。
    pub fn clear_blocked_fingers(&mut self) {
        self.blocked_finger_ids.clear();
    }

    /// 播放头回退到 `time` 之后调用：把判定进度退回到 `time`。
    ///
    /// 回退点之后已经判过的记录要撤掉（`judgements` 里逐条删），分数 / 连击 / 准确率按剩下的
    /// 记录重建 —— 只挪游标不撤记录的话，那段音符会被判第二次，分数直接算重。
    /// 回退点之前的判定原样保留。
    pub fn rewind_to(&mut self, chart: &Chart, time: f64) {
        let num_of_notes = count_notes(chart, self.berry_hold);
        let mut inner = JudgeInner::new(num_of_notes);
        let mut judgements = self.judgements.borrow_mut();
        judgements.retain(|(t, line_id, note_id, what)| {
            let note_time = chart.lines[*line_id as usize].notes[*note_id as usize].time;
            let kept = note_time < time;
            if let (true, Ok(what)) = (kept, what) {
                // 长条的按下动作记成 `Err(..)`，不进 `inner`，这里同样跳过。
                // 第二项是「判定时刻 - 音符时刻」，用来还原 early / late 统计的符号。
                inner.commit(what.clone(), t - note_time);
            }
            kept
        });
        drop(judgements);
        self.inner = inner;
        for (line, (idx, cursor)) in chart.lines.iter().zip(self.notes.iter_mut()) {
            // `idx` 在 `Judge::new` 里按音符时刻排过序，`partition_point` 就是第一个 `time >= time`
            // 的音符的位置。
            *cursor = idx.partition_point(|id| line.notes[*id as usize].time < time);
        }
        self.trackers.clear();
        self.blocked_finger_ids.clear();
        self.click_matched.clear();
        self.sim_fingers.clear();
        self.sim_pressed.clear();
        self.key_down_count = 0;
        // 触摸事件的时间戳按「上一帧时刻 → 这一帧时刻」插值，回退后不跟上的话会插到未来去。
        self.last_time = time;
    }

    /// 播放头跳到 `time` 之后调用：把判定进度补到 `time`（AUTOPLAY 用）。
    ///
    /// 编辑器预览 / 网页版预览拖进度条时，判定是从落点重新开始的：不补的话连击数从零重新涨、
    /// 分数一直是零。这里把 `time` 之前的音符全部记成已判，分数 / 连击 / 准确率与「从头播到
    /// 同一位置」一致。只补判定，不出打击粒子、不放打击音效。
    pub fn catch_up(&mut self, res: &mut Resource, chart: &mut Chart, time: f64) {
        let t = time - res.config.judge_offset;
        let judge_type = if res.config.all_bad {
            Judgement::Bad
        } else if res.config.all_good {
            Judgement::Good
        } else {
            Judgement::Perfect
        };
        let mut judged: Vec<(usize, u32, Option<PlanJudgement>)> = Vec::new();
        for (line_id, (line, (idx, st))) in chart.lines.iter_mut().zip(self.notes.iter_mut()).enumerate() {
            for id in idx[*st..].iter().map(|it| *it as usize) {
                let note = &mut line.notes[id];
                if note.time > t {
                    break;
                }
                if !matches!(note.judge, JudgeStatus::NotJudged) {
                    continue;
                }
                match note.kind {
                    // 长条跨过 `time`：按「正在按住」记，剩下的等它自己结束
                    NoteKind::Hold { end_time, .. } if t < end_time => {
                        let planned = self.plan.get(&(line_id as u32, id as u32)).copied().map(|it| match it {
                            PlanJudgement::Bad => PlanJudgement::Miss,
                            other => other,
                        });
                        if matches!(planned, Some(PlanJudgement::Miss)) {
                            // 点名漏掉的长条：跳过后不按，直接判 Miss
                            note.judge = JudgeStatus::Judged;
                            judged.push((line_id, id as u32, planned));
                            continue;
                        }
                        note.judge = JudgeStatus::Hold(true, note.time, 0., HOLD_SAFE_FRAMES, false);
                        // 长条的按下动作记成 `Err(..)`，不计入分数（与 AUTOPLAY 一致）
                        self.judgements.borrow_mut().push((t, line_id as _, id as u32, Err(true)));
                        // Berry 的长条按两个算：跳过后补判定时，头这一半也补一次。
                        if self.berry_hold {
                            judged.push((line_id, id as u32, None));
                        }
                    }
                    _ => {
                        let planned = self.plan.get(&(line_id as u32, id as u32)).copied();
                        note.judge = JudgeStatus::Judged;
                        judged.push((line_id, id as u32, planned));
                        #[cfg(feature = "play")]
                        if res.config.health_mode.is_some() {
                            res.health.on_judge(planned.map_or(judge_type, |it| it.judgement()));
                        }
                    }
                }
            }
            while idx
                .get(*st)
                .map_or(false, |id| matches!(line.notes[*id as usize].judge, JudgeStatus::Judged))
            {
                *st += 1;
            }
        }
        for (line_id, id, planned) in judged {
            let note_time = chart.lines[line_id].notes[id as usize].time;
            let what = planned.map_or(judge_type, |it| it.judgement());
            self.commit(note_time, what, line_id as _, id, 0.);
        }
    }

    pub fn commit(&mut self, t: f64, what: Judgement, line_id: u32, note_id: u32, diff: f64) {
        self.judgements.borrow_mut().push((t, line_id, note_id, Ok(what)));
        self.inner.commit(what, diff);
    }

    #[inline]
    pub fn accuracy(&self) -> f64 {
        self.inner.accuracy()
    }

    #[inline]
    pub fn real_time_accuracy(&self) -> f64 {
        self.inner.real_time_accuracy()
    }

    #[inline]
    pub fn score(&self) -> f64 {
        self.inner.score()
    }

    pub(crate) fn on_new_frame() {
        let mut handler = Handler(Vec::new(), 0, 0);
        repeat_all_miniquad_input(&mut handler, *SUBSCRIBER_ID);
        handler.finalize();
        TOUCHES.with(|it| {
            *it.borrow_mut() = (handler.0, handler.1, handler.2);
        });
    }

    fn rotate_vec2(vec: Vec2, angle_rad: f32) -> Vec2 {
        let cos_theta = angle_rad.cos();
        let sin_theta = angle_rad.sin();

        Vec2::new(
            vec.x * cos_theta - vec.y * sin_theta,
            vec.x * sin_theta + vec.y * cos_theta,
        )
    }

    fn touch_transform(flip_x: bool, flip_y: bool, mirror: Option<f32>, scale: f32, angle: f32, render_scale: f32) -> impl Fn(&mut Touch) {
        let vp = get_viewport();
        move |touch| {
            // `render_scale` < 1（低分辨率模式或「渲染分辨率倍率」）时，触点也要按同一比例折回去。
            let p = if render_scale != 1. {
                touch.position / render_scale
            } else {
                touch.position
            };
            touch.position = vec2(
                (p.x - vp.0 as f32) / vp.2 as f32 * 2. - 1.,
                ((p.y - (vp.3 as f32 - (vp.1 + vp.3) as f32)) / vp.3 as f32 * 2. - 1.) / (vp.2 as f32 / vp.3 as f32),
            );
            if flip_x {
                touch.position.x *= -1.;
            }
            if flip_y {
                touch.position.y *= -1.;
            }
            if let Some(mirror_angle) = mirror {
                // 「镜像角度」属于屏幕空间，叠在两个 flip 之后（与 `chart_model` 的
                // `A * F` 同序），这样判定点才和看到的镜像谱面对齐。
                let (sin, cos) = (2. * mirror_angle).to_radians().sin_cos();
                let p = touch.position;
                touch.position = vec2(p.x * cos + p.y * sin, p.x * sin - p.y * cos);
            }
            touch.position = Self::rotate_vec2(touch.position, angle);
            touch.position /= scale;
        }
    }

    pub fn get_touches(scale: f32, render_scale: f32) -> Vec<Touch> {
        TOUCHES.with(|it| {
            let guard = it.borrow();
            let tr = Self::touch_transform(false, false, None, scale, 0., render_scale);
            guard
                .0
                .iter()
                .cloned()
                .map(|mut it| {
                    tr(&mut it);
                    it
                })
                .collect()
        })
    }

    /// 「屏幕进水」/「谱面进岩浆」：把血量归零的按键判成 MISS（AUTOPLAY 也一样 —— 所以放在
    /// `autoplay()` 早退之前）。
    fn update_water_death(&mut self, res: &mut Resource, chart: &mut Chart) {
        let water = res.config.water_screen;
        let lava = res.config.lava_fall;
        if !water && !lava {
            return;
        }
        let t = res.time;
        for (line_id, line) in chart.lines.iter_mut().enumerate() {
            for (index, note) in line.notes.iter_mut().enumerate() {
                if note.water.pending_miss {
                    note.water.pending_miss = false;
                    note.judge = JudgeStatus::Judged;
                    self.commit(t, Judgement::Miss, line_id as u32, index as u32, 0.25);
                } else if note.lava.pending_miss {
                    note.lava.pending_miss = false;
                    note.judge = JudgeStatus::Judged;
                    self.commit(t, Judgement::Miss, line_id as u32, index as u32, 0.25);
                }
            }
        }
    }

    pub fn update(&mut self, res: &mut Resource, chart: &mut Chart, bad_notes: &mut Vec<BadNote>, angle: f32) {
        res.played_hitsounds_count.clear();
        // 「落点模拟」：落点每帧重填（`update` 末尾填），别让上一帧的留着。
        res.sim_touch_points.clear();
        self.update_water_death(res, chart);
        if res.config.autoplay() {
            if res.config.touch_sim {
                // 「落点模拟」不走 AUTOPLAY 那套无条件 Perfect：合成触点下去走真实判定，
                // 于是落点固定、长条照常被判定线带走、一个落点也可能接住别的按键。
                self.sim_fingers_update(res, chart);
            } else {
                self.auto_play_update(res, chart);
                return;
            }
        }
        let spd = res.config.speed as f64;

        let uptime = get_uptime();
        // 严判（课题模式）的补偿量：最近最多 10 帧的平均帧时间的一半。
        if self.last_uptime > 0. {
            self.frame_times[(self.frame_count as usize) % self.frame_times.len()] = uptime - self.last_uptime;
            self.frame_count = self.frame_count.saturating_add(1);
        }
        self.last_uptime = uptime;
        self.windows = if res.config.strict_judge() {
            let count = (self.frame_count as usize).clamp(1, self.frame_times.len());
            let avg = self.frame_times[..count].iter().sum::<f64>() / count as f64;
            JudgeWindows::strict(avg)
        } else {
            JudgeWindows::WIDE
        };
        let w = self.windows;
        // 垂直判定范围：蓝键 / 长条 1.9 world unit，黄键 / 红键 2.1 world unit
        let ranges = Ranges::new(res);
        let t = res.time;
        // TODO optimize
        let mut touches: HashMap<u64, Touch> = {
            let mut touches = touches();
            let btn = MouseButton::Left;
            let id = button_to_id(btn);
            if is_mouse_button_pressed(btn) {
                let p = mouse_position();
                touches.push(Touch {
                    id,
                    phase: TouchPhase::Started,
                    position: vec2(p.0, p.1),
                    time: f64::NEG_INFINITY,
                });
            } else if is_mouse_button_down(btn) {
                let p = mouse_position();
                touches.push(Touch {
                    id,
                    phase: TouchPhase::Moved,
                    position: vec2(p.0, p.1),
                    time: f64::NEG_INFINITY,
                });
            } else if is_mouse_button_released(btn) {
                let p = mouse_position();
                touches.push(Touch {
                    id,
                    phase: TouchPhase::Ended,
                    position: vec2(p.0, p.1),
                    time: f64::NEG_INFINITY,
                });
            }
            let tr = Self::touch_transform(
                res.config.flip_x(),
                res.config.flip_chart,
                res.mirror_angle(),
                res.config.chart_ratio,
                angle,
                res.config.render_scale_factor(),
            );
            touches
                .into_iter()
                .map(|mut it| {
                    tr(&mut it);
                    (it.id, it)
                })
                .collect()
        };
        let (events, keys_down) = TOUCHES.with(|it| {
            let guard = it.borrow();
            (guard.0.clone(), guard.2)
        });
        self.key_down_count = self.key_down_count.saturating_add_signed(TOUCHES.with(|it| it.borrow().1));
        {
            fn to_local(Vec2 { x, y }: Vec2) -> Point {
                Point::new(x / screen_width() * 2. - 1., y / screen_height() * 2. - 1.)
            }
            let delta = (t / spd - self.last_time) as f64 / (events.len() + 1) as f64;
            let mut t = self.last_time as f64;
            for Touch {
                id,
                phase,
                position: p,
                time,
            } in events.into_iter()
            {
                t += delta;
                let t = t as f32;
                let p = to_local(p);
                // 划动速度按 world unit 算（1 world unit = 屏幕高度 / 10，判定空间里屏幕宽是 2，
                // 而 chart 的 y 只到 ±1/aspect，所以两轴都乘 5 * 宽高比）
                let pw = Point::new(p.x * res.aspect_ratio * 5., p.y * res.aspect_ratio * 5.);
                match phase {
                    TouchPhase::Started => {
                        self.trackers.insert(id, FlickTracker::new(res.dpi, t, pw));
                        touches
                            .entry(id)
                            .or_insert_with(|| Touch {
                                id,
                                phase: TouchPhase::Started,
                                position: vec2(p.x, p.y),
                                time,
                            })
                            .phase = TouchPhase::Started;
                    }
                    TouchPhase::Moved | TouchPhase::Stationary => {
                        if let Some(tracker) = self.trackers.get_mut(&id) {
                            tracker.push(t, pw);
                        }
                    }
                    TouchPhase::Ended | TouchPhase::Cancelled => {
                        self.trackers.remove(&id);
                    }
                }
            }
        }
        let mut touches: Vec<Touch> = touches
            .into_values()
            .map(|mut it| {
                it.time = if it.time.is_infinite() {
                    f64::NEG_INFINITY
                } else {
                    t as f64 - (uptime - it.time) * spd as f64
                };
                it
            })
            .collect();
        // 「噪域吞触摸」：落在 `Active` 相位噪域里的手指直接从触点列表里摘掉 ——
        // 下面的按键因此打不中（官方语义：噪域是一层禁止打击的区域），同时把它记进
        // `chart.blocked_touches`，噪域渲染会在触点位置点亮 hover 光晕。
        //
        // 官方一旦判定这根手指被噪域挡住，就一直挡到松手：中途滑出噪域也不会解除，
        // 光晕跟着手指走。所以挡住的触点是**持续**的，不能只看当前位置。
        chart.blocked_touches.clear();
        // 口径统一走 `Chart::touch_noise`：渲染没画的噪域不挡；画出来的合成噪域（强制定位的
        // 整屏噪域、反向强制定位与纯配置的按键矩形）照样挡；「保留原噪域」与噪域总开关决定
        // 原谱方块还算不算噪域。
        let noise = chart.touch_noise(res, t);
        if noise.chart_areas || noise.fullscreen || !noise.rects.is_empty() {
            let aspect = res.aspect_ratio;
            // 真实噪域的减算块在判定时按触摸内缩往外放宽（见 `block_touch_blocked`）；强制定位的
            // 洞相当于「反过来的减算块」，这里同样放宽，免得洞边缘差一点点按不下去。`rects` 是
            // 噪域本体时就是画出来的那块矩形，按原样判，不再内缩。
            let inset = touch_inset_world(aspect);
            let areas = &chart.block_areas;
            let next = &chart.next_block_areas;
            let live: Vec<u64> = touches.iter().map(|touch| touch.id).collect();
            // 已经抬起来的触摸不会再走到下面那趟 retain，这里顺手清掉它的挡标记
            self.blocked_finger_ids.retain(|id| live.contains(id));
            let mut blocked = Vec::new();
            touches.retain(|touch| {
                // 触点 y 轴与 chart 相反（触摸是屏幕坐标，chart 的 y 向上）
                let p = Vector::new(touch.position.x, -touch.position.y);
                // 已经被挡住的触点不再重复测试（它可能已经滑出噪域），仍然算挡着
                let inside = !self.blocked_finger_ids.contains(&touch.id) && {
                    let in_chart_noise = noise.chart_areas
                        && block_touch_blocked(
                            areas,
                            next,
                            p,
                            t,
                            aspect,
                            chart.next_single_inversion,
                            res.config.block_area_swap_activation,
                        );
                    let in_rect = noise.rects.iter().any(|r| {
                        if noise.fullscreen {
                            p.x >= r[0] - inset && p.x <= r[2] + inset && p.y >= r[1] - inset && p.y <= r[3] + inset
                        } else {
                            p.x >= r[0] && p.x <= r[2] && p.y >= r[1] && p.y <= r[3]
                        }
                    });
                    if noise.fullscreen {
                        // 强制定位：洞内才是可以打击的地方，洞外全部吞掉
                        !in_rect || in_chart_noise
                    } else {
                        // 反向强制定位 / 纯配置：矩形本身就是噪域
                        in_rect || in_chart_noise
                    }
                };
                if finger_blocked(&mut self.blocked_finger_ids, touch.id, touch.phase, inside) {
                    blocked.push((touch.id, p));
                    false
                } else {
                    true
                }
            });
            chart.blocked_touches = blocked;
        }
        // 「落点模拟」：把合成的手指塞进触点列表，后面完全按真实游玩判定。
        // 放在噪域过滤之后 —— 模拟不跟噪域联动。
        if res.config.touch_sim {
            for finger in &self.sim_fingers {
                touches.push(Touch {
                    id: finger.id,
                    phase: finger.phase,
                    position: finger.pos,
                    time: f64::NEG_INFINITY,
                });
            }
        }
        // pos[line][touch]
        let mut pos = Vec::<Vec<Option<Point>>>::with_capacity(chart.lines.len());
        for id in 0..chart.lines.len() {
            chart.lines[id].object.set_time(t);
            let inv = chart.lines[id].now_transform(res, &chart.lines).try_inverse().unwrap();
            pos.push(
                touches
                    .iter()
                    .map(|touch| {
                        let p = touch.position;
                        let p = inv.transform_point(&Point::new(p.x, -p.y));
                        fn ok(f: f32) -> bool {
                            matches!(f.classify(), FpCategory::Zero | FpCategory::Subnormal | FpCategory::Normal)
                        }
                        if ok(p.x) && ok(p.y) {
                            Some(p)
                        } else {
                            None
                        }
                    })
                    .collect(),
            );
        }
        let time_of = |touch: &Touch| {
            if touch.time.is_infinite() {
                t
            } else {
                touch.time
            }
        };
        let mut judgements: Vec<PendingJudgement> = Vec::new();
        // ---- 触发 + 匹配（官方的 CheckNote / CheckFlick）----
        // 同一帧里先把点击、划动都匹配完，再统一跑一遍评分；「帧内延迟」就出在这里：
        // 点击要等这一帧的 update 才被处理，比实际按下最多晚一帧。
        let mut new_flicks: Vec<usize> = Vec::new();
        for (touch_index, touch) in touches.iter().enumerate() {
            let click = touch.phase == TouchPhase::Started;
            // 「落点模拟」的合成手指没有真实滑动轨迹（`trackers` 只从系统触摸事件里建），
            // 所以它按住期间的 Moved 直接当作一次划动，让它按真实规则接住滑键。
            let sim_finger = res.config.touch_sim && self.sim_fingers.iter().any(|it| it.id == touch.id);
            let flick = matches!(touch.phase, TouchPhase::Moved | TouchPhase::Stationary)
                && (self.trackers.get(&touch.id).map_or(false, |it| it.flicked) || sim_finger);
            if flick {
                new_flicks.push(touch_index);
                continue;
            }
            if !click {
                continue;
            }
            let touch_time = time_of(touch);
            let Some(target) = check_note(&self.order, w, &mut self.click_matched, chart, &pos, touch_index, touch_time, spd, &ranges) else {
                continue;
            };
            let (line_id, id) = match target {
                // 被黄键 / 红键吃掉的点击：不再判到任何蓝键上（黄键保护、红键保护）
                ClickTarget::Slide => continue,
                ClickTarget::Note(line_id, id) => (line_id, id),
            };
            let note = &mut chart.lines[line_id].notes[id as usize];
            let dt = (note.time - touch_time) / spd;
            let perfect = dt.abs() < w.perfect;
            let good = dt.abs() < w.good;
            match note.kind.clone() {
                NoteKind::Click => {
                    // 蓝键在匹配到的这一帧就出分：Perfect / Good / Bad（早 Bad 也算 Bad）
                    let judge = if perfect {
                        Judgement::Perfect
                    } else if good {
                        Judgement::Good
                    } else {
                        Judgement::Bad
                    };
                    note.judge = JudgeStatus::Judged;
                    // 「谱面进岩浆」：判中的按键在谱面上方留一块岩浆
                    note.lava.hit = true;
                    judgements.push((judge, line_id, id, Some(touch_time)));
                    #[cfg(feature = "play")]
                    if res.config.health_mode.is_some() {
                        res.health.on_judge(judge);
                    }
                }
                NoteKind::Hold { .. } => {
                    if good {
                        begin_hold(res, note, &self.judgements, line_id, id, perfect, true, touch_time, &mut judgements);
                    } else {
                        // 「糊长条」：早 Bad 区间里点到长条只是先标记上，等 |Δt| 进 good 再结算
                        // 头部（长条没有 Bad）；点得太晚的留到尾部之后补 Miss。
                        note.judge = JudgeStatus::PreJudge;
                    }
                }
                NoteKind::Drag | NoteKind::Flick => {}
            }
        }
        for touch_index in new_flicks {
            let touch = &touches[touch_index];
            let touch_time = time_of(touch);
            let Some((line_id, id)) = check_flick(&self.order, w, chart, &pos, touch_index, touch_time, spd, &ranges) else {
                continue;
            };
            chart.lines[line_id].notes[id as usize].judge = JudgeStatus::PreJudge;
            // 一次划动最多判一个红键：匹配到就把这次划动的新划动标记清掉
            if let Some(tracker) = self.trackers.get_mut(&touch.id) {
                tracker.flicked = false;
            }
        }
        for _ in 0..keys_down {
            // 键盘 / 手柄没有坐标，只把「最早的那个还没判的蓝键 / 长条」当成点中
            if let Some((line_id, id)) = chart
                .lines
                .iter()
                .zip(self.notes.iter())
                .enumerate()
                .filter_map(|(line_id, (line, (idx, st)))| {
                    idx[*st..]
                        .iter()
                        .cloned()
                        .find(|id| {
                            let note = &line.notes[*id as usize];
                            matches!(note.judge, JudgeStatus::NotJudged)
                                && matches!(note.kind, NoteKind::Click | NoteKind::Hold { .. })
                        })
                        .map(|id| (line_id, id))
                })
                .min_by_key(|(line_id, id)| chart.lines[*line_id].notes[*id as usize].time.not_nan())
            {
                let note = &mut chart.lines[line_id].notes[id as usize];
                let dt = (t - note.time).abs() / spd;
                let perfect = dt < w.perfect;
                match note.kind.clone() {
                    NoteKind::Click => {
                        if dt < w.bad {
                            let judge = if perfect {
                                Judgement::Perfect
                            } else if dt < w.good {
                                Judgement::Good
                            } else {
                                Judgement::Bad
                            };
                            note.judge = JudgeStatus::Judged;
                            // 「谱面进岩浆」：判中的按键在谱面上方留一块岩浆
                            note.lava.hit = true;
                            judgements.push((judge, line_id, id, Some(t)));
                            #[cfg(feature = "play")]
                            if res.config.health_mode.is_some() {
                                res.health.on_judge(judge);
                            }
                        }
                    }
                    NoteKind::Hold { .. } => {
                        if dt < w.good {
                            // 已经溺水 / 烧死的按键不再放打击音效，但照样算打中
                            let play = note.danger_death().1 <= 0.;
                            if !play {
                                eprintln!(
                                    "[water] 已溺水死亡 / 已被烧死的按键不再播放打击音效 note_t={:.3}",
                                    note.time
                                );
                            }
                            begin_hold(res, note, &self.judgements, line_id, id, perfect, play, t, &mut judgements);
                        } else if dt < w.bad {
                            // 只落在 Bad 里：先标记上，等 |Δt| 进 good 再结算头部
                            note.judge = JudgeStatus::PreJudge;
                        }
                    }
                    _ => unreachable!(),
                }
            } else {
                break;
            }
        }
        // ---- 评分（官方各 Control.Judge 的合并版）----
        //
        // 触发与匹配已经在上面做完，这里只按「按键与现在的时间差」决定出分 / 补 Miss。
        // 官方在同一帧里也是「先把所有点击匹配完再统一评分」，所以同一帧内不会互相抢判定。
        for (line_id, ((line, line_pos), (idx, st))) in chart.lines.iter_mut().zip(pos.iter()).zip(self.notes.iter_mut()).enumerate() {
            line.object.set_time(t);
            // 长条交点的进度要用「判定线现在的高度」，渲染那一路也是在 update 里设它
            line.height.set_time(t);
            // 键盘 / 手柄没有真实触点：这一帧完全没有触点时才把按键当作被按住
            let keyboard_only = self.key_down_count != 0 && line_pos.iter().all(|it| it.is_none());
            for id in &idx[*st..] {
                let note = &mut line.notes[*id as usize];
                let dt = (note.time - t) / spd;
                if dt > w.bad {
                    // 再往后的按键只会更晚，后面的不用看了
                    break;
                }
                let status = note.judge.clone();
                if matches!(status, JudgeStatus::Judged) {
                    continue;
                }
                let note_x = {
                    let x = &mut note.object.translation.0;
                    x.set_time(t);
                    x.now()
                };
                let kind = note.kind.clone();
                let stretch = note.judge_stretch();
                // 弧线 / 折线长条的条身会离开按键头：判定点要跟条身与判定线的交点走
                let contact_x = if note.rotary_arc.is_some() || note.hold_path.is_some() {
                    let line_height = line.height.now();
                    let mut ctrl_obj = line.ctrl_obj.borrow_mut();
                    note.init_ctrl_obj(&mut ctrl_obj, line_height);
                    let spd = note.speed * ctrl_obj.y.now_opt().unwrap_or(1.) as f64;
                    let height = line_height / res.aspect_ratio as f64 * spd;
                    note_x + note.judge_body_offset(res, &ctrl_obj, height)
                } else {
                    note_x
                };
                // 这个按键的垂直判定里现在有没有手指（「落点模拟」的合成手指也在 `line_pos` 里）
                let touched = line_pos
                    .iter()
                    .flatten()
                    .any(|p| (p.x - contact_x).abs() as f64 <= ranges.half(&kind, note.judge_scale, stretch));
                let holding = touched || res.config.touch_sim || keyboard_only;
                match kind {
                    NoteKind::Click => {
                        // 过了 late good 还没被匹配 → Miss。落在早 Bad 区间里的点击已经在匹配时判掉了。
                        if dt < -w.good {
                            finish_miss(res, note, line_id, *id, &mut judgements);
                        }
                    }
                    NoteKind::Hold { end_time, .. } => match status {
                        JudgeStatus::NotJudged => {
                            if dt < -w.good {
                                finish_miss(res, note, line_id, *id, &mut judgements);
                            }
                        }
                        // 早 Bad 区间里点到的长条：等 |Δt| 进 good 再结算头部
                        JudgeStatus::PreJudge => {
                            if dt.abs() < w.good {
                                begin_hold(
                                    res,
                                    note,
                                    &self.judgements,
                                    line_id,
                                    *id,
                                    dt.abs() < w.perfect,
                                    true,
                                    t,
                                    &mut judgements,
                                );
                            } else if dt < -w.good && t > end_time + HOLD_TAIL_LATE {
                                // 「延迟 Miss」：头部一直没结算，要等过了尾部 0.25s 才 Miss
                                finish_miss(res, note, line_id, *id, &mut judgements);
                            }
                        }
                        JudgeStatus::Hold(perfect, at, diff, safe, scored) => {
                            // 进了尾部前 0.22s 就结算（不受严判影响），所以尾部可以提前松手。
                            // 分数只结算一次：这一帧时间跳得比较远、直接越过尾部时，这里也要先补上。
                            let scored = if !scored && t > end_time - HOLD_TAIL_EARLY {
                                let judge = if perfect {
                                    Judgement::Perfect
                                } else {
                                    Judgement::Good
                                };
                                // 「谱面进岩浆」：判中的按键在谱面上方留一块岩浆
                                note.lava.hit = true;
                                judgements.push((judge, line_id, *id, Some(diff)));
                                #[cfg(feature = "play")]
                                if res.config.health_mode.is_some() {
                                    res.health.on_judge(judge);
                                }
                                true
                            } else {
                                scored
                            };
                            if t >= end_time {
                                // 真实尾部走完才判掉。这里才换成 `Judged` 是因为 `Judged` 同时是
                                // miss 的渲染状态（`note.rs` 里按 0.5 透明画）和溺水 / 岩浆的
                                // 「已判定」判据，提前换上去会让成功按完的长条看起来像断连。
                                note.judge = JudgeStatus::Judged;
                            } else if scored {
                                // 分数已经结算过：尾巴还在，保持按住的样子；手指离开也不再算断连
                                note.judge = JudgeStatus::Hold(perfect, at, diff, HOLD_SAFE_FRAMES, true);
                            } else if holding {
                                // 手指还在判定范围内 → 抬手保护次数复位
                                note.judge = JudgeStatus::Hold(perfect, at, diff, HOLD_SAFE_FRAMES, false);
                            } else if safe <= 0 {
                                // 抬手保护用完（最多可以离开 3 帧）→ 断连
                                finish_miss(res, note, line_id, *id, &mut judgements);
                            } else {
                                note.judge = JudgeStatus::Hold(perfect, at, diff, safe - 1, false);
                            }
                        }
                        JudgeStatus::Judged => {}
                    },
                    NoteKind::Drag => match status {
                        JudgeStatus::NotJudged => {
                            // 黄键匹配：|Δt| ≤ 0.1（闭区间）且有一根手指落在 ±2.1 内
                            if dt.abs() <= w.drag && holding {
                                note.judge = JudgeStatus::PreJudge;
                            } else if dt < -w.drag {
                                // 黄键没有 Good / Bad，而且比蓝键更早 Miss
                                finish_miss(res, note, line_id, *id, &mut judgements);
                            }
                        }
                        JudgeStatus::PreJudge => {
                            // 匹配过就不会再 Miss（官方只会给它 Perfect）；手指一直不来也要结算，
                            // 否则这个按键会永远停在待判状态、卡住整条判定线。
                            if dt < SLIDE_SETTLE && (holding || dt < -w.drag) {
                                let judge = Judgement::Perfect;
                                note.judge = JudgeStatus::Judged;
                                // 「谱面进岩浆」：判中的按键在谱面上方留一块岩浆
                                note.lava.hit = true;
                                judgements.push((judge, line_id, *id, Some(t)));
                                #[cfg(feature = "play")]
                                if res.config.health_mode.is_some() {
                                    res.health.on_judge(judge);
                                }
                            }
                        }
                        _ => {}
                    },
                    NoteKind::Flick => match status {
                        JudgeStatus::NotJudged => {
                            if dt < -w.flick {
                                finish_miss(res, note, line_id, *id, &mut judgements);
                            }
                        }
                        JudgeStatus::PreJudge => {
                            if dt < SLIDE_SETTLE {
                                let judge = Judgement::Perfect;
                                note.judge = JudgeStatus::Judged;
                                // 「谱面进岩浆」：判中的按键在谱面上方留一块岩浆
                                note.lava.hit = true;
                                judgements.push((judge, line_id, *id, Some(t)));
                                #[cfg(feature = "play")]
                                if res.config.health_mode.is_some() {
                                    res.health.on_judge(judge);
                                }
                            }
                        }
                        _ => {}
                    },
                }
            }
            // 游标跳过已经判完的按键，下一帧不用回头看
            while *st < idx.len() && matches!(line.notes[idx[*st] as usize].judge, JudgeStatus::Judged) {
                *st += 1;
            }
        }
        for (judgement, line_id, id, diff) in judgements {
            // 「实时 BPM 染色」的打击特效：与按键本体同一个颜色（含「浅 20%」），先于下面的
            // 可变借用算好，避免和 `chart.lines` 的借用撞车。
            let bpm_tint = {
                let note = &chart.lines[line_id].notes[id as usize];
                note.bpm_debug_tint(res, &mut chart.bpm_list.borrow_mut(), line_id)
            };
            let line = &mut chart.lines[line_id];
            let note = &mut line.notes[id as usize];
            line.object.set_time(t);
            note.object.set_time(t);
            let line = &chart.lines[line_id];
            let note = &line.notes[id as usize];
            let mut note_transform = note.object.now(res);
            if !note.above {
                note_transform.append_nonuniform_scaling_mut(&Vector::new(1.0, -1.0));
            }
            let line_tr = line.now_transform(res, &chart.lines);
            self.commit(
                t,
                judgement,
                line_id as _,
                id,
                if matches!(judgement, Judgement::Miss) {
                    0.25
                } else if matches!(note.kind, NoteKind::Drag | NoteKind::Flick) {
                    0.
                } else {
                    (diff.unwrap_or(t) - note.time) / spd
                },
            );
            if matches!(note.kind, NoteKind::Hold { .. }) {
                // 「Milthm 界面」：长条只在按下的那一刻放命中圈 + 少量散射；按住期间的
                // 持续粒子由 `Note::update` 每几拍补，只补细条不再放圈（参考工程里长条
                // 没有单独的判定圈，按「长条头就是一颗普通按键」处理）。
                if res.config.render_ui_milthm
                    && matches!(judgement, Judgement::Perfect | Judgement::Good)
                {
                    let is_perfect = matches!(judgement, Judgement::Perfect);
                    let base = note
                        .hit_fx_color
                        .now_opt()
                        .unwrap_or_else(|| Note::hit_fx_color(res, is_perfect, &note.kind));
                    let color = match bpm_tint {
                        Some((_, rgb)) => Color::new(rgb[0], rgb[1], rgb[2], base.a),
                        None => base,
                    };
                    res.with_model(line_tr * note_transform, |res| {
                        res.emit_hold_head(note.rotation(line), color)
                    });
                }
                continue;
            }
            if match judgement {
                Judgement::Perfect => {
                    let base = note
                        .hit_fx_color
                        .now_opt()
                        .unwrap_or_else(|| Note::hit_fx_color(res, true, &note.kind));
                    let color = match bpm_tint {
                        Some((_, rgb)) => Color::new(rgb[0], rgb[1], rgb[2], base.a),
                        None => base,
                    };
                    res.with_model(line_tr * note_transform, |res| res.emit_at_origin(note.rotation(line), color));
                    true
                }
                Judgement::Good => {
                    let base = note
                        .hit_fx_color
                        .now_opt()
                        .unwrap_or_else(|| Note::hit_fx_color(res, false, &note.kind));
                    let color = match bpm_tint {
                        Some((_, rgb)) => Color::new(rgb[0], rgb[1], rgb[2], base.a),
                        None => base,
                    };
                    res.with_model(line_tr * note_transform, |res| res.emit_at_origin(note.rotation(line), color));
                    true
                }
                Judgement::Bad => {
                    if !matches!(note.kind, NoteKind::Hold { .. }) {
                        // 坏键标记按谱面坐标摆放（渲染时走 `with_model(self.matrix)`），
                        // 所以要补上谱面模型矩阵，才能和「颠倒界面」/水平镜像对齐。
                        let chart_model = res.chart_model();
                        bad_notes.push(BadNote {
                            time: t,
                            kind: note.kind.clone(),
                            matrix: {
                                let incline_sin = line.incline.now_opt().map(|it| it.to_radians().sin()).unwrap_or_default();
                                let mut note_transform = note.now_transform(
                                    res,
                                    &line.ctrl_obj.borrow_mut(),
                                    (note.height - line.height.now()) as f32 / res.aspect_ratio * note.speed as f32,
                                    incline_sin,
                                    true, true
                                );
                                if !note.above {
                                    note_transform.append_nonuniform_scaling_mut(&Vector::new(1.0, -1.0));
                                }
                                chart_model * line_tr * note_transform
                            },
                        });
                    }
                    false
                }
                _ => false,
            } {
                if note.danger_death().1 <= 0. {
                    note.hitsound.play(res);
                } else {
                    eprintln!(
                        "[water] 已溺水死亡 / 已被烧死的按键不再播放打击音效 note_t={:.3}",
                        note.time
                    );
                }
            }
        }
        for (line, (idx, st)) in chart.lines.iter().zip(self.notes.iter_mut()) {
            while idx
                .get(*st)
                .map_or(false, |id| matches!(line.notes[*id as usize].judge, JudgeStatus::Judged))
            {
                *st += 1;
            }
        }
        // 「落点模拟」：抬完的手指摘掉，剩下的落点交给渲染（`Chart::render` 画在按键之上）。
        // 手指锚定的按键被判成 Miss / 已经结束时落点转红。
        for finger in self.sim_fingers.iter_mut() {
            if matches!(finger.phase, TouchPhase::Ended) {
                finger.retired = true;
            }
        }
        if res.config.touch_sim {
            res.sim_touch_points.extend(self.sim_fingers.iter().filter(|it| !it.retired).map(|it| {
                let (x, y, half) = it.chart;
                let anchor = &chart.lines[it.anchor.0 as usize].notes[it.anchor.1 as usize];
                (x, y, half, matches!(anchor.judge, JudgeStatus::Judged))
            }));
        }
        self.last_time = t / spd;
    }

    fn auto_play_update(&mut self, res: &mut Resource, chart: &mut Chart) {
        let t = res.time - res.config.judge_offset;
        let (judge_type, judge_type_hold, judge_time) = if res.config.all_bad {
            (Judgement::Bad, Judgement::Good, LIMIT_BAD)
        } else if res.config.all_good {
            (Judgement::Good, Judgement::Good, LIMIT_GOOD)
        } else {
            (Judgement::Perfect, Judgement::Perfect, 0.)
        };
        //let spd = res.config.speed;
        let mut judgements: Vec<(usize, u32, Option<PlanJudgement>)> = Vec::new();
        // 「Milthm 界面」里这一帧刚按下的长条头：特效要等第一趟循环跑完再放（那时才借得到
        // `&chart.lines` 算模型矩阵），而且只在按下那一刻放一次，尾端那次不放圈。
        let mut hold_heads: Vec<(usize, u32)> = Vec::new();
        for (line_id, (line, (idx, st))) in chart.lines.iter_mut().zip(self.notes.iter_mut()).enumerate() {
            for id in &idx[*st..] {
                let note = &mut line.notes[*id as usize];
                if let JudgeStatus::Hold(..) = note.judge {
                    if let NoteKind::Hold { end_time, .. } = note.kind {
                        if t >= end_time {
                            note.judge = JudgeStatus::Judged;
                            // 「谱面进岩浆」：判中的按键在谱面上方留一块岩浆
                            note.lava.hit = true;
                            // 点名打 Good 的长条按下时就记在策略里，尾端按策略判；没点名的照旧 Perfect
                            let planned = self.plan.get(&(line_id as u32, *id)).copied().map(|it| match it {
                                PlanJudgement::Bad => PlanJudgement::Miss,
                                other => other,
                            });
                            judgements.push((line_id, *id, planned));
                            #[cfg(feature = "play")]
                            if res.config.health_mode.is_some() {
                                res.health.on_judge(Judgement::Perfect);
                            }
                            continue;
                        }
                    }
                }
                if !matches!(note.judge, JudgeStatus::NotJudged) {
                    continue;
                }
                // 「分数策略」点名的按键按真实点按时机回放：Good 在判定窗内随机提前、Miss 干脆不点。
                // 策略里的 Bad 一律按「不点」演（Bad 与 Miss 都不给分，没必要再演一个点太早的动作）。
                let planned = self.plan.get(&(line_id as u32, *id)).copied();
                let click = matches!(note.kind, NoteKind::Click);
                let plan = match planned {
                    Some(PlanJudgement::Bad) => Some(PlanJudgement::Miss),
                    other => other,
                };
                // 只有带策略 JSON 的谱面才做「点按时刻随机偏移」，普通谱面仍是精确按在判定线上
                let lead = if chart.score_strategy.is_some() { plan_lead(plan, line_id, *id as usize) } else { 0.0 };
                if note.time - t > lead {
                    break;
                }
                if matches!(plan, Some(PlanJudgement::Miss)) {
                    // 真实漏键要等按键完全过线才判；提前判会让按键在半空消失
                    let window = if click { LIMIT_BAD } else { LIMIT_GOOD };
                    if t < note.time + window {
                        continue;
                    }
                    note.judge = JudgeStatus::Judged;
                    judgements.push((line_id, *id, Some(PlanJudgement::Miss)));
                    continue;
                }
                note.judge = if matches!(note.kind, NoteKind::Hold { .. }) {
                    if res.info.berry_hold {
                        // Berry 的长条按下去不放打击音；头单独算一个按键，尾在 `end_time` 再算一个。
                        judgements.push((line_id, *id, None));
                    } else {
                        if note.time >= res.config.play_start_time && !res.disable_hit_fx {
                            if note.danger_death().1 <= 0. {
                                note.hitsound.play(res);
                            } else {
                                eprintln!(
                                    "[water] 已溺水死亡 / 已被烧死的按键不再播放打击音效 note_t={:.3}",
                                    note.time
                                );
                            }
                        }
                        self.judgements.borrow_mut().push((t, line_id as _, *id, Err(true)));
                    }
                    // AutoPlay 无需输出打击时间差
                    if res.config.render_ui_milthm && !res.disable_hit_fx {
                        hold_heads.push((line_id, *id));
                    }
                    JudgeStatus::Hold(true, t, judge_time, HOLD_SAFE_FRAMES, false)
                } else {
                    judgements.push((line_id, *id, plan));
                    #[cfg(feature = "play")]
                    if res.config.health_mode.is_some() {
                        // 血量按「自动打击成功」处理：策略点名的漏键只影响结算分，
                        // 不然一条几百个漏键的策略会中途把血打空、曲子直接断掉。
                        res.health.on_judge(planned.map_or(judge_type, |_| Judgement::Perfect));
                    }
                    JudgeStatus::Judged
                };
                // 「谱面进岩浆」：这一帧判中的按键在谱面上方留一块岩浆
                note.lava.hit = true;
            }
            while idx
                .get(*st)
                .map_or(false, |id| matches!(line.notes[*id as usize].judge, JudgeStatus::Judged))
            {
                *st += 1;
            }
        }
        for (line_id, id, planned) in judgements.into_iter() {
            // 策略点名的按键按策略判，没点名的按 AUTOPLAY 的默认判定
            let what = planned.map_or(judge_type, |it| it.judgement());
            // 策略里的 Miss 是真的「没点」：按键不炸、不响、不留岩浆
            let hit = !matches!(what, Judgement::Miss);
            let bpm_tint = {
                let note = &chart.lines[line_id].notes[id as usize];
                note.bpm_debug_tint(res, &mut chart.bpm_list.borrow_mut(), line_id)
            };
            let mut note_transform = {
                let line = &mut chart.lines[line_id];
                let note = &mut line.notes[id as usize];
                // 策略谱按实际点按时刻取位置（Good 是提前点出来的，粒子要出在按键当时的位置）；
                // 普通谱面保持原来的取点：长条用当前帧，其余用按键自身时刻。
                let nt = if chart.score_strategy.is_some() {
                    t
                } else if matches!(note.kind, NoteKind::Hold { .. }) {
                    t
                } else {
                    note.time
                };
                line.object.set_time(nt);
                note.object.set_time(nt);
                note.object.now(res)
            };
            let line = &chart.lines[line_id];
            let note = &line.notes[id as usize];
            if !note.above {
                note_transform.append_nonuniform_scaling_mut(&Vector::new(1.0, -1.0));
            }
            match note.kind {
                NoteKind::Click => {
                    let base = match note.hit_fx_color.now_opt() {
                        Some(color) => color,
                        None if res.config.all_bad => Color::new(0., 0., 0., 0.),
                        None => Note::hit_fx_color(res, matches!(what, Judgement::Perfect), &note.kind),
                    };
                    let color = match bpm_tint {
                        Some((_, rgb)) => Color::new(rgb[0], rgb[1], rgb[2], base.a),
                        None => base,
                    };
                    self.commit(t, what, line_id as _, id, 0.);
                    // 策略点名的 Good 是提前点出来的：粒子照常出，颜色按判定换成 Good 色
                    //（`hit_fx_color` 的 non-perfect 分支），位置在按键当时的高度
                    if hit && note.time >= res.config.play_start_time && !res.disable_hit_fx {
                        res.with_model(line.now_transform(res, &chart.lines) * note_transform, |res| {
                            res.emit_at_origin(note.rotation(line), color)
                        });
                        if !res.config.all_bad {
                            if note.danger_death().1 <= 0. {
                                note.hitsound.play(res)
                            } else {
                                eprintln!(
                                    "[water] 已溺水死亡 / 已被烧死的按键不再播放打击音效 note_t={:.3}",
                                    note.time
                                );
                            }
                        }
                    }
                }
                NoteKind::Hold { .. } => {
                    // 策略点名的长条按策略判（Good），没点名的仍是 AUTOPLAY 的默认判定
                    self.commit(t, planned.map_or(judge_type_hold, |it| it.judgement()), line_id as _, id, 0.);
                }
                _ => {
                    let base = match note.hit_fx_color.now_opt() {
                        Some(color) => color,
                        None if res.config.all_bad => Color::new(0., 0., 0., 0.),
                        None => Note::hit_fx_color(res, matches!(what, Judgement::Perfect), &note.kind),
                    };
                    let color = match bpm_tint {
                        Some((_, rgb)) => Color::new(rgb[0], rgb[1], rgb[2], base.a),
                        None => base,
                    };
                    self.commit(t, planned.map_or(Judgement::Perfect, |it| it.judgement()), line_id as _, id, 0.);
                    if hit && note.time >= res.config.play_start_time && !res.disable_hit_fx {
                        res.with_model(line.now_transform(res, &chart.lines) * note_transform, |res| {
                            res.emit_at_origin(note.rotation(line), color)
                        });
                        if note.danger_death().1 <= 0. {
                            note.hitsound.play(res)
                        } else {
                            eprintln!(
                                "[water] 已溺水死亡 / 已被烧死的按键不再播放打击音效 note_t={:.3}",
                                note.time
                            );
                        }
                    }
                },
            };
        }
        // 「Milthm 界面」的长条头特效：按下那一刻放一次命中圈 + 少量散射（与点按同一个位置、
        // 同一个颜色来源）。按住期间每几拍补的细条由 `Note::update` 自己发，不再放圈。
        for (line_id, id) in hold_heads {
            let line = &mut chart.lines[line_id];
            line.object.set_time(t);
            let note = &mut line.notes[id as usize];
            note.object.set_time(t);
            let line = &chart.lines[line_id];
            let note = &line.notes[id as usize];
            let mut note_transform = note.object.now(res);
            if !note.above {
                note_transform.append_nonuniform_scaling_mut(&Vector::new(1.0, -1.0));
            }
            let color = note
                .hit_fx_color
                .now_opt()
                .unwrap_or_else(|| Note::hit_fx_color(res, true, &note.kind));
            let tr = line.now_transform(res, &chart.lines);
            res.with_model(tr * note_transform, |res| res.emit_hold_head(note.rotation(line), color));
        }
    }

    /// 「落点模拟」：替这一帧到点、还没被按过的按键各合成一根「自动点击的手指」。
    ///
    /// 落点在按下那一刻由按键中心算出，之后钉在屏幕上不再移动；手指按住期间由 `update` 塞进
    /// 真实判定的触点列表，判定完全复用真实游玩那条链路 —— 所以长条被判定线带走会断连，而
    /// 别的按键被带到这根手指底下时也能被它接住。
    fn sim_fingers_update(&mut self, res: &mut Resource, chart: &mut Chart) {
        let t = res.time;
        let x_diff_max: f64 = if res.config.full_scrrn_judge() {
            2. / res.config.chart_ratio as f64
        } else {
            0.21 / (16. / 9.) * 2.
        };
        // 上一帧已经抬完的摘掉。
        self.sim_fingers.retain(|it| !it.retired);
        // 手上的手指推进相位：到点就抬，否则第一帧之后一直是 Moved。
        for finger in self.sim_fingers.iter_mut() {
            finger.phase = if t >= finger.release {
                TouchPhase::Ended
            } else if matches!(finger.phase, TouchPhase::Started) {
                TouchPhase::Moved
            } else {
                finger.phase
            };
        }
        for line in chart.lines.iter_mut() {
            line.object.set_time(t);
        }
        // 这一帧该按下的按键。
        let mut starts = Vec::new();
        for (line_id, line) in chart.lines.iter().enumerate() {
            for (note_id, note) in line.notes.iter().enumerate() {
                if note.fake || note.time > t {
                    continue;
                }
                if !matches!(note.judge, JudgeStatus::NotJudged | JudgeStatus::PreJudge) {
                    continue;
                }
                let key = (line_id as u32, note_id as u32);
                if !self.sim_pressed.contains(&key) {
                    starts.push(key);
                }
            }
        }
        for (line_id, note_id) in starts {
            let (rel, scale, stretch, is_slide, note_time, release) = {
                let note = &mut chart.lines[line_id as usize].notes[note_id as usize];
                note.object.set_time(t);
                let release = match note.kind {
                    // 长条一直按到 HOLDTIME 结束（断连也不提前松手）。
                    NoteKind::Hold { end_time, .. } => end_time,
                    _ => note.time + 1e-3,
                };
                (
                    note.object.now(res),
                    note.judge_scale as f64,
                    note.judge_stretch(),
                    matches!(note.kind, NoteKind::Drag | NoteKind::Flick),
                    note.time,
                    release,
                )
            };
            let chart_pos = {
                let line_tr = chart.lines[line_id as usize].now_transform(res, &chart.lines);
                (line_tr * rel).transform_point(&Point::default())
            };
            // 判定半宽：默认与真实判定同一套（蓝键 / 长条 `(x_diff_max - NOTE_WIDTH) + NOTE_WIDTH * scale`、
            // 黄红键 `x_diff_max`），横向拉伸也照 `Ranges::half` 那样跟着放大 —— 画出来的方框就是这个范围；
            // 「落点宽度」填了就用它。
            let half = res.config.touch_sim_half().map_or(
                if is_slide {
                    (x_diff_max * stretch) as f32
                } else {
                    ((x_diff_max - NOTE_WIDTH_RATIO_BASE) + NOTE_WIDTH_RATIO_BASE * scale * stretch) as f32
                },
                |it| it as f32,
            );
            self.sim_fingers.push(SimFinger {
                id: SIM_FINGER_ID_BASE | self.sim_finger_seq,
                // `Touch::position` 的 y 轴与谱面相反。
                pos: vec2(chart_pos.x, -chart_pos.y),
                chart: (chart_pos.x, chart_pos.y, half),
                anchor: (line_id, note_id),
                release: release.max(note_time),
                phase: TouchPhase::Started,
                retired: false,
            });
            self.sim_finger_seq += 1;
            self.sim_pressed.insert((line_id, note_id));
        }
    }


    pub fn commit_all(&mut self, chart: &mut Chart) {
        for note in chart
            .lines
            .iter()
            .flat_map(|it| it.notes.iter())
            .filter(|it| !it.fake && matches!(it.judge, JudgeStatus::NotJudged | JudgeStatus::PreJudge))
            .collect::<Vec<_>>()
        {
            self.commit(0., Judgement::Perfect, 0, 0, 0.);
            // Berry 的长条按两个算：头尾各一，这里也要补第二次，否则总数会对不上。
            if self.berry_hold && matches!(note.kind, NoteKind::Hold { .. }) {
                self.commit(0., Judgement::Perfect, 0, 0, 0.);
            }
        }
    }

    #[inline]
    pub fn result(&self) -> PlayResult {
        self.inner.result()
    }

    #[inline]
    pub fn combo(&self) -> u32 {
        self.inner.combo()
    }

    #[inline]
    pub fn counts(&self) -> [u32; 4] {
        self.inner.counts()
    }

    /// 参与判定的按键总数（不含 `fake`），界面调试的「按键数量」分母。
    #[inline]
    pub fn num_of_notes(&self) -> u32 {
        self.inner.num_of_notes()
    }

    /// 已判定的按键按种类计数，顺序 TAP / HOLD / FLICK / DRAG（长条按下那条 `Err` 记录不计）。
    ///
    /// 直接按 `judgements` 数：回退时那张表会被裁掉，分类计数因此与分数同步，不用另存一份。
    pub fn counts_by_kind(&self, chart: &Chart) -> [u32; 4] {
        let mut counts = [0; 4];
        for (_, line_id, note_id, what) in self.judgements.borrow().iter() {
            if what.is_ok() {
                if let Some(note) = chart.lines.get(*line_id as usize).and_then(|line| line.notes.get(*note_id as usize)) {
                    counts[note.kind.kind_index()] += 1;
                }
            }
        }
        counts
    }

    /// 参与判定的按键按种类计数（不含 `fake`），与 `num_of_notes()` 同一口径。
    pub fn num_of_notes_by_kind(&self, chart: &Chart) -> [u32; 4] {
        count_notes_by_kind(chart, self.berry_hold)
    }

    /// 最近一条成功判定记录的（判定线下标, 按键下标）；「实时 BPM」用它定位。
    pub fn last_judged(&self) -> Option<(usize, usize)> {
        self.judgements
            .borrow()
            .iter()
            .rev()
            .find(|(_, _, _, what)| what.is_ok())
            .map(|(_, line_id, note_id, _)| (*line_id as usize, *note_id as usize))
    }
}

struct Handler(Vec<Touch>, i32, u32);
impl Handler {
    fn finalize(&mut self) {
        if is_mouse_button_down(MouseButton::Left) {
            self.0.push(Touch {
                id: button_to_id(MouseButton::Left),
                phase: TouchPhase::Moved,
                position: mouse_position().into(),
                time: f64::NEG_INFINITY,
            });
        }
    }
}

/// 操作键（空格、方向键、回车 / 退格 / Esc / Tab、修饰键、F1~F25、编辑与锁定键）不算打击输入。
///
/// 引擎把任意按键的按下都计进「手指按下数」（`Handler.1` / `Handler.2`），判定那边就当成一次
/// 全屏触摸：游玩时按空格暂停、按方向键跳转，都会顺带打中按键。这些键只用来操作，按下不该
/// 产生触摸，所以在按下 / 松开两处一起跳过（两处必须一致，否则按下数会算错）。
fn is_function_key(keycode: KeyCode) -> bool {
    use KeyCode::*;
    matches!(
        keycode,
        Space
            | Escape
            | Enter
            | KpEnter
            | Tab
            | Backspace
            | Insert
            | Delete
            | Right
            | Left
            | Down
            | Up
            | PageUp
            | PageDown
            | Home
            | End
            | CapsLock
            | ScrollLock
            | NumLock
            | PrintScreen
            | Pause
            | F1
            | F2
            | F3
            | F4
            | F5
            | F6
            | F7
            | F8
            | F9
            | F10
            | F11
            | F12
            | F13
            | F14
            | F15
            | F16
            | F17
            | F18
            | F19
            | F20
            | F21
            | F22
            | F23
            | F24
            | F25
            | LeftShift
            | LeftControl
            | LeftAlt
            | LeftSuper
            | RightShift
            | RightControl
            | RightAlt
            | RightSuper
    )
}

fn button_to_id(button: MouseButton) -> u64 {
    u64::MAX
        - match button {
            MouseButton::Left => 0,
            MouseButton::Middle => 1,
            MouseButton::Right => 2,
            MouseButton::Unknown => 3,
        }
}

impl EventHandler for Handler {
    fn update(&mut self, _: &mut miniquad::Context) {}
    fn draw(&mut self, _: &mut miniquad::Context) {}
    fn touch_event(&mut self, _: &mut miniquad::Context, phase: miniquad::TouchPhase, id: u64, x: f32, y: f32, time: f64) {
        self.0.push(Touch {
            id,
            phase: phase.into(),
            position: vec2(x, y),
            time,
        });
    }

    fn mouse_button_down_event(&mut self, _ctx: &mut miniquad::Context, button: MouseButton, x: f32, y: f32) {
        self.0.push(Touch {
            id: button_to_id(button),
            phase: TouchPhase::Started,
            position: vec2(x, y),
            time: f64::NEG_INFINITY,
        });
    }

    fn mouse_button_up_event(&mut self, _ctx: &mut miniquad::Context, button: MouseButton, x: f32, y: f32) {
        self.0.push(Touch {
            id: button_to_id(button),
            phase: TouchPhase::Ended,
            position: vec2(x, y),
            time: f64::NEG_INFINITY,
        });
    }

    fn key_down_event(&mut self, _ctx: &mut miniquad::Context, keycode: KeyCode, _keymods: miniquad::KeyMods, repeat: bool) {
        if !repeat && !is_function_key(keycode) {
            self.1 += 1;
            self.2 += 1;
        }
    }

    fn key_up_event(&mut self, _ctx: &mut miniquad::Context, keycode: KeyCode, _keymods: miniquad::KeyMods) {
        if !is_function_key(keycode) {
            self.1 -= 1;
        }
    }
}

#[derive(Default)]
pub struct PlayResult {
    pub score: f64,
    pub accuracy: f64,
    pub max_combo: u32,
    pub num_of_notes: u32,
    pub counts: [u32; 4],
    pub early: u32,
    pub late: u32,
    pub std: f32,
}

pub fn icon_index(score: u32, full_combo: bool) -> usize {
    match (score, full_combo) {
        (x, _) if x >= 1000000 => 0,
        (_, true) => 1,
        (x, _) if x < 700000 => 7,
        (x, _) if x < 820000 => 6,
        (x, _) if x < 880000 => 5,
        (x, _) if x < 920000 => 4,
        (x, _) if x < 960000 => 3,
        (_, false) => 2,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 「噪域挡住一根手指就挡到松手」：滑出噪域不解除，抬起 / 取消才解除；
    /// 复用的手指 id 不带旧标记。
    #[test]
    fn blocked_finger_persists_until_release() {
        use TouchPhase::*;
        let mut blocked = FxHashSet::default();
        assert!(finger_blocked(&mut blocked, 7, Started, true), "按下时落在噪域里");
        assert!(finger_blocked(&mut blocked, 7, Stationary, false), "滑出噪域仍然挡着");
        assert!(finger_blocked(&mut blocked, 7, Moved, false), "继续按着仍然挡着");
        assert!(!finger_blocked(&mut blocked, 8, Started, false), "另一根手指没被挡");
        assert!(!finger_blocked(&mut blocked, 7, Ended, true), "抬起解除");
        assert!(!finger_blocked(&mut blocked, 7, Started, false), "复用的 id 不带旧标记");
        assert!(finger_blocked(&mut blocked, 7, Moved, true), "重新按进噪域又挡住");
        assert!(!finger_blocked(&mut blocked, 7, Cancelled, true), "取消解除");
    }
}
