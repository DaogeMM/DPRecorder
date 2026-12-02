//! 全谱卡顿变速：把整张谱面的滚动速度改成「停一下、再窜一下」的节奏。
//!
//! 做法是把每条判定线原来的高度曲线按时间重采样：一个周期里前 `freeze` 那一段冻结在
//! 上一段的速度上（高度停在周期起点），剩下的 `1 - freeze` 里按 `1 / (1 - freeze)` 倍冲过去。
//! 高度在周期边界上和原曲线完全一致，所以正好落在边界上的按键不会跳；其余按键按新曲线
//! 重新烘焙高度，判定时刻仍然精确落在判定线上。
//!
//! 和「谱面修改」分开：这里不往 `chart_mod::Mods` 里加东西，改完谱面修改之后整体再叠一层，
//! 两类功能可以同时开。

use super::anim::{AnimFloatF64, Keyframe};
use super::line::{JudgeLine, JudgeLineKind};
use super::note::{Note, NoteKind};
use super::HEIGHT_RATIO;

/// `freeze` 允许的最大值：留一点冲刺时间，否则冲刺段除零。
const MAX_FREEZE: f64 = 0.99;

/// 周期下限（秒）：再小一局就要切出几十万个关键帧，画面也看不出差别。
const MIN_INTERVAL: f64 = 0.02;

/// 把 `lines` 里普通判定线的高度曲线换成「冻结 + 冲刺」的循环，并把按键按新曲线重新烘焙。
///
/// `interval` 是一个周期的秒数；`freeze` 是周期里冻结的比例（`0.8` = 前 80% 停住、
/// 后 20% 冲过去）。`track_end` 是这一局的结束时刻，曲线至少铺到这里，之后再补一个周期。
pub fn apply(lines: &mut [JudgeLine], interval: f64, freeze: f64, track_end: f64) {
    if !interval.is_finite() || interval <= 0.0 {
        return;
    }
    let interval = interval.max(MIN_INTERVAL);
    let freeze = if freeze.is_finite() {
        freeze.clamp(0.0, MAX_FREEZE)
    } else {
        0.0
    };
    for line in lines.iter_mut() {
        // 贴图 / 文字 / 画笔判定线不跟着变速：它们没有按键，速度只影响自己的高度。
        if line.attach_ui.is_some() || !matches!(line.kind, JudgeLineKind::Normal) {
            continue;
        }
        // 没有速度事件的判定线高度恒为 0，改它没有意义。
        if line.height.keyframes.is_empty() {
            continue;
        }
        let end = line_end(line, track_end);
        let curve = warp_curve(&line.height, interval, freeze, end);
        rebake(&mut line.notes, &curve);
        line.height = curve;
        line.cache = super::line::JudgeLineCache::new(&mut line.notes);
    }
}

/// 这条线要铺到哪一刻：最后一个按键之后一个周期，且不早于这一局结束。
fn line_end(line: &JudgeLine, track_end: f64) -> f64 {
    let last = line
        .notes
        .iter()
        .map(|note| match &note.kind {
            NoteKind::Hold { end_time, .. } => (*end_time).max(note.time),
            _ => note.time,
        })
        .fold(track_end.max(0.0), f64::max);
    last + 1.0
}

/// 按 `interval` 切周期，构造「冻结 + 冲刺」的新高度曲线。
///
/// 采样点取四类：周期起点、冻结结束点、原曲线关键帧映射到的时间、末尾。原关键帧也要留，
/// 否则原谱面里真正改变速度的地方在重采样后会被抹平。
fn warp_curve(orig: &AnimFloatF64, interval: f64, freeze: f64, end: f64) -> AnimFloatF64 {
    let mut times: Vec<f64> = Vec::new();
    times.push(0.0);
    let cycles = (end / interval).ceil() as u64 + 1;
    for k in 0..cycles {
        let start = k as f64 * interval;
        if start >= end {
            break;
        }
        times.push(start);
        let frozen = start + freeze * interval;
        if frozen < end {
            times.push(frozen);
        }
    }
    for keyframe in orig.keyframes.iter() {
        if keyframe.time <= 0.0 {
            continue;
        }
        let time = unmorph(keyframe.time, interval, freeze);
        if time > 0.0 && time < end {
            times.push(time);
        }
    }
    times.push(end);
    times.sort_by(|a, b| a.total_cmp(b));
    times.dedup_by(|a, b| (*a - *b).abs() <= 1e-9);

    let mut sample = orig.clone();
    let last = times.len().saturating_sub(1);
    let mut keyframes = Vec::with_capacity(times.len());
    for (index, time) in times.iter().enumerate() {
        sample.set_time(morph(*time, interval, freeze));
        keyframes.push(Keyframe::new(
            *time,
            sample.now(),
            if index == last { 0 } else { 2 },
        ));
    }
    AnimFloatF64::new(keyframes)
}

/// 数据时间 → 原曲线时间：第 `k` 个周期里，`[k*T, k*T+freeze*T]` 都读原曲线在 `k*T` 处的值，
/// 后面那一小段线性压回原来的时长。
fn morph(time: f64, interval: f64, freeze: f64) -> f64 {
    if time <= 0.0 {
        return 0.0;
    }
    let cycle = (time / interval).floor();
    let local = time - cycle * interval;
    if local <= 0.0 {
        return cycle * interval;
    }
    let frozen = freeze * interval;
    if local <= frozen {
        cycle * interval
    } else {
        cycle * interval + (local - frozen) / (1.0 - freeze)
    }
}

/// `morph` 的反函数：原曲线的关键帧时刻在数据时间轴上落在哪里。
fn unmorph(time: f64, interval: f64, freeze: f64) -> f64 {
    if time <= 0.0 {
        return 0.0;
    }
    let cycle = (time / interval).floor();
    let local = time - cycle * interval;
    if local <= 0.0 {
        return cycle * interval;
    }
    let frozen = freeze * interval;
    cycle * interval + frozen + local * (1.0 - freeze)
}

/// 按新曲线重算按键高度，并让长条尾端也落在曲线上。
///
/// 高度必须是同一份曲线在按键时刻的取值，否则按键会在判定时刻偏出判定线；因此这里同时
/// 把 `speed` 归一到 `1`（原谱速度已经包含在曲线里），长条的 `end_speed` 用两端高度差
/// 反推平均速度，这样长条主体在 `end_time` 时正好收在判定线上。
fn rebake(notes: &mut [Note], curve: &AnimFloatF64) {
    let mut anim = curve.clone();
    for note in notes.iter_mut() {
        let start = note.time;
        anim.set_time(start);
        let height = anim.now();
        note.height = height;
        note.speed = 1.0;
        if let NoteKind::Hold {
            end_time,
            end_height,
            end_speed,
        } = &mut note.kind
        {
            let end = *end_time;
            anim.set_time(end);
            let hold_end = anim.now();
            *end_height = hold_end;
            let span = end - start;
            *end_speed = (span > 1e-6).then(|| (hold_end - height) * HEIGHT_RATIO / span);
        }
    }
}
