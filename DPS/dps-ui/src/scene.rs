dps::tl_file!("import" itl);

mod chart_order;
pub use chart_order::{ChartOrder, ORDERS};

// 活动场景还没接进选曲流程，整块先留着。
#[allow(dead_code)]
pub(crate) mod event;
pub use event::EventScene;

mod main;
pub use main::{MainScene, BGM_VOLUME_UPDATED, MP_PANEL};

mod song;
pub use song::{Downloading, SongScene, RECORD_ID};

mod profile;
pub use profile::ProfileScene;

mod unlock;
pub use unlock::UnlockScene;

use crate::{client::UserManager, dir, get_data, page::Fader};
use anyhow::{Context, Result};
use dps::{
    ext::{semi_white, RectExt, SafeTexture},
    fs::{self, FileSystem},
    ui::{Dialog, RectButton, Scroll, Ui},
};
use std::{
    cell::RefCell,
    collections::HashMap,
    path::Path,
    sync::{
        atomic::{AtomicBool, Ordering},
        Arc,
    },
};

thread_local! {
    pub static TEX_BACKGROUND: RefCell<Option<SafeTexture>> = RefCell::new(None);
    pub static TEX_BACKGROUND_BLUR: RefCell<Option<SafeTexture>> = RefCell::new(None);
    pub static TEX_ICON_BACK: RefCell<Option<SafeTexture>> = RefCell::new(None);
}

/// 本地谱面记录 → 文件系统。
///
/// 记录名带 `#<难度>` 时（集合式谱面的一档难度），把该难度的信息文件顶成 `:info`，
/// 读谱、封面、音乐就都走同一份信息，不用每个调用点各自区分。
pub fn fs_from_path(path: &str) -> Result<Box<dyn FileSystem + Send + Sync + 'static>> {
    let (folder, diff) = fs::split_local_path(path);
    let inner = if let Some(name) = folder.strip_prefix(':') {
        fs::fs_from_assets(format!("charts/{name}/"))?
    } else {
        fs::fs_from_file(Path::new(&format!("{}/{folder}", dir::charts()?)))?
    };
    let diff = match diff {
        Some(diff) if !folder.starts_with(':') => diff,
        _ => return Ok(inner),
    };
    let name = fs::difficulty_info_name(Some(diff));
    let bytes = std::fs::read(format!("{}/{folder}/{name}", dir::charts()?))
        .with_context(|| itl!("info-fail"))?;
    Ok(Box::new(fs::PatchedFileSystem(inner, HashMap::from([(":info".to_string(), bytes)]))))
}

pub fn confirm_dialog(title: impl Into<String>, content: impl Into<String>, res: Arc<AtomicBool>) {
    Dialog::plain(title.into(), content.into())
        .buttons(vec![ttl!("cancel").into_owned(), ttl!("confirm").into_owned()])
        .listener(move |id| {
            if id == 1 {
                res.store(true, Ordering::SeqCst);
            }
        })
        .show();
}

#[inline]
pub fn confirm_delete(res: Arc<AtomicBool>) {
    confirm_dialog(ttl!("del-confirm"), ttl!("del-confirm-content"), res)
}


pub struct LdbDisplayItem<'a> {
    pub player_id: i32,
    pub rank: u32,
    pub score: String,
    pub alt: Option<String>,
    pub btn: &'a mut RectButton,
}

pub fn render_ldb<'a>(
    ui: &mut Ui,
    title: &str,
    w: f32,
    rt: f32,
    scroll: &mut Scroll,
    fader: &mut Fader,
    icon_user: &SafeTexture,
    iter: Option<impl Iterator<Item = LdbDisplayItem<'a>>>,
) {
    use macroquad::prelude::*;

    let pad = 0.03;
    let width = w - pad;
    ui.dy(0.03);
    let r = ui.text(title).size(0.8).draw();
    ui.dy(r.h + 0.03);
    let sh = ui.top * 2. - r.h - 0.08;
    let Some(iter) = iter else {
        ui.loading(width / 2., sh / 2., rt, WHITE, ());
        return;
    };
    scroll.size((width, sh));
    scroll.render(ui, |ui| {
        ui.text(ttl!("release-to-refresh"))
            .pos(width / 2., -0.13)
            .anchor(0.5, 0.)
            .size(0.8)
            .draw();
        let s = 0.14;
        let mut h = 0.;
        ui.dx(0.02);
        fader.reset();
        let me = get_data().me.as_ref().map(|it| it.id);
        fader.for_sub(|f| {
            for item in iter {
                f.render(ui, rt, |ui, c| {
                    if me == Some(item.player_id) {
                        ui.fill_rect(Rect::new(-0.02, 0., width, s).feather(-0.01), Color { a: c.a, ..ui.background() });
                    }
                    let r = s / 2. - 0.02;
                    ui.text(format!("#{}", item.rank))
                        .pos((0.18 - r) / 2., s / 2.)
                        .anchor(0.5, 0.5)
                        .no_baseline()
                        .size(0.52)
                        .color(c)
                        .draw();
                    let ct = (0.18, s / 2.);
                    ui.avatar(ct.0, ct.1, r, c, rt, UserManager::opt_avatar(item.player_id, icon_user));
                    item.btn.set(ui, Rect::new(ct.0 - r, ct.1 - r, r * 2., r * 2.));
                    let mut rt = width - 0.04;
                    if let Some(alt) = item.alt {
                        let r = ui
                            .text(alt)
                            .pos(rt, s / 2.)
                            .anchor(1., 0.5)
                            .no_baseline()
                            .size(0.4)
                            .color(semi_white(c.a * 0.6))
                            .draw();
                        rt -= r.w + 0.01;
                    } else {
                        rt -= 0.01;
                    }
                    let r = ui
                        .text(item.score)
                        .pos(rt, s / 2.)
                        .anchor(1., 0.5)
                        .no_baseline()
                        .size(0.6)
                        .color(c)
                        .draw();
                    rt -= r.w + 0.03;
                    let lt = 0.24;
                    if let Some((name, color)) = UserManager::name_and_color(item.player_id) {
                        ui.text(name)
                            .pos(lt, s / 2.)
                            .anchor(0., 0.5)
                            .no_baseline()
                            .max_width(rt - lt - 0.01)
                            .size(0.5)
                            .color(Color { a: c.a, ..color })
                            .draw();
                    }
                });
                ui.dy(s);
                h += s;
            }
        });
        (width, h)
    });
}
