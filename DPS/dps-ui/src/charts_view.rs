use crate::{
    client::Chart,
    dir, get_data, get_data_mut,
    icons::Icons,
    page::{ChartItem, Fader, Illustration},
    save_data,
    scene::{SongScene, MP_PANEL},
};
use anyhow::Result;
use macroquad::prelude::*;
use dps::{
    ext::{semi_black, semi_white, RectExt, SafeTexture, BLACK_TEXTURE},
    scene::{show_message, NextScene},
    task::Task,
    ui::{button_hit_large, theme, DRectButton, Scroll, Ui},
};
use std::{
    collections::HashSet,
    ops::Range,
    path::Path,
    sync::{
        atomic::{AtomicBool, Ordering},
        Arc,
    },
};
use tokio::sync::Notify;

pub static NEED_UPDATE: AtomicBool = AtomicBool::new(false);

const CHART_PADDING: f32 = 0.013;

/// 长按进多选：按住这么久、位移不超过这么多就算长按。
const LONG_PRESS_TIME: f32 = 0.5;
const LONG_PRESS_DIST: f32 = 0.03;

pub struct ChartDisplayItem {
    chart: ChartItem,
    symbol: Option<char>,
    btn: DRectButton,
}

impl ChartDisplayItem {
    pub fn new(chart: ChartItem, symbol: Option<char>) -> Self {
        Self {
            chart,
            symbol,
            btn: DRectButton::new(),
        }
    }

    pub fn from_remote(chart: &Chart) -> Self {
        Self::new(
            ChartItem {
                info: chart.to_info(),
                illu: {
                    let notify = Arc::new(Notify::new());
                    Illustration {
                        texture: (BLACK_TEXTURE.clone(), BLACK_TEXTURE.clone()),
                        notify: Arc::clone(&notify),
                        task: Some(Task::new({
                            let illu = chart.illustration.clone();
                            async move {
                                notify.notified().await;
                                Ok((illu.load_thumbnail().await?, None))
                            }
                        })),
                        loaded: Arc::default(),
                        load_time: f32::NAN,
                    }
                },
                local_path: None,
                added: None,
            },
            if chart.stable_request {
                Some('+')
            } else if !chart.reviewed {
                Some('*')
            } else {
                None
            },
        )
    }
}

struct TransitState {
    id: u32,
    chart: ChartItem,
    start_time: f32,
    next_scene: Option<NextScene>,
    back: bool,
    done: bool,
    delete: bool,
}

pub struct ChartsView {
    scroll: Scroll,
    fader: Fader,

    icons: Arc<Icons>,
    rank_icons: [SafeTexture; 8],

    transit: Option<TransitState>,
    charts: Option<Vec<ChartDisplayItem>>,

    /// 只有本地列表允许多选，切到在线页时关掉。
    select_enabled: bool,
    /// 多选模式：点卡片只切换选中，不再打开谱面。
    select_mode: bool,
    /// 选中的本地谱面路径。刷新列表后索引会变，所以按路径记。
    selection: HashSet<String>,
    /// 长按判定：触摸 id、按下的时刻与位置、按中的卡片的本地路径。
    press: Option<(u64, f32, Vec2, String)>,
    /// 长按刚进多选的那一下抬起时不能再翻转一次选中；下一次按下时清掉。
    suppress_tap: bool,

    pub row_num: u32,
    pub row_height: f32,

    pub can_refresh: bool,
}

impl ChartsView {
    pub fn new(icons: Arc<Icons>, rank_icons: [SafeTexture; 8]) -> Self {
        Self {
            scroll: Scroll::new(),
            fader: Fader::new().with_distance(0.12),

            icons,
            rank_icons,


            transit: None,
            charts: None,

            select_enabled: false,
            select_mode: false,
            selection: HashSet::new(),
            press: None,
            suppress_tap: false,

            row_num: 5,
            row_height: 0.24,

            can_refresh: true,
        }
    }

    fn charts_display_range(&self, content_size: (f32, f32)) -> Range<u32> {
        let sy = self.scroll.y_scroller.offset;
        let start_line = (sy / self.row_height) as u32;
        let end_line = ((sy + content_size.1) / self.row_height).ceil() as u32;
        (start_line * self.row_num)..((end_line + 1) * self.row_num)
    }

    pub fn clear(&mut self) {
        self.charts = None;
    }

    pub fn set(&mut self, t: f32, charts: Vec<ChartDisplayItem>) {
        self.charts = Some(charts);
        self.fader.sub(t);
    }

    pub fn reset_scroll(&mut self) {
        self.scroll.y_scroller.offset = 0.;
    }

    pub fn transiting(&self) -> bool {
        self.transit.is_some()
    }

    pub fn on_result(&mut self, t: f32, delete: bool) {
        let transit = self.transit.as_mut().unwrap();
        transit.start_time = t;
        transit.back = true;
        transit.done = false;
        transit.delete = delete;
    }

    pub fn need_update(&self) -> bool {
        NEED_UPDATE.fetch_and(false, Ordering::Relaxed)
    }

    /// 只有本地列表才允许多选；关掉时顺带退出多选、清掉选中项。
    pub fn set_select_enabled(&mut self, enabled: bool) {
        self.select_enabled = enabled;
        if !enabled {
            self.exit_select();
        }
    }

    pub fn selecting(&self) -> bool {
        self.select_mode
    }

    pub fn exit_select(&mut self) {
        self.select_mode = false;
        self.selection.clear();
        self.press = None;
        self.suppress_tap = false;
    }

    /// 本地列表里所有记录的路径（多选的「全选 / 反选」用）。
    fn local_paths(&self) -> Vec<String> {
        self.charts
            .as_ref()
            .map(|charts| charts.iter().filter_map(|it| it.chart.local_path.clone()).collect())
            .unwrap_or_default()
    }

    pub fn select_all(&mut self) {
        self.selection = self.local_paths().into_iter().collect();
    }

    pub fn invert_select(&mut self) {
        let paths = self.local_paths();
        let old = std::mem::take(&mut self.selection);
        self.selection = paths.into_iter().filter(|it| !old.contains(it)).collect();
    }

    /// 删掉选中的所有本地记录。集合式谱面只删这一档，同文件夹的其它难度留着。
    pub fn delete_selected(&mut self) -> Result<()> {
        if self.selection.is_empty() {
            return Ok(());
        }
        let paths = self.selection.iter().cloned().collect::<Vec<_>>();
        let mut err = None;
        for path in &paths {
            if let Err(it) = dir::remove_local_chart(path) {
                if err.is_none() {
                    err = Some(it);
                }
            }
        }
        {
            let data = get_data_mut();
            data.charts.retain(|it| !self.selection.contains(&it.local_path));
        }
        save_data()?;
        self.exit_select();
        NEED_UPDATE.store(true, Ordering::SeqCst);
        match err {
            Some(err) => Err(err),
            None => Ok(()),
        }
    }

    /// 触摸位置落在哪张卡片上（用上一帧画出来的可点区域）。
    fn item_at(&self, pos: Vec2) -> Option<String> {
        self.charts
            .as_ref()?
            .iter()
            .find(|it| it.btn.rect().contains(pos))
            .and_then(|it| it.chart.local_path.clone())
    }

    pub fn touch(&mut self, touch: &Touch, t: f32, rt: f32) -> Result<bool> {
        // 长按判定要在滚动吞掉这次触摸之前记下按下的位置与时刻。
        if self.select_enabled {
            match touch.phase {
                TouchPhase::Started => {
                    self.suppress_tap = false;
                    self.press = self.item_at(touch.position).map(|key| (touch.id, t, touch.position, key));
                }
                TouchPhase::Moved => {
                    if let Some((id, _, pos, _)) = &self.press {
                        if *id == touch.id && pos.distance(touch.position) > LONG_PRESS_DIST {
                            self.press = None;
                        }
                    }
                }
                TouchPhase::Ended | TouchPhase::Cancelled => self.press = None,
                TouchPhase::Stationary => {}
            }
        }
        if self.scroll.touch(touch, t) {
            return Ok(true);
        }
        if self.scroll.contains(touch) {
            if let Some(charts) = &mut self.charts {
                for (id, item) in charts.iter_mut().enumerate() {
                    let chart = &item.chart;
                    if item.btn.touch(touch, t) {
                        button_hit_large();
                        // 多选模式下点卡片只切换选中，不打开谱面。
                        if self.select_mode {
                            // 长按触发多选的那一下抬起时不再翻转选中。
                            if self.suppress_tap {
                                return Ok(true);
                            }
                            if let Some(key) = item.chart.local_path.clone() {
                                if !self.selection.remove(&key) {
                                    self.selection.insert(key);
                                }
                            }
                            return Ok(true);
                        }
                        let handled_by_mp = MP_PANEL.with(|it| {
                            if let Some(panel) = it.borrow_mut().as_mut() {
                                if panel.in_room() {
                                    if let Some(id) = chart.info.id {
                                        panel.select_chart(id);
                                        panel.show(rt);
                                    } else {
                                        use crate::mp::{mtl, L10N_LOCAL};
                                        show_message(mtl!("select-chart-local")).error();
                                    }
                                    return true;
                                }
                            }
                            false
                        });
                        if handled_by_mp {
                            continue;
                        }
                        let download_path = chart.info.id.map(|it| format!("download/{it}"));
                        // 谱面没改过 Mods 时用设置页的「默认 Mods」；速度只在开启「记住谱面速度」时带进来。
                        let (mods, chart_speed) = {
                            let data = get_data();
                            let local = data.charts.iter().find(|it| Some(&it.local_path) == download_path.as_ref());
                            let mods = local.map_or(data.config.mods, |it| {
                                if it.mods_customized {
                                    it.mods
                                } else {
                                    data.config.mods
                                }
                            });
                            let speed = if data.config.remember_chart_speed {
                                local.and_then(|it| it.speed)
                            } else {
                                None
                            };
                            (mods, speed)
                        };
                        let scene = SongScene::new(
                            chart.clone(),
                            None,
                            if let Some(path) = &chart.local_path {
                                Some(path.clone())
                            } else {
                                let path = download_path.clone().unwrap();
                                if Path::new(&format!("{}/{path}", dir::charts()?)).exists() {
                                    Some(path)
                                } else {
                                    None
                                }
                            },
                            Arc::clone(&self.icons),
                            self.rank_icons.clone(),
                            mods,
                            chart_speed,
                        );
                        self.transit = Some(TransitState {
                            id: id as _,
                            chart: chart.clone(),
                            start_time: t,
                            next_scene: Some(NextScene::Overlay(Box::new(scene))),
                            back: false,
                            done: true,
                            delete: false,
                        });
                        return Ok(true);
                    }
                }
            }
        }
        Ok(false)
    }

    pub fn update(&mut self, t: f32) -> Result<bool> {
        let refreshed = self.can_refresh && self.scroll.y_scroller.pulled;
        self.scroll.update(t);
        // 按住够久就进多选：这一帧还按着就说明长按成立（松开时 `touch` 已经把 `press` 清掉了）。
        if let Some((_, start, _, _)) = &self.press {
            if t - *start >= LONG_PRESS_TIME {
                let (_, _, _, key) = self.press.take().unwrap();
                self.select_mode = true;
                self.selection.insert(key);
                // 这一下抬起时由长按负责，不再翻转选中。
                self.suppress_tap = true;
            }
        }
        if let Some(transit) = &mut self.transit {
            transit.chart.illu.settle(t);
            if transit.back {
                if transit.delete {
                    let data = get_data_mut();
                    let item = &self.charts.as_ref().unwrap()[transit.id as usize];
                    match item.chart.local_path.clone() {
                        // 集合式谱面只删这一档：同文件夹的其它难度、曲绘与音乐都留着。
                        Some(path) => {
                            dir::remove_local_chart(&path)?;
                            data.charts.retain(|it| it.local_path != path);
                        }
                        None => {
                            let path = format!("download/{}", item.chart.info.id.unwrap());
                            std::fs::remove_dir_all(format!("{}/{path}", dir::charts()?))?;
                            data.charts.remove(data.find_chart_by_path(path.as_str()).unwrap());
                        }
                    }
                    save_data()?;
                    NEED_UPDATE.store(true, Ordering::SeqCst);
                }
                self.transit = None;
            }
        }

        if let Some(charts) = &mut self.charts {
            for chart in charts {
                chart.chart.illu.settle(t);
            }
        }

        Ok(refreshed)
    }

    pub fn render(&mut self, ui: &mut Ui, r: Rect, alpha: f32, t: f32) {
        let content_size = (r.w, r.h);
        let range = self.charts_display_range(content_size);
        let Some(charts) = &mut self.charts else {
            let ct = r.center();
            ui.loading(ct.x, ct.y, t, theme::with_alpha(theme::TEXT_SECONDARY, alpha), ());
            return;
        };
        if charts.is_empty() {
            return;
        }
        // 多选状态在整段渲染里都要用，先拷出来，免得闭包同时借着 `self.charts`。
        let select_mode = self.select_mode;
        let selection = self.selection.clone();
        ui.scope(|ui| {
            ui.dx(r.x);
            ui.dy(r.y);
            self.scroll.size(content_size);
            self.scroll.render(ui, |ui| {
                if self.can_refresh {
                    ui.text(ttl!("release-to-refresh")).pos(r.w / 2., -0.13).anchor(0.5, 0.).size(0.8).draw();
                }
                let cw = r.w / self.row_num as f32;
                let ch = self.row_height;
                let p = CHART_PADDING;
                let r = Rect::new(p, p, cw - p * 2., ch - p * 2.);
                self.fader.reset();
                self.fader.for_sub(|f| {
                    ui.hgrids(content_size.0, ch, self.row_num, charts.len() as u32, |ui, id| {
                        if !range.contains(&id) {
                            if let Some(item) = charts.get_mut(id as usize) {
                                item.btn.invalidate();
                            }
                            return;
                        }
                        f.render(ui, t, |ui, nc| {
                            let c = Color { a: nc.a * alpha, ..nc };
                            let item = &mut charts[id as usize];
                            item.chart.illu.notify();
                            let (r, path) = item.btn.render_shadow(ui, r, t, c.a, |_| semi_black(c.a));
                            ui.fill_path(&path, item.chart.illu.shading(r.feather(0.01), t, c.a));
                            ui.fill_path(&path, (semi_black(0.4 * c.a), (0., 0.), semi_black(0.8 * c.a), (0., ch)));
                            let info = &item.chart.info;
                            // 左上角曲名、右下角难度文本（标识 + 定数拼出来，深灰底白字）；
                            // 左右各留一点空白，不贴卡片边缘。
                            let px = r.w * 0.035;
                            let size = 0.36 * r.w / cw;
                            let name = elide(ui, &info.name, size, r.w - px * 2.);
                            ui.text(&name)
                                .pos(r.x + px, r.y + 0.012)
                                .anchor(0., 0.)
                                .size(size)
                                .color(c)
                                .draw();
                            let level = info.composed_difficulty();
                            let size = 0.315 * r.w / cw;
                            let level = elide(ui, &level, size, r.w - px * 2.);
                            let mut t = ui
                                .text(&level)
                                .pos(r.right() - px, r.bottom() - 0.012)
                                .anchor(1., 1.)
                                .size(size)
                                .no_baseline()
                                .color(semi_white(c.a));
                            let ms = t.measure();
                            t.ui.fill_rect(ms.nonuniform_feather(0.012, 0.006), Color { r: 0x54 as f32 / 255., g: 0x55 as f32 / 255., b: 0x57 as f32 / 255., a: c.a });
                            t.draw();
                            if let Some(symbol) = item.symbol {
                                // 右上角标（锁 / 云端等）。
                                ui.text(symbol.to_string())
                                    .pos(r.right() - 0.01, r.y + 0.01)
                                    .anchor(1., 0.)
                                    .size(0.48 * r.w / cw)
                                    .color(c)
                                    .draw();
                            }
                            // 多选模式：未选中的压暗，右上角一个方框，选中的方框填强调色、整张卡片再描一圈。
                            if select_mode {
                                let selected = item.chart.local_path.as_ref().is_some_and(|path| selection.contains(path));
                                if !selected {
                                    ui.fill_path(&path, semi_black(0.45 * c.a));
                                }
                                let m = 0.043;
                                let mr = Rect::new(r.right() - m - 0.012, r.y + 0.012, m, m);
                                ui.fill_rect(mr, theme::with_alpha(if selected { theme::ACCENT } else { theme::SURFACE_2 }, c.a));
                                ui.border(mr, 0., c.a);
                                if selected {
                                    ui.outline(r, 0., 0.005, theme::with_alpha(theme::ACCENT, c.a));
                                }
                            }
                        });
                    })
                })
            });
        });
    }

    pub fn render_top(&mut self, _ui: &mut Ui, _t: f32) {}

    pub fn next_scene(&mut self) -> Option<NextScene> {
        if let Some(transit) = &mut self.transit {
            if transit.done {
                return transit.next_scene.take();
            }
        }
        None
    }
}

/// 文本超出卡片宽度就截断并补省略号。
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
