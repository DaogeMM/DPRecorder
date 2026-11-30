//! 「旋转式谱面」：把所有按键钉在**以屏幕中心为圆心的一个圆周**上，角度由判定时刻决定，一条穿过圆心的
//! 长判定线以固定的角速度扫过按键 —— 判定线转到某个按键的角度时，正好是那颗按键的判定时刻。
//!
//! 每颗按键的角度是 `START_ANGLE + speed * time`（度，不取模，长时间轴可以转到几万度），所以同一个
//! 时刻的按键（双押、多押）角度完全相同、位置也完全相同；时间越靠后的按键，角度比判定线领先越多。
//!
//! 按键本身**全程不动**：判定线是唯一的运动部件，跟「所有按键沿圆周滑下来」的观感不同，但省掉了逐帧
//! 求值，长按也不需要跟着重算。
//!
//! 按键的角度直接写进 `object.rotation`，而按键贴图的长边沿自身局部 x 轴（见 `Note::draw_center`），
//! 于是每颗按键的长条都沿半径朝外排开，像一圈辐条。长按的条身画在按键自己的局部空间里，会被同一份
//! 旋转一起带走，所以长按也是一条沿圆周方向的弧的弦。
//!
//! 判定线本体另起一条新的 [`JudgeLine`]：它只有旋转动画（线性，从 `0` 秒的 `START_ANGLE` 转到谱面末尾），
//! 半长沿用 `res.info.line_length`，本来就够盖住整个圆。原来的判定线全部拍平并隐形（`alpha` 为 0），
//! 只当按键的容器用 —— 按键的渲染（遮挡、长条、判定范围）都按自己那条线的局部空间算，不拍平会乱。
//!
//! 这个模式不画噪域（方块与「强制定位」的挖洞都关掉，见 [`crate::core::chart::Chart::render_block_area`]）：
//! 谱面盘成一个圆之后那些几何都对不上画面。

use std::cell::RefCell;

use crate::core::{
    Anim, AnimFloat, AnimFloatF64, AnimVector, JudgeLine, JudgeLineCache, JudgeLineKind, Keyframe,
    Object, Vector,
};

use super::NoteKind;

/// 判定线在 `0` 秒时的角度（度）：`90` 是正上方。
const START_ANGLE: f32 = 90.;

/// 线性缓动在 [`crate::core::tween::TWEEN_FUNCTIONS`] 里的下标。
const LINEAR: u8 = 2;

/// 跳变缓动在 [`crate::core::tween::TWEEN_FUNCTIONS`] 里的下标：插值时直接取后一帧的值，
/// 值在帧时刻一步跳过去，用来看得见「硬出现 / 硬消失」。
const STEP: u8 = 1;

/// 同一组多押最多摊开这么多层：再多就绕回最近的一层，免得圆被撑成同心圆堆。
const LAYER_MAX: i32 = 6;

/// 硬消失那一帧比判定时刻晚多少秒：两帧同时刻会让 `Anim` 的插值除零。
const EDGE: f64 = 0.001;

/// 「看得见的时间窗」的上下限（秒）：窗太短按键会一闪而过，太长整圈会挤满按键。
const WINDOW_MIN: f64 = 0.4;
const WINDOW_MAX: f64 = 5.;

/// 「旋转式谱面」的参数，来自 [`crate::config::Config`] 的 `rotary_chart*` 一组字段。
pub struct Rotary {
    /// 扫描角速度，度/秒：正数逆时针、负数顺时针。
    pub speed: f64,
    /// 圆半径（世界单位，`1` 是半个屏宽）。
    pub radius: f32,
    /// 允许按键重叠：开着时同一时刻的多押按键完全叠在一起，不做任何半径偏移。
    pub overlap: bool,
    /// 同一时刻的多押按键之间沿半径的层间距（世界单位），只在「重叠按键」关掉时起作用。
    pub offset: f32,
    /// 长按的条身是否贴着圆周画成弧：关掉时是一条朝圆心方向伸出的直条（弦）。
    pub arc: bool,
}

/// 一颗待落位的按键。
struct Entry {
    line: usize,
    note: usize,
    time: f64,
    /// 长按的尾端时刻，非长按等于 `time`。
    end: f64,
}

/// 第 `rank` 个候选层（从 0 开始）对应的层号：`0, 1, -1, 2, -2, …`，向外与向内交替。
fn layer_at(rank: i32) -> i32 {
    if rank % 2 == 1 {
        (rank + 1) / 2
    } else {
        -(rank / 2)
    }
}

/// 半径方向的层号换成半径：第 0 层就是 `radius`，往外 / 往内各层层间距 `offset`。
fn radius_at(radius: f32, offset: f32, layer: i32) -> f32 {
    (radius + layer as f32 * offset).max(0.)
}

/// 烘焙按键的可见性：判定前 `window` 秒硬出现（不淡入），判定（长按到尾巴）之后硬消失。
///
/// 缓动用 [`STEP`]：`Anim` 在相邻两帧之间插值时直接取后一帧的值，于是透明度在帧时刻**跳**过去，
/// 没有过渡。判定那一瞬间按键仍然要看得见（判定线正好扫到它），所以「亮」「灭」两帧都排在 `end`
/// 之后一点点，且彼此错开 —— 两帧同时刻会让插值除零。
///
/// 时间还必须整体单调递增：长按太短、时间窗太窄（角速度特别大）时后一帧并进前一帧。
///
/// 「扫线式谱面」（`core::sweep`）用的是同一套可见性：按键位置同样是常量，只在判定前整颗硬出现、
/// 判定之后整颗硬消失。
pub(crate) fn visibility_keyframes(appear: f64, end: f64) -> Vec<Keyframe<f32>> {
    let mut frames: Vec<Keyframe<f32>> = Vec::with_capacity(4);
    let mut push = |time: f64, value: f32| {
        match frames.last_mut() {
            // 同一时刻（或时间倒退）就覆盖上一帧的值，不新增一帧。
            Some(last) if time <= last.time => last.value = value,
            _ => frames.push(Keyframe::new(time, value, STEP)),
        }
    };
    push(0., 0.);
    push(appear, 0.);
    push(end + EDGE, 1.);
    push(end + EDGE * 2., 0.);
    frames
}

/// 把所有按键盘到一个圆上，并在圆心追加一条扫过的判定线。
///
/// `end_time` 是谱面末尾时刻，用来给新的判定线定关键帧；`lines` 里原来的判定线只会被拍平，
/// 数量不变，新追加的那条在最后，调用方要把它补进 `Chart::order`。
pub fn apply(lines: &mut Vec<JudgeLine>, rotary: &Rotary, aspect: f32) {
    let end_time = lines
        .iter()
        .flat_map(|line| line.notes.iter())
        .map(|note| match note.kind {
            NoteKind::Hold { end_time, .. } => end_time.max(note.time),
            _ => note.time,
        })
        .fold(0.0_f64, f64::max)
        + 1.0;

    let speed = rotary.speed;
    let offset = rotary.offset;
    // 每个按键提前多久可见：判定线走完三分之一个圆的时间，钳在上下限里 —— 再早整圈会挤满
    // 按键，只剩一条「辐条」在转，反而看不出转动。
    let window = if speed.abs() < 1e-9 {
        WINDOW_MAX
    } else {
        (120. / speed.abs()).clamp(WINDOW_MIN, WINDOW_MAX)
    };

    // 1. 收集所有按键，按判定时刻排序（稳定排序，同刻按键保持原谱面里的先后）。
    let mut entries: Vec<Entry> = Vec::new();
    for (line_index, line) in lines.iter().enumerate() {
        if line.attach_ui.is_some() {
            continue;
        }
        for (note_index, note) in line.notes.iter().enumerate() {
            entries.push(Entry {
                line: line_index,
                note: note_index,
                time: note.time,
                end: match note.kind {
                    NoteKind::Hold { end_time, .. } => end_time.max(note.time),
                    _ => note.time,
                },
            });
        }
    }
    entries.sort_by(|a, b| {
        a.time
            .partial_cmp(&b.time)
            .unwrap_or(std::cmp::Ordering::Equal)
    });

    // 2. 逐颗定半径层：开着「重叠按键」时全部落在基准圆上（允许叠在一起，不产生任何半径偏移）；
    //    关掉时只有同一时刻的多押按键各占一层，判定时刻不同的按键再近也不偏移。
    let mut layers: Vec<i32> = Vec::with_capacity(entries.len());
    let mut group_start = 0;
    for (index, entry) in entries.iter().enumerate() {
        // 与上一颗判定时刻不同就是新的一组多押，从第 0 层重新排起。
        if index == 0 || (entry.time - entries[index - 1].time).abs() >= 1e-4 {
            group_start = index;
        }
        layers.push(if rotary.overlap {
            0
        } else {
            // 同一组多押按 0, 1, -1, 2, -2… 摊开；层数超过上限就绕回最近的那一层。
            layer_at(((index - group_start) as i32) % (LAYER_MAX * 2 + 1))
        });
    }

    // 3. 写回每颗按键：位置是圆上一点（chart 空间的纵向要乘 aspect 才是正圆），旋转让长条沿半径朝外。
    for (entry, layer) in entries.iter().zip(&layers) {
        let note = &mut lines[entry.line].notes[entry.note];
        let radius = radius_at(rotary.radius, offset, *layer);
        let angle = START_ANGLE + speed as f32 * entry.time as f32;
        let (sin, cos) = angle.to_radians().sin_cos();
        note.object.translation.0 = AnimFloat::fixed(radius * cos);
        note.object.translation.1 = AnimFloat::fixed(radius * sin * aspect);
        // 判定线高度与按键高度都归 0：相对位移（`base`）恒为 0，长按条身在判定瞬间不会跳。
        note.height = 0.;
        note.speed = 1.;
        note.above = true;
        note.object.alpha = AnimFloat::new(visibility_keyframes(
            (entry.time - window).max(0.),
            entry.end,
        ));
        if let NoteKind::Hold {
            end_time,
            end_height,
            end_speed,
        } = &mut note.kind
        {
            // 长按沿圆周摊开：条身扫过的角度写进 `rotary_arc`，渲染时按弧一段段画；
            // `end_height` 仍按弦长填（它只参与遮挡判定，不决定条身长度）。
            // 不用 `end_speed`——那会让条身从尾端缩，而扫过来的方向是反的。
            let sweep = speed as f32 * (end_time.max(entry.time) - entry.time) as f32;
            note.object.rotation = AnimFloat::fixed(angle + sweep / 2.);
            note.rotary_arc = rotary.arc.then_some(sweep);
            *end_height = 2. * radius as f64 * (sweep.to_radians() / 2.).sin().abs() as f64 * aspect as f64;
            *end_speed = None;
        } else {
            note.object.rotation = AnimFloat::fixed(angle);
        }
    }

    // 4. 原来的判定线全部拍平并隐形：它们只剩「按键的局部空间」这一层身份。
    for line in lines.iter_mut() {
        if line.attach_ui.is_some() {
            continue;
        }
        line.object.translation = AnimVector::fixed(Vector::new(0., 0.));
        line.object.rotation = AnimFloat::fixed(0.);
        // 缩放归 1：它会再乘一遍按键的位移，圆上的坐标就不准了。
        line.object.scale = AnimVector::fixed(Vector::new(1., 1.));
        // 0 隐藏整条线，同时不吃「负 alpha 扩展」（那是按键视觉用的另一套编码）。
        line.object.alpha = AnimFloat::fixed(0.);
        line.height = AnimFloatF64::fixed(0.);
        // 倾斜会把按键的横向坐标再拉一遍，圆会被压歪。
        line.incline = AnimFloat::default();
        // 父级（含「随父旋转」）会把拍平后的线再一次带走。
        line.parent = None;
        line.rotate_with_parent = false;
        // 画在判定线下方的那一半圆同样要画：`show_below` 为假时，按键会按「离判定线的距离」被
        // 提前藏掉（`Note::render` 的 `is_covered`），圆的下半边会整片消失。
        line.show_below = true;
        // `above` 与按键流速全变过，缓存里按 `above` / `speed` 分的桶全部失效，必须重建。
        line.cache = JudgeLineCache::new(&mut line.notes);
    }

    // 5. 追加一条扫过圆心的判定线：只有旋转关键帧，长度沿用 `line_length`（默认已经够横穿屏幕）。
    let mut notes = Vec::new();
    let cache = JudgeLineCache::new(&mut notes);
    lines.push(JudgeLine {
        object: Object {
            alpha: AnimFloat::fixed(1.),
            scale: AnimVector::fixed(Vector::new(1., 1.)),
            rotation: AnimFloat::new(vec![
                Keyframe::new(0., START_ANGLE, LINEAR),
                Keyframe::new(
                    end_time,
                    START_ANGLE + speed as f32 * end_time as f32,
                    LINEAR,
                ),
            ]),
            translation: AnimVector::fixed(Vector::new(0., 0.)),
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
    });
}

/// 把每颗按键的 `object.alpha` 推到当前播放时刻。
///
/// 按键的可见性完全靠 [`visibility_keyframes`] 烘焙的硬出现 / 硬消失，而动画时刻平时只有
/// `Note::update` 会推进 —— 它只处理还留在 `JudgeLineCache::update_order` 里的按键，并且要求
/// 按键已经过了 `play_start_time`、没开「关闭打击特效」。判掉的、或者提前离开 `update_order`
/// 的按键就停在一个旧时刻上，`now_alpha()` 读到的是冻结值，圆上会突然冒出 / 少掉一颗。
///
/// 旋转式谱面里所有按键的位置都是常量（平移 / 旋转都是单帧动画），只有这一份 alpha 真的需要
/// 跟着时间走，所以这里统一喂一遍就够，代价是每帧每颗按键一次 `set_time`。「扫线式谱面」
/// （`core::sweep`）同理，直接复用这一份。
pub fn sync_visibility(lines: &mut [JudgeLine], time: f64) {
    for line in lines {
        if line.attach_ui.is_some() {
            continue;
        }
        for note in &mut line.notes {
            note.object.alpha.set_time(time);
        }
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

    fn params(speed: f64, radius: f32, overlap: bool) -> Rotary {
        Rotary { speed, radius, overlap, offset: 0.05, arc: true }
    }

    fn at_x(note: &Note, time: f64) -> f32 {
        let mut anim = note.object.translation.0.clone();
        anim.set_time(time);
        anim.now()
    }

    fn at_y(note: &Note, time: f64) -> f32 {
        let mut anim = note.object.translation.1.clone();
        anim.set_time(time);
        anim.now()
    }

    fn at_rotation(note: &Note, time: f64) -> f32 {
        let mut anim = note.object.rotation.clone();
        anim.set_time(time);
        anim.now()
    }

    fn at_alpha(note: &Note, time: f64) -> f32 {
        let mut anim = note.object.alpha.clone();
        anim.set_time(time);
        anim.now()
    }

    fn line_rotation_at(line: &JudgeLine, time: f64) -> f32 {
        let mut anim = line.object.rotation.clone();
        anim.set_time(time);
        anim.now()
    }

    // 每颗按键都落在半径 R 的圆上、角度由自己的判定时刻决定，而且位置全程不动（动画只有一帧）
    #[test]
    fn puts_every_note_on_the_circle() {
        let mut lines = vec![line_with(vec![note(0.), note(1.), note(2.)])];
        let rotary = params(90., 0.5, true);
        apply(&mut lines, &rotary, ASPECT);
        for index in 0..3 {
            let note = &lines[0].notes[index];
            let angle: f32 = 90. + 90. * note.time as f32;
            let (sin, cos) = angle.to_radians().sin_cos();
            assert!((at_x(note, 0.) - 0.5 * cos).abs() < 1e-6);
            assert!((at_y(note, 0.) - 0.5 * sin * ASPECT).abs() < 1e-6);
            // chart 的纵向要乘 aspect，屏幕上才是正圆
            assert!((at_y(note, 0.) / ASPECT - 0.5 * sin).abs() < 1e-6);
            assert!((at_rotation(note, 0.) - angle).abs() < 1e-6);
            // 位置与高度都不动：任意时刻取到的值相同
            assert_eq!(at_x(note, 5.), at_x(note, 0.));
            assert_eq!(at_y(note, 5.), at_y(note, 0.));
            assert_eq!(note.height, 0.);
            assert_eq!(note.speed, 1.);
            assert!(note.above);
        }
    }

    // 开着「重叠按键」时全部落在基准圆上：同刻的双押完全重合
    #[test]
    fn same_time_notes_overlap_by_default() {
        let mut lines = vec![line_with(vec![note(1.), note(1.)])];
        apply(&mut lines, &params(90., 0.5, true), ASPECT);
        let (a, b) = (&lines[0].notes[0], &lines[0].notes[1]);
        assert_eq!(at_x(a, 1.), at_x(b, 1.));
        assert_eq!(at_y(a, 1.), at_y(b, 1.));
        assert_eq!(at_rotation(a, 1.), at_rotation(b, 1.));
        // 半径就是配置的那个，没有任何层偏移
        for note in [a, b] {
            let (x, y) = (at_x(note, 1.), at_y(note, 1.) / ASPECT);
            assert!(((x * x + y * y).sqrt() - 0.5).abs() < 1e-6);
        }
    }

    // 开着「重叠按键」时，时间挨得很近的按键也留在同一圈上（允许重叠，不做半径偏移）
    #[test]
    fn overlap_keeps_a_single_ring() {
        let mut lines = vec![line_with(vec![note(1.), note(1.001), note(1.002)])];
        apply(&mut lines, &params(90., 0.5, true), ASPECT);
        for note in &lines[0].notes {
            let (x, y) = (at_x(note, note.time), at_y(note, note.time) / ASPECT);
            assert!(((x * x + y * y).sqrt() - 0.5).abs() < 1e-6);
        }
    }

    // 关掉「重叠按键」之后同一时刻的按键沿半径错开一层
    #[test]
    fn same_time_notes_split_when_overlap_is_off() {
        let mut lines = vec![line_with(vec![note(1.), note(1.)])];
        apply(&mut lines, &params(90., 0.5, false), ASPECT);
        let (a, b) = (&lines[0].notes[0], &lines[0].notes[1]);
        let (ax, ay) = (at_x(a, 1.), at_y(a, 1.) / ASPECT);
        let (bx, by) = (at_x(b, 1.), at_y(b, 1.) / ASPECT);
        let (ra, rb) = ((ax * ax + ay * ay).sqrt(), (bx * bx + by * by).sqrt());
        assert!((ra - rb).abs() > 0.04, "{ra} 与 {rb} 错开的距离不够");
        assert!((ra - 0.5).abs() < 1e-6 || (rb - 0.5).abs() < 1e-6);
        // 角度不变：错开只沿半径
        assert!((at_rotation(a, 1.) - 180.).abs() < 1e-6);
        assert!((at_rotation(b, 1.) - 180.).abs() < 1e-6);
    }

    // 判定时刻不同的按键再近也不偏移：只有同一组多押才摊开
    #[test]
    fn close_notes_share_one_ring() {
        let mut lines = vec![line_with(vec![note(1.), note(1.01)])];
        apply(&mut lines, &params(90., 0.5, false), ASPECT);
        for note in &lines[0].notes {
            let (x, y) = (at_x(note, note.time), at_y(note, note.time) / ASPECT);
            assert!(((x * x + y * y).sqrt() - 0.5).abs() < 1e-6);
        }
    }

    // 关掉「重叠按键」时，一组多押按 0, 1, -1 摊成三圈
    #[test]
    fn a_chord_splits_into_layers() {
        let mut lines = vec![line_with(vec![note(1.), note(1.), note(1.)])];
        apply(&mut lines, &params(90., 0.5, false), ASPECT);
        let mut radii: Vec<f32> = lines[0]
            .notes
            .iter()
            .map(|note| {
                let (x, y) = (at_x(note, 1.), at_y(note, 1.) / ASPECT);
                (x * x + y * y).sqrt()
            })
            .collect();
        radii.sort_by(|a, b| a.partial_cmp(b).unwrap());
        assert!((radii[0] - 0.45).abs() < 1e-6);
        assert!((radii[1] - 0.5).abs() < 1e-6);
        assert!((radii[2] - 0.55).abs() < 1e-6);
    }

    // 原来的判定线只当按键的容器：拍平、隐形、缩放归 1、不再跟着父级转
    #[test]
    fn flattens_the_original_lines() {
        let mut lines = vec![line_with(vec![note(1.)])];
        apply(&mut lines, &params(90., 0.5, true), ASPECT);
        let line = &lines[0];
        assert_eq!(line.object.translation.0.now(), 0.);
        assert_eq!(line.object.translation.1.now(), 0.);
        assert_eq!(line.object.rotation.now(), 0.);
        assert_eq!(line.object.scale.0.now(), 1.);
        assert_eq!(line.object.scale.1.now(), 1.);
        assert_eq!(line.object.alpha.now(), 0.);
        assert_eq!(line.height.now(), 0.);
        assert_eq!(line.incline.now_opt(), None);
        assert_eq!(line.parent, None);
        assert!(!line.rotate_with_parent);
        // 下半圆不能被「判定线以下不画」提前藏掉
        assert!(line.show_below);
    }

    // 末尾追加一条穿过圆心的判定线：角速度线性、从 0 秒扫到谱面末尾
    #[test]
    fn adds_a_sweeping_line() {
        let mut lines = vec![line_with(vec![note(2.), note(3.)])];
        let rotary = params(-45., 0.5, true);
        apply(&mut lines, &rotary, ASPECT);
        assert_eq!(lines.len(), 2);
        let sweep = &lines[1];
        assert!(sweep.notes.is_empty());
        assert_eq!(line_rotation_at(sweep, 0.), 90.);
        // 谱面末尾是最后一颗按键之后 1 秒
        assert!((line_rotation_at(sweep, 4.) - (90. - 45. * 4.)).abs() < 1e-4);
        assert_eq!(sweep.object.translation.0.now(), 0.);
        assert_eq!(sweep.object.translation.1.now(), 0.);
        assert_eq!(sweep.object.alpha.now(), 1.);
        assert_eq!(sweep.height.now(), 0.);
    }

    // 长按是弧的一段弦：长度按弦长、朝向取平均角度，不用 `end_speed`（那会让条身从尾端缩）
    #[test]
    fn hold_spans_the_arc() {
        let mut hold = note(1.);
        hold.kind = NoteKind::Hold { end_time: 1.2, end_height: 0., end_speed: Some(2.) };
        let mut lines = vec![line_with(vec![hold])];
        let rotary = params(90., 0.5, true);
        apply(&mut lines, &rotary, ASPECT);
        let note = &lines[0].notes[0];
        let sweep = (90f32 * 0.2f32).to_radians();
        let chord = 2. * 0.5 * (sweep / 2.).sin();
        match note.kind {
            NoteKind::Hold { end_height, end_speed, .. } => {
                // 条身在渲染时按 `end_height / aspect` 取长度，所以这里存的是 aspect 倍
                assert!((end_height as f32 / ASPECT - chord).abs() < 1e-5);
                assert_eq!(end_speed, None);
            }
            _ => panic!("长按被改成了别的键型"),
        }
        assert!((at_rotation(note, 1.) - (90. + 90. + sweep.to_degrees() / 2.)).abs() < 1e-5);
        assert_eq!(note.height, 0.);
        // 条身按弧画：扫过的角度（度）要留给渲染，别的位置信息都从落点反推。
        assert!((note.rotary_arc.unwrap() - sweep.to_degrees()).abs() < 1e-5);
    }

    // 关掉「弧线长条」时退回直的弦：条身不按弧画，`rotary_arc` 留空。
    #[test]
    fn arc_off_keeps_a_straight_hold() {
        let mut hold = note(1.);
        hold.kind = NoteKind::Hold {
            end_time: 1.4,
            end_height: 0.,
            end_speed: None,
        };
        let mut lines = vec![line_with(vec![hold])];
        apply(
            &mut lines,
            &Rotary {
                speed: 90.,
                radius: 0.5,
                overlap: true,
                offset: 0.05,
                arc: false,
            },
            ASPECT,
        );
        assert_eq!(lines[0].notes[0].rotary_arc, None);
    }

    // 离判定时刻太远的按键烘焙成透明：一屏只留「半个圆」的按键，不至于整首同时可见
    #[test]
    fn alpha_hides_notes_far_from_their_time() {
        let mut lines = vec![line_with(vec![note(5.)])];
        // 90 度/秒 ⇒ 半个圆 2 秒的可见窗
        apply(&mut lines, &params(90., 0.5, true), ASPECT);
        let note = &lines[0].notes[0];
        assert_eq!(at_alpha(note, 0.), 0.);
        assert_eq!(at_alpha(note, 2.), 0.);
        assert!((at_alpha(note, 4.9) - 1.).abs() < 1e-5);
        assert!((at_alpha(note, 5.) - 1.).abs() < 1e-5);
        assert_eq!(at_alpha(note, 6.), 0.);
    }
}
