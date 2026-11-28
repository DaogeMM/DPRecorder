//! 「谱面进岩浆」（高级 → 更多）。
//!
//! 两件事：
//!
//! 1. **岩浆层**：打击任意按键时，在它当时的横向位置、贴着屏幕顶边留下一块岩浆；岩浆以
//!    `lava_flow_speed` 往下蔓延，长到 `lava_length` 之后整块继续往下掉，掉出屏幕底边就删掉。
//!    由 `scene::game` 在噪域图层（`Chart::render_block_area`）与「屏幕进水」之后、同一台
//!    相机里画一次 —— 那台相机的基础空间是 `x ∈ [-1, 1]`、`y ∈ [-1/aspect, 1/aspect]`、
//!    **y 轴朝上**，所以绘制带 `flip_y: true`。
//! 2. **灼烧血量**：碰到岩浆的按键「点燃」，之后持续累计灼烧时间，够 `lava_burn_delay` 秒后
//!    按 `lava_damage_interval` 的节奏扣 `lava_damage`，归零进入死亡动画并判 MISS。
//!    点燃后**不会熄灭**：按键是高速掠过的，只算「在岩浆里的那几帧」根本攒不够延迟。
//!
//! 素材在 `appendant/appendant.lavafall.zip`（`lava.gif` + `hit/` 下的音效），缺包时整套效果
//! 静默关掉：不画岩浆、不扣血、不出声。

use std::cell::RefCell;

use macroquad::prelude::*;
use once_cell::sync::Lazy;

use crate::core::{
    appendant,
    note::{Note, NoteKind},
    CtrlObject, Matrix, Point, Resource,
};
use crate::judge::JudgeStatus;

/// `lava.gif` 每帧的时长（秒），与素材本身一致（16 帧 × 160ms）。
const LAVA_FRAME_SECONDS: f32 = 0.16;

/// 同时存在的岩浆块上限：打得太密时丢掉最旧的，防止无限增长。
const BLOB_MAX: usize = 256;

/// 灼烧闪红的时长（秒）。
pub const LAVA_FLASH_TIME: f32 = 0.15;

/// 死亡时的最大倾斜角度（弧度）。
pub const LAVA_DEATH_TILT: f32 = 0.5;

/// 岩浆帧（32×32、16 帧）。素材缺了就是 `None`，整层岩浆不画。
static LAVA_FRAMES: Lazy<Option<Vec<Texture2D>>> = Lazy::new(|| {
    use image::AnimationDecoder;
    let bytes = appendant::lavafall_image()?;
    let decoder = image::codecs::gif::GifDecoder::new(std::io::Cursor::new(bytes)).ok()?;
    let frames = decoder.into_frames().collect_frames().ok()?;
    if frames.is_empty() {
        return None;
    }
    // 与 `.water` 一样直接 `from_rgba8`（不做 `tex_from_rgba` 的纵向翻转），绘制时靠
    // `flip_y: true` 摆正。
    let mut out = Vec::with_capacity(frames.len());
    for frame in &frames {
        let buffer = frame.buffer();
        let texture = Texture2D::from_rgba8(buffer.width() as u16, buffer.height() as u16, buffer.as_raw());
        texture.set_filter(FilterMode::Nearest);
        out.push(texture);
    }
    Some(out)
});

/// 「谱面进岩浆」的素材是否可用（岩浆帧读到了就算可用）。
pub fn available() -> bool {
    LAVA_FRAMES.is_some()
}

// ---------------------------------------------------------------------------
// 岩浆块
// ---------------------------------------------------------------------------

/// 一块岩浆：横向中心 + 出生时刻，纵向位置由 [`Blob::extent`] 按时间解析算出
/// （不逐帧累加，进度条拖动 / 跳转后也不会飘）。
#[derive(Clone, Copy, Debug)]
struct Blob {
    /// 横向中心（屏幕坐标，±1 是屏幕左右边）
    x: f32,
    /// 半宽（屏幕坐标）
    half_w: f32,
    /// 出生时刻（`res.time`）
    spawned: f64,
    /// 长满之后的长度（屏幕坐标）
    max_len: f32,
    /// 给边缘抖动用的种子
    seed: u32,
}

impl Blob {
    /// 当前时刻的 `(上边, 下边)`（屏幕坐标，y 朝上）。
    ///
    /// 生长阶段上边钉在屏幕顶边、下边以 `flow` 下移；长满之后整块以同一速度下落。
    fn extent(&self, time: f64, aspect: f32, flow: f32) -> Option<(f32, f32)> {
        let age = (time - self.spawned) as f32;
        // 时间倒流（重开一局）时这一块已经不属于当前这局了
        if !age.is_finite() || age < 0. {
            return None;
        }
        let screen_top = 1. / aspect;
        let grow = self.max_len / flow;
        let (top, len) = if age <= grow {
            (screen_top, flow * age)
        } else {
            (screen_top - flow * (age - grow), self.max_len)
        };
        Some((top, top - len))
    }
}

thread_local! {
    /// 当前场上的岩浆块，按出生顺序排列。
    static BLOBS: RefCell<Vec<Blob>> = RefCell::new(Vec::new());
}

/// 伪随机（不引入 rand 依赖）。
fn rand01(seed: u32) -> f32 {
    let mut x = seed.wrapping_mul(0x9E37_79B1);
    x ^= x >> 15;
    x = x.wrapping_mul(0x2C1B_3C6D);
    x ^= x >> 12;
    x = x.wrapping_mul(0x297A_2D39);
    x ^= x >> 15;
    (x & 0xFFFF) as f32 / 65535.
}

/// 在屏幕横向 `x` 处留一块岩浆。
fn spawn(res: &mut Resource, x: f32) {
    let aspect = res.aspect_ratio;
    if !aspect.is_finite() || aspect <= 0. {
        return;
    }
    let half_w = res.config.lava_blob_size.max(0.005);
    let max_len = (res.config.lava_length.max(0.01) * (2. / aspect)).min(2. / aspect);
    let now = res.time;
    let seed = ((now * 1000.) as i64 as u32) ^ ((x * 977.13) as i32 as u32).rotate_left(7);
    let x = x.clamp(-1. + half_w, 1. - half_w);
    BLOBS.with(|cell| {
        let mut blobs = cell.borrow_mut();
        if blobs.len() >= BLOB_MAX {
            blobs.remove(0);
        }
        blobs.push(Blob { x, half_w, spawned: now, max_len, seed });
    });
}

/// 屏幕上的点 `(sx, sy)` 是不是碰到了某一块岩浆。
fn hit_test(time: f64, aspect: f32, flow: f32, sx: f32, sy: f32) -> bool {
    BLOBS.with(|cell| {
        cell.borrow().iter().any(|blob| {
            let Some((top, bottom)) = blob.extent(time, aspect, flow) else {
                return false;
            };
            sy <= top && sy >= bottom && (sx - blob.x).abs() <= blob.half_w * 1.05
        })
    })
}

// ---------------------------------------------------------------------------
// 绘制
// ---------------------------------------------------------------------------

/// 画岩浆层。`lava_fall` 关闭时清空场上的块并直接返回。
pub fn draw_lava(res: &mut Resource) {
    let aspect = res.aspect_ratio;
    if !aspect.is_finite() || aspect <= 0. {
        return;
    }
    let flow = res.config.lava_flow_speed.clamp(0.01, 5.);
    let time = res.time;
    let screen_top = 1. / aspect;
    BLOBS.with(|cell| {
        let mut blobs = cell.borrow_mut();
        if !res.config.lava_fall {
            blobs.clear();
            return;
        }
        // 整块掉出屏幕底边就删（上边越过底边 = 一点也看不见了）
        blobs.retain(|blob| match blob.extent(time, aspect, flow) {
            Some((top, _bottom)) => top >= -screen_top,
            None => false,
        });
    });
    if !res.config.lava_fall {
        return;
    }
    let Some(frames) = LAVA_FRAMES.as_ref() else {
        return;
    };
    let alpha = res.config.lava_opacity.clamp(0., 1.);
    if alpha <= 0.005 {
        return;
    }
    // 全场岩浆同步播放同一帧
    let index = ((time as f32 / LAVA_FRAME_SECONDS).floor() as i64).rem_euclid(frames.len() as i64) as usize;
    let texture = frames[index];
    let color = Color::new(1., 1., 1., alpha);
    // 先把这一帧要画的块快照出来，免得绘制期间还抱着 `BLOBS` 的借用
    let mut list: Vec<(f32, f32, u32, f32, f32)> = Vec::new();
    BLOBS.with(|cell| {
        for blob in cell.borrow().iter() {
            if let Some((top, bottom)) = blob.extent(time, aspect, flow) {
                list.push((blob.x, blob.half_w, blob.seed, top, bottom));
            }
        }
    });
    for (x, half_w, seed, top, bottom) in list {
        let width = half_w * 2.;
        if width <= 0. || top - bottom <= 0. {
            continue;
        }
        // 三列小格拼一块：格子 = 宽度的 1/3，行数按长度算；边缘列 / 最下面一行按哈希剔掉
        // 一部分、整行再横向抖一点，轮廓就不是一条直边。
        let cell = (width / 3.).max(0.004);
        let mut y = top;
        let mut row = 0u32;
        while y > bottom + 1e-4 {
            let h = cell.min(y - bottom);
            if h < 0.002 {
                break;
            }
            let row_seed = seed ^ row.wrapping_mul(0x9E37_79B1);
            let row_dx = (rand01(row_seed) - 0.5) * cell * 0.7;
            for j in 0..3u32 {
                let key = rand01(row_seed ^ j.wrapping_mul(0x85EB_CA6B));
                // 左右两列参差
                if j != 1 && key < 0.22 {
                    continue;
                }
                // 最下面那一行（前缘）也参差
                if y - h <= bottom + 1e-3 && key > 0.55 {
                    continue;
                }
                let draw_x = x - half_w + j as f32 * cell + row_dx;
                draw_texture_ex(
                    texture,
                    draw_x,
                    y - h,
                    color,
                    DrawTextureParams {
                        dest_size: Some(vec2(cell * 1.04, h * 1.04)),
                        flip_y: true,
                        ..Default::default()
                    },
                );
            }
            y -= cell;
            row += 1;
        }
    }
}

// ---------------------------------------------------------------------------
// 音效
// ---------------------------------------------------------------------------

/// `hit/` 下的三个音效（`fire.mp3`、`hit-1.mp3`、`hit-2.mp3`），下标与 [`appendant::lavafall_sfx`]
/// 一致：0 是灼烧，1、2 是受击。公开是为了让 `DPR` 的渲染器用**同一份素材**补视频音轨。
static SFX_BYTES: Lazy<Vec<Vec<u8>>> = Lazy::new(appendant::lavafall_sfx);

/// 「谱面进岩浆」的音效字节（缺包时为空表）。
pub fn sfx_bytes() -> &'static [Vec<u8>] {
    &SFX_BYTES
}

/// 受伤音效的近似时长（秒），用来把「同一时刻最多几个并发」落到实处。
const SFX_LEN: f64 = 0.4;

/// 一个 `sasa::Sfx` 内部能叠的并发数（创建时传的是 [`crate::core::BUFFER_SIZE`]）。
const SFX_VOICES: usize = crate::core::BUFFER_SIZE;

/// 每个素材最多建几个实例。
const SFX_MAX_INSTANCES: usize = 8;

/// 并发上限的硬上限。
const SFX_MAX_CONCURRENCY: usize = SFX_VOICES * SFX_MAX_INSTANCES;

/// 音效事件日志的条数上限（只给渲染器补音轨用）。
const SFX_EVENT_MAX: usize = 4096;

/// 「因灼烧而死亡的按键」日志的条数上限（给渲染器去掉这些按键的打击音效用）。
const DEAD_NOTE_MAX: usize = 4096;

thread_local! {
    /// 音效实例池：按「每个素材 `per_material` 个」循环建，所以第 `local` 个素材的实例是
    /// `local*per_material .. (local+1)*per_material`。
    static SFX: RefCell<Vec<sasa::Sfx>> = RefCell::new(Vec::new());
    /// 最近几次音效的播放时刻，用来限并发。
    static SFX_TIMES: RefCell<Vec<f64>> = RefCell::new(Vec::new());
    /// 真正播放过的音效事件 `(播放时刻, 素材下标, 音量)`。
    static SFX_EVENTS: RefCell<Vec<(f64, usize, f32)>> = RefCell::new(Vec::new());
    /// 因灼烧而死亡的按键身份 `(谱面时刻, 类型标签, 横向位置)`。
    static DEAD_NOTES: RefCell<Vec<(f64, u8, f64)>> = RefCell::new(Vec::new());
}

/// 取出并清空音效事件日志（渲染器开始渲染前清一次、结束后再取一次）。
pub fn take_sfx_events() -> Vec<(f64, usize, f32)> {
    SFX_EVENTS.with(|cell| std::mem::take(&mut *cell.borrow_mut()))
}

/// 取出并清空「因灼烧而死亡的按键」日志，用法同 [`take_sfx_events`]。
pub fn take_dead_notes() -> Vec<(f64, u8, f64)> {
    DEAD_NOTES.with(|cell| std::mem::take(&mut *cell.borrow_mut()))
}

/// 记一条「这个按键被烧死了」。
fn log_dead_note(note: &Note) {
    DEAD_NOTES.with(|cell| {
        let mut v = cell.borrow_mut();
        if v.len() < DEAD_NOTE_MAX {
            v.push((note.time, crate::core::water::note_kind_tag(&note.kind), note.height));
        }
    });
}

fn sfx_limit(res: &Resource) -> usize {
    (res.config.lava_sfx_max as i64).clamp(1, SFX_MAX_CONCURRENCY as i64) as usize
}

fn sfx_instances(limit: usize) -> usize {
    ((limit + SFX_VOICES - 1) / SFX_VOICES).clamp(1, SFX_MAX_INSTANCES)
}

/// 把实例池建到「每个素材 `per_material` 个」；已经够了就直接返回。
fn init_sfx(res: &mut Resource, per_material: usize) {
    let clips = sfx_bytes();
    if clips.is_empty() {
        return;
    }
    let need = per_material.max(1) * clips.len();
    SFX.with(|cell| {
        if cell.borrow().len() >= need {
            return;
        }
        let mut list = cell.borrow_mut();
        while list.len() < need {
            // 按素材分段建：第 `local` 个素材占 `local*per_material .. (local+1)*per_material`，
            // 这样 `play_sound` 按 `local*per_material + slot` 取实例时一定是那个素材。
            let clip_index = (list.len() / per_material.max(1)).min(clips.len() - 1);
            let bytes = &clips[clip_index];
            match sasa::AudioClip::new(bytes.clone()) {
                Ok(clip) => match res.audio.create_sfx(clip, Some(crate::core::BUFFER_SIZE)) {
                    Ok(sfx) => list.push(sfx),
                    Err(_err) => {
                        #[cfg(debug_assertions)]
                        eprintln!("[lava] create_sfx 失败：{_err:?}");
                        break;
                    }
                },
                Err(_err) => {
                    #[cfg(debug_assertions)]
                    eprintln!("[lava] 音效解码失败：{_err:?}");
                    break;
                }
            }
        }
        #[cfg(debug_assertions)]
        eprintln!("[lava] 音效就绪 {}/{}", list.len(), need);
    });
}

/// 触碰岩浆的瞬间播灼烧音效。
pub fn play_ignite(res: &mut Resource) {
    play_sound(res, 0);
}

/// 每次扣血播一个受击音效（两个素材随机取）。
pub fn play_hurt(res: &mut Resource) {
    let clips = sfx_bytes().len();
    let local = if clips > 1 {
        1 + (((res.time * 977.13).fract().abs() * (clips - 1) as f64) as usize).min(clips - 2)
    } else {
        0
    };
    play_sound(res, local);
}

/// 烧死时再播一个受击音效。
pub fn play_death(res: &mut Resource) {
    play_hurt(res);
}

fn play_sound(res: &mut Resource, local: usize) {
    if !res.config.lava_fall || !available() {
        return;
    }
    let clips = sfx_bytes().len();
    if clips == 0 {
        return;
    }
    let local = local.min(clips - 1);
    let max = sfx_limit(res);
    let per_material = sfx_instances(max);
    init_sfx(res, per_material);
    // 只吃自身的音量：全局 `volume_sfx` 默认是 0，会让这个功能默认听起来是哑的。
    let volume = res.config.lava_sfx_volume.clamp(0., 1.);
    if volume <= 1e-2 {
        return;
    }
    let now = res.time;
    let allowed = SFX_TIMES.with(|cell| {
        let mut v = cell.borrow_mut();
        v.retain(|t| now - *t < SFX_LEN);
        if v.len() >= max {
            false
        } else {
            v.push(now);
            true
        }
    });
    if !allowed {
        return;
    }
    let total = SFX.with(|cell| cell.borrow().len());
    if total == 0 {
        return;
    }
    // 第 `local` 个素材的实例区间里随机挑一个
    let slot = (((now * 977.13).fract().abs() * per_material as f64) as usize).min(per_material - 1);
    let index = (local * per_material + slot).min(total - 1);
    SFX_EVENTS.with(|cell| {
        let mut v = cell.borrow_mut();
        if v.len() < SFX_EVENT_MAX {
            v.push((now, local, volume));
        }
    });
    SFX.with(|cell| {
        // 渲染期间只记事件、不实时出声：成片里的岩浆音轨由渲染器按事件日志离线合成。
        if crate::ext::audio_silent() {
            return;
        }
        if let Some(sfx) = cell.borrow_mut().get_mut(index) {
            let _ = sfx.play(sasa::PlaySfxParams { amplifier: volume });
        }
    });
}

// ---------------------------------------------------------------------------
// 按键的灼烧状态
// ---------------------------------------------------------------------------

/// 每个按键一份：血量、是否已点燃、灼烧时长、闪红 / 死亡动画、待判 MISS 标记。
#[derive(Clone, Copy, Debug)]
pub struct LavaState {
    /// 剩余血量；`< 0` 表示本局还没初始化
    pub hp: f32,
    /// 是否已经被岩浆点燃（点燃后不再熄灭）
    pub ignited: bool,
    /// 点燃之后累计的灼烧时长（秒）
    pub burn: f32,
    /// 闪红的剩余时长（秒）
    pub flash: f32,
    /// 死亡动画的剩余时长（秒）
    pub death: f32,
    /// 死亡动画的总时长（秒）
    pub death_total: f32,
    /// 上一帧的谱面时间；`< 0` 表示还没记过
    pub last: f64,
    /// 下一次扣血的倒计时（秒）
    pub hurt_cd: f32,
    /// 血量归零后等 `Judge::update` 判 MISS 的标记
    pub pending_miss: bool,
    /// `Judge` 置位：这个按键被打中过（要留一块岩浆）
    pub hit: bool,
    /// 已经为这个按键留过岩浆（一块按键只留一块）
    pub spawned: bool,
}

/// **注意**：`hp` 与 `last` 的默认值是哨兵（`-1.`）而不是 0：`hp = 0.` 会让 [`update`] 一上来
/// 就在 `hp <= 0.` 处返回，按键永远不会被烧；`last = 0.` 会让第一帧按 `res.time` 的差值扣一大截。
impl Default for LavaState {
    fn default() -> Self {
        Self {
            hp: -1.,
            ignited: false,
            burn: 0.,
            flash: 0.,
            death: 0.,
            death_total: 0.,
            last: -1.,
            hurt_cd: 0.,
            pending_miss: false,
            hit: false,
            spawned: false,
        }
    }
}

/// 把按键的中心换成岩浆层用的屏幕坐标（`x`、`y` 都是 ±1 / ±1/aspect 那套，y 朝上）。
///
/// `world_to_screen` 给的是**谱面空间**（还没乘 `Chart::render` 的模型矩阵），而岩浆层画在
/// 噪域 / 进水那台相机里。两台相机的可见范围差一个 `chart_ratio`（谱面相机 `zoom.x = ratio`
/// ⇒ 可见 `|x| ≤ 1/ratio`；基础相机 `zoom.x = 1` ⇒ 可见 `|x| ≤ 1`），所以这里乘上
/// `chart_ratio`；`flip_x` / `flip_chart` 是 `Chart::render` 的模型矩阵，也要一起翻。
fn screen_point(res: &Resource) -> (f32, f32) {
    let pt = res.world_to_screen(Point::default());
    let ratio = res.config.chart_ratio;
    let x = pt.x * ratio * if res.config.flip_x() { -1. } else { 1. };
    let y = pt.y * ratio * if res.config.flip_chart { -1. } else { 1. };
    (x, y)
}

/// 「谱面进岩浆」：留岩浆 + 按键灼烧。
///
/// 位置公式与 `Note::render` 完全一致（同一套 `base = height - line_height`）。
pub fn update(note: &mut Note, res: &mut Resource, parent_tr: &Matrix, ctrl_obj: &mut CtrlObject, line_height: f64) {
    if !res.config.lava_fall || !available() {
        note.lava.last = -1.;
        note.lava.ignited = false;
        note.lava.burn = 0.;
        return;
    }
    if note.lava.last < 0. {
        // 第一帧只对表、不扣血
        note.lava.last = res.time;
        if note.lava.hp < 0. {
            note.lava.hp = res.config.lava_hp.max(0.);
        }
        return;
    }
    let dt = (res.time - note.lava.last).clamp(0., 0.25) as f32;
    note.lava.last = res.time;
    note.lava.flash = (note.lava.flash - dt).max(0.);
    note.lava.hurt_cd = (note.lava.hurt_cd - dt).max(0.);
    if note.lava.death > 0. {
        note.lava.death = (note.lava.death - dt).max(0.);
        return;
    }
    if note.lava.hp < 0. {
        note.lava.hp = res.config.lava_hp.max(0.);
    }
    if note.lava.hp <= 0. {
        return;
    }

    note.init_ctrl_obj(ctrl_obj, line_height);
    let aspect_ratio = res.aspect_ratio as f64;
    if !aspect_ratio.is_finite() || aspect_ratio <= 0. {
        return;
    }
    let spd = note.speed * ctrl_obj.y.now_opt().unwrap_or(1.) as f64;
    let line_height = line_height / aspect_ratio * spd;
    let height = note.height / aspect_ratio * spd;
    let base = (height - line_height) as f32;
    let transform = *parent_tr * note.now_transform(res, ctrl_obj, base, 0., true, true);
    let mut head = None;
    res.with_model(transform, |res: &mut Resource| {
        head = Some(screen_point(res));
    });
    // 长条判定之后本体贴在判定线上：音头坐标可能已经飞出屏幕，补一个 `base = 0.` 的探针点
    // （与 `render_force_linger` 的 Hold 分支同一个变换）。
    let mut line_pt = None;
    if res.time >= note.time {
        if let NoteKind::Hold { .. } = note.kind {
            let line_tr = *parent_tr * note.now_transform(res, ctrl_obj, 0., 0., true, false);
            res.with_model(line_tr, |res: &mut Resource| {
                line_pt = Some(screen_point(res));
            });
        }
    }

    // ① 被打中过的按键留一块岩浆：只留一次，位置取它当时的横向中心
    if note.lava.hit && !note.lava.spawned {
        note.lava.spawned = true;
        if let Some((sx, _sy)) = head {
            spawn(res, sx);
        }
    }

    // ② 碰到任意一块岩浆就点燃（点燃后不再熄灭）
    if !note.lava.ignited {
        let aspect = res.aspect_ratio;
        let flow = res.config.lava_flow_speed.clamp(0.01, 5.);
        let hit = head.map(|(sx, sy)| hit_test(res.time, aspect, flow, sx, sy)).unwrap_or(false)
            || line_pt.map(|(sx, sy)| hit_test(res.time, aspect, flow, sx, sy)).unwrap_or(false);
        if hit {
            note.lava.ignited = true;
            note.lava.burn = 0.;
            play_ignite(res);
        }
    }

    // ③ 灼烧掉血：点燃后持续累计，够延迟之后按间隔扣血；已判定的按键不再扣
    if !note.lava.ignited {
        return;
    }
    if matches!(note.judge, JudgeStatus::Judged) {
        return;
    }
    note.lava.burn += dt;
    if note.lava.burn < res.config.lava_burn_delay.max(0.) {
        return;
    }
    if note.lava.hurt_cd > 0. {
        return;
    }
    note.lava.hurt_cd = res.config.lava_damage_interval.max(0.01);
    note.lava.hp -= res.config.lava_damage.max(0.);
    note.lava.flash = LAVA_FLASH_TIME;
    play_hurt(res);
    if note.lava.hp <= 0. {
        note.lava.hp = 0.;
        let total = res.config.lava_death_time.max(0.05);
        note.lava.death = total;
        note.lava.death_total = total;
        note.lava.pending_miss = !matches!(note.judge, JudgeStatus::Judged);
        log_dead_note(note);
        play_death(res);
        let count = res.config.lava_death_particles.max(0.) as usize;
        if count > 0 && res.config.particle {
            let old = res.emitter.particle_count;
            res.emitter.particle_count = count;
            // 与溺水死亡一样只要散落的粒子，不要中心特效
            res.with_model(transform, |res| res.emit_squares_at_origin(WHITE));
            res.emitter.particle_count = old;
        }
    }
}
