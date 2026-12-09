dps::tl_file!("respack");

use super::{Page, SharedState};
use crate::{
    dir, get_data, get_data_mut,
    icons::Icons,
    save_data,
    scene::{confirm_delete, MainScene},
};
use anyhow::Result;
use dps::{
    core::{NoteStyle, ParticleEmitter, ResPackInfo, ResourcePack},
    ext::{create_audio_manger, poll_future, LocalTask, RectExt, SafeTexture, ScaleType},
    scene::{request_file, show_error, show_message},
    ui::{theme, DRectButton, Dialog, Scroll, Ui},
};
use macroquad::prelude::*;
use sasa::{AudioManager, PlaySfxParams, Sfx};
use std::{
    fs::File,
    path::{Path, PathBuf},
    sync::{
        atomic::{AtomicBool, Ordering},
        Arc,
    },
};

fn build_emitter(pack: &ResourcePack) -> ParticleEmitter {
    ParticleEmitter::new(pack, get_data().config.note_scale * 0.6, None)
}

pub struct ResPackItem {
    path: Option<PathBuf>,
    name: String,
    btn: DRectButton,

    loaded: Option<ResourcePack>,
    load_task: LocalTask<Result<ResourcePack>>,
}

impl ResPackItem {
    pub fn new(path: Option<PathBuf>, name: String) -> Self {
        Self {
            path,
            name,
            btn: DRectButton::new().with_radius(0.0).with_elevation(-0.04),

            loaded: None,
            load_task: None,
        }
    }

    fn load(&mut self) {
        if self.load_task.is_some() {}
        if let Some(loaded) = self.loaded.take() {
            self.load_task = Some(Box::pin(async move { Ok(loaded) }));
        } else {
            self.load_task = Some(Box::pin(ResourcePack::from_path(self.path.clone())));
        }
    }
}

pub struct ResPackPage {
    audio: AudioManager,
    items: Vec<ResPackItem>,
    import_btn: DRectButton,
    btns_scroll: Scroll,
    index: usize,

    icons: Arc<Icons>,

    info_btn: DRectButton,
    delete_btn: DRectButton,

    should_delete: Arc<AtomicBool>,

    emitter: Option<ParticleEmitter>,
    sfxs: Option<[Sfx; 3]>,
    last_round: u32,
}

impl ResPackPage {
    pub fn new(icons: Arc<Icons>) -> Result<Self> {
        MainScene::take_imported_respack();
        let dir = dir::respacks()?;
        let mut items = vec![ResPackItem::new(None, tl!("default").into_owned())];
        for path in &get_data().respacks {
            let p = format!("{dir}/{path}");
            let p = Path::new(&p);
            if !p.is_dir() {
                continue;
            }
            let info: ResPackInfo = serde_yaml::from_reader(File::open(p.join("info.yml"))?)?;
            items.push(ResPackItem::new(Some(p.to_owned()), info.name));
        }
        let index = get_data().respack_id;
        items[index].load();
        let delete_btn = DRectButton::new().with_delta(-0.004).with_elevation(0.);
        Ok(Self {
            audio: create_audio_manger(&get_data().config)?,
            items,
            import_btn: DRectButton::new().with_radius(0.0).with_elevation(-0.04),
            btns_scroll: Scroll::new(),
            index,

            icons,

            info_btn: delete_btn.clone(),
            delete_btn,

            should_delete: Arc::new(AtomicBool::default()),

            emitter: None,
            sfxs: None,
            last_round: u32::MAX,
        })
    }
}

impl Page for ResPackPage {
    fn label(&self) -> std::borrow::Cow<'static, str> {
        "RESPACK".into()
    }

    fn touch(&mut self, touch: &Touch, s: &mut SharedState) -> Result<bool> {
        let t = s.t;
        if self.btns_scroll.touch(touch, t) {
            return Ok(true);
        }
        if self.import_btn.touch(touch, t) {
            request_file("_import_respack");
            return Ok(true);
        }
        if self.items[self.index].load_task.is_none() {
            for (index, item) in self.items.iter_mut().enumerate() {
                if item.btn.touch(touch, t) {
                    self.index = index;
                    get_data_mut().respack_id = index;
                    save_data()?;
                    item.load();
                    return Ok(true);
                }
            }
        }
        if self.info_btn.touch(touch, t) {
            let item = &self.items[self.index];
            let info = &item.loaded.as_ref().unwrap().info;
            Dialog::plain(
                tl!("info"),
                tl!("info-content", "name" => item.name.clone(), "author" => info.author.clone(), "desc" => info.description.clone()),
            )
            .show();
            return Ok(true);
        }
        if self.delete_btn.touch(touch, t) {
            if self.index == 0 {
                show_message(tl!("cant-delete-builtin")).error();
                return Ok(true);
            }
            confirm_delete(self.should_delete.clone());
            return Ok(true);
        }
        Ok(false)
    }

    fn update(&mut self, s: &mut SharedState) -> Result<()> {
        let t = s.t;
        self.btns_scroll.update(t);
        let item = &mut self.items[self.index];
        if let Some(task) = &mut item.load_task {
            if let Some(res) = poll_future(task.as_mut()) {
                match res {
                    Err(err) => {
                        show_error(err.context(tl!("load-failed")));
                    }
                    Ok(val) => {
                        self.emitter = Some(build_emitter(&val));
                        self.sfxs = Some([
                            self.audio.create_sfx(val.sfx_click.clone(), None)?,
                            self.audio.create_sfx(val.sfx_drag.clone(), None)?,
                            self.audio.create_sfx(val.sfx_flick.clone(), None)?,
                        ]);
                        item.loaded = Some(val);
                    }
                }
                item.load_task = None;
            }
        }
        if self.should_delete.fetch_and(false, Ordering::Relaxed) {
            std::fs::remove_dir_all(self.items[self.index].path.as_ref().unwrap())?;
            self.items.remove(self.index);
            get_data_mut().respacks.remove(self.index - 1);
            self.index -= 1;
            get_data_mut().respack_id = self.index;
            save_data()?;
            self.items[self.index].load();
            show_message(tl!("deleted")).ok();
        }
        if let Some(item) = MainScene::take_imported_respack() {
            self.items.push(item);
        }
        Ok(())
    }

    fn render(&mut self, ui: &mut Ui, s: &mut SharedState) -> Result<()> {
        let t = s.t;
        let cr = ui.content_rect();
        // 名称栏贴住左侧导航栏，右侧预览占满剩下的宽度。
        let wl = 0.26;
        let r = Rect::new(cr.x, cr.y, wl, cr.h);
        let px = r.right();
        // 预览内容按剩余宽度居中，别全挤在最左边。
        let ox = px + ((cr.right() - px - 1.16) * 0.5).max(0.03);
        s.render_fader(ui, |ui, c| {
            // 左右两块并成一张卡片，用一条分隔线断开：原来的两面板之间有一道空隙。
            ui.panel(Rect::new(r.x, cr.y, 1. - r.x, cr.h), theme::RADIUS_MD, c.a);
            ui.fill_rect(Rect::new(px - theme::HAIRLINE * 0.5, cr.y, theme::HAIRLINE, cr.h), theme::with_alpha(theme::BORDER_1, c.a));
            let pad = 0.02;
            self.btns_scroll.size((r.w, r.h - pad));
            ui.dx(r.x);
            ui.dy(r.y + pad);
            self.btns_scroll.render(ui, |ui| {
                let w = r.w - pad * 2.;
                let mut h = 0.;
                let r = Rect::new(pad, 0., r.w - pad * 2., 0.05);
                for (index, item) in self.items.iter_mut().enumerate() {
                    item.btn.render_text(ui, r, t, c.a, &item.name, 0.35, index == self.index);
                    ui.dy(r.h + pad);
                    h += r.h + pad;
                }
                self.import_btn.render_text(ui, r, t, c.a, "+", 0.4, false);
                ui.dy(r.h + pad);
                h += r.h + pad;
                (w, h)
            });
        });
        s.render_fader(ui, |ui, c| {
            let item = &self.items[self.index];
            if let Some(res_pack) = &item.loaded {
                let width = 0.15;
                let mut r = Rect::new(ox + 0.02, cr.y + 0.1, width, 0.);
                let mut draw = |mut r: Rect, tex: Texture2D, mh: Texture2D| {
                    let y = r.y;
                    r.h = tex.height() / tex.width() * r.w;
                    r.y = y - r.h / 2.;
                    ui.fill_rect(r, (tex, r, ScaleType::Fit, c));
                    r.x += r.w * 1.8;
                    r.w *= mh.width() / tex.width();
                    r.x -= r.w / 2.;
                    r.h = mh.height() / mh.width() * r.w;
                    r.y = y - r.h / 2.;
                    ui.fill_rect(r, (mh, r, ScaleType::Fit, c));
                };
                let sp = (cr.h - 0.4) / 2.;
                draw(r, *res_pack.note_style.click, *res_pack.note_style_mh.click);
                r.y += sp;
                draw(r, *res_pack.note_style.drag, *res_pack.note_style_mh.drag);
                r.y += sp;
                draw(r, *res_pack.note_style.flick, *res_pack.note_style_mh.flick);
                let mut r = Rect::new(ox + 0.46, cr.y + 0.1, width, cr.h - 0.38);
                let draw = |mut r: Rect, style: &NoteStyle, width: f32| {
                    let conv = |r: Rect, tex: &SafeTexture| Rect::new(r.x * tex.width(), r.y * tex.height(), r.w * tex.width(), r.h * tex.height());
                    let tr = conv(style.hold_tail_rect(), &style.hold);
                    let factor = if res_pack.info.hold_compact { 0.5 } else { 1. };
                    let h = tr.h / tr.w * width;
                    let r2 = Rect::new(r.x, r.y - h * factor, width, h);
                    let r2 = ui.rect_to_global(r2);
                    draw_texture_ex(
                        *style.hold,
                        r2.x,
                        r2.y,
                        c,
                        DrawTextureParams {
                            source: Some(tr),
                            dest_size: Some(vec2(r2.w, r2.h)),
                            ..Default::default()
                        },
                    );
                    let tr = conv(style.hold_head_rect(), &style.hold);
                    let h = tr.h / tr.w * width;
                    let r2 = Rect::new(r.x, r.bottom() - h * (1. - factor), width, h);
                    let r2 = ui.rect_to_global(r2);
                    draw_texture_ex(
                        *style.hold,
                        r2.x,
                        r2.y,
                        c,
                        DrawTextureParams {
                            source: Some(tr),
                            dest_size: Some(vec2(r2.w, r2.h)),
                            ..Default::default()
                        },
                    );
                    r.w = width;
                    let r2 = ui.rect_to_global(r);
                    draw_texture_ex(
                        if res_pack.info.hold_repeat {
                            **style.hold_body.as_ref().unwrap()
                        } else {
                            *style.hold
                        },
                        r2.x,
                        r2.y,
                        c,
                        DrawTextureParams {
                            source: Some({
                                if res_pack.info.hold_repeat {
                                    let hold_body = style.hold_body.as_ref().unwrap();
                                    let w = hold_body.width();
                                    Rect::new(0., 0., w, r2.h / width / 2. * w)
                                } else {
                                    conv(style.hold_body_rect(), &style.hold)
                                }
                            }),
                            dest_size: Some(vec2(r2.w, r2.h)),
                            ..Default::default()
                        },
                    )
                };
                draw(r, &res_pack.note_style, width);
                r.x += width + 0.08;
                draw(r, &res_pack.note_style_mh, width * res_pack.note_style_mh.hold.width() / res_pack.note_style.hold.width());
                let x = ox + 0.02;
                if let Some(emitter) = &mut self.emitter {
                    emitter.draw(get_frame_time());
                };

                let inter = 1.5;
                let rnd = t.div_euclid(inter);
                let irnd = rnd as u32;
                let tex = match irnd % 3 {
                    0 => *res_pack.note_style.click,
                    1 => *res_pack.note_style.drag,
                    2 => *res_pack.note_style.flick,
                    _ => unreachable!(),
                };
                let st = r.y + 0.06;
                let cx = ox + 1.01;
                let line = 0.12;
                let p = (t - inter * rnd) / 0.9;
                let mut line_color = if irnd % 2 == 0 {
                    res_pack.info.line_perfect()
                } else {
                    res_pack.info.line_good()
                };
                line_color.a *= c.a;
                let mut fx_color = if irnd % 2 == 0 {
                    res_pack.info.fx_perfect()
                } else {
                    res_pack.info.fx_good()
                };
                fx_color.a *= c.a;
                ui.fill_rect(Rect::new(cx - 0.15, line - 0.00375, 0.30, 0.0075), line_color);
                if p <= 1. {
                    let y = st + (line - st) * p;
                    let h = tex.height() / tex.width() * width;
                    let r = Rect::new(cx - width / 2., y - h / 2., width, h);
                    ui.fill_rect(r, (tex, r, ScaleType::Fit, c));
                } else if irnd != self.last_round {
                    if let Some(emitter) = &mut self.emitter {
                        emitter.emit_at(vec2(cx, line), 0., fx_color);
                    }
                    if let Some(sfxs) = &mut self.sfxs {
                        let _ = sfxs[(irnd % 3) as usize].play(PlaySfxParams::default());
                    }
                    self.last_round = irnd;
                }
                ui.text(&item.name)
                    .pos(x, cr.bottom() - 0.04)
                    .anchor(0., 1.)
                    .max_width(cr.right() - x - 0.05)
                    .size(0.95)
                    .draw();
            } else {
                let ct = cr.center();
                ui.loading(ct.x, ct.y, t, c, ());
            }
            let s = 0.06;
            let mut tr = Rect::new(cr.right() - 0.024 - s, cr.bottom() - 0.024 - s, s, s);
            let (r, _) = self
                .delete_btn
                .render_shadow(ui, tr, t, c.a, |_| theme::with_alpha(theme::SURFACE_2, c.a));
            ui.border(r, theme::RADIUS_MD, c.a);
            let r = r.feather(-0.012);
            ui.fill_rect(r, (*self.icons.delete, r, ScaleType::Fit, c));
            if item.loaded.is_some() {
                tr.x -= tr.w + 0.012;
                let (r, _) = self.info_btn.render_shadow(ui, tr, t, c.a, |_| theme::with_alpha(theme::SURFACE_2, c.a));
                ui.border(r, theme::RADIUS_MD, c.a);
                let r = r.feather(-0.014);
                ui.fill_rect(r, (*self.icons.info, r, ScaleType::Fit, c));
            }
        });
        Ok(())
    }
}
