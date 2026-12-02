//! 「分数策略」：谱面包根上的一份 `strategy.json`。
//!
//! Editor 的「分数计算器」按目标分数算出一组「哪些按键打差 / 漏掉、哪些按键只打 Good」，
//! 把结果写进这份文件。渲染 / 试玩在 AUTOPLAY 下读它，按点名的判定出分 —— 于是同一张
//! 谱面能稳定打出事先算好的分数，用来做「结算画面截图」「打到某个分数」这类演示。
//!
//! 文件里只记「偏离全 Perfect 的按键」：没点名的按键一律按 AUTOPLAY 的默认判定
//! （Perfect）处理，所以策略文件可以很小，也不怕谱面以后加按键。
//!
//! 按键用「判定线下标 + 按键下标」定位，同时记一份时刻：谱面被别的功能改过、
//! 键序变了时按时刻找回同一颗按键（见 [`ScoreStrategy::plan_map`]）。
//!
//! 回放按真实点按时机演：Good 在 Good 判定窗内随机提前 0.09–0.16 秒，Perfect 也带几毫秒到
//! 几十毫秒的随机提前；Miss 干脆不点、等按键过线后才判掉；策略里的 Bad 也按「不点」处理。
//! 偏移由「判定线 + 按键」哈希决定，同一份策略重渲一遍还是同一套时机。
//! 所以画面里看到的是「手滑了一下」或「漏了一颗」，
//! 而不是准点命中再改个判定字。
//!
//! 判定种类跟着真实游玩走：长条可以打 Good 或漏掉；Drag / Flick 只有 Perfect 和 Miss，
//! 所以策略不会给它们点 Good（见 [`plan`] 里的 `goods_pool`）。

use serde::{Deserialize, Serialize};
use rustc_hash::FxHashMap;

use crate::core::{Chart, NoteKind};
use crate::judge::Judgement;

/// 策略文件在谱面包里的名字。
pub const STRATEGY_FILE: &str = "strategy.json";

/// 判定分上限：90 万，按物量平摊给每颗按键。
pub const JUDGE_SCORE: f64 = 900_000.;

/// 连击分上限：10 万，按「最大连击 / 物量」给。
pub const COMBO_SCORE: f64 = 100_000.;

/// 回放时 Good 的提前量范围（秒）：都落在真实 Good 窗（0.08–0.18）内，
/// 所以看上去是「手滑了一下」，而不是准点命中再改判定。
const PLAN_GOOD_EARLY_MIN: f64 = 0.09;
const PLAN_GOOD_EARLY_MAX: f64 = 0.16;

/// 回放时 Perfect 也带一点随机提前，免得整张谱像节拍器。
const PLAN_PERFECT_EARLY_MIN: f64 = 0.005;
const PLAN_PERFECT_EARLY_MAX: f64 = 0.04;

/// 把 `(判定线, 按键, 盐)` 混成 `[0, 1)` 的小数：确定性伪随机，同一颗按键每次回放 / 每次渲染都一样。
fn plan_rand(line: usize, note: usize, salt: u64) -> f64 {
    use std::hash::{Hash, Hasher};
    let mut hasher = std::collections::hash_map::DefaultHasher::new();
    (line as u64, note as u64, salt).hash(&mut hasher);
    (hasher.finish() >> 11) as f64 / (1u64 << 53) as f64
}

/// 策略回放时这颗按键提前多少秒按：Good 在 Good 窗内随机，Perfect 也带一点随机；
/// 点名 Miss 的不按，提前量 0。
///
/// 渲染器铺打击音轨时用同一个函数，成片里的按键音才和试玩听到的对得上。
pub fn plan_lead(plan: Option<PlanJudgement>, line: usize, note: usize) -> f64 {
    match plan {
        Some(PlanJudgement::Miss) => 0.,
        Some(PlanJudgement::Good) => {
            let r = plan_rand(line, note, 0x676f_6f64);
            PLAN_GOOD_EARLY_MIN + (PLAN_GOOD_EARLY_MAX - PLAN_GOOD_EARLY_MIN) * r
        }
        _ => {
            let r = plan_rand(line, note, 0x7065_7266);
            PLAN_PERFECT_EARLY_MIN + (PLAN_PERFECT_EARLY_MAX - PLAN_PERFECT_EARLY_MIN) * r
        }
    }
}

/// 策略文件里点名的判定（只允许比 Perfect 差的三档）。
///
/// `Perfect` 只是给「补齐整串判定、再跑一遍分数」用的，写文件时不会出现。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum PlanJudgement {
    Perfect,
    Good,
    Bad,
    Miss,
}

impl PlanJudgement {
    pub fn judgement(self) -> Judgement {
        match self {
            Self::Perfect => Judgement::Perfect,
            Self::Good => Judgement::Good,
            Self::Bad => Judgement::Bad,
            Self::Miss => Judgement::Miss,
        }
    }
}

/// 一颗被策略点名的按键。
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PlannedNote {
    /// 判定线下标（`Chart::lines` 的顺序）。
    pub line: u32,
    /// 按键在该判定线里的下标（`JudgeLine::notes` 的顺序）。
    pub note: u32,
    /// 谱面时刻（秒）：键序对不上时靠它找回同一颗按键。
    pub time: f64,
    pub judgement: PlanJudgement,
}

/// 谱包里的一份分数策略。
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct ScoreStrategy {
    /// 文件格式版本，目前只有 1。
    pub version: u32,
    /// 给人看的策略名（「尾段断连 × 12」这种）。
    pub name: String,
    /// 谱面信息里的总分（结算分数的满值）。
    pub score_total: u32,
    /// 算这份策略时填的目标分数（显示用，不参与判定）。
    pub target_score: u32,
    /// 写入时的按键总数（`count_notes` 的口径），显示用。
    pub note_count: u32,
    pub notes: Vec<PlannedNote>,
}

impl ScoreStrategy {
    /// 从 JSON 文本解析；格式不对返回 `None`（坏文件按「没有策略」处理，不影响正常游玩）。
    pub fn parse(text: &str) -> Option<Self> {
        serde_json::from_str(text).ok()
    }

    /// 把策略落到一张已解析好的谱面上：`(判定线下标, 按键下标) -> 目标判定`。
    ///
    /// 先按记下的下标找；那一下标的时刻对不上（谱面被「谱面修改」改过键序、或者换了难度）
    /// 时退而在整张谱里找时刻相同、还没被占用的按键 —— 宁可少认几颗，也不要把判定打到
    /// 别的按键上。长按也参与策略（按下的那一刻算这颗按键），Berry 长条头尾各算一颗、
    /// 不参与策略，`plan` 不会给它写条目。
    pub fn plan_map(&self, chart: &Chart) -> FxHashMap<(u32, u32), PlanJudgement> {
        let mut out = FxHashMap::with_capacity_and_hasher(self.notes.len(), Default::default());
        for it in &self.notes {
            if let Some(note) = chart.lines.get(it.line as usize).and_then(|line| line.notes.get(it.note as usize)) {
                if (note.time - it.time).abs() <= 1e-4 {
                    out.insert((it.line, it.note), it.judgement);
                    continue;
                }
            }
            'search: for (line_index, line) in chart.lines.iter().enumerate() {
                for (note_index, note) in line.notes.iter().enumerate() {
                    let key = (line_index as u32, note_index as u32);
                    if out.contains_key(&key) {
                        continue;
                    }
                    if (note.time - it.time).abs() <= 1e-4 {
                        out.insert(key, it.judgement);
                        break 'search;
                    }
                }
            }
        }
        out
    }
}

/// 一次判定的累计结果（`JudgeInner` 那套公式的复刻，写策略前用它验证分数）。
#[derive(Debug, Clone, Copy, Default)]
pub struct ScorePreview {
    pub score: f64,
    pub accuracy: f64,
    pub max_combo: u32,
    pub counts: [u32; 4],
}

/// 按顺序跑一遍判定，算出这份策略最终打出的分数。
///
/// `judgements` 是「每一条计入分数的判定」按发生先后排好的完整序列（长按在 Berry 谱里
/// 算两条，见 `judge::count_notes`）：没被策略点名的按键要填 Perfect，由调用方补齐。
/// 公式必须与 `JudgeInner::score` 一致，否则算出来的分数和 AUTOPLAY 真正的结算对不上。
pub fn simulate(judgements: &[PlanJudgement]) -> ScorePreview {
    let num_of_notes = judgements.len() as u32;
    if num_of_notes == 0 {
        return ScorePreview { score: 1_000_000., accuracy: 1., ..ScorePreview::default() };
    }
    let mut counts = [0u32; 4];
    let mut combo = 0u32;
    let mut max_combo = 0u32;
    for &it in judgements {
        counts[it.judgement() as usize] += 1;
        match it {
            PlanJudgement::Bad | PlanJudgement::Miss => combo = 0,
            _ => {
                combo += 1;
                max_combo = max_combo.max(combo);
            }
        }
    }
    preview_of(counts, max_combo, num_of_notes)
}

/// 按「真实落账顺序」跑一遍判定，让算出来的分和渲染时的结算一致。
///
/// 长条的判定在尾端才提交、Miss 要等过了判定窗才提交，所以连击的先后顺序和谱面时间序不同；
/// 最大连击必须按提交时刻排序来算，否则算出来的分会比实际高几点连击。
fn simulate_timed(events: &[Event], seq: &[PlanJudgement]) -> ScorePreview {
    let num_of_notes = seq.len() as u32;
    if num_of_notes == 0 || events.len() != seq.len() {
        return simulate(seq);
    }
    let mut order: Vec<(f64, usize)> = events
        .iter()
        .enumerate()
        .map(|(index, event)| {
            let it = seq[index];
            let commit = match it {
                PlanJudgement::Miss => {
                    event.time + if event.click { crate::judge::LIMIT_BAD } else { crate::judge::LIMIT_GOOD }
                }
                // 长条在尾端提交
                _ if event.commit > event.time => event.commit,
                // 普通按键提前一点按下，落账时刻也随之提前
                _ => event.time - plan_lead(Some(it), event.line as usize, event.note as usize),
            };
            (commit, index)
        })
        .collect();
    order.sort_by(|a, b| a.0.total_cmp(&b.0).then(a.1.cmp(&b.1)));
    let mut counts = [0u32; 4];
    let mut combo = 0u32;
    let mut max_combo = 0u32;
    for &(_, index) in &order {
        let it = seq[index];
        counts[it.judgement() as usize] += 1;
        match it {
            PlanJudgement::Bad | PlanJudgement::Miss => combo = 0,
            _ => {
                combo += 1;
                max_combo = max_combo.max(combo);
            }
        }
    }
    preview_of(counts, max_combo, num_of_notes)
}

/// 由判定数量与最大连击拼出结算分（判定分 90 万 + 连击分 10 万）。
fn preview_of(counts: [u32; 4], max_combo: u32, num_of_notes: u32) -> ScorePreview {
    let accuracy = (counts[0] as f64 + counts[1] as f64 * 0.65) / num_of_notes as f64;
    // 判定分 90 万按物量平摊：每颗 Perfect 拿满 `900000 / 物量`，Good 拿 65%，Bad / Miss 为 0；
    // 连击分 10 万按「最大连击 / 物量」给。两项相加就是百万分制的结算分。
    let judge_score = JUDGE_SCORE * accuracy;
    let combo_score = COMBO_SCORE * max_combo as f64 / num_of_notes as f64;
    let score = if counts[0] == num_of_notes {
        1_000_000.
    } else {
        judge_score + combo_score
    };
    ScorePreview { score, accuracy, max_combo, counts }
}

/// 「断连」摆在谱面的哪一段：影响最大连击，也决定观感（前段漏 vs 尾段漏）。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Placement {
    /// 从开头漏起（连击只保后半段）。
    Head,
    /// 从中间漏（前后各留一段连击）。
    Middle,
    /// 从结尾漏起（连击保住前面最长的一段）。
    Tail,
}

impl Placement {
    /// 给人看的名字，写进策略名。
    pub fn label(self) -> &'static str {
        match self {
            Self::Head => "前段断连",
            Self::Middle => "中段断连",
            Self::Tail => "尾段断连",
        }
    }
}

/// 一条候选策略：算出来的分数、以及要写进谱面的按键判定。
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct StrategyOption {
    /// 策略名（「尾段断连：漏 3、Good 5」）。
    pub name: String,
    pub placement: Placement,
    pub misses: u32,
    pub goods: u32,
    /// 这张谱要判定的按键数（`count_notes` 的口径：Berry 谱的一根长条算两条判定）。
    pub note_count: u32,
    /// 结算公式算出的分数（百万分制）。
    pub score: f64,
    /// 按 `score_total` 显示的整数分数（游戏里看到的就是这个）。
    pub displayed: u32,
    pub accuracy: f64,
    pub max_combo: u32,
    /// 每条判定的数量（`[Perfect, Good, Bad, Miss]`）。
    pub counts: [u32; 4],
    pub notes: Vec<PlannedNote>,
}

/// 一次判定在谱面上的位置：判定线下标、按键下标、判定时刻、能不能被策略点名（Berry 长条不能）。
struct Event {
    time: f64,
    /// 判定真正落账的时刻：普通按键是点按时刻，长条是尾端（AUTOPLAY 在松手时才提交长条的判定）。
    commit: f64,
    line: u32,
    note: u32,
    candidate: bool,
    /// 这颗按键能不能打 Good。真实游玩里 Drag / Flick 只有 Perfect 和 Miss，没有 Good。
    good: bool,
    /// Click 的 Miss 窗口更宽（`LIMIT_BAD`），其余用 `LIMIT_GOOD`。
    click: bool,
}

/// 按「目标分数」算候选策略。
///
/// `score_total` 是谱面信息里的总分（结算分数的满值），`target_score` 是用户想打到的分数
/// —— 先换成百万分制，再枚举「漏几颗 / 几颗 Good / 断在哪一段」，返回最接近的 `limit` 条。
///
/// 长按与普通按键一样参与策略，事件记在按下那一刻（长条只在按下时判一次）。
/// 只有 Berry 长条例外：头尾各算一颗，改一颗要同时管两次判定，直接不参与。
pub fn plan(chart: &Chart, berry_hold: bool, score_total: u32, target_score: u32, limit: usize) -> Vec<StrategyOption> {
    let mut events = Vec::new();
    for (line_index, line) in chart.lines.iter().enumerate() {
        for (note_index, note) in line.notes.iter().enumerate() {
            if note.fake {
                continue;
            }
            if let NoteKind::Hold { end_time, .. } = note.kind {
                // Berry 的长条算两条：按下时一条、尾端再一条，所以按下的那一刻也要占一个位置。
                if berry_hold {
                    events.push(Event { time: note.time, commit: end_time, line: line_index as u32, note: note_index as u32, candidate: false, good: false, click: false });
                    events.push(Event { time: end_time, commit: end_time, line: line_index as u32, note: note_index as u32, candidate: false, good: false, click: false });
                } else {
                    events.push(Event { time: note.time, commit: end_time, line: line_index as u32, note: note_index as u32, candidate: true, good: true, click: false });
                }
            } else {
                let good = matches!(note.kind, NoteKind::Click);
                events.push(Event { time: note.time, commit: note.time, line: line_index as u32, note: note_index as u32, candidate: true, good, click: good });
            }
        }
    }
    events.sort_by(|a, b| a.time.total_cmp(&b.time).then(a.line.cmp(&b.line)).then(a.note.cmp(&b.note)));
    let n = events.len() as u32;
    if n == 0 || chart.lines.is_empty() {
        return Vec::new();
    }
    let total = if score_total == 0 { 1_000_000 } else { score_total };
    let target = target_score.min(total);
    let candidates: Vec<usize> = events.iter().enumerate().filter(|(_, it)| it.candidate).map(|(i, _)| i).collect();
    if candidates.is_empty() {
        return Vec::new();
    }
    // Drag / Flick 在真实游玩里只有 Perfect 与 Miss，所以 Good 只能落在 Click / 长条上。
    let goods_pool: Vec<usize> = candidates.iter().copied().filter(|&i| events[i].good).collect();
    let max_m = candidates.len() as u32;
    let max_g = goods_pool.len() as u32;
    let mut options = Vec::new();
    // 两遍扫：先每 `step` 颗试一次（找到大致「漏几颗」），再在那个范围里逐颗细扫。
    // 目标分数通常很高，漏的颗数不多，粗扫足够定位；细扫保证能精确命中。
    let step = (max_m / 400).max(1);
    let mut probes: Vec<u32> = (0..=max_m).step_by(step as usize).collect();
    if probes.last().copied() != Some(max_m) {
        probes.push(max_m);
    }
    let mut m_list = probes.clone();
    let mut best = (i64::MAX, 0u32);
    for &m in &probes {
        let cap = max_g.min(4096);
        let (_, _, hit) = search_goods(&events, &candidates, &goods_pool, Placement::Tail, m, cap, target, total, n);
        for g in [hit.saturating_sub(1), hit, (hit + 1).min(cap)] {
            let (preview, _) = build(&events, &candidates, &goods_pool, Placement::Tail, m, g, n);
            let diff = (displayed_score(preview.score, total) as i64 - target as i64).abs();
            if diff < best.0 {
                best = (diff, m);
            }
        }
    }
    let refine_start = best.1.saturating_sub(step * 2);
    let refine_end = (best.1 + step * 2).min(max_m);
    m_list.extend(refine_start..=refine_end);
    m_list.sort_unstable();
    m_list.dedup();
    for placement in [Placement::Tail, Placement::Head, Placement::Middle] {
        for &m in &m_list {
            let cap = max_g.min(4096);
            // 分数随 Good 数单调下降：二分出「还能达到目标」的最大 Good 数，再取它和邻居。
            let (_, _, base) = search_goods(&events, &candidates, &goods_pool, placement, m, cap, target, total, n);
            for g in [base.saturating_sub(1), base, (base + 1).min(cap)] {
                let (preview, notes) = build(&events, &candidates, &goods_pool, placement, m, g, n);
                // Good 只在 Click / 长条里挑，可能比 `g` 少（或与漏键重叠被跳过），按实际名单记数。
                let misses = notes.iter().filter(|it| matches!(it.judgement, PlanJudgement::Miss)).count() as u32;
                let goods = notes.iter().filter(|it| matches!(it.judgement, PlanJudgement::Good)).count() as u32;
                options.push(StrategyOption {
                    name: format!("{}：漏 {misses}、Good {goods}", placement.label()),
                    placement,
                    misses,
                    goods,
                    note_count: n,
                    score: preview.score,
                    displayed: displayed_score(preview.score, total),
                    accuracy: preview.accuracy,
                    max_combo: preview.max_combo,
                    counts: preview.counts,
                    notes,
                });
            }
        }
    }
    // 全 Perfect 永远作为一条候选：目标正好是满分时它就是答案，否则排在最远的位置。
    let perfect = simulate(&vec![PlanJudgement::Perfect; n as usize]);
    options.push(StrategyOption {
        name: "全 Perfect".to_string(),
        placement: Placement::Tail,
        misses: 0,
        goods: 0,
        note_count: n,
        score: perfect.score,
        displayed: displayed_score(perfect.score, total),
        accuracy: perfect.accuracy,
        max_combo: perfect.max_combo,
        counts: perfect.counts,
        notes: Vec::new(),
    });
    options.sort_by(|a, b| {
        let da = (a.displayed as i64 - target as i64).abs();
        let db = (b.displayed as i64 - target as i64).abs();
        da.cmp(&db).then((a.misses + a.goods).cmp(&(b.misses + b.goods)))
    });
    options.dedup_by(|a, b| a.placement == b.placement && a.misses == b.misses && a.goods == b.goods);
    options.truncate(limit.max(1));
    options
}

/// 谱面的按键数（判定次数）：与 `judge::count_notes` 同一条口径（非 fake 按键各算一次，
/// Berry 谱的长条按下与尾端各算一条）。
pub fn note_count(chart: &Chart, berry_hold: bool) -> u32 {
    let mut count = 0;
    for note in chart.lines.iter().flat_map(|it| it.notes.iter()).filter(|it| !it.fake) {
        count += 1;
        if berry_hold && matches!(note.kind, NoteKind::Hold { .. }) {
            count += 1;
        }
    }
    count
}

/// 谱面各键型的数量（不含 fake 按键）：Editor 的谱面信息栏直接显示这几个数。
#[derive(Debug, Clone, Copy, Default, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct NoteCounts {
    pub tap: u32,
    pub hold: u32,
    pub drag: u32,
    pub flick: u32,
    /// 四个键型之和，也就是这张谱真正要按的按键数。
    pub total: u32,
}

/// 按键型数一遍谱面。长条在 Berry 谱里算两条判定，但这里仍按「一颗按键」记作一个 HOLD。
pub fn note_counts(chart: &Chart) -> NoteCounts {
    let mut counts = NoteCounts::default();
    for note in chart.lines.iter().flat_map(|it| it.notes.iter()).filter(|it| !it.fake) {
        counts.total += 1;
        match note.kind {
            NoteKind::Click => counts.tap += 1,
            NoteKind::Hold { .. } => counts.hold += 1,
            NoteKind::Drag => counts.drag += 1,
            NoteKind::Flick => counts.flick += 1,
        }
    }
    counts
}

/// 把分数换成游戏结算里显示的整数（与 `GameScene` 的 HUD 同一个口径）。
pub fn displayed_score(score: f64, score_total: u32) -> u32 {
    let total = if score_total == 0 { 1_000_000 } else { score_total };
    (score / 1_000_000. * total as f64).round() as u32
}

/// 二分出「还能达到目标分数」的最大 Good 数：返回 `(二分的 lo, hi, 命中的 Good 数)`。
fn search_goods(
    events: &[Event],
    candidates: &[usize],
    goods_pool: &[usize],
    placement: Placement,
    misses: u32,
    max_goods: u32,
    target: u32,
    total: u32,
    n: u32,
) -> (u32, u32, u32) {
    let (mut lo, mut hi, mut hit) = (0u32, max_goods, 0u32);
    while lo <= hi {
        let mid = lo + (hi - lo) / 2;
        let (preview, _) = build(events, candidates, goods_pool, placement, misses, mid, n);
        if displayed_score(preview.score, total) >= target {
            hit = mid;
            lo = mid + 1;
        } else if mid == 0 {
            break;
        } else {
            hi = mid - 1;
        }
    }
    (lo, hi, hit)
}

/// 只跑分数、不建按键表（二分里用，省一次分配）。
fn build(
    events: &[Event],
    candidates: &[usize],
    goods_pool: &[usize],
    placement: Placement,
    misses: u32,
    goods: u32,
    n: u32,
) -> (ScorePreview, Vec<PlannedNote>) {
    let seq = build_seq(events, candidates, goods_pool, placement, misses, goods, n);
    let preview = simulate_timed(events, &seq);
    let notes = planned_notes(events, candidates, goods_pool, placement, misses, goods)
        .into_iter()
        .map(|(event_index, judgement)| PlannedNote {
            line: events[event_index].line,
            note: events[event_index].note,
            time: events[event_index].time,
            judgement,
        })
        .collect();
    (preview, notes)
}

/// 每个判定位置上的判定序列。
fn build_seq(
    events: &[Event],
    candidates: &[usize],
    goods_pool: &[usize],
    placement: Placement,
    misses: u32,
    goods: u32,
    n: u32,
) -> Vec<PlanJudgement> {
    let mut seq = vec![PlanJudgement::Perfect; n as usize];
    for (event_index, judgement) in planned_notes(events, candidates, goods_pool, placement, misses, goods) {
        seq[event_index] = judgement;
    }
    seq
}

/// 选出「哪几颗按键算漏 / 算 Good」：`(判定序列下标, 目标判定)`。
///
/// 漏键按 `candidates` 的先后排；Good 只在 `goods_pool`（Click / 长条）里挑，
/// 按同样的「前段 / 中段 / 尾段」朝向取，遇到已经算漏的那颗就跳过。
fn planned_notes(
    events: &[Event],
    candidates: &[usize],
    goods_pool: &[usize],
    placement: Placement,
    misses: u32,
    goods: u32,
) -> Vec<(usize, PlanJudgement)> {
    let len = candidates.len();
    let misses = (misses as usize).min(len);
    let goods = (goods as usize).min(goods_pool.len());
    let miss_range = match placement {
        Placement::Head => 0..misses,
        Placement::Tail => len - misses..len,
        Placement::Middle => {
            let start = (len - misses) / 2;
            start..start + misses
        }
    };
    let mut out = Vec::with_capacity(misses + goods);
    let missed: Vec<usize> = candidates
        .iter()
        .enumerate()
        .filter(|(rank, _)| miss_range.contains(rank))
        .map(|(_, &index)| index)
        .collect();
    for &event_index in &missed {
        out.push((event_index, PlanJudgement::Miss));
    }
    // Good 均匀散在「没被算漏的 Click / 长条」里：按时间顺序每隔一段取一颗，而不是挤在
    // 「前段 / 中段 / 尾段」的一小撮上 —— 否则回放看起来像某一段集体手滑。
    // 漏键占掉的那一段（例如中段断连）里自然不会有 Good。
    let rest: Vec<usize> = goods_pool
        .iter()
        .copied()
        .filter(|index| !missed.contains(index))
        .collect();
    let goods = goods.min(rest.len());
    for i in 0..goods {
        let at = i * rest.len() / goods.max(1);
        out.push((rest[at], PlanJudgement::Good));
    }
    out.sort_by(|a, b| events[a.0].time.total_cmp(&events[b.0].time));
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn all_perfect_is_one_million() {
        let got = simulate(&[]);
        assert_eq!(got.score, 1_000_000.);
        assert_eq!(got.accuracy, 1.);
        assert_eq!(got.max_combo, 0);
    }

    #[test]
    fn one_miss_costs_accuracy_and_combo() {
        // 100 条里漏最后一条：准确率 0.99、最大连击 99。
        let mut plan = vec![PlanJudgement::Perfect; 100];
        plan[99] = PlanJudgement::Miss;
        let got = simulate(&plan);
        assert!((got.score - (0.9 * 0.99 + 0.1 * 0.99) * 1_000_000.).abs() < 1e-6);
        assert!((got.accuracy - 0.99).abs() < 1e-12);
        assert_eq!(got.max_combo, 99);
        assert_eq!(got.counts[3], 1);
    }

    #[test]
    fn good_keeps_max_combo() {
        let plan = [PlanJudgement::Good, PlanJudgement::Good, PlanJudgement::Perfect];
        let got = simulate(&plan);
        assert_eq!(got.max_combo, 3);
        assert!((got.accuracy - (1. + 1.3) / 3.).abs() < 1e-12);
    }

    fn sample_chart() -> Chart {
        let source = "\
0
bp 0 120
cv 0 0 5.85
cv 1 0 5.85
n1 0 0 512 1 0
n1 0 2 512 1 0
n1 0 4 512 1 0
n1 0 6 512 1 0
n2 1 0 3 512 1 0
n2 1 4 6 512 1 0
";
        crate::parse::parse_pec(source, crate::core::ChartExtra::default()).unwrap()
    }

    #[test]
    fn plan_options_are_self_consistent() {
        let chart = sample_chart();
        let total = 1_000_000;
        let target = 900_000;
        let count = note_count(&chart, false);
        let options = plan(&chart, false, total, target, 200);
        assert!(!options.is_empty());
        let first_delta = (options[0].displayed as i64 - target as i64).abs();
        for it in &options {
            let delta = (it.displayed as i64 - target as i64).abs();
            assert!(delta >= first_delta, "候选应按离目标分数的距离排序");
            assert_eq!(it.note_count, count);
            assert_eq!(it.displayed, displayed_score(it.score, total));
            assert_eq!(it.notes.len() as u32, it.misses + it.goods);
            for pair in it.notes.windows(2) {
                assert!(pair[0].time <= pair[1].time + 1e-9, "策略名单应按时间递增");
            }
        }
        let all_perfect = options.iter().find(|it| it.misses == 0 && it.goods == 0).unwrap();
        assert_eq!(all_perfect.score, 1_000_000.);
        assert_eq!(all_perfect.max_combo, count);
    }
}
