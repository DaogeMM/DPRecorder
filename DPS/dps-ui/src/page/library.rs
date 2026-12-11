dps::tl_file!("library");

use super::{ChartItem, Page, SharedState};
use crate::{
    charts_view::{ChartDisplayItem, ChartsView, NEED_UPDATE},
    client::{Chart, Client},
    get_data,
    icons::Icons,
    popup::Popup,
    rate::RateDialog,
    scene::{ChartOrder, ORDERS},
    tags::TagsDialog,
};
use anyhow::{anyhow, Result};
use macroquad::prelude::*;
use dps::{
    ext::{JoinToString, RectExt, SafeTexture, ScaleType},
    scene::{request_files, request_folder, request_input, return_input, show_error, show_message, take_input, NextScene},
    task::Task,
    ui::{button_hit, theme, DRectButton, RectButton, Ui},
};
use std::{
    any::Any,
    borrow::Cow,
    ops::Deref,
    sync::{atomic::Ordering, Arc},
};
use tap::Tap;

const PAGE_NUM: u64 = 28;

/// 本地列表的排序键。在线列表的 `ChartOrder` 走服务器，这里只排本地谱面。
#[derive(Clone, Copy)]
enum LocalSortKey {
    /// 曲名
    Name,
    /// 难度（按谱面里写的定数）
    Level,
    /// 加入本地谱面库的时间
    Added,
}

/// 排序字段（第一个按钮）与正序 / 倒序（第二个按钮）分开：字段按钮点开三选一，
/// 顺序按钮直接在第一项与第二项之间切换。
const LOCAL_SORT_NUM: usize = 3;
/// 三个排序字段。
const LOCAL_SORT_KEYS: [&str; LOCAL_SORT_NUM] = ["sort-field-name", "sort-field-level", "sort-field-added"];
/// 与 `LOCAL_SORT_KEYS` 一一对应。
static LOCAL_SORTS: [LocalSortKey; LOCAL_SORT_NUM] = [LocalSortKey::Name, LocalSortKey::Level, LocalSortKey::Added];
/// 顺序按钮上的文字，索引与 `local_sort_rev` 一致。
const LOCAL_SORT_ORDER_KEYS: [&str; 2] = ["sort-order-asc", "sort-order-desc"];
/// 默认按加入时间倒序：新导入的谱面排在最前，和以前的列表顺序一致。
const LOCAL_SORT_DEFAULT: usize = 2;
const LOCAL_SORT_REV_DEFAULT: bool = true;

#[derive(Clone, Copy, PartialEq, Eq)]
enum ChartListType {
    Local,
    Ranked,
    Special,
    Unstable,
    Popular,
}

type OnlineTaskResult = (Vec<ChartDisplayItem>, Vec<Chart>, u64);
type OnlineTask = Task<Result<OnlineTaskResult>>;

pub struct LibraryPage {
    btn_local: DRectButton,
    btn_ranked: DRectButton,
    btn_special: DRectButton,
    btn_unstable: DRectButton,
    btn_popular: DRectButton,
    chosen: ChartListType,

    charts_view: ChartsView,

    current_page: u64,
    online_total_page: u64,
    prev_page_btn: DRectButton,
    next_page_btn: DRectButton,

    online_task: Option<OnlineTask>,

    icons: Arc<Icons>,

    import_btn: DRectButton,
    /// 导入按钮点开的二选一菜单：导入文件（可多选）/ 导入文件夹。
    import_menu: Popup,
    need_show_import_menu: bool,

    sort_field_btn: DRectButton,
    sort_order_btn: DRectButton,
    sort_menu: Popup,
    need_show_sort_menu: bool,
    local_sort: usize,
    local_sort_rev: bool,
    /// 排序字段 / 顺序 / 导入按钮压在列表上，记下上一帧的位置，触摸先过它们，
    /// 免得被下面的谱面卡片吃掉（返回给 `render` 的 rect 还是局部坐标，这里存全局的）。
    sort_field_btn_rect: Rect,
    sort_order_btn_rect: Rect,
    import_btn_rect: Rect,

    /// 长按本地谱面进多选后，左下角的操作栏：取消 / 全选 / 反选 / 删除。
    sel_cancel_btn: DRectButton,
    sel_all_btn: DRectButton,
    sel_invert_btn: DRectButton,
    sel_delete_btn: DRectButton,
    /// 操作栏压在列表下沿，触摸不交给列表。
    sel_bar_rect: Rect,

    /// 本地列表的搜索按钮（左下角），点开输入框按曲名 / 曲师 / 难度过滤。
    local_search_btn: DRectButton,
    /// 搜索按钮同样压在列表上，触摸不交给列表。
    local_search_btn_rect: Rect,

    search_btn: DRectButton,
    search_str: String,
    search_clr_btn: RectButton,

    order_btn: DRectButton,
    order_menu: Popup,
    need_show_order_menu: bool,
    current_order: usize,

    filter_btn: DRectButton,
    tags: TagsDialog,
    tags_last_show: bool,
    rating: RateDialog,
    rating_last_show: bool,
    filter_show_tag: bool,
}

impl LibraryPage {
    pub fn new(icons: Arc<Icons>, rank_icons: [SafeTexture; 8]) -> Result<Self> {
        NEED_UPDATE.store(true, Ordering::Relaxed);
        let icon_star = icons.star.clone();
        Ok(Self {
            btn_local: DRectButton::new(),
            btn_ranked: DRectButton::new(),
            btn_special: DRectButton::new(),
            btn_unstable: DRectButton::new(),
            btn_popular: DRectButton::new(),
            chosen: ChartListType::Local,

            charts_view: ChartsView::new(Arc::clone(&icons), rank_icons),

            current_page: 0,
            online_total_page: 0,
            prev_page_btn: DRectButton::new(),
            next_page_btn: DRectButton::new(),

            online_task: None,

            icons,

            import_btn: DRectButton::new(),
            import_menu: Popup::new()
                .with_options(vec![tl!("import-file").into_owned(), tl!("import-folder").into_owned()])
                .with_size(0.3)
                .with_height(0.05)
                .with_left(0.012),
            need_show_import_menu: false,

            sort_field_btn: DRectButton::new(),
            sort_order_btn: DRectButton::new(),
            sort_menu: Popup::new()
                .with_options(LOCAL_SORT_KEYS.iter().map(|key| tl!(*key).into_owned()).collect())
                .with_size(0.3)
                .with_height(0.05)
                .with_left(0.012),
            need_show_sort_menu: false,
            local_sort: LOCAL_SORT_DEFAULT,
            local_sort_rev: LOCAL_SORT_REV_DEFAULT,
            sort_field_btn_rect: Rect::default(),
            sort_order_btn_rect: Rect::default(),
            import_btn_rect: Rect::default(),

            sel_cancel_btn: DRectButton::new(),
            sel_all_btn: DRectButton::new(),
            sel_invert_btn: DRectButton::new(),
            sel_delete_btn: DRectButton::new(),
            sel_bar_rect: Rect::default(),

            local_search_btn: DRectButton::new(),
            local_search_btn_rect: Rect::default(),

            search_btn: DRectButton::new(),
            search_str: String::new(),
            search_clr_btn: RectButton::new(),

            order_btn: DRectButton::new(),
            order_menu: Popup::new().with_options(ChartOrder::names()),
            need_show_order_menu: false,
            current_order: 0,

            filter_btn: DRectButton::new(),
            tags: TagsDialog::new(true).tap_mut(|it| it.perms = get_data().me.as_ref().map(|it| it.perms()).unwrap_or_default()),
            tags_last_show: false,
            rating: RateDialog::new(icon_star, true).tap_mut(|it| {
                it.rate.score = 3;
                it.rate_upper.as_mut().unwrap().score = 10;
            }),
            rating_last_show: false,
            filter_show_tag: true,
        })
    }
}

impl LibraryPage {
    fn total_page(&self, s: &SharedState) -> u64 {
        match self.chosen {
            ChartListType::Local => {
                if s.charts_local.is_empty() {
                    0
                } else {
                    (s.charts_local.len() - 1) as u64 / PAGE_NUM + 1
                }
            }
            _ => self.online_total_page,
        }
    }

    pub fn render_charts(&mut self, ui: &mut Ui, c: Color, t: f32, r: Rect) {
        self.charts_view.render(ui, r, c.a, t);
    }

    pub fn load_online(&mut self) {
        // 联网功能暂时关掉：在线列表一个请求都不发，也要防止别处把界面切到在线分类。
        if !crate::ONLINE {
            return;
        }
        if get_data().config.offline_mode {
            show_message(tl!("offline-mode")).error();
            return;
        }
        if get_data().me.is_none() {
            show_error(anyhow!(tl!("must-login")));
            return;
        }
        self.charts_view.reset_scroll();
        self.charts_view.clear();
        let page = self.current_page;
        let search = self.search_str.clone();
        let order = {
            let (order, mut rev) = ORDERS[self.current_order];
            let order = match order {
                ChartOrder::Default => {
                    rev ^= true;
                    "updated"
                }
                ChartOrder::Name => "name",
                ChartOrder::Rating => "rating",
            };
            if rev {
                format!("-{order}")
            } else {
                order.to_owned()
            }
        };
        let tags = self
            .tags
            .tags
            .tags()
            .iter()
            .cloned()
            .chain(self.tags.unwanted.as_ref().unwrap().tags().iter().map(|it| format!("-{it}")))
            .join(",");
        let division = self.tags.division;
        let rating_range = format!("{},{}", self.rating.rate.score as f32 / 10., self.rating.rate_upper.as_ref().unwrap().score as f32 / 10.);
        let popular = matches!(self.chosen, ChartListType::Popular);
        let typ = match self.chosen {
            ChartListType::Ranked => 0,
            ChartListType::Special => 1,
            ChartListType::Unstable => 2,
            _ => -1,
        };
        let by_me = if self.tags.show_me {
            get_data().me.as_ref().map(|it| it.id)
        } else {
            None
        };
        let show_unreviewed = self.tags.show_unreviewed;
        let show_stabilize = self.tags.show_stabilize;
        self.online_task = Some(Task::new(async move {
            let mut q = Client::query::<Chart>();
            if popular {
                q = q.suffix("/popular");
            } else {
                q = q.search(search).order(order).tags(tags).query("rating", rating_range);
            }
            if let Some(me) = by_me {
                q = q.query("uploader", me.to_string());
            }
            if show_stabilize {
                q = q.query("stableRequest", "true");
            } else if show_unreviewed {
                q = q.query("reviewed", "false").query("stableRequest", "false");
            }
            let (remote_charts, count) = q
                .query("type", typ.to_string())
                .query("division", division)
                .page(page)
                .page_num(PAGE_NUM)
                .send()
                .await?;
            let total_page = if count == 0 { 0 } else { (count - 1) / PAGE_NUM + 1 };
            let charts: Vec<_> = remote_charts.iter().map(ChartDisplayItem::from_remote).collect();
            Ok((charts, remote_charts, total_page))
        }));
    }

    #[inline]
    fn switch_to_type(&mut self, s: &mut SharedState, ty: ChartListType) {
        if self.chosen != ty {
            self.chosen = ty;
            // 多选只在本地列表里存在，切到在线页要把选中项清掉。
            self.charts_view.set_select_enabled(ty == ChartListType::Local);
            self.charts_view.reset_scroll();
            if ty == ChartListType::Local {
                self.sync_local(s);
            } else {
                self.charts_view.can_refresh = true;
                self.load_online();
            }
        }
    }

    /// 删除多选里的谱面档；单个文件删不掉报错但其余照删，之后刷新本地列表。
    fn delete_selected(&mut self, s: &mut SharedState) {
        if let Err(err) = self.charts_view.delete_selected() {
            show_error(err);
        }
        s.reload_local_charts();
        self.sync_local(s);
    }

    /// 按当前的排序字段与顺序重排本地列表。排的是列表项的引用，`SharedState` 里的那份顺序不动。
    fn sort_local(&self, charts: &mut [&ChartItem]) {
        let key = LOCAL_SORTS[self.local_sort];
        match key {
            LocalSortKey::Name => charts.sort_by(|x, y| x.info.name.cmp(&y.info.name)),
            // 定数相同时保持原来的顺序（稳定排序）
            LocalSortKey::Level => charts.sort_by(|x, y| x.info.lvl.total_cmp(&y.info.lvl)),
            LocalSortKey::Added => charts.sort_by(|x, y| x.added.cmp(&y.added)),
        }
        if self.local_sort_rev {
            charts.reverse();
        }
    }

    fn sync_local(&mut self, s: &SharedState) {
        if self.chosen == ChartListType::Local {
            self.charts_view.can_refresh = false;
            self.charts_view.set_select_enabled(true);
            let query = self.search_str.to_lowercase();
            let mut charts: Vec<&ChartItem> = s
                .charts_local
                .iter()
                .filter(|it| {
                    query.is_empty()
                        || [it.info.name.as_str(), it.info.composer.as_str(), it.info.difficulty.as_str()]
                            .iter()
                            .any(|key| key.to_lowercase().contains(&query))
                })
                .collect();
            self.sort_local(&mut charts);
            self.charts_view.set(s.t, charts.into_iter().map(|it| ChartDisplayItem::new((*it).clone(), None)).collect());
        }
    }
}

impl Page for LibraryPage {
    fn label(&self) -> Cow<'static, str> {
        "LIBRARY".into()
    }

    /// 多选时退一步先退出多选，不离开谱面列表。
    fn on_back_pressed(&mut self, _s: &mut SharedState) -> bool {
        if self.charts_view.selecting() {
            self.charts_view.exit_select();
            return true;
        }
        false
    }

    fn on_result(&mut self, res: Box<dyn Any>, s: &mut SharedState) -> Result<()> {
        let _res = match res.downcast::<bool>() {
            Err(res) => res,
            Ok(delete) => {
                self.charts_view.on_result(s.t, *delete);
                return Ok(());
            }
        };
        Ok(())
    }

    fn touch(&mut self, touch: &Touch, s: &mut SharedState) -> Result<bool> {
        let t = s.t;
        if self.order_menu.showing() {
            self.order_menu.touch(touch, t);
            return Ok(true);
        }
        if self.sort_menu.showing() {
            self.sort_menu.touch(touch, t);
            return Ok(true);
        }
        if self.import_menu.showing() {
            self.import_menu.touch(touch, t);
            return Ok(true);
        }
        if self.tags.touch(touch, t) {
            return Ok(true);
        }
        if self.rating.touch(touch, t) {
            return Ok(true);
        }
        if self.charts_view.transiting() {
            return Ok(true);
        }
        if self.btn_local.touch(touch, t) {
            self.switch_to_type(s, ChartListType::Local);
            self.online_task = None;
            return Ok(true);
        }
        let to_type = [
            (&mut self.btn_ranked, ChartListType::Ranked),
            (&mut self.btn_special, ChartListType::Special),
            (&mut self.btn_unstable, ChartListType::Unstable),
            (&mut self.btn_popular, ChartListType::Popular),
        ]
        .into_iter()
        .filter_map(|it| if crate::ONLINE && it.0.touch(touch, t) { Some(it.1) } else { None })
        .next();
        if let Some(typ) = to_type {
            if self.chosen != typ {
                self.online_task = None;
                self.current_page = 0;
                self.switch_to_type(s, typ);
            }
            return Ok(true);
        }
        if crate::ONLINE && !matches!(self.chosen, ChartListType::Local) && self.online_task.is_none() {
            if self.prev_page_btn.touch(touch, t) {
                if self.current_page != 0 {
                    self.current_page -= 1;
                    self.load_online();
                }
                return Ok(true);
            }
            if self.next_page_btn.touch(touch, t) {
                if self.current_page + 1 < self.total_page(s) {
                    self.current_page += 1;
                    self.load_online();
                }
                return Ok(true);
            }
        }
        // 左下角搜索与右下角排序 / 导入按钮压着列表，落在它们上面的触摸不交给列表，
        // 否则会同时把下面的谱面卡片按下去。多选时换成长按后的操作栏。
        let over_local_btns = if self.chosen != ChartListType::Local {
            false
        } else if self.charts_view.selecting() {
            self.sel_bar_rect.contains(touch.position)
        } else {
            [
                self.local_search_btn_rect,
                self.sort_field_btn_rect,
                self.sort_order_btn_rect,
                self.import_btn_rect,
            ]
            .iter()
            .any(|it| it.contains(touch.position))
        };
        if !over_local_btns && self.charts_view.touch(touch, t, s.rt)? {
            return Ok(true);
        }
        match self.chosen {
            ChartListType::Local => {
                // 多选时左下角操作栏顶替排序 / 导入按钮。
                if self.charts_view.selecting() {
                    if self.sel_cancel_btn.touch(touch, t) {
                        self.charts_view.exit_select();
                        return Ok(true);
                    }
                    if self.sel_all_btn.touch(touch, t) {
                        self.charts_view.select_all();
                        return Ok(true);
                    }
                    if self.sel_invert_btn.touch(touch, t) {
                        self.charts_view.invert_select();
                        return Ok(true);
                    }
                    if self.sel_delete_btn.touch(touch, t) {
                        button_hit();
                        self.delete_selected(s);
                        return Ok(true);
                    }
                } else {
                    if self.local_search_btn.touch(touch, t) {
                        request_input("search", &self.search_str, tl!("search"));
                        return Ok(true);
                    }
                    if self.sort_field_btn.touch(touch, t) {
                        self.need_show_sort_menu = true;
                        return Ok(true);
                    }
                    if self.sort_order_btn.touch(touch, t) {
                        button_hit();
                        self.local_sort_rev = !self.local_sort_rev;
                        self.sync_local(s);
                        return Ok(true);
                    }
                    if self.import_btn.touch(touch, t) {
                        self.need_show_import_menu = true;
                        return Ok(true);
                    }
                }
            }
            ChartListType::Ranked | ChartListType::Special | ChartListType::Unstable => {
                if !self.search_str.is_empty() && self.search_clr_btn.touch(touch) {
                    button_hit();
                    self.search_str.clear();
                    self.current_page = 0;
                    self.load_online();
                    return Ok(true);
                }
                if !self.search_clr_btn.rect.contains(touch.position) && self.search_btn.touch(touch, t) {
                    request_input("search", &self.search_str, tl!("search"));
                    return Ok(true);
                }
                if self.order_btn.touch(touch, t) {
                    self.need_show_order_menu = true;
                    return Ok(true);
                }
                if self.filter_btn.touch(touch, t) {
                    if self.filter_show_tag {
                        self.tags.enter(t);
                    } else {
                        self.rating.enter(t);
                    }
                    return Ok(true);
                }
            }
            ChartListType::Popular => {}
        }
        Ok(false)
    }

    fn update(&mut self, s: &mut SharedState) -> Result<()> {
        let t = s.t;
        self.tags.update(t);
        self.rating.update(t);
        if self.tags.show_rating {
            self.tags.show_rating = false;
            self.filter_show_tag = false;
            self.rating.enter(t);
        } else if self.tags_last_show && !self.tags.showing() {
            self.current_page = 0;
            self.load_online();
        }
        if self.rating.show_tags {
            self.rating.show_tags = false;
            self.filter_show_tag = true;
            self.tags.enter(t);
        } else if self.rating_last_show && !self.rating.showing() {
            self.current_page = 0;
            self.load_online();
        }
        self.tags_last_show = self.tags.showing();
        self.rating_last_show = self.rating.showing();
        if let Some(task) = &mut self.online_task {
            if let Some(res) = task.take() {
                match res {
                    Err(err) => show_error(err.context(tl!("failed-to-load-online"))),
                    Ok(res) => {
                        self.online_total_page = res.2;
                        self.charts_view.set(t, res.0);
                    }
                }
                self.online_task = None;
            }
        }
        self.order_menu.update(t);
        self.sort_menu.update(t);
        if self.sort_menu.changed() {
            self.local_sort = self.sort_menu.selected();
            self.sync_local(s);
        }
        self.import_menu.update(t);
        self.import_menu.update(t);
        if self.import_menu.changed() {
            if self.import_menu.selected() == 0 {
                request_files("_import_files");
            } else {
                request_folder("_import_folder");
            }
        }
        for chart in &mut s.charts_local {
            chart.illu.settle(t);
        }
        if self.charts_view.update(t)? {
            self.load_online();
        }
        if self.charts_view.need_update() {
            s.reload_local_charts();
            self.sync_local(s);
        }
        if let Some((id, text)) = take_input() {
            if id == "search" {
                self.search_str = text;
                self.current_page = 0;
                self.load_online();
                // 本地页的过滤在 sync_local 里做，输入完要重排一次列表。
                if self.chosen == ChartListType::Local {
                    self.sync_local(s);
                }
            } else {
                return_input(id, text);
            }
        }
        if self.order_menu.changed() {
            self.current_order = self.order_menu.selected();
            self.current_page = 0;
            self.load_online();
        }
        Ok(())
    }

    fn render(&mut self, ui: &mut Ui, s: &mut SharedState) -> Result<()> {
        let t = s.t;
        let mut r = ui.content_rect();
        if crate::ONLINE && !matches!(self.chosen, ChartListType::Local) {
            r.h -= 0.08;
        }
        match self.chosen {
            // 导入按钮在面板之后画：它压在列表面板的上沿，先画会被面板盖住。
            ChartListType::Local => {}
            ChartListType::Ranked | ChartListType::Special | ChartListType::Unstable => {
                s.render_fader(ui, |ui, c| {
                    let empty = self.search_str.is_empty();
                    let w = 0.53;
                    let mut r = Rect::new(r.right() - w, r.y + 0.03, w, 0.1);
                    if empty {
                        r.x += r.h;
                        r.w -= r.h;
                    }
                    let rt = r.right();
                    let (_, _) = self.search_btn.render_shadow(ui, r, t, c.a, |_| theme::with_alpha(theme::SURFACE_1, c.a));
                    ui.border(r, theme::RADIUS_MD, c.a);
                    let mut r = r.feather(-0.01);
                    r.w = r.h;
                    if !empty {
                        ui.fill_rect(r, (*self.icons.close, r, ScaleType::Fit, c));
                        self.search_clr_btn.set(ui, r);
                        r.x += r.w;
                    }
                    ui.fill_rect(r, (*self.icons.search, r, ScaleType::Fit, c));
                    ui.text(&self.search_str)
                        .pos(r.right() + 0.01, r.center().y)
                        .anchor(0., 0.5)
                        .no_baseline()
                        .size(0.6)
                        .max_width(rt - r.right() - 0.02)
                        .color(c)
                        .draw();
                    let mut r = r.feather(0.01);
                    r.x = 1. - w - r.w - 0.05;
                    if empty {
                        r.x += r.w;
                    }
                    let (cr, _) = self.order_btn.render_shadow(ui, r, t, c.a, |_| theme::with_alpha(theme::SURFACE_1, c.a));
                    ui.border(cr, theme::RADIUS_MD, c.a);
                    ui.fill_rect(cr, (*self.icons.order, cr, ScaleType::Fit, c));
                    if self.need_show_order_menu {
                        self.need_show_order_menu = false;
                        self.order_menu.set_bottom(true);
                        self.order_menu.set_selected(self.current_order);
                        self.order_menu.show(ui, t, Rect::new(r.x, r.bottom() + 0.02, 0.3, 0.4));
                    }
                    r.x -= r.w + 0.02;
                    let (cr, _) = self.filter_btn.render_shadow(ui, r, t, c.a, |_| theme::with_alpha(theme::SURFACE_1, c.a));
                    ui.border(cr, theme::RADIUS_MD, c.a);
                    let cr = cr.feather(-0.005);
                    ui.fill_rect(cr, (*self.icons.filter, cr, ScaleType::Fit, c));
                });
            }
            ChartListType::Popular => {}
        }
        s.fader.render(ui, t, |ui, c| {
            ui.panel(r, theme::RADIUS_MD, c.a);
            self.render_charts(ui, c, s.t, r.feather(-0.01));
        });
        if matches!(self.chosen, ChartListType::Local) {
            s.render_fader(ui, |ui, c| {
                // 底部一排按钮：左边是搜索，右边依次是排序字段、正序 / 倒序、导入，
                // 四个按钮同宽同高，都压在列表面板上。
                let w = 0.12;
                let h = 0.05;
                let gap = 0.02;
                let y = r.bottom() - h - 0.03;
                // 多选时长按后的操作栏顶替这一排，排在左下角。
                if self.charts_view.selecting() {
                    let x = r.x + 0.03;
                    self.sel_bar_rect = ui.rect_to_global(Rect::new(x, y, (w + gap) * 4. - gap, h));
                    self.sel_cancel_btn.render_text(ui, Rect::new(x, y, w, h), t, c.a, tl!("select-cancel"), 0.3, false);
                    self.sel_all_btn.render_text(ui, Rect::new(x + w + gap, y, w, h), t, c.a, tl!("select-all"), 0.3, false);
                    self.sel_invert_btn.render_text(ui, Rect::new(x + (w + gap) * 2., y, w, h), t, c.a, tl!("select-invert"), 0.3, false);
                    self.sel_delete_btn.render_text(ui, Rect::new(x + (w + gap) * 3., y, w, h), t, c.a, tl!("select-delete"), 0.3, false);
                    return;
                }
                // 左下角搜索按钮：按下打开输入框，有过滤词时按钮上换成截断的过滤词。
                let mut search_label = self.search_str.clone();
                if search_label.chars().count() > 6 {
                    search_label = search_label.chars().take(6).collect::<String>() + "…";
                }
                let search_label = if search_label.is_empty() { tl!("search").into_owned() } else { search_label };
                let (sr, _) = self
                    .local_search_btn
                    .render_text(ui, Rect::new(r.x + 0.03, y, w, h), t, c.a, search_label, 0.3, false);
                self.local_search_btn_rect = ui.rect_to_global(sr);
                // 排序字段按钮：点开是三选一。
                let (fr, _) = self.sort_field_btn.render_text(
                    ui,
                    Rect::new(r.right() - (w + gap) * 3. - 0.03, y, w, h),
                    t,
                    c.a,
                    tl!(LOCAL_SORT_KEYS[self.local_sort]),
                    0.3,
                    false,
                );
                self.sort_field_btn_rect = ui.rect_to_global(fr);
                if self.need_show_sort_menu {
                    self.need_show_sort_menu = false;
                    self.sort_menu.set_bottom(false);
                    self.sort_menu.set_selected(self.local_sort);
                    self.sort_menu.show(ui, t, Rect::new(fr.right() - w, fr.y - h * LOCAL_SORT_NUM as f32 - 0.02, w, h * LOCAL_SORT_NUM as f32));
                }
                // 顺序按钮：正序 / 倒序直接切换。
                let (orr, _) = self.sort_order_btn.render_text(
                    ui,
                    Rect::new(r.right() - (w + gap) * 2. - 0.03, y, w, h),
                    t,
                    c.a,
                    tl!(LOCAL_SORT_ORDER_KEYS[self.local_sort_rev as usize]),
                    0.3,
                    false,
                );
                self.sort_order_btn_rect = ui.rect_to_global(orr);
                let (ir, _) = self
                    .import_btn
                    .render_text(ui, Rect::new(r.right() - w - 0.03, y, w, h), t, c.a, tl!("import"), 0.3, false);
                self.import_btn_rect = ui.rect_to_global(ir);
                if self.need_show_import_menu {
                    self.need_show_import_menu = false;
                    self.import_menu.set_bottom(false);
                    // 清掉上次选中的项，否则再点同一个选项时 `changed` 不会触发
                    self.import_menu.set_selected(usize::MAX);
                    // 两项菜单与导入按钮同宽同高，右对齐地叠在按钮上方。
                    self.import_menu.show(ui, t, Rect::new(ir.right() - w, ir.y - h * 2. - 0.02, w, h * 2.));
                }
            });
        }
        if crate::ONLINE && !matches!(self.chosen, ChartListType::Local) {
            let total_page = self.total_page(s);
            s.render_fader(ui, |ui, c| {
                let cx = r.center().x;
                let r = ui
                    .text(tl!("page", "current" => self.current_page + 1, "total" => total_page))
                    .pos(cx, r.bottom() + 0.034)
                    .anchor(0.5, 0.)
                    .no_baseline()
                    .size(0.5)
                    .color(c)
                    .draw();
                let dist = 0.3;
                let ft = 0.024;
                let prev_page = tl!("prev-page");
                let r = ui.text(prev_page.deref()).pos(cx - dist, r.y).anchor(0.5, 0.).size(0.5).measure();
                self.prev_page_btn.render_text(ui, r.feather(ft), t, c.a, prev_page, 0.5, false);
                let next_page = tl!("next-page");
                let r = ui.text(next_page.deref()).pos(cx + dist, r.y).anchor(0.5, 0.).size(0.5).measure();
                self.next_page_btn.render_text(ui, r.feather(ft), t, c.a, next_page, 0.5, false);
            });
        }
        self.charts_view.render_top(ui, t);
        self.order_menu.render(ui, t, 1.);
        self.sort_menu.render(ui, t, 1.);
        self.import_menu.render(ui, t, 1.);
        self.tags.render(ui, t);
        self.rating.render(ui, t);
        Ok(())
    }

    fn next_scene(&mut self, _s: &mut SharedState) -> NextScene {
        self.charts_view.next_scene().unwrap_or_default()
    }
}
