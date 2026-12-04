//! 「扫线式谱面」：一条横贯屏幕的判定线沿纵向来回扫过按键 —— 判定线扫到某颗按键的纵坐标时，正好是那颗
//! 按键的判定时刻。
//!
//! 纵坐标由 [`position`] 给出：从下方安全线起步、以 `speed`（屏幕高度/秒）往上扫，扫到上方安全线就掉头
//! 往下，如此来回。同一时刻的按键（双押、多押）纵坐标完全相同。横坐标在转谱时一次算定：取**按键判定那一
//! 刻落在屏幕上的 x**（判定线当时的位移与旋转、按键自己的关键帧都算进去，见 [`screen_x`]），之后不再随判定
//! 线移动。
//!
//! 按键本身**全程不动**（动画只有一帧），运动部件只有那条判定线，理由与 `core::rotary` 相同：省掉逐帧
//! 求值，长按也不必跟着重算。
//!
//! 按键是**浮现**出来的（不是硬出现）：判定前 `fade` 趟（默认半趟）开始从全透明淡入，到判定前
//! `window` 趟（原来的「可见范围」，默认四成）变成完全不透明。再往前上一趟扫过这个高度时它还看不见，
//! 扫过去之后它就在屏幕另一侧补上来。于是屏幕上始终是「一趟 × `window`」那么多实心谱面：线附近是
//! 这一趟还没打的，再往前是下一趟补上来的，更远处是正在淡入的。下一趟补上来的那些是**另一个扫向**的，
//! 先按 `sweep_chart_early_alpha` 画成半透明，等判定线掉头、扫向与它们一致了再恢复正常。
//!
//! 判定线本体另起一条新的 [`JudgeLine`]（横贯屏幕、只有纵向平移关键帧），两条安全区界线再各起一条半透明
//! 的判定线当刻度。原来的判定线全部拍平并隐形，只当按键的容器用 —— 拍平之后按键的局部空间就是屏幕坐标，
//! 烘焙进去的屏幕横坐标不会再被判定线的位移折算一遍。
//!
//! 这个模式不画噪域（方块与「强制定位」的挖洞都关掉，见 [`crate::core::chart::render_block_area`]）：
//! 谱面被拍平后那些几何都对不上画面。

use std::cell::RefCell;

use nalgebra::Rotation2;

use crate::core::{
    Anim, AnimFloat, AnimFloatF64, AnimVector, JudgeLine, JudgeLineCache, JudgeLineKind, Keyframe,
    Object, Vector,
};

use super::NoteKind;

/// 线性缓动在 [`crate::core::tween::TWEEN_FUNCTIONS`] 里的下标。
const LINEAR: u8 = 2;

/// 瞬间跳变（取后一帧的值）在 [`crate::core::tween::TWEEN_FUNCTIONS`] 里的下标。
const STEP: u8 = 1;

/// 关键帧之间的最小间隔：同一时刻两帧会被判成「时间倒流」。
const EDGE: f64 = 0.001;

/// 可见窗口（＝浮现结束）的默认值：按键在判定前多少趟变成完全不透明，占一趟的比例。
///
/// 四成意味着一趟里排在最前面那六成的按键还没完全显现，屏幕上看到的实心谱面只有一趟的四成。
pub const DEFAULT_WINDOW: f32 = 0.4;

/// 浮现开始的默认值：判定前多少趟开始淡入（比 [`DEFAULT_WINDOW`] 更早，两者之差才是浮现时长）。
pub const DEFAULT_FADE: f32 = 0.5;

/// 安全区界线的不透明度。
const SAFE_LINE_ALPHA: f32 = 0.3;

/// 还没轮到这一趟的按键（可见范围里提前露出来的、属于另一个扫向的）默认乘上的不透明度。
///
/// 判定线掉头、扫向与它们那一趟一致之后恢复成 1。实际取值来自配置（`sweep_chart_early_alpha`）。
pub const DEFAULT_EARLY_ALPHA: f32 = 1.0;

/// 长按轨迹最多取这么多个折点：再多也只是同一根竖线来回碾，多出来的直接连到尾端。
const MAX_VERTICES: usize = 64;

/// 「扫线式谱面」的参数，来自 [`crate::config::Config`] 的 `sweep_chart*` 一组字段。
pub struct Sweep {
    /// 扫动速度，屏幕高度/秒。
    pub speed: f32,
    /// 安全区：折返处离上下屏幕边的距离，占屏幕高度的比例（`0.05` = 各留 5%）。
    pub safe: f32,
    /// 可见窗口（＝浮现结束）：按键在判定前多少趟变成完全不透明，占一趟的比例。
    ///
    /// 越小屏幕上同时看到的实心谱面越少：`0.4` = 一趟的四成（默认），`1.0` = 整整一趟，
    /// `0`（或更小）等于按键只在判定那一刻才完全不透明。
    pub window: f32,
    /// 还没轮到这一趟的按键（属于另一个扫向的）乘上的不透明度，`1` = 与别的按键一样不透明。
    pub early_alpha: f32,
    /// 浮现开始：判定前多少趟开始从全透明淡入（应大于等于 `window`，否则等于没有浮现）。
    pub fade: f32,
}

/// 判定线的活动范围（谱面坐标）：`y_lo` 是下方安全线、`y_hi` 是上方安全线。
///
/// ⚠️ 谱面坐标的纵轴在渲染时会**除以 `aspect`**（`Object::now_translation`），所以屏幕半高对应
/// 谱面坐标里的 `aspect`，整屏高是 `2 * aspect`；安全区按整屏高度取比例。
fn band(aspect: f32, safe: f32) -> (f32, f32) {
    let half = aspect;
    let inset = safe.clamp(0., 0.5) * 2. * half;
    let edge = (half - inset).max(0.);
    (-edge, edge)
}

/// 单程行程（谱面坐标）：从一条安全线扫到另一条要走的距离。
fn travel(aspect: f32, safe: f32) -> f32 {
    let (lo, hi) = band(aspect, safe);
    (hi - lo).max(1e-6)
}

/// 每秒扫过的谱面高度：`speed` 是「屏幕高度/秒」，整屏高是 `2 * aspect`。
fn rate(aspect: f32, speed: f32) -> f32 {
    speed.max(0.) * 2. * aspect
}

/// 单程时长（秒）。
fn pass_time(aspect: f32, sweep: &Sweep) -> f64 {
    let rate = rate(aspect, sweep.speed) as f64;
    if rate <= 1e-9 {
        f64::INFINITY
    } else {
        (travel(aspect, sweep.safe) as f64 / rate).max(1e-6)
    }
}

/// 判定线在 `time` 时刻的纵坐标（谱面坐标）。
pub fn position(aspect: f32, sweep: &Sweep, time: f64) -> f32 {
    let (lo, _) = band(aspect, sweep.safe);
    let rate = rate(aspect, sweep.speed) as f64;
    if rate <= 1e-9 {
        return lo;
    }
    let travel = travel(aspect, sweep.safe) as f64;
    // 一来一回：前半个周期自下而上，后半个周期掉头往下，合成一条三角波。
    let passed = (rate * time).rem_euclid(2. * travel);
    let offset = if passed <= travel {
        passed
    } else {
        2. * travel - passed
    };
    lo + offset as f32
}

/// 判定线在 `time` 时刻是不是往上扫（自下方安全线朝上方去）。
///
/// 「扫线式谱面」拿它选按键皮肤：往上扫的那一趟用单押版，掉头往下扫的那一趟用多押版 ——
/// 与按键本身有几个手指完全无关。
pub fn is_upward(aspect: f32, sweep: &Sweep, time: f64) -> bool {
    let rate = rate(aspect, sweep.speed) as f64;
    if rate <= 1e-9 {
        return true;
    }
    let travel = travel(aspect, sweep.safe) as f64;
    (rate * time).rem_euclid(2. * travel) <= travel
}

/// `time` 之后（不含这一帧）最近的一个折返时刻；判定线不动时是无穷大。
fn next_turn(aspect: f32, sweep: &Sweep, time: f64) -> f64 {
    let pass = pass_time(aspect, sweep);
    if !pass.is_finite() {
        return f64::INFINITY;
    }
    ((time / pass).floor() + 1.) * pass
}

/// 长按期间判定线走过的纵向轨迹（谱面坐标，按时间顺序）：首点是按键头，折返处是折点，末点是尾端。
pub fn hold_path(aspect: f32, sweep: &Sweep, start: f64, end: f64) -> Vec<(f64, f32)> {
    let mut path = vec![(start, position(aspect, sweep, start))];
    let mut time = start;
    // 折返再密也有限：一张谱面的长按跨不过几百个来回，多出来的直接连到尾端。
    while path.len() < MAX_VERTICES {
        let next = next_turn(aspect, sweep, time);
        if !next.is_finite() || next >= end {
            break;
        }
        path.push((next, position(aspect, sweep, next)));
        // 跨过折返点：往前进一点点，免得下一次还停在同一个时刻上。
        time = next + 1e-6;
    }
    path.push((end, position(aspect, sweep, end)));
    path
}

/// 判定线的纵向关键帧：一趟从一条安全线线性扫到另一条，下一趟再扫回来，如此交替。
///
/// 关键帧时刻严格按 `0, pass, 2 * pass, …` 排，所以判定线与 [`position`] 算出来的按键位置**始终
/// 同相位**，趟数再多也不会越扫越偏。
fn line_keyframes(aspect: f32, sweep: &Sweep, end_time: f64) -> Vec<Keyframe<f32>> {
    let (y_lo, y_hi) = band(aspect, sweep.safe);
    let pass = pass_time(aspect, sweep);
    let mut frames: Vec<Keyframe<f32>> = Vec::with_capacity(8);
    push_frame(&mut frames, 0., y_lo, end_time);
    if !pass.is_finite() {
        return frames;
    }
    let mut index = 0usize;
    loop {
        let start = index as f64 * pass;
        if start >= end_time {
            break;
        }
        let end = start + pass;
        // 一来一回：去程从下往上、回程从上往下，交替着接下去就是三角波。
        let (from, to) = if index % 2 == 0 {
            (y_lo, y_hi)
        } else {
            (y_hi, y_lo)
        };
        push_frame(&mut frames, start, from, end_time);
        push_frame(&mut frames, end, to, end_time);
        index += 1;
        // 扫得极快（一趟不到零点几秒）时关键帧会成千上万，帧数封顶既省内存也不影响观感。
        if frames.len() > 4000 {
            break;
        }
    }
    frames
}

/// 加一帧：时刻钳在 `0..=end_time` 里；早于等于上一帧（被钳没了）就直接覆盖上一帧的值。
fn push_frame(frames: &mut Vec<Keyframe<f32>>, time: f64, value: f32, end_time: f64) {
    let time = time.clamp(0., end_time.max(0.));
    match frames.last_mut() {
        Some(last) if time <= last.time => last.value = value,
        _ => frames.push(Keyframe::new(time, value, LINEAR)),
    }
}

/// 按键的透明度关键帧：`start` 开始浮现、`full` 浮现完成，判定之后的 `end` 那一刻消失。
///
/// `full >= start`（浮现时段长度为 0，或浮现被夹没）时退化成「到点硬出现」，与没有浮现设置时一样。
fn fade_in_keyframes(start: f64, full: f64, end: f64) -> Vec<Keyframe<f32>> {
    let start = start.max(0.);
    let full = full.max(start);
    let mut frames: Vec<Keyframe<f32>> = Vec::with_capacity(5);
    frames.push(Keyframe::new(0., 0., LINEAR));
    if start > 0. {
        frames.push(Keyframe::new(start, 0., LINEAR));
    }
    if full > start {
        frames.push(Keyframe::new(full, 1., LINEAR));
    } else if start > 0. {
        // 浮现时段被夹没了：到点直接出现。不能把上一帧的值改成 1 —— 上一帧在 0 秒上，
        // 那样会从 0 秒一路线性爬到 `start`，等于整段时间都是半透明。
        frames.push(Keyframe::new(start, 1., STEP));
    } else if let Some(first) = frames.first_mut() {
        first.value = 1.;
    }
    // 判定之后消失：与 `rotary` 的可见性关键帧同一个套路，末尾两帧拉出 1 → 0。
    let last = frames.last().map(|frame| frame.time).unwrap_or(0.);
    let gone = last.max(end + EDGE);
    frames.push(Keyframe::new(gone, 1., STEP));
    frames.push(Keyframe::new(gone + EDGE, 0., STEP));
    frames
}


/// 把所有按键盘到「扫过的判定线」上，并追加判定线与两条安全区界线。
///
/// `lines` 里原来的判定线只会被拍平，数量不变；新增的三条在最后，调用方要把它们补进 `Chart::order`。
pub fn apply(lines: &mut Vec<JudgeLine>, sweep: &Sweep, aspect: f32) {
    let end_time = lines
        .iter()
        .flat_map(|line| line.notes.iter())
        .map(|note| match note.kind {
            NoteKind::Hold { end_time, .. } => end_time.max(note.time),
            _ => note.time,
        })
        .fold(0.0_f64, f64::max)
        + 1.0;

    // 1. 写回每颗按键：纵坐标换成判定线在它判定时刻的位置，横坐标换成**按键判定那一刻落在屏幕上的 x**
    //    —— 判定线当时的位移与旋转、以及按键自己的关键帧都算进去（见 [`screen_x`]）。
    //
    // ⚠️ 判定比的是「判定线局部空间里的 x」：`Judge::update` 先用判定线变换的逆把触点折回局部空间，再拿
    // 按键的 `translation.x` 去比。第 2 步会把原来的判定线拍平成单位变换，局部空间从此与屏幕坐标重合，
    // 所以这里直接把屏幕横坐标烘焙进按键：判定点与画面上看到的位置是同一处，原谱面判定线横向动画带来的
    // 位移也不会在拍平之后丢掉。
    let baked: Vec<Vec<f32>> = lines
        .iter()
        .enumerate()
        .map(|(id, line)| {
            line.notes
                .iter()
                .map(|note| {
                    let mut x = note.object.translation.0.clone();
                    x.set_time(note.time);
                    let mut y = note.object.translation.1.clone();
                    y.set_time(note.time);
                    screen_x(lines, id, aspect, note.time, x.now(), y.now())
                })
                .collect()
        })
        .collect();

    for (id, line) in lines.iter_mut().enumerate() {
        if line.attach_ui.is_some() {
            continue;
        }
        for (index, note) in line.notes.iter_mut().enumerate() {
            let end = match note.kind {
                NoteKind::Hold { end_time, .. } => end_time.max(note.time),
                _ => note.time,
            };
            note.object.translation.0 = AnimFloat::fixed(baked[id][index]);
            note.object.translation.1 = AnimFloat::fixed(position(aspect, sweep, note.time));
            // 判定线高度与按键高度都归 0：相对位移（`base`）恒为 0，长按条身不会在判定瞬间跳一下。
            note.height = 0.;
            note.speed = 1.;
            note.above = true;
            // 浮现：`window`（原来的可见范围）是「完全显现」的时刻，`fade` 是「开始浮现」的时刻，
            // 两者都按「判定前多少趟」量 —— 判定线扫得越快，浮现实际持续的秒数越短。
            // `fade` 比 `window` 还小的等于没有浮现，退化成到点硬出现。
            let pass = pass_time(aspect, sweep);
            let (start, full) = if pass.is_finite() {
                let full = (note.time - pass * sweep.window.clamp(0., 4.) as f64).max(0.);
                let start = (note.time - pass * sweep.fade.clamp(0., 4.) as f64).max(0.);
                (start.min(full), full)
            } else {
                (0., 0.)
            };
            note.object.alpha = AnimFloat::new(fade_in_keyframes(start, full, end));
            if let NoteKind::Hold {
                end_height,
                end_speed,
                ..
            } = &mut note.kind
            {
                // 条身不量 `end_height`：按判定线在按住期间走过的轨迹铺（见 `hold_path`）。
                *end_height = 0.;
                *end_speed = None;
            }
        }
    }

    // 2. 原来的判定线全部拍平并隐形：它们只剩「按键的局部空间」这一层身份。
    for line in lines.iter_mut() {
        if line.attach_ui.is_some() {
            continue;
        }
        line.object.translation = AnimVector::fixed(Vector::new(0., 0.));
        line.object.rotation = AnimFloat::fixed(0.);
        // 缩放归 1：它会再乘一遍按键的位移，屏幕横坐标就不准了。
        line.object.scale = AnimVector::fixed(Vector::new(1., 1.));
        // 0 隐藏整条线，同时不吃「负 alpha 扩展」（那是按键视觉用的另一套编码）。
        line.object.alpha = AnimFloat::fixed(0.);
        line.height = AnimFloatF64::fixed(0.);
        // 倾斜会把按键的横向坐标再拉一遍。
        line.incline = AnimFloat::default();
        // 父级（含「随父旋转」）会把拍平后的线再一次带走。
        line.parent = None;
        line.rotate_with_parent = false;
        // 判定线上方与下方的按键都要画：`show_below` 为假时，判定线下方的按键会按「离判定线的距离」
        // 被提前藏掉（`Note::render` 的 `is_covered`），下半屏会整片消失。
        line.show_below = true;
        // `above` 与按键流速全变过，缓存里按 `above` / `speed` 分的桶全部失效，必须重建。
        line.cache = JudgeLineCache::new(&mut line.notes);
    }

    // 3. 追加三条判定线：扫过屏幕的那条，以及上下两条安全区界线。
    let mut translation = AnimVector::fixed(Vector::new(0., 0.));
    translation.1 = AnimFloat::new(line_keyframes(aspect, sweep, end_time));
    lines.push(new_line(translation, AnimFloat::fixed(1.)));
    let (y_lo, y_hi) = band(aspect, sweep.safe);
    for y in [y_lo, y_hi] {
        lines.push(new_line(
            AnimVector::fixed(Vector::new(0., y)),
            AnimFloat::fixed(SAFE_LINE_ALPHA),
        ));
    }
}

/// 把 `lines[id]`（连同祖先）的时间设到 `time`，返回它自己的 [`Object`]。
///
/// 直接改原谱面对象是不行的：算横坐标时还要读整条父链，借着 `&mut` 就借不到 `&lines` 了；判定线数量
/// 通常个位数、按键再多也只是每颗按键克隆一条线，代价可以接受。
fn object_at(lines: &[JudgeLine], id: usize, time: f64) -> Object {
    let mut object = lines[id].object.clone();
    object.set_time(time);
    object
}

/// 判定线在 `time` 时刻的世界位移：与 `JudgeLine::fetch_pos` 同义（父链的位移先按父链的旋转折算，
/// 再叠加子线自己的位移），只是这里没有 `Resource`，纵坐标按 `aspect` 折成屏幕坐标。
fn line_pos(lines: &[JudgeLine], id: usize, aspect: f32, time: f64) -> Vector {
    let object = object_at(lines, id, time);
    let tr = Vector::new(
        object.translation.now().x,
        object.translation.now().y / aspect,
    );
    // 父级只认更靠前的下标：畸形数据里的自引用会让递归停不下来。
    match lines[id].parent.filter(|&parent| parent < id) {
        Some(parent) => {
            line_pos(lines, parent, aspect, time)
                + Rotation2::new(line_rot(lines, parent, time).to_radians()) * tr
        }
        None => tr,
    }
}

/// 判定线在 `time` 时刻的世界旋转（度）：与 `JudgeLine::fetch_rot` 同义，`rotate_with_parent` 为真时
/// 叠加父链的旋转。
fn line_rot(lines: &[JudgeLine], id: usize, time: f64) -> f32 {
    let object = object_at(lines, id, time);
    let mut rot = object.rotation.now();
    if lines[id].rotate_with_parent {
        if let Some(parent) = lines[id].parent.filter(|&parent| parent < id) {
            rot += line_rot(lines, parent, time);
        }
    }
    rot
}

/// 按键在 `time` 时刻落到屏幕上的横坐标。
///
/// 局部坐标 `(x, y / aspect)` 先按判定线的旋转转一下，再加上判定线的位移 —— 与判定线渲染时
/// `now_transform` 的结果一致（缩放通常在谱面里恒为 1，且判定本身不经过缩放）。
pub fn screen_x(lines: &[JudgeLine], id: usize, aspect: f32, time: f64, x: f32, y: f32) -> f32 {
    let angle = line_rot(lines, id, time).to_radians();
    let pos = line_pos(lines, id, aspect, time);
    angle.cos() * x - angle.sin() * (y / aspect) + pos.x
}

/// 一条横贯屏幕、位置固定的空判定线（只有平移与透明度）。
fn new_line(translation: AnimVector, alpha: AnimFloat) -> JudgeLine {
    let mut notes = Vec::new();
    let cache = JudgeLineCache::new(&mut notes);
    JudgeLine {
        object: Object {
            alpha,
            scale: AnimVector::fixed(Vector::new(1., 1.)),
            rotation: AnimFloat::fixed(0.),
            translation,
        },
        color: Anim::default(),
        ctrl_obj: RefCell::default(),
        kind: JudgeLineKind::default(),
        height: AnimFloatF64::fixed(0.),
        incline: AnimFloat::default(),
        notes,
        parent: None,
        rotate_with_parent: false,
        z_index: 0,
        show_below: true,
        length: None,
        attach_ui: None,
        cache,
        anchor: [0.5, 0.5],
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::core::{HitSound, Note};
    use crate::judge::JudgeStatus;

    const ASPECT: f32 = 16. / 9.;

    fn note(time: f64) -> Note {
        Note {
            object: Object {
                alpha: AnimFloat::fixed(1.),
                scale: AnimVector::fixed(Vector::new(1., 1.)),
                rotation: AnimFloat::fixed(0.),
                translation: AnimVector::fixed(Vector::new(0., 0.)),
            },
            kind: NoteKind::Click,
            hitsound: HitSound::Click,
            time,
            height: 7.,
            speed: 2.,
            above: false,
            multiple_hint: false,
            fake: false,
            judge: JudgeStatus::NotJudged,
            judge_scale: 1.,
            color: Anim::default(),
            hit_fx_color: Anim::default(),
            protected: false,
            hidden: false,
            pure_config_noise: false,
            water: Default::default(),
            lava: Default::default(),
            rotary_arc: None,
            hold_path: None,
        }
    }

    fn hold(time: f64, end_time: f64) -> Note {
        let mut note = note(time);
        note.kind = NoteKind::Hold {
            end_time,
            end_height: 4.,
            end_speed: Some(1.),
        };
        note
    }

    fn line_with(notes: Vec<Note>) -> JudgeLine {
        let mut notes = notes;
        let cache = JudgeLineCache::new(&mut notes);
        JudgeLine {
            object: Object {
                alpha: AnimFloat::fixed(1.),
                scale: AnimVector::fixed(Vector::new(1.5, 1.5)),
                rotation: AnimFloat::fixed(30.),
                translation: AnimVector::fixed(Vector::new(0.25, 0.1)),
            },
            color: Anim::default(),
            ctrl_obj: RefCell::default(),
            kind: JudgeLineKind::default(),
            height: AnimFloatF64::fixed(3.),
            incline: AnimFloat::fixed(12.),
            notes,
            parent: Some(0),
            rotate_with_parent: true,
            z_index: 0,
            show_below: false,
            length: None,
            attach_ui: None,
            cache,
            anchor: [0.5, 0.5],
        }
    }

    fn params(speed: f32, safe: f32) -> Sweep {
        Sweep {
            speed,
            safe,
            window: DEFAULT_WINDOW,
            early_alpha: DEFAULT_EARLY_ALPHA,
            fade: DEFAULT_FADE,
        }
    }

    fn at_y(note: &Note) -> f32 {
        let mut anim = note.object.translation.1.clone();
        anim.set_time(0.);
        anim.now()
    }

    fn at_x(note: &Note) -> f32 {
        let mut anim = note.object.translation.0.clone();
        anim.set_time(0.);
        anim.now()
    }

    // 0 秒的按键落在下方安全线上，按键的横坐标原样保留
    #[test]
    fn starts_on_the_lower_safe_line() {
        let mut lines = vec![line_with(vec![note(0.)])];
        let sweep = params(0.3, 0.05);
        apply(&mut lines, &sweep, ASPECT);
        let (lo, hi) = band(ASPECT, 0.05);
        assert!((at_y(&lines[0].notes[0]) - lo).abs() < 1e-6);
        assert!(lo < hi);
        assert_eq!(lines[0].notes[0].height, 0.);
        assert_eq!(lines[0].notes[0].speed, 1.);
    }

    // 扫到顶之后掉头往下，位置是对称的
    #[test]
    fn bounces_between_the_safe_lines() {
        let sweep = params(0.3, 0.05);
        let pass = pass_time(ASPECT, &sweep);
        let (lo, hi) = band(ASPECT, 0.05);
        assert!((position(ASPECT, &sweep, 0.) - lo).abs() < 1e-6);
        assert!((position(ASPECT, &sweep, pass * 0.5) - (lo + hi) / 2.).abs() < 1e-3);
        assert!((position(ASPECT, &sweep, pass) - hi).abs() < 1e-4);
        assert!((position(ASPECT, &sweep, pass * 1.5) - (lo + hi) / 2.).abs() < 1e-3);
        assert!((position(ASPECT, &sweep, pass * 2.) - lo).abs() < 1e-4);
    }

    // 扫向：前半趟往上、后半趟往下（按键皮肤靠它挑单押版 / 多押版）
    #[test]
    fn upward_and_downward_passes_alternate() {
        let sweep = params(0.3, 0.05);
        let pass = pass_time(ASPECT, &sweep);
        assert!(is_upward(ASPECT, &sweep, 0.));
        assert!(is_upward(ASPECT, &sweep, pass * 0.5));
        // 折返那一刻正好落在边界上（浮点上可能算作「还没掉头」），断言取刚过折返的时刻，
        // 语义是「过了顶点就往下了」，不对边界那一帧较真。
        assert!(!is_upward(ASPECT, &sweep, pass * 1.001));
        assert!(!is_upward(ASPECT, &sweep, pass * 1.5));
        assert!(is_upward(ASPECT, &sweep, pass * 2.));
    }

    // 长按轨迹按判定线真实走过的路径取折点：不折返时是单调的一段，折返时中途掉头
    #[test]
    fn hold_path_follows_the_trajectory() {
        let sweep = params(0.3, 0.05);
        let pass = pass_time(ASPECT, &sweep);
        let (lo, hi) = band(ASPECT, 0.05);
        // 从 0 秒按住到半个来回：一路向上，只有首尾两个点
        let path = hold_path(ASPECT, &sweep, 0., pass * 0.5);
        assert_eq!(path.len(), 2);
        assert!((path[0].1 - lo).abs() < 1e-6);
        assert!(path[1].1 > path[0].1);
        // 按住到 1.5 个来回：中间有一个折点（顶上），末点在中间高度
        let path = hold_path(ASPECT, &sweep, 0., pass * 1.5);
        assert_eq!(path.len(), 3);
        assert!((path[1].1 - hi).abs() < 1e-3);
        assert!((path[2].1 - (lo + hi) / 2.).abs() < 1e-2);
        // 落地到按键上时：长按的条身长度那套字段（`end_height` / `end_speed`）让位
        let mut lines = vec![line_with(vec![hold(0., pass * 0.5)])];
        apply(&mut lines, &sweep, ASPECT);
        match lines[0].notes[0].kind {
            NoteKind::Hold {
                end_height,
                end_speed,
                ..
            } => {
                assert_eq!(end_height, 0.);
                assert!(end_speed.is_none());
            }
            _ => panic!("应该是长按"),
        }
    }

    // 浮现从「判定前 fade 趟」开始、到「判定前 window 趟」完全显现（window 就是原来的可见范围）
    #[test]
    fn fade_in_between_fade_and_window() {
        let pass = pass_time(ASPECT, &params(0.3, 0.05));
        let mut lines = vec![line_with(vec![note(pass * 1.2)])];
        let mut sweep = params(0.3, 0.05);
        // 固定成 1.0 → 0.7，方便按趟数断言（默认值随配置变，不参与这里）
        sweep.fade = 1.0;
        sweep.window = 0.7;
        apply(&mut lines, &sweep, ASPECT);
        let mut alpha = lines[0].notes[0].object.alpha.clone();
        // 判定前 1.1 趟：还没开始浮现
        alpha.set_time(pass * 0.1);
        assert_eq!(alpha.now(), 0.);
        // 判定前 0.85 趟：正在淡入（0 < a < 1）
        alpha.set_time(pass * 0.35);
        let mid = alpha.now();
        assert!(mid > 0.05 && mid < 0.95, "浮现中间应该是半透明，实际 {mid}");
        // 判定前 0.7 趟以内：完全显现
        alpha.set_time(pass * 0.55);
        assert!(alpha.now() > 0.99);
        // 判定之后：消失
        alpha.set_time(pass * 1.25);
        assert_eq!(alpha.now(), 0.);

        // 浮现开始比「完全显现」还晚（= 没有浮现）：直接硬出现
        let mut sweep = params(0.3, 0.05);
        sweep.window = 0.7;
        sweep.fade = 0.3;
        let mut lines = vec![line_with(vec![note(pass * 1.2)])];
        apply(&mut lines, &sweep, ASPECT);
        let mut alpha = lines[0].notes[0].object.alpha.clone();
        // 浮现从 0.4 趟开始：刚好踩在起点上时可能算作已进入淡入，取起点之前一点断言「还没出现」
        alpha.set_time(pass * 0.39);
        assert_eq!(alpha.now(), 0.);
        alpha.set_time(pass * 0.55);
        assert!(alpha.now() > 0.99);
    }

    // 横坐标取「按键判定那一刻落在屏幕上的 x」：按键自己的关键帧与判定线的横向动画都算进去
    #[test]
    fn bakes_judge_time_x() {
        // 平放一条判定线：0 秒位于 x = -0.5，2 秒时挪到 +0.5
        let mut line = line_with(vec![note(0.5)]);
        line.object.rotation = AnimFloat::fixed(0.);
        line.object.translation = AnimVector::fixed(Vector::new(0., 0.));
        line.object.translation.0 = AnimFloat::new(vec![
            Keyframe::new(0., -0.5, LINEAR),
            Keyframe::new(2., 0.5, LINEAR),
        ]);
        line.parent = None;
        line.rotate_with_parent = false;
        line.notes[0].object.translation.0 = AnimFloat::fixed(0.2);
        let sweep = params(0.3, 0.05);
        let mut lines = vec![line];
        apply(&mut lines, &sweep, ASPECT);
        // 0.5 秒判定时判定线在 -0.25，按键自己是 0.2 ⇒ 屏幕横坐标 -0.05
        let x = at_x(&lines[0].notes[0]);
        assert!((x + 0.05).abs() < 1e-3, "按键的横坐标应该取它判定时刻落在屏幕上的 x，实际 {x}");

        // 判定线不动、按键自己的 x 带关键帧：按判定时刻取值再固定下来
        let mut line = line_with(vec![note(1.)]);
        line.object.rotation = AnimFloat::fixed(0.);
        line.object.translation = AnimVector::fixed(Vector::new(0., 0.));
        line.parent = None;
        line.rotate_with_parent = false;
        line.notes[0].object.translation.0 = AnimFloat::new(vec![
            Keyframe::new(0., -0.3, LINEAR),
            Keyframe::new(2., 0.5, LINEAR),
        ]);
        let mut lines = vec![line];
        apply(&mut lines, &sweep, ASPECT);
        assert!((at_x(&lines[0].notes[0]) - 0.1).abs() < 1e-3);

        // 判定线转 180°：屏幕横坐标与按键自己的 x 反号
        let mut line = line_with(vec![note(1.)]);
        line.object.rotation = AnimFloat::fixed(180.);
        line.object.translation = AnimVector::fixed(Vector::new(0., 0.));
        line.parent = None;
        line.rotate_with_parent = false;
        line.notes[0].object.translation.0 = AnimFloat::fixed(0.2);
        let mut lines = vec![line];
        apply(&mut lines, &sweep, ASPECT);
        assert!((at_x(&lines[0].notes[0]) + 0.2).abs() < 1e-3);
    }

    // 判定线追加三条：扫动线 + 两条半透明安全线，而且都横贯屏幕（旋转 0、缩放 1）
    #[test]
    fn appends_sweep_and_safe_lines() {
        let mut lines = vec![line_with(vec![note(1.)])];
        let sweep = params(0.3, 0.05);
        apply(&mut lines, &sweep, ASPECT);
        assert_eq!(lines.len(), 4);
        let (y_lo, y_hi) = band(ASPECT, 0.05);
        assert!((lines[2].object.translation.now().y - y_lo).abs() < 1e-6);
        assert!((lines[3].object.translation.now().y - y_hi).abs() < 1e-6);
        for line in &lines[1..] {
            assert!(line.notes.is_empty());
            assert_eq!(line.object.rotation.now(), 0.);
            assert_eq!(line.object.scale.now(), Vector::new(1., 1.));
        }
        assert!((lines[2].object.alpha.now() - SAFE_LINE_ALPHA).abs() < 1e-6);
    }

    // 速度 0：判定线不动，所有按键都堆在下方安全线上
    #[test]
    fn zero_speed_keeps_everything_at_the_start() {
        let sweep = params(0., 0.05);
        let (lo, _) = band(ASPECT, 0.05);
        for time in [0., 1., 5.] {
            assert!((position(ASPECT, &sweep, time) - lo).abs() < 1e-6);
        }
    }
}
