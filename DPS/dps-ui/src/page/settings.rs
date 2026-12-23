dps::tl_file!("settings");

mod chart_panel;

use super::{NextPage, OffsetPage, Page, SharedState};
use crate::{get_data, get_data_mut, save_data, scene::BGM_VOLUME_UPDATED};
use anyhow::Result;
use dps::{
    config::{ChallengeModeColor, Config, CustomJudgeWindows, Mods},
    ext::{poll_future, LocalTask, RectExt},
    scene::{request_input, return_input, show_error, show_message, take_input},
    ui::{theme, DRectButton, Dialog, Scroll, Slider, Ui},
};
use macroquad::prelude::*;
use std::{borrow::Cow, net::ToSocketAddrs, sync::atomic::Ordering};

const ITEM_HEIGHT: f32 = 0.058;

/// 设置页的分组；侧栏里的顺序就是这里的书写顺序。
///
/// 「谱面」这一大页按 DPRecorder 渲染页的面板拆回 8 个栏目，条目内容、顺序、
/// 层级、灰显条件都照搬那边（生成自 `tools/gen_chart_panel.py`）。
#[derive(Clone, Copy, PartialEq, Eq)]
pub enum SettingListType {
    /// 网络联机、延迟与校准、音量、判定与提示，以及恢复默认配置。
    General,
    /// 元素：渲染哪些物件。
    Elements,
    /// 界面：画幅、淡出、背景与屏幕。
    Interface,
    /// 玩家：头像、RKS、名字与课题颜色。
    Player,
    /// 按键：缩放、透明度、长条、弹跳。
    Keys,
    /// 判定线与判定范围、打击特效。
    JudgeLine,
    /// 判定机制：判定宽度与全屏判定。
    Judgment,
    /// 噪域。
    Noise,
    /// 谱面修改。
    ChartMod,
    /// 更多：速度、性能、模式与调试、谱面演出。
    More,
}

impl SettingListType {
    /// 侧栏与面板标题用的 ftl 键（都在 `home.ftl`）。
    pub fn label(self) -> &'static str {
        match self {
            Self::General => "general-settings",
            Self::Elements => "elements",
            Self::Interface => "interface",
            Self::Player => "player",
            Self::Keys => "keys",
            Self::JudgeLine => "judge-line",
            Self::Judgment => "judgment",
            Self::Noise => "noise",
            Self::ChartMod => "chart-mod",
            Self::More => "more",
        }
    }
}

/// 取生成表里某个栏目的行：`CHART_TABS` 给出起止行号（左闭右开）。
fn tab_rows(tab: &str) -> &'static [ExtRow] {
    let (_, start, end) = chart_panel::CHART_TABS
        .iter()
        .find(|(key, _, _)| *key == tab)
        .copied()
        .unwrap_or(("", 0, 0));
    &chart_panel::ROWS_CHART[start..end]
}

pub struct SettingsPage {
    chosen: SettingListType,

    list_general: GeneralList,
    list_elements: ExtendList,
    list_interface: ExtendList,
    list_player: ExtendList,
    list_keys: ExtendList,
    list_judge_line: ExtendList,
    list_judgment: JudgmentList,
    list_noise: ExtendList,
    list_chart_mod: ExtendList,
    list_more: ExtendList,

    scroll: Scroll,
    save_time: f32,
}

/// 按当前页签把调用转发给对应的列表；各列表的这组方法签名一致。
macro_rules! with_list {
    ($self:expr, $call:ident ( $($arg:expr),* )) => {{
        let chosen = $self.chosen;
        match chosen {
            SettingListType::General => $self.list_general.$call($($arg),*),
            SettingListType::Elements => $self.list_elements.$call($($arg),*),
            SettingListType::Interface => $self.list_interface.$call($($arg),*),
            SettingListType::Player => $self.list_player.$call($($arg),*),
            SettingListType::Keys => $self.list_keys.$call($($arg),*),
            SettingListType::JudgeLine => $self.list_judge_line.$call($($arg),*),
            SettingListType::Judgment => $self.list_judgment.$call($($arg),*),
            SettingListType::Noise => $self.list_noise.$call($($arg),*),
            SettingListType::ChartMod => $self.list_chart_mod.$call($($arg),*),
            SettingListType::More => $self.list_more.$call($($arg),*),
        }
    }};
}

impl SettingsPage {
    const SAVE_TIME: f32 = 0.5;

    pub fn new() -> Self {
        Self {
            chosen: SettingListType::General,

            list_general: GeneralList::new(),
            list_elements: ExtendList::new(tab_rows("elements")),
            list_interface: ExtendList::new(tab_rows("interface")),
            list_player: ExtendList::new(tab_rows("player")),
            list_keys: ExtendList::new(tab_rows("keys")),
            list_judge_line: ExtendList::new(tab_rows("judge-line")),
            list_judgment: JudgmentList::new(),
            list_noise: ExtendList::new(tab_rows("noise")),
            list_chart_mod: ExtendList::new(tab_rows("chart-mod")),
            list_more: ExtendList::new(tab_rows("more")),

            scroll: Scroll::new(),
            save_time: f32::INFINITY,
        }
    }

    #[inline]
    fn switch_to_type(&mut self, ty: SettingListType) {
        if self.chosen != ty {
            self.chosen = ty;
            self.scroll.y_scroller.offset = 0.;
        }
    }

    /// 侧栏切换分组；和页内切换走同一套滚动复位。
    pub fn set_tab(&mut self, ty: SettingListType) {
        self.switch_to_type(ty);
    }
}

impl Page for SettingsPage {
    fn label(&self) -> Cow<'static, str> {
        "SETTINGS".into()
    }

    fn exit(&mut self) -> Result<()> {
        BGM_VOLUME_UPDATED.store(true, Ordering::Relaxed);
        if self.save_time.is_finite() {
            save_data()?;
        }
        Ok(())
    }

    fn touch(&mut self, touch: &Touch, s: &mut SharedState) -> Result<bool> {
        let t = s.t;
        if with_list!(self, top_touch(touch, t)) {
            return Ok(true);
        }

        if self.scroll.touch(touch, t) {
            return Ok(true);
        }
        if let Some(p) = with_list!(self, touch(touch, t))? {
            if p {
                self.save_time = t;
            }
            self.scroll.y_scroller.halt();
            return Ok(true);
        }
        Ok(false)
    }

    fn update(&mut self, s: &mut SharedState) -> Result<()> {
        let t = s.t;
        self.scroll.update(t);
        if with_list!(self, update(t))? {
            self.save_time = t;
        }
        if t > self.save_time + Self::SAVE_TIME {
            save_data()?;
            self.save_time = f32::INFINITY;
        }
        Ok(())
    }

    fn render(&mut self, ui: &mut Ui, s: &mut SharedState) -> Result<()> {
        let t = s.t;
        let r = ui.content_rect();
        s.fader.render(ui, t, |ui, c| {
            ui.panel(r, theme::RADIUS_MD, c.a);
            let r = r.feather(-0.01);
            self.scroll.size((r.w, r.h));
            ui.scope(|ui| {
                ui.dx(r.x);
                ui.dy(r.y);
                self.scroll.render(ui, |ui| with_list!(self, render(ui, r, t, c)));
            });
        });
        Ok(())
    }

    fn next_page(&mut self) -> NextPage {
        self.list_general.next_page().unwrap_or_default()
    }
}

fn render_title<'a>(ui: &mut Ui, c: Color, title: impl Into<Cow<'a, str>>, subtitle: Option<Cow<'a, str>>) -> f32 {
    render_title_at(ui, c, 0., title, subtitle)
}

fn render_title_at<'a>(ui: &mut Ui, c: Color, indent: f32, title: impl Into<Cow<'a, str>>, _subtitle: Option<Cow<'a, str>>) -> f32 {
    // 介绍文本一律不画：每行只留标题、竖直居中。`_subtitle` 保留参数是为了
    // 不逐个改调用点（各页仍按「标题 + 介绍」传）。
    const TITLE_SIZE: f32 = 0.42;
    const LEFT: f32 = 0.06;
    let left = LEFT + indent;
    ui.text(title.into())
        .pos(left, ITEM_HEIGHT / 2.)
        .anchor(0., 0.5)
        .no_baseline()
        .size(TITLE_SIZE)
        .color(c)
        .draw()
        .right()
}

/// 分组之间的空隙：比一条条目略矮，用来和上一块拉开距离。
const GROUP_GAP: f32 = 0.026;
/// 分组标题占的高度。
const GROUP_HEIGHT: f32 = 0.062;

/// 分组标题：小一号、淡一档的一行字，用来把一页切成几块。
fn render_group<'a>(ui: &mut Ui, c: Color, title: impl Into<Cow<'a, str>>) {
    ui.text(title.into())
        .pos(0.06, GROUP_HEIGHT / 2.)
        .anchor(0., 0.5)
        .no_baseline()
        .size(0.3)
        .color(Color { a: c.a * 0.55, ..c })
        .draw();
}

/// 在条目流里插一个分组标题；`h` 是本页已经排掉的高度，第一块不留上间距。
macro_rules! group {
    ($ui:expr, $c:expr, $h:expr, $title:expr) => {{
        let gap = if $h <= 0. { 0. } else { GROUP_GAP };
        $ui.dy(gap);
        $h += gap;
        render_group($ui, $c, $title);
        $ui.dy(GROUP_HEIGHT);
        $h += GROUP_HEIGHT;
    }};
}

#[inline]
fn render_switch(ui: &mut Ui, r: Rect, t: f32, c: Color, btn: &mut DRectButton, on: bool) {
    btn.render_switch(ui, r, t, c.a, on);
}

/// 右侧开关列：宽高固定，右端留出面板内边距。
#[inline]
fn right_rect(w: f32) -> Rect {
    const H: f32 = 0.056;
    Rect::new(w - 0.26, (ITEM_HEIGHT - H) / 2., 0.22, H)
}

/// 输入框与滑条列：宽度是开关的两倍，右端与开关列对齐。
#[inline]
fn wide(w: f32) -> Rect {
    const H: f32 = 0.056;
    const WIDTH: f32 = 0.44;
    Rect::new(w - 0.04 - WIDTH, (ITEM_HEIGHT - H) / 2., WIDTH, H)
}

/// 「判定机制」页：判定宽度预设、四类按键的边界文本框、判定模式（常规 / 全屏 / 扫键）。
struct JudgmentList {
    preset_btn: DRectButton,
    /// 三个判定模式各有一枚开关，互斥；不用单个循环按钮，避免手机上不知道还能继续点。
    mode_btns: [DRectButton; 3],
    /// 顺序与输入框一致：TAP 6、HOLD 6、FLICK 2、DRAG 2。
    boxes: [DRectButton; 16],
}

impl JudgmentList {
    fn new() -> Self {
        Self {
            preset_btn: DRectButton::new(),
            mode_btns: std::array::from_fn(|_| DRectButton::new()),
            boxes: std::array::from_fn(|_| DRectButton::new()),
        }
    }

    fn top_touch(&mut self, _touch: &Touch, _t: f32) -> bool {
        false
    }

    fn touch(&mut self, touch: &Touch, t: f32) -> Result<Option<bool>> {
        if self.preset_btn.touch(touch, t) {
            let config = &mut get_data_mut().config;
            if config.custom_judge() {
                config.mods.set(Mods::STRICT_JUDGE, false);
                config.mods.set(Mods::CUSTOM_JUDGE, false);
            } else if config.strict_judge() {
                config.mods.set(Mods::STRICT_JUDGE, false);
                config.mods.set(Mods::CUSTOM_JUDGE, true);
                if config.judge_custom_windows.is_none() {
                    config.judge_custom_windows = Some(CustomJudgeWindows::strict());
                }
            } else {
                config.mods.set(Mods::STRICT_JUDGE, true);
                config.mods.set(Mods::CUSTOM_JUDGE, false);
            }
            return Ok(Some(true));
        }
        for (index, btn) in self.mode_btns.iter_mut().enumerate() {
            if btn.touch(touch, t) {
                let config = &mut get_data_mut().config;
                config.mods.set(Mods::FULL_SCREEN_JUDGE, index == 1);
                config.mods.set(Mods::SWEEP_JUDGE, index == 2);
                return Ok(Some(true));
            }
        }
        for (index, btn) in self.boxes.iter_mut().enumerate() {
            if !btn.touch(touch, t) {
                continue;
            }
            let config = &mut get_data_mut().config;
            if !config.custom_judge() {
                return Ok(Some(false));
            }
            let windows = config
                .judge_custom_windows
                .get_or_insert_with(CustomJudgeWindows::default);
            *windows = windows.sanitized();
            let value = judge_field(windows, index).copied().unwrap_or(0.);
            request_input(format!("judge:{index}"), &format!("{value:.0}"), tl!("item-judge-width"));
            return Ok(Some(true));
        }
        Ok(None)
    }

    fn update(&mut self, _t: f32) -> Result<bool> {
        let Some((id, text)) = take_input() else {
            return Ok(false);
        };
        let Some(index) = id.strip_prefix("judge:").and_then(|it| it.parse::<usize>().ok()) else {
            return_input(id, text);
            return Ok(false);
        };
        let Ok(value) = text.trim().parse::<f32>() else {
            show_message(tl!("illegal-input")).error();
            return Ok(false);
        };
        if !value.is_finite() {
            show_message(tl!("illegal-input")).error();
            return Ok(false);
        }
        let config = &mut get_data_mut().config;
        let windows = config
            .judge_custom_windows
            .get_or_insert_with(CustomJudgeWindows::default);
        let mut next = windows.sanitized();
        let Some(slot) = judge_field_mut(&mut next, index) else {
            show_message(tl!("illegal-input")).error();
            return Ok(false);
        };
        *slot = value;
        if !next.is_valid() {
            show_message(tl!("illegal-input")).error();
            return Ok(false);
        }
        *windows = next;
        Ok(true)
    }

    fn render(&mut self, ui: &mut Ui, r: Rect, t: f32, c: Color) -> (f32, f32) {
        let w = r.w;
        let mut h = 0.;
        let config = &get_data().config;
        let custom = config.custom_judge();
        let width_label = if custom {
            tl!("ext-judge-custom")
        } else if config.strict_judge() {
            tl!("ext-judge-strict")
        } else {
            tl!("ext-judge-wide")
        };
        let shown = if custom {
            config.custom_judge_windows()
        } else if config.strict_judge() {
            CustomJudgeWindows::strict()
        } else {
            CustomJudgeWindows::default()
        };

        // 判定模式放在页首：常规判定 / 全屏判定 / 扫键允许用三枚互斥开关直接展示，
        // 不再藏在一枚循环按钮里，进页面就能看到。
        let full = config.full_scrrn_judge();
        let sweep = config.sweep_judge();
        render_group(ui, c, tl!("item-judge-mode"));
        ui.dy(GROUP_HEIGHT);
        h += GROUP_HEIGHT;
        let modes = [
            (tl!("ext-normal-judge"), !full && !sweep),
            (tl!("ext-full-judge"), full && !sweep),
            (tl!("ext-sweep-judge"), sweep && !full),
        ];
        for (index, (label, on)) in modes.into_iter().enumerate() {
            render_title(ui, c, label, None);
            render_switch(ui, right_rect(w), t, c, &mut self.mode_btns[index], on);
            ui.dy(ITEM_HEIGHT);
            h += ITEM_HEIGHT;
        }

        ui.dy(GROUP_GAP);
        h += GROUP_GAP;
        render_title(ui, c, tl!("item-judge-width"), None);
        self.preset_btn
            .render_text(ui, wide(w), t, c.a, width_label, 0.36, false);
        ui.dy(ITEM_HEIGHT);
        h += ITEM_HEIGHT;

        let label_w = 0.18;
        let gap = 0.008;
        let avail = (w - label_w - 0.04).max(0.7);
        let box_w = (avail - gap * 5.) / 6.;
        let box_h = 0.05;
        let box_c = Color {
            a: c.a * if custom { 1. } else { 0.45 },
            ..c
        };
        // 标题写在相邻档位框之间的缝里。
        let header = [
            (0usize, tl!("judge-late-bad")),
            (1, tl!("judge-late-good")),
            (2, tl!("judge-perfect")),
            (3, tl!("judge-early-good")),
            (4, tl!("judge-early-bad")),
        ];
        let header_h = 0.04;
        for (col, label) in header {
            let x = label_w + col as f32 * (box_w + gap) + box_w + gap * 0.5;
            ui.text(label)
                .pos(x, header_h * 0.5)
                .anchor(0.5, 0.5)
                .no_baseline()
                .size(0.2)
                .color(Color { a: c.a * 0.6, ..c })
                .draw();
        }
        ui.dy(header_h);
        h += header_h;

        let rows = [
            ("TAP", 6usize, 0usize),
            ("HOLD", 6, 6),
            ("FLICK", 2, 12),
            ("DRAG", 2, 14),
        ];
        for (label, count, offset) in rows {
            render_title(ui, c, label, None);
            // 每行都铺满整行；FLICK / DRAG 只有 2 框，框会相应拉宽。
            let col_w = (avail - gap * (count - 1) as f32) / count as f32;
            let start = label_w;
            for col in 0..count {
                let value = shown_all(shown, offset + col);
                let rect = Rect::new(
                    start + col as f32 * (col_w + gap),
                    (ITEM_HEIGHT - box_h) / 2.,
                    col_w,
                    box_h,
                );
                self.boxes[offset + col].render_text(
                    ui,
                    rect,
                    t,
                    box_c.a,
                    format!("{value:.0}"),
                    0.32,
                    false,
                );
            }
            ui.dy(ITEM_HEIGHT);
            h += ITEM_HEIGHT;
        }

        (w, h)
    }
}

fn judge_field(windows: &CustomJudgeWindows, index: usize) -> Option<&f32> {
    match index {
        0..=5 => windows.tap.get(index),
        6..=11 => windows.hold.get(index - 6),
        12..=13 => windows.flick.get(index - 12),
        14..=15 => windows.drag.get(index - 14),
        _ => None,
    }
}

fn judge_field_mut(windows: &mut CustomJudgeWindows, index: usize) -> Option<&mut f32> {
    match index {
        0..=5 => windows.tap.get_mut(index),
        6..=11 => windows.hold.get_mut(index - 6),
        12..=13 => windows.flick.get_mut(index - 12),
        14..=15 => windows.drag.get_mut(index - 14),
        _ => None,
    }
}

/// TAP / HOLD 的六个边界按顺序展示，FLICK / DRAG 的两个边界相应后移。
fn shown_all(windows: CustomJudgeWindows, index: usize) -> f32 {
    if index < 6 {
        windows.tap[index]
    } else if index < 12 {
        windows.hold[index - 6]
    } else if index < 14 {
        windows.flick[index - 12]
    } else {
        windows.drag[index - 14]
    }
}

/// 「通用」页：联机、延迟与校准、音量、判定与提示，底部是恢复默认配置。
struct GeneralList {
    offline_btn: DRectButton,
    mp_btn: DRectButton,
    mp_addr_btn: DRectButton,
    insecure_btn: DRectButton,
    adjust_btn: DRectButton,
    music_delay_btn: DRectButton,
    music_slider: Slider,
    sfx_slider: Slider,
    bgm_slider: Slider,
    #[cfg(target_os = "android")]
    audio_compatibility_btn: DRectButton,
    show_acc_btn: DRectButton,
    dc_pause_btn: DRectButton,
    dhint_btn: DRectButton,
    reset_btn: DRectButton,

    cali_task: LocalTask<Result<OffsetPage>>,
    next_page: Option<NextPage>,
}

impl GeneralList {
    pub fn new() -> Self {
        Self {
            offline_btn: DRectButton::new(),
            mp_btn: DRectButton::new(),
            mp_addr_btn: DRectButton::new(),
            insecure_btn: DRectButton::new(),
            adjust_btn: DRectButton::new(),
            music_delay_btn: DRectButton::new(),
            music_slider: Slider::new(0.0..2.0, 0.05),
            sfx_slider: Slider::new(0.0..2.0, 0.05),
            bgm_slider: Slider::new(0.0..2.0, 0.05),
            #[cfg(target_os = "android")]
            audio_compatibility_btn: DRectButton::new(),
            show_acc_btn: DRectButton::new(),
            dc_pause_btn: DRectButton::new(),
            dhint_btn: DRectButton::new(),
            reset_btn: DRectButton::new(),

            cali_task: None,
            next_page: None,
        }
    }

    pub fn top_touch(&mut self, _touch: &Touch, _t: f32) -> bool {
        false
    }

    pub fn touch(&mut self, touch: &Touch, t: f32) -> Result<Option<bool>> {
        let data = get_data_mut();
        let config = &mut data.config;
        if self.adjust_btn.touch(touch, t) {
            config.auto_tweak_offset ^= true;
            return Ok(Some(true));
        }
        // 音乐延迟这一行就是校准入口：点一下进右侧区域的延迟调整页。
        if self.music_delay_btn.touch(touch, t) {
            self.cali_task = Some(Box::pin(OffsetPage::new()));
            return Ok(Some(false));
        }
        if let wt @ Some(_) = self.music_slider.touch(touch, t, &mut config.volume_music) {
            return Ok(wt);
        }
        if let wt @ Some(_) = self.sfx_slider.touch(touch, t, &mut config.volume_sfx) {
            return Ok(wt);
        }
        let old = config.volume_bgm;
        if let wt @ Some(_) = self.bgm_slider.touch(touch, t, &mut config.volume_bgm) {
            if (config.volume_bgm - old).abs() > 0.001 {
                BGM_VOLUME_UPDATED.store(true, Ordering::Relaxed);
            }
            return Ok(wt);
        }
        #[cfg(target_os = "android")]
        if self.audio_compatibility_btn.touch(touch, t) {
            config.audio_compatibility ^= true;
            return Ok(Some(true));
        }
        if self.show_acc_btn.touch(touch, t) {
            config.show_acc ^= true;
            return Ok(Some(true));
        }
        if self.dc_pause_btn.touch(touch, t) {
            config.double_click_to_pause ^= true;
            return Ok(Some(true));
        }
        if self.dhint_btn.touch(touch, t) {
            config.render_double_hint ^= true;
            return Ok(Some(true));
        }
        if self.offline_btn.touch(touch, t) {
            config.offline_mode ^= true;
            return Ok(Some(true));
        }
        if self.mp_btn.touch(touch, t) {
            config.mp_enabled ^= true;
            return Ok(Some(true));
        }
        if self.mp_addr_btn.touch(touch, t) {
            request_input("mp_addr", &config.mp_address, tl!("item-mp-addr"));
            return Ok(Some(true));
        }
        if self.insecure_btn.touch(touch, t) {
            data.accept_invalid_cert ^= true;
            return Ok(Some(true));
        }
        if self.reset_btn.touch(touch, t) {
            // 整份配置换回默认值；全屏、音量这些运行时状态要立刻跟着改。
            Dialog::plain(tl!("reset-defaults"), tl!("reset-defaults-confirm"))
                .buttons(vec![tl!("cancel").to_string(), tl!("reset").to_string()])
                .listener(|pos| {
                    if pos == 1 {
                        let data = get_data_mut();
                        data.config = Default::default();
                        #[cfg(any(target_os = "windows", target_os = "linux"))]
                        macroquad::window::set_fullscreen(data.config.fullscreen_mode);
                        BGM_VOLUME_UPDATED.store(true, Ordering::Relaxed);
                        if let Err(err) = save_data() {
                            show_error(err);
                        }
                        show_message(tl!("reset-done")).ok();
                    }
                })
                .show();
            return Ok(Some(false));
        }
        Ok(None)
    }

    pub fn update(&mut self, _t: f32) -> Result<bool> {
        if let Some(task) = &mut self.cali_task {
            if let Some(res) = poll_future(task.as_mut()) {
                match res {
                    Err(err) => show_error(err.context(tl!("load-cali-failed"))),
                    Ok(page) => {
                        self.next_page = Some(NextPage::Overlay(Box::new(page)));
                    }
                }
                self.cali_task = None;
            }
        }
        let data = get_data_mut();
        if let Some((id, text)) = take_input() {
            match id.as_str() {
                "mp_addr" => {
                    if let Err(err) = text.to_socket_addrs() {
                        show_error(anyhow::Error::new(err).context(tl!("item-mp-addr-invalid")));
                        return Ok(false);
                    }
                    data.config.mp_address = text;
                    return Ok(true);
                }
                // 延迟在界面上按毫秒输入，存档里是秒。
                "music-delay" => {
                    let Ok(ms) = text.trim().parse::<f64>() else {
                        show_message(tl!("illegal-input")).error();
                        return Ok(false);
                    };
                    if !ms.is_finite() {
                        show_message(tl!("illegal-input")).error();
                        return Ok(false);
                    }
                    let sec = (ms / 1000.).clamp(-1., 1.);
                    if id == "music-delay" {
                        data.config.offset = sec;
                    } else {
                        data.config.judge_offset = sec;
                    }
                    return Ok(true);
                }
                _ => return_input(id, text),
            }
        }
        Ok(false)
    }

    pub fn render(&mut self, ui: &mut Ui, r: Rect, t: f32, c: Color) -> (f32, f32) {
        let w = r.w;
        let mut h = 0.;
        macro_rules! item {
            ($($b:tt)*) => {{
                $($b)*
                ui.dy(ITEM_HEIGHT);
                h += ITEM_HEIGHT;
            }}
        }
        let rr = right_rect(w);

        let data = get_data();
        let config = &data.config;
        group!(ui, c, h, tl!("section-audio-delay"));
        item! {
            render_title(ui, c, tl!("item-auto-latency"), Some(tl!("item-auto-latency-sub")));
            render_switch(ui, rr, t, c, &mut self.adjust_btn, config.auto_tweak_offset);
        }
        item! {
            render_title(ui, c, tl!("item-music-delay"), Some(tl!("item-music-delay-sub")));
            self.music_delay_btn.render_text(ui, rr, t, c.a, format!("{:.0}ms", config.offset * 1000.), 0.4, false);
        }
        group!(ui, c, h, tl!("section-audio-volume"));
        item! {
            render_title(ui, c, tl!("item-music"), Some(tl!("item-music-sub")));
            self.music_slider.render(ui, wide(w), t, c, config.volume_music, format!("{:.2}", config.volume_music));
        }
        item! {
            render_title(ui, c, tl!("item-sfx"), Some(tl!("item-sfx-sub")));
            self.sfx_slider.render(ui, wide(w), t, c, config.volume_sfx, format!("{:.2}", config.volume_sfx));
        }
        item! {
            render_title(ui, c, tl!("item-bgm"), Some(tl!("item-bgm-sub")));
            self.bgm_slider.render(ui, wide(w), t, c, config.volume_bgm, format!("{:.2}", config.volume_bgm));
        }
        #[cfg(target_os = "android")]
        item! {
            render_title(ui, c, tl!("item-audio-compatibility"), Some(tl!("item-audio-compatibility-sub")));
            render_switch(ui, rr, t, c, &mut self.audio_compatibility_btn, config.audio_compatibility);
        }
        group!(ui, c, h, tl!("section-chart-judge"));
        item! {
            render_title(ui, c, tl!("item-show-acc"), Some(tl!("item-show-acc-sub")));
            render_switch(ui, rr, t, c, &mut self.show_acc_btn, config.show_acc);
        }
        item! {
            render_title(ui, c, tl!("item-dc-pause"), Some(tl!("item-dc-pause-sub")));
            render_switch(ui, rr, t, c, &mut self.dc_pause_btn, config.double_click_to_pause);
        }
        item! {
            render_title(ui, c, tl!("item-dhint"), Some(tl!("item-dhint-sub")));
            render_switch(ui, rr, t, c, &mut self.dhint_btn, config.render_double_hint);
        }
        // 联机功能关着，网络与联机这一组整体不显示；打开 `ONLINE` 就回来。
        if crate::ONLINE {
            group!(ui, c, h, tl!("section-general-network"));
            item! {
                render_title(ui, c, tl!("item-offline"), Some(tl!("item-offline-sub")));
                render_switch(ui, rr, t, c, &mut self.offline_btn, config.offline_mode);
            }
            item! {
                render_title(ui, c, tl!("item-mp"), Some(tl!("item-mp-sub")));
                render_switch(ui, rr, t, c, &mut self.mp_btn, config.mp_enabled);
            }
            item! {
                render_title(ui, c, tl!("item-mp-addr"), Some(tl!("item-mp-addr-sub")));
                self.mp_addr_btn.render_text_left(ui, wide(w), t, c.a, &config.mp_address, 0.36, false);
            }
            item! {
                render_title(ui, c, tl!("item-insecure"), Some(tl!("item-insecure-sub")));
                render_switch(ui, rr, t, c, &mut self.insecure_btn, data.accept_invalid_cert);
            }
        }
        group!(ui, c, h, tl!("section-general-misc"));
        item! {
            render_title(ui, c, tl!("reset-defaults"), None);
            self.reset_btn.render_text(ui, rr, t, c.a, tl!("reset"), 0.4, false);
        }
        (w, h)
    }

    pub fn next_page(&mut self) -> Option<NextPage> {
        self.next_page.take()
    }
}

/// 「界面」页：画幅与淡出、屏幕方向、背景与文本。

/// 0~1 的 rgb 转 `#RRGGBB`（判重输入的显示与写回都用这个格式）。
fn hex_of([r, g, b]: [f32; 3]) -> String {
    let to = |it: f32| (it.clamp(0., 1.) * 255.).round() as u8;
    format!("#{:02X}{:02X}{:02X}", to(r), to(g), to(b))
}

fn parse_rgb(text: &str) -> Option<[f32; 3]> {
    let text = text.trim();
    let text = text.strip_prefix('#').unwrap_or(text);
    if text.len() != 6 || !text.chars().all(|it| it.is_ascii_hexdigit()) {
        return None;
    }
    let v = |i: usize| u8::from_str_radix(&text[i..i + 2], 16).ok().map(|it| it as f32 / 255.);
    Some([v(0)?, v(2)?, v(4)?])
}

// ---------------------------------------------------------------------------
// 渲染配置表：与 DPRecorder 渲染配置一一对应。
//
// 表内容由脚本从 `DPR/src/config/fields.ts`（默认值之外的取值范围）与
// `DPR/src/locales/zh-CN/config.json`（标题与介绍文本）生成，再按前缀分组；
// 字段增减时重新生成，不要手改下面这些行。
//
// 交互与上面的列表一致：开关直接点，数值 / 文本 / 颜色点右侧方框输入，
// 输入框里的文字是当前值的文本形式（颜色用 `#RRGGBB`，留空表示关闭）。

/// 表格里一行的控件类型。`ColorText` 是存 `#RRGGBB` 字符串的颜色字段。
// 少数分支暂时没有对应字段（例如整型），保留是为了重新生成表格时不必改代码。
#[allow(dead_code)]
#[derive(Clone, Copy, PartialEq, Eq)]
enum ExtKind {
    Switch,
    F32,
    F64,
    U32,
    /// `usize` 的计数（例如谱面复制次数）。
    US,
    Text,
    ColorText,
    Color,
    ColorOpt,
    /// 纯分组行（只有标题和一个齿轮），没有自己的取值。
    None,
    /// `judgeMode` 那种下拉：正常 / 全 Good / 全 Bad，配置里落在两个 bool 上。
    JudgeMode,
    /// `judgeRangeTransition` 那种派生数值：配置里存的是淡出时长，界面显示过渡时间。
    Transition,
    /// 色板枚举 `ChallengeModeColor`，按 `to_string()` 显示、循环切换。
    ChallengeColor,
    /// `aspectRatio` 那种可留空的数值（留空 = 不指定）。
    F32Opt,
}

struct ExtRow {
    key: &'static str,
    label: &'static str,
    /// 悬停介绍（DPS 设置页没有气泡，先留着给以后）。
    #[allow(dead_code)]
    tip: &'static str,
    kind: ExtKind,
    /// 数值条的取值范围，`f32::MIN` / `f32::MAX` 表示不限。
    min: f32,
    max: f32,
    /// 分组标题的 ftl 键，空串表示沿用上一行所属的分组；栏目已由侧栏承担，不再画标题。
    #[allow(dead_code)]
    section: &'static str,
    /// 0 = 顶层条目，1 = 挂在上一行开关下面的子条目（整行缩进、父开关关掉时变淡）。
    level: u8,
}

/// 指向某个配置字段的引用；`Option` 两种情况分开，留空表示关闭。
#[allow(dead_code)]
enum ExtRef<'a> {
    B(&'a mut bool),
    F(&'a mut f32),
    D(&'a mut f64),
    U(&'a mut u32),
    US(&'a mut usize),
    T(&'a mut String),
    C(&'a mut [f32; 3]),
    CO(&'a mut Option<[f32; 3]>),
    /// 判定模式：两个 bool 组合成 正常 / 全 Good / 全 Bad。
    G(&'a mut bool, &'a mut bool),
    /// 判定过渡时间：`judge_range_time` 与 `judge_range_fade_time` 的派生量。
    TR(&'a mut Config),
    /// 挑战色板。
    CC(&'a mut ChallengeModeColor),
    /// 可留空的数值。
    FO(&'a mut Option<f32>),
}

// 谱面页改用生成的 `chart_panel::chart_ref`；这张旧表保留给还没搬过去的分组。
#[allow(dead_code)]
fn ext_ref<'a>(config: &'a mut Config, key: &str) -> Option<ExtRef<'a>> {
    Some(match key {
        "renderNote" => ExtRef::B(&mut config.render_note),
        "renderDoubleHint" => ExtRef::B(&mut config.render_double_hint),
        "renderLine" => ExtRef::B(&mut config.render_line),
        "renderLineExtra" => ExtRef::B(&mut config.render_line_extra),
        "renderBlockArea" => ExtRef::B(&mut config.render_block_area),
        "renderBg" => ExtRef::B(&mut config.render_bg),
        "renderBgDim" => ExtRef::B(&mut config.render_bg_dim),
        "particle" => ExtRef::B(&mut config.particle),
        "particleSquare" => ExtRef::B(&mut config.particle_square),
        "renderPendingNote" => ExtRef::B(&mut config.render_pending_note),
        "pendingNoteColor" => ExtRef::C(&mut config.pending_note_color),
        "renderUiPause" => ExtRef::B(&mut config.render_ui_pause),
        "renderUiName" => ExtRef::B(&mut config.render_ui_name),
        "renderUiLevel" => ExtRef::B(&mut config.render_ui_level),
        "renderUiDifficulty" => ExtRef::B(&mut config.render_ui_difficulty),
        "renderUiScore" => ExtRef::B(&mut config.render_ui_score),
        "renderUiCombo" => ExtRef::B(&mut config.render_ui_combo),
        "renderUiBar" => ExtRef::B(&mut config.render_ui_bar),
        "renderExtra" => ExtRef::B(&mut config.render_extra),
        "renderUiMilthm" => ExtRef::B(&mut config.render_ui_milthm),
        "noiseNote" => ExtRef::B(&mut config.noise_note),
        "noiseNoteTint" => ExtRef::B(&mut config.noise_note_tint),
        "noiseLine" => ExtRef::B(&mut config.noise_line),
        "noiseLineTint" => ExtRef::B(&mut config.noise_line_tint),
        "renderScale" => ExtRef::F(&mut config.render_scale),
        "fxaa" => ExtRef::B(&mut config.fxaa),
        "chartRatio" => ExtRef::F(&mut config.chart_ratio),
        "effectChartInput" => ExtRef::B(&mut config.effect_chart_input),
        "noteBounce" => ExtRef::B(&mut config.note_bounce),
        "noteBounceAmplitude" => ExtRef::F(&mut config.note_bounce_amplitude),
        "noteBounceOmega" => ExtRef::F(&mut config.note_bounce_omega),
        "noteBouncePhase" => ExtRef::F(&mut config.note_bounce_phase),
        "noteBounceAbsolute" => ExtRef::B(&mut config.note_bounce_absolute),
        "bgBlurriness" => ExtRef::F(&mut config.bg_blurriness),
        "pureConfigChart" => ExtRef::B(&mut config.pure_config_chart),
        "pureConfigChartLineY" => ExtRef::F(&mut config.pure_config_chart_line_y),
        "pureConfigChartSpeed" => ExtRef::D(&mut config.pure_config_chart_speed),
        "pureConfigChartSideLines" => ExtRef::B(&mut config.pure_config_chart_side_lines),
        "pureConfigChartSideX" => ExtRef::F(&mut config.pure_config_chart_side_x),
        "pureConfigChartAngle" => ExtRef::F(&mut config.pure_config_chart_angle),
        "pureConfigChartNoise" => ExtRef::B(&mut config.pure_config_chart_noise),
        "pureConfigChartNoiseHeight" => ExtRef::F(&mut config.pure_config_chart_noise_height),
        "pureConfigChartNoiseWidth" => ExtRef::F(&mut config.pure_config_chart_noise_width),
        "pureConfigChartNoiseTime" => ExtRef::F(&mut config.pure_config_chart_noise_time),
        "pureConfigChartNoiseDelay" => ExtRef::F(&mut config.pure_config_chart_noise_delay),
        "rotaryChart" => ExtRef::B(&mut config.rotary_chart),
        "rotaryChartSpeed" => ExtRef::D(&mut config.rotary_chart_speed),
        "rotaryChartRadius" => ExtRef::F(&mut config.rotary_chart_radius),
        "rotaryChartOverlap" => ExtRef::B(&mut config.rotary_chart_overlap),
        "rotaryChartOffset" => ExtRef::F(&mut config.rotary_chart_offset),
        "rotaryChartArc" => ExtRef::B(&mut config.rotary_chart_arc),
        "sweepChart" => ExtRef::B(&mut config.sweep_chart),
        "sweepChartSpeed" => ExtRef::F(&mut config.sweep_chart_speed),
        "sweepChartSafe" => ExtRef::F(&mut config.sweep_chart_safe),
        "sweepChartWindow" => ExtRef::F(&mut config.sweep_chart_window),
        "sweepChartFade" => ExtRef::F(&mut config.sweep_chart_fade),
        "sweepChartEarlyAlpha" => ExtRef::F(&mut config.sweep_chart_early_alpha),
        "sweepChartHintDirection" => ExtRef::B(&mut config.sweep_chart_hint_direction),
        "maxParticles" => ExtRef::US(&mut config.max_particles),
        "chartModCopyTimes" => ExtRef::US(&mut config.chart_mod_copy_times),
        "hitcolor" => ExtRef::T(&mut config.hitcolor),
        "linecolor" => ExtRef::T(&mut config.linecolor),
        "chartDebugUi" => ExtRef::B(&mut config.chart_debug_ui),
        "chartDebugUiAnchorX" => ExtRef::F(&mut config.chart_debug_ui_anchor_x),
        "chartDebugUiAnchorY" => ExtRef::F(&mut config.chart_debug_ui_anchor_y),
        "chartDebugUiSize" => ExtRef::F(&mut config.chart_debug_ui_size),
        "chartDebugUiAlpha" => ExtRef::F(&mut config.chart_debug_ui_alpha),
        "chartDebugUiNoteCount" => ExtRef::B(&mut config.chart_debug_ui_note_count),
        "chartDebugUiTap" => ExtRef::B(&mut config.chart_debug_ui_tap),
        "chartDebugUiHold" => ExtRef::B(&mut config.chart_debug_ui_hold),
        "chartDebugUiFlick" => ExtRef::B(&mut config.chart_debug_ui_flick),
        "chartDebugUiDrag" => ExtRef::B(&mut config.chart_debug_ui_drag),
        "chartDebugUiBpm" => ExtRef::B(&mut config.chart_debug_ui_bpm),
        "chartDebugUiBpmColor" => ExtRef::B(&mut config.chart_debug_ui_bpm_color),
        "chartDebugUiBpmTextOffset" => ExtRef::F(&mut config.chart_debug_ui_bpm_text_offset),
        "chartDebugUiBpmTextSize" => ExtRef::F(&mut config.chart_debug_ui_bpm_text_size),
        "renderJudgeRange" => ExtRef::B(&mut config.render_judge_range),
        "alphaTint" => ExtRef::B(&mut config.alpha_tint),
        "hideNotesOnNegativeLineAlpha" => ExtRef::B(&mut config.hide_notes_on_negative_line_alpha),
        "blockAreaHover" => ExtRef::B(&mut config.block_area_hover),
        "blockAreaHoverRadius" => ExtRef::F(&mut config.block_area_hover_radius),
        "blockAreaNoiseBlotch" => ExtRef::B(&mut config.block_area_noise_blotch),
        "blockAreaDistort" => ExtRef::B(&mut config.block_area_distort),
        "blockAreaSpark" => ExtRef::B(&mut config.block_area_spark),
        "simplifiedBlockArea" => ExtRef::B(&mut config.simplified_block_area),
        "simplifiedBlockAreaText" => ExtRef::B(&mut config.simplified_block_area_text),
        "blockAreaReuse" => ExtRef::B(&mut config.block_area_reuse),
        "blockAreaLava" => ExtRef::B(&mut config.block_area_lava),
        "blockAreaForcePosition" => ExtRef::B(&mut config.block_area_force_position),
        "blockAreaForceShow" => ExtRef::B(&mut config.block_area_force_show),
        "blockAreaForceInvert" => ExtRef::B(&mut config.block_area_force_invert),
        "blockAreaForceKeepNoise" => ExtRef::B(&mut config.block_area_force_keep_noise),
        "directBlockHollow" => ExtRef::B(&mut config.direct_block_hollow),
        "blockAreaDensity" => ExtRef::F(&mut config.block_area_density),
        "blockAreaNormalColor" => ExtRef::C(&mut config.block_area_normal_color),
        "blockAreaDisplaceStrength" => ExtRef::F(&mut config.block_area_displace_strength),
        "blockAreaColorRadius" => ExtRef::F(&mut config.block_area_color_radius),
        "blockAreaFillStrength" => ExtRef::F(&mut config.block_area_fill_strength),
        "blockAreaPixelScale" => ExtRef::F(&mut config.block_area_pixel_scale),
        "blockAreaDisplaceSpeed" => ExtRef::F(&mut config.block_area_displace_speed),
        "blockAreaNoiseRadius" => ExtRef::F(&mut config.block_area_noise_radius),
        "blockAreaNoiseSmoothness" => ExtRef::F(&mut config.block_area_noise_smoothness),
        "blockAreaEdgeNoise" => ExtRef::F(&mut config.block_area_edge_noise),
        "blockAreaEdgeOpacity" => ExtRef::F(&mut config.block_area_edge_opacity),
        "blockAreaEdgeColor" => ExtRef::CO(&mut config.block_area_edge_color),
        "blockAreaGlowIntensity" => ExtRef::F(&mut config.block_area_glow_intensity),
        "blockAreaGlowColor" => ExtRef::CO(&mut config.block_area_glow_color),
        "blockAreaShineSpeed" => ExtRef::F(&mut config.block_area_shine_speed),
        "blockAreaShineBrightness" => ExtRef::F(&mut config.block_area_shine_brightness),
        "blockAreaDisabledOpacity" => ExtRef::F(&mut config.block_area_disabled_opacity),
        "blockAreaColorBlur" => ExtRef::F(&mut config.block_area_color_blur),
        "blockAreaNoiseEvoSpeed" => ExtRef::F(&mut config.block_area_noise_evo_speed),
        "blockAreaSparkColor" => ExtRef::CO(&mut config.block_area_spark_color),
        "blockAreaSparkOpacity" => ExtRef::F(&mut config.block_area_spark_opacity),
        "blockAreaSparkHueShift" => ExtRef::F(&mut config.block_area_spark_hue_shift),
        "blockAreaSparkDisplace" => ExtRef::F(&mut config.block_area_spark_displace),
        "blockAreaNoiseTint" => ExtRef::CO(&mut config.block_area_noise_tint),
        "blockAreaDisplaceBlend" => ExtRef::F(&mut config.block_area_displace_blend),
        "blockAreaAlpha" => ExtRef::F(&mut config.block_area_alpha),
        "blockAreaDrawOnTop" => ExtRef::B(&mut config.block_area_draw_on_top),
        "blockAreaIgnoreSkin" => ExtRef::B(&mut config.block_area_ignore_skin),
        "blockAreaReveal" => ExtRef::B(&mut config.block_area_reveal),
        "blockAreaRevealCutouts" => ExtRef::B(&mut config.block_area_reveal_cutouts),
        "blockAreaRevealOutline" => ExtRef::B(&mut config.block_area_reveal_outline),
        "blockAreaRevealAlpha" => ExtRef::F(&mut config.block_area_reveal_alpha),
        "blockAreaSwapActivation" => ExtRef::B(&mut config.block_area_swap_activation),
        "blockAreaColor" => ExtRef::C(&mut config.block_area_color),
        "simplifiedBlockAreaTextColor" => ExtRef::C(&mut config.simplified_block_area_text_color),
        "simplifiedBlockAreaTextPaleColor" => ExtRef::C(&mut config.simplified_block_area_text_pale_color),
        "blockAreaForceHeight" => ExtRef::F(&mut config.block_area_force_height),
        "blockAreaForceWidth" => ExtRef::F(&mut config.block_area_force_width),
        "blockAreaForceTime" => ExtRef::F(&mut config.block_area_force_time),
        "blockAreaForceDelay" => ExtRef::F(&mut config.block_area_force_delay),
        "chartModReplace" => ExtRef::B(&mut config.chart_mod_replace),
        "chartModReplaceTap" => ExtRef::T(&mut config.chart_mod_replace_tap),
        "chartModReplaceDrag" => ExtRef::T(&mut config.chart_mod_replace_drag),
        "chartModReplaceHold" => ExtRef::T(&mut config.chart_mod_replace_hold),
        "chartModReplaceFlick" => ExtRef::T(&mut config.chart_mod_replace_flick),
        "chartModRandom" => ExtRef::B(&mut config.chart_mod_random),
        "chartModRandomSpeed" => ExtRef::B(&mut config.chart_mod_random_speed),
        "chartModRandomSpeedMin" => ExtRef::D(&mut config.chart_mod_random_speed_min),
        "chartModRandomSpeedMax" => ExtRef::D(&mut config.chart_mod_random_speed_max),
        "chartModSpreadHold" => ExtRef::B(&mut config.chart_mod_spread_hold),
        "chartModSpreadHoldNoteType" => ExtRef::T(&mut config.chart_mod_spread_hold_note_type),
        "chartModSpreadHoldInterval" => ExtRef::D(&mut config.chart_mod_spread_hold_interval),
        "chartModExtendHold" => ExtRef::B(&mut config.chart_mod_extend_hold),
        "chartModExtendHoldBlank" => ExtRef::D(&mut config.chart_mod_extend_hold_blank),
        "chartModCopy" => ExtRef::B(&mut config.chart_mod_copy),
        "chartModCopyOffset" => ExtRef::F(&mut config.chart_mod_copy_offset),
        "chartModRandomPos" => ExtRef::B(&mut config.chart_mod_random_pos),
        "chartModRandomPosRange" => ExtRef::F(&mut config.chart_mod_random_pos_range),
        "chartModArrange" => ExtRef::B(&mut config.chart_mod_arrange),
        "chartModArrangeGap" => ExtRef::F(&mut config.chart_mod_arrange_gap),
        "chartModArrangeLineY" => ExtRef::F(&mut config.chart_mod_arrange_line_y),
        "chartModArrangeSpeed" => ExtRef::D(&mut config.chart_mod_arrange_speed),
        "chartModHide" => ExtRef::B(&mut config.chart_mod_hide),
        "playStartTime" => ExtRef::D(&mut config.play_start_time),
        "volumeMusic" => ExtRef::F(&mut config.volume_music),
        "volumeSfx" => ExtRef::F(&mut config.volume_sfx),
        "noteScale" => ExtRef::F(&mut config.note_scale),
        "offset" => ExtRef::D(&mut config.offset),
        "allGood" => ExtRef::B(&mut config.all_good),
        "allBad" => ExtRef::B(&mut config.all_bad),
        _ => return None,
    })
}

struct ExtendList {
    rows: &'static [ExtRow],
    btns: Vec<DRectButton>,
}

/// 子条目只在直接父条目为开关且已打开时出现；父级隐藏时整棵子树跟着隐藏。
fn row_visible(rows: &[ExtRow], index: usize, config: &mut Config) -> bool {
    let level = rows[index].level;
    if level == 0 {
        return true;
    }
    let mut parent = index;
    while parent > 0 {
        parent -= 1;
        if rows[parent].level < level {
            break;
        }
    }
    if parent == index || !row_visible(rows, parent, config) {
        return false;
    }
    if rows[parent].key == "flipScreen" {
        return config.flip_chart || config.flip_ui;
    }
    if matches!(chart_panel::kind(rows[parent].key), Some(ExtKind::Switch)) {
        if let Some(ExtRef::B(on)) = chart_panel::chart_ref(config, rows[parent].key) {
            return *on;
        }
    }
    true
}

impl ExtendList {
    fn new(rows: &'static [ExtRow]) -> Self {
        Self {
            rows,
            btns: rows.iter().map(|_| DRectButton::new()).collect(),
        }
    }

    pub fn top_touch(&mut self, _touch: &Touch, _t: f32) -> bool {
        false
    }

    fn touch(&mut self, touch: &Touch, t: f32) -> Result<Option<bool>> {
        let rows = self.rows;
        for index in 0..rows.len() {
            if !self.btns[index].touch(touch, t) {
                continue;
            }
            if !row_visible(rows, index, &mut get_data_mut().config) {
                continue;
            }
            let row = &rows[index];
            let key = row.key;
            // 头像不是手填路径，点一下直接开系统文件选择框。
            #[cfg(not(target_arch = "wasm32"))]
            if key == "playerAvatar" {
                dps::scene::request_file("ext:playerAvatar");
                return Ok(Some(true));
            }
            let config = &mut get_data_mut().config;
            match chart_panel::kind(key) {
                Some(ExtKind::Switch) => {
                    if key == "flipScreen" {
                        let on = !(config.flip_chart || config.flip_ui);
                        config.flip_chart = on;
                        config.flip_ui = on;
                    } else if let Some(ExtRef::B(slot)) = chart_panel::chart_ref(config, key) {
                        *slot = !*slot;
                    }
                }
                // 下拉 / 色板：点一下就在取值里循环，不走输入框。
                Some(ExtKind::JudgeMode) | Some(ExtKind::ChallengeColor) => {
                    ext_apply(config, row, "");
                }
                // 纯分组行没有可写字段，点标题不做事。
                None => {}
                _ => {
                    let text = ext_text(config, key);
                    request_input(format!("ext:{}", key), &text, tl!(row.label));
                }
            }
            return Ok(Some(true));
        }
        Ok(None)
    }

    fn update(&mut self, _t: f32) -> Result<bool> {
        #[cfg(not(target_arch = "wasm32"))]
        if let Some((id, file)) = dps::scene::take_file() {
            if id == "ext:playerAvatar" {
                get_data_mut().config.player_avatar = file;
                return Ok(true);
            }
            dps::scene::return_file(id, file);
        }
        let Some((id, text)) = take_input() else {
            return Ok(false);
        };
        let Some(key) = id.strip_prefix("ext:") else {
            return_input(id, text);
            return Ok(false);
        };
        let Some(row) = self.rows.iter().find(|it| it.key == key) else {
            return_input(id, text);
            return Ok(false);
        };
        let config = &mut get_data_mut().config;
        if ext_apply(config, row, text.trim()) {
            Ok(true)
        } else {
            show_message(tl!("illegal-input")).error();
            Ok(false)
        }
    }

    /// 一行一项：标题在左，控件在右，标题字号与通用设置一致；
    /// 三级条目只缩进、不折叠。分组标题不画，栏目名由侧栏承担。
    fn render(&mut self, ui: &mut Ui, r: Rect, t: f32, c: Color) -> (f32, f32) {
        let w = r.w;
        let rows = self.rows;
        let config = &mut get_data_mut().config;
        let mut shown = 0;
        for index in 0..rows.len() {
            let row = &rows[index];
            if !row_visible(rows, index, config) {
                self.btns[index].invalidate();
                continue;
            }
            shown += 1;
            let dim = chart_panel::dim_of(config, row.key);
            let rc = Color { a: c.a * dim, ..c };
            let indent = if row.level > 0 { 0.03 } else { 0. };
            render_title_at(ui, rc, indent, tl!(row.label), None);
            let btn = &mut self.btns[index];
            if row.key == "flipScreen" {
                let on = config.flip_chart || config.flip_ui;
                render_switch(ui, right_rect(w), t, rc, btn, on);
                ui.dy(ITEM_HEIGHT);
                continue;
            }
            match chart_panel::chart_ref(config, row.key) {
                Some(ExtRef::B(on)) => render_switch(ui, right_rect(w), t, rc, btn, *on),
                Some(ExtRef::F(v)) => {
                    btn.render_text_left(ui, wide(w), t, rc.a, ext_num32(*v), 0.36, false);
                }
                Some(ExtRef::D(v)) => {
                    btn.render_text_left(ui, wide(w), t, rc.a, ext_num(*v), 0.36, false);
                }
                Some(ExtRef::U(v)) => {
                    btn.render_text_left(ui, wide(w), t, rc.a, v.to_string(), 0.36, false);
                }
                Some(ExtRef::US(v)) => {
                    btn.render_text_left(ui, wide(w), t, rc.a, v.to_string(), 0.36, false);
                }
                Some(ExtRef::T(v)) => {
                    let text = elide(ui, v, 0.36, wide(w).w - 0.04);
                    btn.render_text_left(ui, wide(w), t, rc.a, text, 0.36, false);
                }
                Some(ExtRef::C(v)) => {
                    btn.render_text_left(ui, wide(w), t, rc.a, hex_of(*v), 0.36, false);
                }
                Some(ExtRef::CO(v)) => {
                    btn.render_text_left(ui, wide(w), t, rc.a, v.map_or_else(String::new, hex_of), 0.36, false);
                }
                Some(ExtRef::G(good, bad)) => {
                    let mark = match (*good, *bad) {
                        (true, _) => tl!("ext-all-good"),
                        (_, true) => tl!("ext-all-bad"),
                        _ => tl!("ext-normal"),
                    };
                    btn.render_text_left(ui, wide(w), t, rc.a, mark, 0.36, false);
                }
                Some(ExtRef::TR(c)) => {
                    let v = (c.judge_range_time - c.judge_range_fade_time).max(0.);
                    btn.render_text_left(ui, wide(w), t, rc.a, ext_num(v), 0.36, false);
                }
                Some(ExtRef::CC(v)) => {
                    btn.render_text_left(ui, wide(w), t, rc.a, v.to_string(), 0.36, false);
                }
                Some(ExtRef::FO(v)) => {
                    btn.render_text_left(ui, wide(w), t, rc.a, v.map_or_else(String::new, ext_num32), 0.36, false);
                }
                None => {}
            }
            ui.dy(ITEM_HEIGHT);
        }
        (w, shown as f32 * ITEM_HEIGHT)
    }
}

/// 当前值的文本形式，供输入框预填。
fn ext_text(config: &mut Config, key: &str) -> String {
    match chart_panel::chart_ref(config, key) {
        Some(ExtRef::B(v)) => v.to_string(),
        Some(ExtRef::F(v)) => ext_num32(*v),
        Some(ExtRef::D(v)) => ext_num(*v),
        Some(ExtRef::U(v)) => v.to_string(),
        Some(ExtRef::US(v)) => v.to_string(),
        Some(ExtRef::T(v)) => v.clone(),
        Some(ExtRef::C(v)) => hex_of(*v),
        Some(ExtRef::CO(v)) => v.map_or_else(String::new, hex_of),
        Some(ExtRef::G(good, bad)) => match (*good, *bad) {
            (true, _) => tl!("ext-all-good").to_string(),
            (_, true) => tl!("ext-all-bad").to_string(),
            _ => tl!("ext-normal").to_string(),
        },
        Some(ExtRef::TR(c)) => ext_num((c.judge_range_time - c.judge_range_fade_time).max(0.)),
        Some(ExtRef::CC(v)) => v.to_string(),
        Some(ExtRef::FO(v)) => v.map_or_else(String::new, ext_num32),
        None => String::new(),
    }
}

/// 把输入框里的文字写回配置；解析失败返回 `false`，由调用方弹提示。
fn ext_apply(config: &mut Config, row: &ExtRow, text: &str) -> bool {
    match chart_panel::chart_ref(config, row.key) {
        Some(ExtRef::B(v)) => {
            *v = !*v;
            true
        }
        Some(ExtRef::F(v)) => match text.parse::<f32>() {
            Ok(v2) if v2.is_finite() => {
                *v = v2.clamp(row.min, row.max);
                true
            }
            _ => false,
        },
        Some(ExtRef::D(v)) => match text.parse::<f64>() {
            Ok(v2) if v2.is_finite() => {
                *v = v2.clamp(row.min as f64, row.max as f64);
                true
            }
            _ => false,
        },
        Some(ExtRef::U(v)) => match text.parse::<u32>() {
            Ok(v2) => {
                *v = v2;
                true
            }
            _ => false,
        },
        Some(ExtRef::US(v)) => match text.trim().parse::<usize>() {
            Ok(v2) => {
                *v = v2.clamp(row.min.max(0.) as usize, row.max as usize);
                true
            }
            _ => false,
        },
        Some(ExtRef::T(v)) => {
            if row.kind == ExtKind::ColorText {
                if text.is_empty() {
                    v.clear();
                    return true;
                }
                match parse_rgb(text) {
                    Some(rgb) => {
                        *v = hex_of(rgb);
                        true
                    }
                    None => false,
                }
            } else {
                *v = text.to_owned();
                true
            }
        }
        Some(ExtRef::C(v)) => match parse_rgb(text) {
            Some(rgb) => {
                *v = rgb;
                true
            }
            None => false,
        },
        Some(ExtRef::CO(v)) => {
            if text.is_empty() {
                *v = None;
                return true;
            }
            match parse_rgb(text) {
                Some(rgb) => {
                    *v = Some(rgb);
                    true
                }
                None => false,
            }
        }
        Some(ExtRef::G(good, bad)) => {
            match (*good, *bad) {
                (false, false) => {
                    *good = true;
                }
                (true, _) => {
                    *good = false;
                    *bad = true;
                }
                _ => {
                    *bad = false;
                }
            }
            true
        }
        Some(ExtRef::TR(c)) => match text.trim().parse::<f64>() {
            // 界面上的「过渡时间」是判定前多少秒开始淡出；配置存的是淡出结束的时刻，
            // 所以写回时是 judge_range_time - 过渡时间，不能为负。
            Ok(v) if v.is_finite() => {
                c.judge_range_fade_time = (c.judge_range_time - v).max(0.);
                true
            }
            _ => false,
        },
        Some(ExtRef::CC(v)) => {
            *v = match *v {
                ChallengeModeColor::White => ChallengeModeColor::Green,
                ChallengeModeColor::Green => ChallengeModeColor::Blue,
                ChallengeModeColor::Blue => ChallengeModeColor::Red,
                ChallengeModeColor::Red => ChallengeModeColor::Golden,
                ChallengeModeColor::Golden => ChallengeModeColor::Rainbow,
                ChallengeModeColor::Rainbow => ChallengeModeColor::White,
            };
            true
        }
        Some(ExtRef::FO(v)) => {
            if text.trim().is_empty() {
                *v = None;
                return true;
            }
            match text.trim().parse::<f32>() {
                Ok(v2) if v2.is_finite() => {
                    *v = Some(v2.clamp(row.min, row.max));
                    true
                }
                _ => false,
            }
        }
        None => false,
    }
}

/// 数值的显示文本：整数不带小数点，其余按最短形式。
fn ext_num32(v: f32) -> String {
    if v.fract() == 0. {
        format!("{v:.0}")
    } else {
        format!("{v}")
    }
}

fn ext_num(v: f64) -> String {
    if v.fract() == 0. && v.abs() < 1e15 {
        format!("{v:.0}")
    } else {
        format!("{v}")
    }
}

/// 文本值超出按钮宽度就截断并补省略号，长路径不会糊出边框。
fn elide(ui: &mut Ui, text: &str, size: f32, max_w: f32) -> String {
    if ui.text(text).size(size).measure().w <= max_w {
        return text.to_string();
    }
    let mut s = text.to_string();
    while !s.is_empty() {
        s.pop();
        let t = format!("{s}…");
        if ui.text(&t).size(size).measure().w <= max_w {
            return t;
        }
    }
    "…".into()
}
