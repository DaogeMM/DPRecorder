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

    pub fn touch(&mut self, touch: &Touch, t: f32, rt: f32) -> Result<bool> {
        if self.scroll.touch(touch, t) {
            return Ok(true);
        }
        if self.scroll.contains(touch) {
            if let Some(charts) = &mut self.charts {
                for (id, item) in charts.iter_mut().enumerate() {
                    let chart = &item.chart;
                    if item.btn.touch(touch, t) {
                        button_hit_large();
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
        if let Some(transit) = &mut self.transit {
            transit.chart.illu.settle(t);
            if transit.back {
                if transit.delete {
                    let data = get_data_mut();
                    let item = &self.charts.as_ref().unwrap()[transit.id as usize];
                    let path = if let Some(path) = &item.chart.local_path {
                        path.clone()
                    } else {
                        format!("download/{}", item.chart.info.id.unwrap())
                    };
                    std::fs::remove_dir_all(format!("{}/{path}", dir::charts()?))?;
                    data.charts.remove(data.find_chart_by_path(path.as_str()).unwrap());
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
