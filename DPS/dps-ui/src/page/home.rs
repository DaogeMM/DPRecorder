dps::tl_file!("home");

use std::{borrow::Cow, sync::Arc};

use super::{LibraryPage, NextPage, Page, ResPackPage, SettingListType, SettingsPage, SharedState};
use crate::icons::Icons;
use anyhow::Result;
use macroquad::prelude::*;
use dps::{
    core::Resource,
    ext::{SafeTexture, ScaleType},
    scene::NextScene,
    ui::{theme, DRectButton, Ui},
};

/// 左侧常驻导航栏的宽度（NDC）；`Ui::content_rect` 也从这个位置开始。
const RAIL_W: f32 = 0.3;
/// 导航项高度与间距：11 项要在半屏高里排完不算紧。
const ITEM_H: f32 = 0.05;
const ITEM_GAP: f32 = 0.006;
/// 分组之间那条分隔线占的高度。
const SEP: f32 = 0.022;

/// 导航栏里选中项对应的页面。
#[derive(Clone, Copy, PartialEq, Eq)]
enum NavItem {
    Library,
    ResPack,
    Settings(SettingListType),
}

/// 设置分组在导航栏里的顺序，与 `btn_settings` 的下标一一对应。
/// 「谱面」按 DPRecorder 渲染页的面板拆回元素 / 界面 / 玩家 / 按键 / 判定线 /
/// 噪域 / 谱面修改 / 更多 8 栏，条目内容与顺序都照搬那边；判定机制单独一页。
const SETTINGS_TABS: [SettingListType; 10] = [
    SettingListType::General,
    SettingListType::Elements,
    SettingListType::Interface,
    SettingListType::Player,
    SettingListType::Keys,
    SettingListType::JudgeLine,
    SettingListType::Judgment,
    SettingListType::Noise,
    SettingListType::ChartMod,
    SettingListType::More,
];

/// 主页面：左侧一根常驻导航栏，右半边嵌当前选中的页面。
///
/// 本地谱面 / 资源包 / 设置各是一个独立的 [`Page`] 实现，这里只负责切换与转发。
pub struct HomePage {
    icon: SafeTexture,

    btn_library: DRectButton,
    btn_respack: DRectButton,
    btn_settings: [DRectButton; SETTINGS_TABS.len()],
    chosen: NavItem,

    library: LibraryPage,
    respack: ResPackPage,
    settings: SettingsPage,
}

impl HomePage {
    pub async fn new() -> Result<Self> {
        let icons = Arc::new(Icons::new().await?);
        Ok(Self {
            icon: load_texture("icon.png").await?.into(),

            btn_library: DRectButton::new(),
            btn_respack: DRectButton::new(),
            btn_settings: std::array::from_fn(|_| DRectButton::new()),
            chosen: NavItem::Library,

            library: LibraryPage::new(Arc::clone(&icons), Resource::load_icons().await?)?,
            respack: ResPackPage::new(Arc::clone(&icons))?,
            settings: SettingsPage::new(),
        })
    }

    fn select(&mut self, item: NavItem) {
        if self.chosen == item {
            return;
        }
        self.chosen = item;
        if let NavItem::Settings(ty) = item {
            self.settings.set_tab(ty);
        }
    }

    fn render_rail(&mut self, ui: &mut Ui, t: f32, c: Color) {
        let rail = Rect::new(-1., -ui.top, RAIL_W, ui.top * 2.);
        ui.fill_rect(rail, theme::with_alpha(theme::NAV, c.a));
        ui.fill_rect(
            Rect::new(rail.right() - theme::HAIRLINE, rail.y, theme::HAIRLINE, rail.h),
            theme::with_alpha(theme::BORDER_1, c.a),
        );

        let x = -0.98;
        let w = 0.26;
        let mut y = -ui.top + 0.09;

        macro_rules! item {
            ($btn:expr, $item:expr, $text:expr) => {{
                $btn.render_nav(ui, Rect::new(x, y, w, ITEM_H), t, c.a, $text, self.chosen == $item);
                y += ITEM_H + ITEM_GAP;
            }};
        }
        macro_rules! sep {
            () => {{
                y += SEP * 0.5;
                ui.fill_rect(
                    Rect::new(x + 0.02, y, w - 0.04, theme::HAIRLINE),
                    theme::with_alpha(theme::BORDER_1, c.a * 0.75),
                );
                y += SEP * 0.5;
            }};
        }

        item!(self.btn_library, NavItem::Library, tl!("local-charts"));
        sep!();
        item!(self.btn_respack, NavItem::ResPack, tl!("respack"));
        item!(
            self.btn_settings[0],
            NavItem::Settings(SettingListType::General),
            tl!("general-settings")
        );
        sep!();
        // 谱面面板的 8 栏与判定机制页，顺序与 DPRecorder 渲染页一致。
        for (index, ty) in SETTINGS_TABS.into_iter().enumerate().skip(1) {
            item!(self.btn_settings[index], NavItem::Settings(ty), tl!(ty.label()));
        }
        // 排到哪儿不影响别的，留着给以后插项时确认布局。
        let _ = y;

        // 栏底：程序图标 + 名字与版本号，整块在导航列里居中。
        let by = ui.top - 0.13;
        let ver = format!("v{}", env!("CARGO_PKG_VERSION"));
        let name_w = ui.text("DPSimulator").size(0.32).measure().w;
        let ver_w = ui.text(ver.as_str()).size(0.24).measure().w;
        let group = 0.064 + 0.018 + name_w.max(ver_w);
        let x0 = x + ((w - group) * 0.5).max(0.);
        let icon = Rect::new(x0, by + 0.011, 0.064, 0.064);
        ui.fill_rect(icon, (*self.icon, icon, ScaleType::Fit, c));
        ui.text("DPSimulator")
            .pos(x0 + 0.082, by + 0.024)
            .anchor(0., 0.5)
            .no_baseline()
            .size(0.32)
            .max_width(w - 0.086)
            .color(theme::with_alpha(theme::TEXT_SECONDARY, c.a))
            .draw();
        ui.text(ver)
            .pos(x0 + 0.082, by + 0.062)
            .anchor(0., 0.5)
            .no_baseline()
            .size(0.24)
            .color(theme::with_alpha(theme::TEXT_TERTIARY, c.a * 0.9))
            .draw();
    }
}

impl Page for HomePage {
    fn label(&self) -> Cow<'static, str> {
        "main".into()
    }

    fn can_play_bgm(&self) -> bool {
        true
    }

    fn touch(&mut self, touch: &Touch, s: &mut SharedState) -> Result<bool> {
        let t = s.t;
        if self.btn_library.touch(touch, t) {
            self.select(NavItem::Library);
            return Ok(true);
        }
        if self.btn_respack.touch(touch, t) {
            self.select(NavItem::ResPack);
            return Ok(true);
        }
        for (index, ty) in SETTINGS_TABS.into_iter().enumerate() {
            if self.btn_settings[index].touch(touch, t) {
                self.select(NavItem::Settings(ty));
                return Ok(true);
            }
        }
        match self.chosen {
            NavItem::Library => self.library.touch(touch, s),
            NavItem::ResPack => self.respack.touch(touch, s),
            NavItem::Settings(_) => self.settings.touch(touch, s),
        }
    }

    fn update(&mut self, s: &mut SharedState) -> Result<()> {
        match self.chosen {
            NavItem::Library => self.library.update(s),
            NavItem::ResPack => self.respack.update(s),
            NavItem::Settings(_) => self.settings.update(s),
        }
    }

    fn render(&mut self, ui: &mut Ui, s: &mut SharedState) -> Result<()> {
        let t = s.t;
        match self.chosen {
            NavItem::Library => self.library.render(ui, s)?,
            NavItem::ResPack => self.respack.render(ui, s)?,
            NavItem::Settings(_) => self.settings.render(ui, s)?,
        }
        // 导航栏最后画，压住页面自己铺到左边缘的部分。
        s.render_fader(ui, |ui, c| self.render_rail(ui, t, c));
        Ok(())
    }

    fn next_page(&mut self) -> NextPage {
        match self.chosen {
            NavItem::Library => self.library.next_page(),
            NavItem::ResPack => self.respack.next_page(),
            NavItem::Settings(_) => self.settings.next_page(),
        }
    }

    fn next_scene(&mut self, s: &mut SharedState) -> NextScene {
        match self.chosen {
            NavItem::Library => self.library.next_scene(s),
            NavItem::ResPack => self.respack.next_scene(s),
            NavItem::Settings(_) => self.settings.next_scene(s),
        }
    }

    fn on_result(&mut self, result: Box<dyn std::any::Any>, s: &mut SharedState) -> Result<()> {
        match self.chosen {
            NavItem::Library => self.library.on_result(result, s),
            NavItem::ResPack => self.respack.on_result(result, s),
            NavItem::Settings(_) => self.settings.on_result(result, s),
        }
    }

    fn on_back_pressed(&mut self, s: &mut SharedState) -> bool {
        match self.chosen {
            NavItem::Library => self.library.on_back_pressed(s),
            NavItem::ResPack => self.respack.on_back_pressed(s),
            NavItem::Settings(_) => self.settings.on_back_pressed(s),
        }
    }
}
