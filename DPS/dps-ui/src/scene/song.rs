dps::tl_file!("song");

use super::{confirm_delete, confirm_dialog, fs_from_path, render_ldb, LdbDisplayItem, ProfileScene};
use crate::{
    charts_view::NEED_UPDATE, client::{CLIENT_TOKEN, Chart, Client, Permissions, Ptr, Record, UserManager, basic_client_builder, recv_raw}, data::{BriefChartInfo, LocalChart}, dir, get_data, get_data_mut, icons::Icons, page::{illustration_task, ChartItem, Fader, Illustration, SFader, thumbnail_path}, rate::RateDialog, save_data, scene::UnlockScene, tags::TagsDialog
};
use ::rand::{rng, Rng};
use anyhow::{anyhow, bail, Context, Result};
use chrono::{DateTime, Utc};
use futures_util::StreamExt;
use macroquad::prelude::*;
use phira_mp_common::{ClientCommand, CompactPos, JudgeEvent, TouchFrame};
use dps::{
    config::Mods,
    core::Tweenable,
    ext::{JoinToString, LocalTask, RectExt, SafeTexture, ScaleType, poll_future, semi_black, semi_white, unzip_into},
    fs,
    info::ChartInfo,
    judge::{Judge, icon_index},
    scene::{
        BasicPlayer, GameMode, LoadingScene, LocalSceneTask, NextScene, RecordUpdateState, Scene, SimpleRecord, UpdateFn, UploadFn, request_input, return_input, show_error, show_message, take_input
    },
    task::Task,
    time::TimeManager,
    ui::{ChartInfoEdit, DRectButton, Dialog, LoadingParams, RectButton, Scroll, UI_AUDIO, Ui, button_hit, render_chart_info},
};
use reqwest::Method;
use sasa::{AudioClip, Frame, Music, MusicParams};
use serde::{Deserialize, Serialize};
use serde_json::json;
use std::{
    any::Any,
    borrow::Cow,
    collections::{hash_map, HashMap, VecDeque},
    fs::File,
    io::{Cursor, Write},
    path::Path,
    sync::{
        atomic::{AtomicBool, AtomicI32, Ordering},
        Arc, Mutex, Weak,
    },
    thread_local,
};
use tokio::{net::TcpStream, sync::Notify};
use tracing::warn;
use uuid::Uuid;
use walkdir::WalkDir;
use zip::{write::FileOptions, CompressionMethod, ZipWriter};

const FADE_IN_TIME: f32 = 0.3;
const EDIT_TRANSIT: f32 = 0.32;

static CONFIRM_UPLOAD: AtomicBool = AtomicBool::new(false);
pub static RECORD_ID: AtomicI32 = AtomicI32::new(-1);

fn create_music(clip: AudioClip) -> Result<Music> {
    let mut music = UI_AUDIO.with(|it| {
        it.borrow_mut().create_music(
            clip,
            MusicParams {
                amplifier: 0.7,
                loop_mix_time: 0.,
                ..Default::default()
            },
        )
    })?;
    music.play()?;
    Ok(music)
}

fn with_effects((mut frames, sample_rate): (Vec<Frame>, u32), range: Option<(f64, f64)>) -> Result<AudioClip> {
    if let Some((begin, end)) = range {
        frames.drain(((end * sample_rate as f64) as usize).min(frames.len())..);
        frames.drain(..((begin * sample_rate as f64) as usize));
    }
    let len = (0.8 * sample_rate as f64) as usize;
    let len = len.min(frames.len() / 2);
    for (i, frame) in frames[..len].iter_mut().enumerate() {
        let s = i as f32 / len as f32;
        frame.0 *= s;
        frame.1 *= s;
    }
    let st = frames.len() - len;
    for (i, frame) in frames[st..].iter_mut().rev().enumerate() {
        let s = i as f32 / len as f32;
        frame.0 *= s;
        frame.1 *= s;
    }
    Ok(AudioClip::from_raw(frames, sample_rate))
}

pub struct Downloading {
    info: BriefChartInfo,
    local_path: Option<String>,
    loading_last: f32,
    cancel_download_btn: DRectButton,
    status: Arc<Mutex<Cow<'static, str>>>,
    prog: Arc<Mutex<Option<f32>>>,
    task: Task<Result<LocalChart>>,
}

impl Downloading {
    pub fn touch(&mut self, touch: &Touch, t: f32) -> bool {
        self.cancel_download_btn.touch(touch, t)
    }

    pub fn render(&mut self, ui: &mut Ui, t: f32) {
        ui.fill_rect(ui.screen_rect(), semi_black(0.6));
        ui.loading(0., -0.06, t, WHITE, (*self.prog.lock().unwrap(), &mut self.loading_last));
        ui.text(self.status.lock().unwrap().clone())
            .pos(0., 0.02)
            .anchor(0.5, 0.)
            .size(0.6)
            .draw();
        let size = 0.7;
        let r = ui.text(tl!("dl-cancel")).pos(0., 0.12).anchor(0.5, 0.).size(size).measure().feather(0.02);
        self.cancel_download_btn.render_text(ui, r, t, 1., tl!("dl-cancel"), 0.6, true);
    }

    pub fn check(&mut self) -> Result<Option<bool>> {
        if let Some(res) = self.task.take() {
            match res {
                Err(err) => {
                    let path = format!("{}/{}", dir::downloaded_charts()?, self.info.id.unwrap());
                    let path = Path::new(&path);
                    if path.exists() {
                        std::fs::remove_dir_all(path)?;
                    }
                    show_error(err.context(tl!("dl-failed")));
                    Ok(Some(false))
                }
                Ok(chart) => {
                    self.info = chart.info.clone();
                    if let Some(local_path) = &self.local_path {
                        // update
                        SongScene::global_update_chart_info(local_path, self.info.clone())?;
                    } else {
                        NEED_UPDATE.store(true, Ordering::Relaxed);
                        self.local_path = Some(chart.local_path.clone());
                        get_data_mut().charts.push(chart);
                    }
                    save_data()?;
                    show_message(tl!("dl-success")).ok();
                    Ok(Some(true))
                }
            }
        } else {
            Ok(None)
        }
    }
}

enum SideContent {
    Edit,
    Leaderboard,
    Info,
    Mods,
}

impl SideContent {
    fn width(&self) -> f32 {
        match self {
            Self::Edit => 0.84,
            Self::Leaderboard => 0.94,
            Self::Info => 0.75,
            Self::Mods => 0.8,
        }
    }
}

#[derive(Deserialize)]
struct StableR {
    status: i8,
}

#[derive(Deserialize)]
struct LdbItem {
    #[serde(flatten)]
    pub inner: Record,
    pub rank: u32,
    #[serde(skip, default)]
    pub btn: RectButton,
}

pub struct SongScene {
    illu: Illustration,

    first_in: bool,

    back_btn: RectButton,
    play_btn: DRectButton,

    icons: Arc<Icons>,

    next_scene: Option<NextScene>,

    preview: Option<Music>,
    preview_task: Option<Task<Result<AudioClip>>>,

    load_task: Option<Task<Result<Option<Arc<Chart>>>>>,
    entity: Option<Chart>,
    info: BriefChartInfo,
    local_path: Option<String>,

    downloading: Option<Downloading>,
    loading_last: f32,

    rank_icons: [SafeTexture; 8],
    record: Option<SimpleRecord>,

    fetch_best_task: Option<Task<Result<SimpleRecord>>>,

    /// 右上角那一排菜单按钮里点中的项（`menu_options` 里的 id），下一帧 `update` 执行。
    menu_click: Option<&'static str>,
    should_delete: Arc<AtomicBool>,
    menu_options: Vec<&'static str>,
    /// 菜单项的点击区域，与 `menu_options` 一一对应；图标按钮靠它判点击。
    menu_btns: Vec<(&'static str, RectButton)>,

    info_edit: Option<ChartInfoEdit>,
    edit_btn: RectButton,
    edit_scroll: Scroll,

    mods: Mods,
    /// 这张谱面记住的速度（「记住谱面速度」关掉时恒为 `None`，见 `charts_view`）。
    speed: Option<f32>,
    mod_btn: RectButton,
    mod_scroll: Scroll,
    mod_btns: Vec<(DRectButton, bool)>,

    side_content: SideContent,
    side_enter_time: f32,

    save_task: Option<Task<Result<(ChartInfo, AudioClip)>>>,
    upload_task: Option<Task<Result<BriefChartInfo>>>,

    ldb: Option<(Option<u32>, Vec<LdbItem>)>,
    ldb_task: Option<Task<Result<Vec<LdbItem>>>>,
    ldb_btn: RectButton,
    ldb_scroll: Scroll,
    ldb_fader: Fader,
    ldb_type_btn: DRectButton,
    ldb_std: bool,

    info_btn: RectButton,
    info_scroll: Scroll,

    review_task: Option<Task<Result<String>>>,
    chart_should_delete: Arc<AtomicBool>,

    edit_tags_task: Option<Task<Result<()>>>,
    tags: TagsDialog,

    rate_dialog: RateDialog,
    rate_task: Option<Task<Result<()>>>,

    should_update: Arc<AtomicBool>,

    my_rating_task: Option<Task<Result<i16>>>,
    my_rate_score: Option<i16>,

    stabilize_task: Option<Task<Result<()>>>,
    should_stabilize: Arc<AtomicBool>,

    scene_task: LocalTask<Result<NextScene>>,

    uploader_btn: RectButton,

    sf: SFader,
}

impl SongScene {
    pub fn new(
        mut chart: ChartItem,
        local_illu: Option<Illustration>,
        local_path: Option<String>,
        icons: Arc<Icons>,
        rank_icons: [SafeTexture; 8],
        mods: Mods,
        speed: Option<f32>,
    ) -> Self {
        if let Some(path) = &local_path {
            if let Some(id) = path.strip_prefix("download/") {
                chart.info.id = Some(id.parse().unwrap());
            }
        }
        // 列表项里的封面是 347x200 缩略图（铺满整屏会糊），详情页按原图重新加载一次；
        // 有本地谱面文件时优先读本地，下载过的谱面不必再走网络。
        let illu = if let Some(illu) = local_illu {
            illu
        } else {
            let notify = Arc::new(Notify::new());
            let task = if let Some(path) = &local_path {
                Some(illustration_task(Arc::clone(&notify), path.clone(), true))
            } else if let Some(id) = chart.info.id {
                Some(Task::new({
                    let notify = Arc::clone(&notify);
                    async move {
                        notify.notified().await;
                        let chart = Ptr::<Chart>::new(id).load().await?;
                        let image = chart.illustration.load_image().await?;
                        Ok((image, None))
                    }
                }))
            } else {
                None
            };
            // 场景不会自己发通知，这里直接放行，进页面就开始加载原图。
            notify.notify_one();
            Illustration {
                texture: chart.illu.texture.clone(),
                notify,
                task,
                loaded: Arc::default(),
                load_time: f32::NAN,
            }
        };
        let record = get_data()
            .charts
            .iter()
            .find(|it| Some(&it.local_path) == local_path.as_ref())
            .and_then(|it| it.record.clone());
        // 联网功能暂时关掉：不去拉线上最佳成绩。
        let fetch_best_task = if crate::ONLINE && get_data().me.is_some() {
            chart.info.id.map(|id| Task::new(Client::best_record(id)))
        } else {
            None
        };
        let id = chart.info.id;
        let offline_mode = get_data().config.offline_mode;
        let icon_star = icons.star.clone();
        Self {
            illu,

            first_in: true,

            back_btn: RectButton::new(),
            play_btn: DRectButton::new(),

            icons,

            next_scene: None,

            preview: None,
            preview_task: Some(Task::new({
                let local_path = local_path.clone();
                async move {
                    if let Some(path) = local_path {
                        let mut fs = fs_from_path(&path)?;
                        let info = fs::load_info(fs.as_mut()).await?;
                        with_effects(
                            AudioClip::decode(fs.load_file(&info.music).await?)?,
                            Some((info.preview_start, info.preview_end.unwrap_or(info.preview_start + 15.))),
                        )
                    } else {
                        let chart = Ptr::<Chart>::new(id.unwrap()).fetch().await?;
                        with_effects(AudioClip::decode(chart.preview.fetch().await?.to_vec())?, None)
                    }
                }
            })),

            load_task: if offline_mode || !crate::ONLINE {
                None
            } else {
                id.map(|it| Task::new(async move { Ptr::new(it).fetch_opt().await }))
            },
            entity: None,
            info: chart.info,
            local_path,

            downloading: None,
            loading_last: 0.,

            rank_icons,
            record,

            fetch_best_task,

            menu_click: None,
            should_delete: Arc::new(AtomicBool::default()),
            menu_options: Vec::new(),
            menu_btns: Vec::new(),

            info_edit: None,
            edit_btn: RectButton::new(),
            edit_scroll: Scroll::new(),

            mods,
            speed,
            mod_btn: RectButton::new(),
            mod_scroll: Scroll::new(),
            mod_btns: Vec::new(),

            side_content: SideContent::Edit,
            side_enter_time: f32::INFINITY,

            save_task: None,
            upload_task: None,

            ldb: None,
            ldb_task: None,
            ldb_btn: RectButton::new(),
            ldb_scroll: Scroll::new(),
            ldb_fader: Fader::new().with_distance(0.12),
            ldb_type_btn: DRectButton::new(),
            ldb_std: false,

            info_btn: RectButton::new(),
            info_scroll: Scroll::new(),

            review_task: None,
            chart_should_delete: Arc::default(),

            edit_tags_task: None,
            tags: TagsDialog::new(false),

            rate_dialog: RateDialog::new(icon_star, false),
            rate_task: None,

            should_update: Arc::default(),

            my_rating_task: if offline_mode {
                None
            } else {
                id.map(|id| {
                    Task::new(async move {
                        #[derive(Deserialize)]
                        struct Resp {
                            score: i16,
                        }
                        let resp: Resp = recv_raw(Client::get(format!("/chart/{id}/rate"))).await?.json().await?;
                        Ok(resp.score)
                    })
                })
            },
            my_rate_score: None,

            stabilize_task: None,
            should_stabilize: Arc::default(),

            scene_task: None,

            uploader_btn: RectButton::new(),

            sf: SFader::new(),
        }
    }

    fn start_download(&mut self) -> Result<()> {
        let chart = self.info.clone();
        let Some(entity) = self.entity.clone() else {
            show_error(anyhow!(tl!("no-chart-for-download")));
            return Ok(());
        };
        self.loading_last = 0.;
        self.downloading = Some(Self::global_start_download(chart, entity, self.local_path.clone())?);
        Ok(())
    }

    pub fn global_start_download(chart: BriefChartInfo, entity: Chart, local_path: Option<String>) -> Result<Downloading> {
        let progress = Arc::new(Mutex::new(None));
        let prog_wk = Arc::downgrade(&progress);
        let status = Arc::new(Mutex::new(tl!("dl-status-fetch")));
        let status_shared = Arc::clone(&status);
        Ok(Downloading {
            info: chart.clone(),
            local_path,
            loading_last: 0.,
            cancel_download_btn: DRectButton::new(),
            prog: progress,
            status: status_shared,
            task: Task::new({
                let path = format!("{}/{}", dir::downloaded_charts()?, Uuid::new_v4());
                async move {
                    let path = std::path::Path::new(&path);
                    tokio::fs::create_dir(path).await?;
                    let dir = dps::dir::Dir::new(path)?;

                    let chart = chart;
                    async fn download(mut file: impl Write, url: &str, prog_wk: &Weak<Mutex<Option<f32>>>) -> Result<()> {
                        let Some(prog) = prog_wk.upgrade() else { return Ok(()) };
                        *prog.lock().unwrap() = None;
                        let req = basic_client_builder().build().unwrap().get(url);
                        let req = if let Some(token) = CLIENT_TOKEN.load().as_ref() {
                            req.header("Authorization", format!("Bearer {token}"))
                        } else {
                            req
                        };
                        let res = req.send().await.with_context(|| tl!("request-failed"))?.error_for_status()?;
                        let size = res.content_length();
                        let mut stream = res.bytes_stream();
                        let mut count = 0;
                        while let Some(chunk) = stream.next().await {
                            let chunk = chunk?;
                            file.write_all(&chunk)?;
                            count += chunk.len() as u64;
                            if let Some(size) = size {
                                *prog.lock().unwrap() = Some(count.min(size) as f32 / size as f32);
                            }
                            if prog_wk.strong_count() == 1 {
                                // cancelled
                                break;
                            }
                        }
                        Ok(())
                    }

                    *status.lock().unwrap() = tl!("dl-status-chart");
                    let mut bytes = Vec::new();
                    download(Cursor::new(&mut bytes), &entity.file.url, &prog_wk).await?;
                    *status.lock().unwrap() = tl!("dl-status-extract");
                    if prog_wk.strong_count() != 0 {
                        unzip_into(Cursor::new(bytes), &dir, false)?;
                    }
                    *status.lock().unwrap() = tl!("dl-status-saving");
                    if let Some(prog) = prog_wk.upgrade() {
                        *prog.lock().unwrap() = None;
                    }
                    let mut info: ChartInfo = serde_yaml::from_reader(dir.open("info.yml")?)?;
                    info.id = Some(entity.id);
                    info.created = Some(entity.created);
                    info.updated = Some(entity.updated);
                    info.chart_updated = Some(entity.chart_updated);
                    info.uploader = Some(entity.uploader.id);
                    serde_yaml::to_writer(dir.create("info.yml")?, &info)?;

                    if prog_wk.strong_count() == 0 {
                        // cancelled
                        drop(dir);
                        tokio::fs::remove_dir_all(&path).await?;
                    }

                    let local_path = format!("download/{}", chart.id.unwrap());
                    let to_path = format!("{}/{local_path}", dir::charts()?);
                    let to_path = Path::new(&to_path);
                    if to_path.exists() {
                        if to_path.is_file() {
                            tokio::fs::remove_file(to_path).await?;
                        } else {
                            tokio::fs::remove_dir_all(to_path).await?;
                        }
                    }
                    tokio::fs::rename(path, to_path).await?;

                    Ok(LocalChart {
                        info: entity.to_info(),
                        local_path,
                        added: Some(Utc::now()),
                        record: None,
                        mods: Mods::default(),
                        mods_customized: false,
                        speed: None,
                        played_unlock: false,
                    })
                }
            }),
        })
    }

    fn load_ldb(&mut self) {
        if get_data().config.offline_mode {
            return;
        }
        let Some(id) = self.info.id else { return };
        self.ldb = None;
        let std = self.ldb_std;
        self.ldb_task = Some(Task::new(async move {
            Ok(recv_raw(Client::get(format!("/record/list15/{id}")).query(&[("std", std)]))
                .await?
                .json()
                .await?)
        }));
    }

    fn update_record(&mut self, new_rec: SimpleRecord) -> Result<()> {
        let chart = get_data_mut()
            .charts
            .iter_mut()
            .find(|it| Some(&it.local_path) == self.local_path.as_ref());
        let Some(chart) = chart else {
            if let Some(rec) = &mut self.record {
                rec.update(&new_rec);
            } else {
                self.record = Some(new_rec);
            }
            return Ok(());
        };
        if let Some(rec) = &mut chart.record {
            if rec.update(&new_rec) {
                save_data()?;
            }
        } else {
            chart.record = Some(new_rec);
            save_data()?;
        }
        self.record = chart.record.clone();
        Ok(())
    }

    fn update_menu(&mut self) {
        self.menu_options.clear();
        if self.local_path.is_some() {
            self.menu_options.push("delete");
        }
        // 联网功能暂时关掉：评分、审核、稳定、上传这些条目都不出现。
        if crate::ONLINE && self.info.id.is_some() {
            self.menu_options.push("rate");
        }
        if let Some(local_path) = &self.local_path {
            self.menu_options.push("exercise");
            self.menu_options.push("offset");
            if get_data()
                .charts
                .iter()
                .find(|it| it.local_path == *local_path)
                .is_some_and(|it| it.played_unlock)
            {
                self.menu_options.push("unlock");
            }
        }
        let perms = get_data().me.as_ref().map(|it| it.perms()).unwrap_or_default();
        let is_uploader = get_data()
            .me
            .as_ref()
            .map_or(false, |it| Some(it.id) == self.info.uploader.as_ref().map(|it| it.id));
        if self.info.id.is_some() && perms.contains(Permissions::REVIEW) && crate::ONLINE {
            if self.entity.as_ref().map_or(false, |it| !it.reviewed && !it.stable_request) {
                self.menu_options.push("review-approve");
                self.menu_options.push("review-deny");
            }
            self.menu_options.push("review-edit-tags");
        }
        if self.info.id.is_some() && is_uploader && self.entity.as_ref().map_or(false, |it| !it.stable && !it.stable_request) {
            self.menu_options.push("stabilize");
        }
        if self.info.id.is_some() && self.entity.as_ref().map_or(false, |it| it.stable_request) && perms.contains(Permissions::STABILIZE_CHART) {
            self.menu_options.push("stabilize-approve");
            self.menu_options.push("stabilize-approve-ranked");
            self.menu_options.push("stabilize-comment");
            self.menu_options.push("stabilize-deny");
        }
        if self.info.id.is_some()
            && self.entity.as_ref().map_or(false, |it| {
                if it.stable {
                    perms.contains(Permissions::DELETE_STABLE)
                } else {
                    is_uploader || perms.contains(Permissions::DELETE_UNSTABLE)
                }
            })
        {
            self.menu_options.push("review-del");
        }
    }

    fn launch(&mut self, mode: GameMode, force_unlock: bool) -> Result<()> {
        let local_path = self.local_path.as_ref().unwrap();
        let is_unlock = force_unlock
            || (mode == GameMode::Normal
                && get_data()
                    .charts
                    .iter()
                    .find(|it| it.local_path == *local_path)
                    .is_some_and(|it| it.info.has_unlock && !it.played_unlock));
        self.scene_task = Self::global_launch(self.info.id, local_path, self.mods, self.speed, mode, None, is_unlock)?;
        Ok(())
    }

    #[must_use]
    pub fn global_launch(
        id: Option<i32>,
        local_path: &str,
        mods: Mods,
        speed: Option<f32>,
        mode: GameMode,
        client: Option<Arc<phira_mp_client::Client>>,
        is_unlock: bool,
    ) -> Result<LocalSceneTask> {
        let mut fs = fs_from_path(local_path)?;
        let local_path = local_path.to_owned();
        #[cfg(feature = "closed")]
        let rated = {
            let config = &get_data().config;
            !config.offline_mode && id.is_some() && !mods.contains(Mods::AUTOPLAY) && config.speed >= 1.0 - 1e-3
        };
        #[cfg(not(feature = "closed"))]
        let rated = false;
        if !rated && id.is_some() && mode == GameMode::Normal {
            show_message(tl!("warn-unrated")).warn();
        }
        let update_fn = client.and_then(|mut client| {
            let live = client.blocking_state().unwrap().live;
            let token = get_data().tokens.as_ref().map(|it| it.0.clone()).unwrap();
            let addr = get_data().config.mp_address.clone();
            let mut reconnect_task: Option<Task<Result<phira_mp_client::Client>>> = None;
            let update_fn: Option<UpdateFn> = if live {
                Some(Box::new({
                    let mut touch_ids: HashMap<u64, i8> = HashMap::new();
                    let mut touch_last_update: HashMap<i8, f32> = HashMap::new();
                    let mut touches: VecDeque<TouchFrame> = VecDeque::new();
                    let mut judges: VecDeque<JudgeEvent> = VecDeque::new();
                    let mut last_send_touch_time: f32 = 0.;
                    move |t, res, judge| {
                        let t = t as f32;
                        if client.ping_fail_count() >= 1 && reconnect_task.is_none() {
                            warn!("lost connection, auto re-connect");
                            let token = token.clone();
                            let addr = addr.clone();
                            reconnect_task = Some(Task::new(async move {
                                let client = phira_mp_client::Client::new(TcpStream::connect(addr).await?).await?;
                                client.authenticate(token).await?;
                                Ok(client)
                            }));
                        }
                        if let Some(task) = &mut reconnect_task {
                            if let Some(res) = task.take() {
                                match res {
                                    Err(err) => {
                                        warn!("failed to reconnect: {:?}", err);
                                    }
                                    Ok(new) => {
                                        warn!("reconnected!");
                                        client = new.into();
                                    }
                                }
                                reconnect_task = None;
                            }
                        }
                        let points: Vec<_> = Judge::get_touches(1.0, 1.0)
                            .into_iter()
                            .filter_map(|it| {
                                if matches!(it.phase, TouchPhase::Stationary) {
                                    return None;
                                }
                                let len = touch_ids.len();
                                let mut id = match touch_ids.entry(it.id) {
                                    hash_map::Entry::Occupied(val) => *val.get(),
                                    hash_map::Entry::Vacant(place) => *place.insert(len.try_into().ok()?),
                                };
                                if matches!(it.phase, TouchPhase::Moved) && touch_last_update.get(&id).map_or(false, |it| *it + 1. / 20. >= t) {
                                    return None;
                                }
                                touch_last_update.insert(id, t);
                                if matches!(it.phase, TouchPhase::Ended | TouchPhase::Cancelled) {
                                    touch_ids.remove(&it.id);
                                    id = !id;
                                }
                                Some((id, CompactPos::new(it.position.x, it.position.y * res.aspect_ratio)))
                            })
                            .collect();
                        if !points.is_empty() {
                            touches.push_back(TouchFrame { time: t, points });
                        }
                        if last_send_touch_time + 1. < t || touches.len() > 20 {
                            if touches.is_empty() {
                                touches.push_back(TouchFrame { time: t, points: Vec::new() });
                            }
                            let frames = Arc::new(touches.drain(..).collect());
                            client.blocking_send(ClientCommand::Touches { frames }).unwrap();
                            last_send_touch_time = t;
                        }
                        judges.extend(judge.judgements.borrow_mut().drain(..).map(|it| JudgeEvent {
                            time: it.0 as f32,
                            line_id: it.1,
                            note_id: it.2,
                            judgement: {
                                use phira_mp_common::Judgement::*;
                                use dps::judge::Judgement as OJ;
                                match it.3 {
                                    Ok(OJ::Perfect) => Perfect,
                                    Ok(OJ::Good) => Good,
                                    Ok(OJ::Bad) => Bad,
                                    Ok(OJ::Miss) => Miss,
                                    Err(true) => HoldPerfect,
                                    Err(false) => HoldGood,
                                }
                            },
                        }));
                        if judges.len() > 10 || judges.front().map_or(false, |it| it.time + 0.6 < t) {
                            let judges = Arc::new(judges.drain(..).collect());
                            client.blocking_send(ClientCommand::Judges { judges }).unwrap();
                        }
                    }
                }))
            } else {
                None
            };
            update_fn
        });
        Ok(Some(Box::pin(async move {
            let mut info = fs::load_info(fs.as_mut()).await?;
            info.id = id;
            let mut config = get_data().config.clone();
            // 结算界面的玩家：登录后以账号的名字 / RKS / 头像为准（那是玩家在服务器上的身份），
            // 未登录时用设置页「玩家」那三项 —— 否则离线游玩永远显示 Guest 和默认头像，
            // RKS 也不是自己填的那个。
            let player = match get_data().me.as_ref() {
                Some(me) => {
                    config.player_name = me.name.clone();
                    Some(BasicPlayer {
                        avatar: UserManager::get_avatar(me.id).flatten(),
                        id: me.id,
                        rks: Some(me.rks),
                    })
                }
                None => {
                    let avatar = match config.player_avatar.trim() {
                        "" => None,
                        path => match dps::ext::load_avatar(path) {
                            Ok(avatar) => Some(avatar),
                            Err(err) => {
                                show_error(err.context(tl!("load-avatar-failed")));
                                None
                            }
                        },
                    };
                    Some(BasicPlayer {
                        avatar,
                        // 离线没有账号：`id` 只在联网上传成绩时用，这里只是个占位
                        id: -1,
                        rks: Some(config.player_rks),
                    })
                }
            };
            config.res_pack_path = {
                let id = get_data().respack_id;
                if id == 0 {
                    None
                } else {
                    Some(format!("{}/{}", dir::respacks()?, get_data().respacks[id - 1]))
                }
            };
            let chart_updated = info.chart_updated;
            config.mods = mods;
            if let Some(speed) = speed {
                config.speed = speed;
            }
        let upload_fn: Option<UploadFn> = if crate::ONLINE && id.is_some() {
            Some(Arc::new(move |data| {
                Task::new(async move {
                    #[derive(Serialize)]
                    #[serde(rename_all = "camelCase")]
                    struct Req {
                        chart: i32,
                        token: String,
                        chart_updated: Option<DateTime<Utc>>,
                    }
                    #[derive(Deserialize)]
                    #[serde(rename_all = "camelCase")]
                    struct Resp {
                        id: i32,
                        exp_delta: f64,
                        new_best: bool,
                        improvement: u32,
                        new_rks: f32,
                    }
                    let resp: Resp = recv_raw(Client::post(
                        "/play/upload",
                        &Req {
                            chart: id.unwrap(),
                            token: base64::Engine::encode(&base64::engine::general_purpose::STANDARD, data),
                            chart_updated,
                        },
                    ))
                    .await?
                    .json()
                    .await?;
                    RECORD_ID.store(resp.id, Ordering::Relaxed);
                    Ok(RecordUpdateState {
                        best: resp.new_best,
                        improvement: resp.improvement,
                        gain_exp: resp.exp_delta as f32,
                        new_rks: resp.new_rks,
                    })
                })
            }))
        } else {
            None
        };
            if is_unlock {
                let chart = get_data_mut().charts.iter_mut().find(|it| it.local_path == local_path).unwrap();
                if !chart.played_unlock {
                    chart.played_unlock = true;
                    save_data()?;
                }

                UnlockScene::new(mode, info, config, fs, player, upload_fn, update_fn)
                    .await
                    .map(|it| NextScene::Overlay(Box::new(it)))
            } else {
                LoadingScene::new(None, mode, info, &config, fs, player, upload_fn, update_fn)
                    .await
                    .map(|it| NextScene::Overlay(Box::new(it)))
            }
        })))
    }

    fn is_owner(&self) -> bool {
        self.info.id.is_none()
            || (self.info.created.is_some() && self.info.uploader.as_ref().map(|it| it.id) == get_data().me.as_ref().map(|it| it.id))
    }

    fn side_chart_info(&mut self, ui: &mut Ui, rt: f32) -> Result<()> {
        let h = 0.11;
        let pad = 0.03;
        let width = self.side_content.width() - pad;

        // 底部只有「取消 / 保存」两颗，上传入口不再放在这里。
        let vpad = 0.02;
        let hpad = 0.01;
        let dx = width / 2.;
        let mut r = Rect::new(hpad, ui.top * 2. - h + vpad, dx - hpad * 2., h - vpad * 2.);
        if ui.button("cancel", r, tl!("edit-cancel")) {
            self.side_enter_time = -rt;
        }
        r.x += dx;
        if ui.button("save", r, tl!("edit-save")) {
            self.save_edit();
        }

        ui.ensure_touches()
            .retain(|it| !matches!(it.phase, TouchPhase::Started) || self.edit_scroll.contains(it));

        self.edit_scroll.size((width, ui.top * 2. - h));
        self.edit_scroll.render(ui, |ui| {
            let (w, mut h) = render_chart_info(ui, self.info_edit.as_mut().unwrap(), width);
            h += 0.06;
            ui.dy(h);
            (w, h)
        });
        Ok(())
    }

    fn side_ldb(&mut self, ui: &mut Ui, rt: f32) {
        let pad = 0.03;
        let width = self.side_content.width() - pad;
        ui.dy(0.03);
        self.ldb_type_btn.render_text(
            ui,
            Rect::new(width - 0.24, -0.01, 0.23, 0.09),
            rt,
            1.,
            if self.ldb_std { tl!("ldb-std") } else { tl!("ldb-score") },
            0.6,
            true,
        );
        render_ldb(
            ui,
            &tl!("ldb"),
            self.side_content.width(),
            rt,
            &mut self.ldb_scroll,
            &mut self.ldb_fader,
            &self.icons.user,
            self.ldb.as_mut().map(|it| {
                it.1.iter_mut().map(|it| LdbDisplayItem {
                    player_id: it.inner.player.id,
                    rank: it.rank,
                    score: if self.ldb_std {
                        format!("{:07}", it.inner.std_score.unwrap_or(0.) as i64)
                    } else {
                        format!("{:07}", it.inner.score)
                    },
                    alt: Some(if self.ldb_std {
                        format!("{}ms", (it.inner.std.unwrap_or(0.) * 1000.) as i32)
                    } else {
                        format!("{:.2}%", it.inner.accuracy * 100.)
                    }),
                    btn: &mut it.btn,
                })
            }),
        );
    }

    fn side_info(&mut self, ui: &mut Ui, rt: f32) {
        let pad = 0.03;
        ui.dx(pad);
        ui.dy(0.03);
        let width = self.side_content.width() - pad;
        self.info_scroll.size((width - pad, ui.top * 2. - 0.06));
        self.info_scroll.render(ui, |ui| {
            let mut h = 0.;
            macro_rules! dy {
                ($e:expr) => {{
                    let dy = $e;
                    h += dy;
                    ui.dy(dy);
                }};
            }
            if let Some(uploader) = &self.info.uploader {
                let c = 0.06;
                let s = 0.05;
                let r = ui.avatar(c, c, s, WHITE, rt, UserManager::opt_avatar(uploader.id, &self.icons.user));
                self.uploader_btn.set(ui, Rect::new(c - s, c - s, s * 2., s * 2.));
                if let Some((name, color)) = UserManager::name_and_color(uploader.id) {
                    ui.text(name)
                        .pos(r.right() + 0.02, r.center().y)
                        .anchor(0., 0.5)
                        .no_baseline()
                        .max_width(width - 0.15)
                        .size(0.6)
                        .color(color)
                        .draw();
                }
                dy!(0.14);
            }
            let mw = width - pad * 3.;
            let mut item = |title: Cow<'_, str>, content: Cow<'_, str>| {
                dy!(ui.text(title).size(0.4).color(semi_white(0.7)).draw().h + 0.02);
                dy!(ui.text(content).pos(pad, 0.).size(0.6).multiline().max_width(mw).draw().h + 0.03);
            };
            item(tl!("info-name"), self.info.name.as_str().into());
            item(tl!("info-composer"), self.info.composer.as_str().into());
            item(tl!("info-charter"), self.info.charter.as_str().into());
            item(tl!("info-difficulty"), format!("{} ({:.1})", self.info.difficulty, self.info.difficulty).into());
            item(tl!("info-desc"), self.info.intro.as_str().into());
            if let Some(entity) = &self.entity {
                item(tl!("info-rating"), entity.rating.map_or(Cow::Borrowed("NaN"), |r| format!("{:.2} / 5.00", r * 5.).into()));
                item(
                    tl!("info-type"),
                    format!(
                        "{}{}",
                        if entity.reviewed { tl!("reviewed") } else { tl!("unreviewed") },
                        match (entity.stable, entity.ranked) {
                            (true, true) => ttl!("chart-ranked"),
                            (true, false) => ttl!("chart-special"),
                            (false, _) => ttl!("chart-unstable"),
                        }
                    )
                    .into(),
                );
                item(tl!("info-tags"), entity.tags.iter().map(|it| format!("#{it}")).join(" ").into());
            }
            if let Some(id) = self.info.id {
                item("ID".into(), id.to_string().into());
            }
            (width, h)
        });
    }

    fn side_mods(&mut self, ui: &mut Ui, rt: f32) {
        let pad = 0.03;
        ui.dx(pad);
        ui.dy(0.03);
        let width = self.side_content.width() - pad;
        self.mod_scroll.size((width - pad, ui.top * 2. - 0.06));
        self.mod_scroll.render(ui, |ui| {
            const ITEM_HEIGHT: f32 = 0.15;
            let mut h = 0.;
            macro_rules! dy {
                ($e:expr) => {{
                    let dy = $e;
                    h += dy;
                    ui.dy(dy);
                }};
            }
            dy!(ui.text(tl!("mods")).size(0.8).draw().h + 0.02);
            let rh = ITEM_HEIGHT * 3. / 5.;
            let rr = Rect::new(width - 0.24, (ITEM_HEIGHT - rh) / 2., 0.2, rh);
            let mut index = 0;
            let mut item = |title: Cow<'_, str>, subtitle: Option<Cow<'_, str>>, flag: Mods| {
                const TITLE_SIZE: f32 = 0.6;
                const SUBTITLE_SIZE: f32 = 0.35;
                const LEFT: f32 = 0.03;
                const PAD: f32 = 0.01;
                const SUB_MAX_WIDTH: f32 = 1.;
                if let Some(subtitle) = subtitle {
                    let r1 = ui.text(Cow::clone(&title)).size(TITLE_SIZE).measure();
                    let r2 = ui
                        .text(Cow::clone(&subtitle))
                        .size(SUBTITLE_SIZE)
                        .max_width(SUB_MAX_WIDTH)
                        .no_baseline()
                        .measure();
                    let h = r1.h + PAD + r2.h;
                    ui.text(subtitle)
                        .pos(LEFT, (ITEM_HEIGHT + h) / 2.)
                        .anchor(0., 1.)
                        .size(SUBTITLE_SIZE)
                        .max_width(SUB_MAX_WIDTH)
                        .color(semi_white(0.6))
                        .draw();
                    ui.text(title).pos(LEFT, (ITEM_HEIGHT - h) / 2.).no_baseline().size(TITLE_SIZE).draw();
                } else {
                    ui.text(title)
                        .pos(LEFT, ITEM_HEIGHT / 2.)
                        .anchor(0., 0.5)
                        .no_baseline()
                        .size(TITLE_SIZE)
                        .draw();
                }
                if self.mod_btns.len() <= index {
                    self.mod_btns.push(Default::default());
                }
                let (btn, clicked) = &mut self.mod_btns[index];
                if *clicked {
                    *clicked = false;
                    self.mods.toggle(flag);
                }
                let on = self.mods.contains(flag);
                let oh = rr.h;
                let (r, path) = btn.build(ui, rt, rr);
                let ct = r.center();
                ui.fill_path(&path, if on { WHITE } else { ui.background() });
                ui.text(if on { ttl!("switch-on") } else { ttl!("switch-off") })
                    .pos(ct.x, ct.y)
                    .anchor(0.5, 0.5)
                    .no_baseline()
                    .size(0.5 * (1. - (1. - r.h / oh).powf(1.3)))
                    .max_width(r.w)
                    .color(if on { Color::new(0.3, 0.3, 0.3, 1.) } else { WHITE })
                    .draw();
                dy!(ITEM_HEIGHT);
                index += 1;
            };
            item(tl!("mods-autoplay"), Some(tl!("mods-autoplay-sub")), Mods::AUTOPLAY);
            item(tl!("mods-flip-x"), Some(tl!("mods-flip-x-sub")), Mods::FLIP_X);
            item(tl!("mods-fade-out"), Some(tl!("mods-fade-out-sub")), Mods::FADE_OUT);
            item(tl!("mods-full-screen-judge"), None, Mods::FULL_SCREEN_JUDGE);
            item(tl!("mods-strict-judge"), Some(tl!("mods-strict-judge-sub")), Mods::STRICT_JUDGE);
            (width, h)
        });
    }

    fn save_edit(&mut self) {
        let Some(edit) = &self.info_edit else { unreachable!() };
        let info = edit.info.clone();
        let path = self.local_path.clone().unwrap();
        let edit = edit.clone();
        let is_owner = self.is_owner();
        self.save_task = Some(Task::new(async move {
            let dir = dps::dir::Dir::new(dir::chart_path(&path)?)?;
            let patches = edit.to_patches().await.with_context(|| tl!("edit-load-file-failed"))?;
            if !is_owner && patches.contains_key(&info.chart) {
                bail!(tl!("edit-downloaded"));
            }
            let bytes = if let Some(bytes) = patches.get(&info.music) {
                bytes.clone()
            } else {
                dir.read(&info.music)?
            };
            let (frames, sample_rate) = AudioClip::decode(bytes)?;
            let length = frames.len() as f64 / sample_rate as f64;
            if info.preview_end.unwrap_or(info.preview_start + 1.) > length {
                tl!(bail "edit-preview-invalid");
            }
            let preview = with_effects((frames, sample_rate), Some((info.preview_start, info.preview_end.unwrap_or(info.preview_start + 15.))))?;
            // 集合式谱面的一档难度：信息写回自己那份 `info_<难度>.yml`，别盖掉主难度的 `info.yml`
            let mut patches = patches;
            let info_name = dir::chart_info_file(&path);
            if info_name != "info.yml" {
                if let Some(bytes) = patches.remove("info.yml") {
                    patches.insert(info_name, bytes);
                }
            }
            for (file, bytes) in patches.into_iter() {
                dir.create(file)?.write_all(&bytes)?;
            }
            Ok((info, preview))
        }));
    }

    fn update_chart_info(&self) -> Result<()> {
        Self::global_update_chart_info(self.local_path.as_ref().unwrap(), self.info.clone())
    }

    fn global_update_chart_info(local_path: &str, info: BriefChartInfo) -> Result<()> {
        get_data_mut().charts[get_data().find_chart_by_path(local_path).unwrap()].info = info;
        NEED_UPDATE.store(true, Ordering::Relaxed);
        save_data()?;
        Ok(())
    }
}

impl Scene for SongScene {
    fn on_result(&mut self, tm: &mut TimeManager, res: Box<dyn Any>) -> Result<()> {
        let res = match res.downcast::<SimpleRecord>() {
            Err(res) => res,
            Ok(rec) => {
                if self.my_rate_score == Some(0) && rng().random_ratio(2, 5) {
                    self.rate_dialog.enter(tm.real_time() as _);
                }
                self.update_record(*rec)?;
                self.load_ldb();
                return Ok(());
            }
        };
        let res = match res.downcast::<anyhow::Error>() {
            Ok(error) => {
                show_error(error.context(tl!("load-chart-failed")));
                return Ok(());
            }
            Err(res) => res,
        };
        let _res = match res.downcast::<Option<f64>>() {
            Ok(offset) => {
                if let Some(offset) = *offset {
                    let local = self.local_path.as_ref().unwrap();
                    let dir = dps::dir::Dir::new(dir::chart_path(local)?)?;
                    let name = dir::chart_info_file(local);
                    let mut info: ChartInfo = match dir.open(&name) {
                        Ok(it) => serde_yaml::from_reader(it)?,
                        // 旧谱面可能只有 info.txt / info.csv，没有 info.yml
                        Err(_) => {
                            let (name, bytes) = dir::read_chart_info(local)?;
                            dps::fs::parse_info_file(&name, &bytes)?
                        }
                    };
                    info.offset = offset;
                    dir.create(&name)?.write_all(serde_yaml::to_string(&info)?.as_bytes())?;
                    let path = thumbnail_path(self.local_path.as_ref().unwrap())?;
                    if path.exists() {
                        std::fs::remove_file(path)?;
                    }
                    show_message(tl!("edit-saved")).ok();
                }
                return Ok(());
            }
            Err(res) => res,
        };
        Ok(())
    }

    fn pause(&mut self, _tm: &mut TimeManager) -> Result<()> {
        if let Some(preview) = &mut self.preview {
            preview.pause()?;
        }
        Ok(())
    }

    fn resume(&mut self, _tm: &mut TimeManager) -> Result<()> {
        if let Some(preview) = &mut self.preview {
            preview.play()?;
        }
        Ok(())
    }

    fn enter(&mut self, tm: &mut TimeManager, _target: Option<RenderTarget>) -> Result<()> {
        if self.first_in {
            self.first_in = false;
            tm.seek_to(-FADE_IN_TIME as _);
            self.load_ldb();
        }
        if let Some(music) = &mut self.preview {
            music.seek_to(0.)?;
            music.play()?;
        }
        self.update_menu();
        Ok(())
    }

    fn touch(&mut self, tm: &mut TimeManager, touch: &Touch) -> Result<bool> {
        let t = tm.now() as f32;
        if self.scene_task.is_some()
            || self.save_task.is_some()
            || self.upload_task.is_some()
            || self.review_task.is_some()
            || self.edit_tags_task.is_some()
            || self.rate_task.is_some()
        {
            return Ok(true);
        }
        if self.downloading.is_some() {
            if let Some(dl) = &mut self.downloading {
                if dl.touch(touch, t) {
                    self.downloading = None;
                    return Ok(true);
                }
            }
            return Ok(false);
        }
        let rt = tm.real_time() as f32;
        if self.tags.touch(touch, rt) {
            return Ok(true);
        }
        if self.rate_dialog.touch(touch, rt) {
            return Ok(true);
        }
        if !self.side_enter_time.is_infinite() {
            if self.side_enter_time > 0. && tm.real_time() as f32 > self.side_enter_time + EDIT_TRANSIT {
                if touch.position.x < 1. - self.side_content.width() && touch.phase == TouchPhase::Started && self.save_task.is_none() {
                    if matches!(self.side_content, SideContent::Mods) {
                        let chart = &mut get_data_mut().charts[get_data().find_chart_by_path(self.local_path.as_deref().unwrap()).unwrap()];
                        if chart.mods != self.mods {
                            chart.mods = self.mods;
                            // 改过就记下来，之后这张谱面不再跟随设置页的「默认 Mods」。
                            chart.mods_customized = true;
                            save_data()?;
                        }
                    }
                    self.side_enter_time = -tm.real_time() as _;
                    return Ok(true);
                }
                match self.side_content {
                    SideContent::Edit => {
                        if self.edit_scroll.touch(touch, t) {
                            return Ok(true);
                        }
                    }
                    SideContent::Leaderboard => {
                        if self.ldb_type_btn.touch(touch, t) {
                            self.ldb_std ^= true;
                            self.ldb_scroll.y_scroller.offset = 0.;
                            self.load_ldb();
                            return Ok(true);
                        }
                        if self.ldb_scroll.touch(touch, t) {
                            return Ok(true);
                        }
                        if let Some((_, ldb)) = &mut self.ldb {
                            for item in ldb {
                                if item.btn.touch(touch) {
                                    button_hit();
                                    self.sf
                                        .goto(t, ProfileScene::new(item.inner.player.id, self.icons.user.clone(), self.rank_icons.clone()));
                                    return Ok(true);
                                }
                            }
                        }
                    }
                    SideContent::Info => {
                        if self.info_scroll.touch(touch, t) {
                            return Ok(true);
                        }
                        if self.uploader_btn.touch(touch) {
                            button_hit();
                            self.sf.goto(
                                t,
                                ProfileScene::new(self.info.uploader.as_ref().unwrap().id, self.icons.user.clone(), self.rank_icons.clone()),
                            );
                            return Ok(true);
                        }
                    }
                    SideContent::Mods => {
                        if self.mod_scroll.touch(touch, t) {
                            return Ok(true);
                        }
                        let rt = tm.real_time() as _;
                        for (btn, clicked) in &mut self.mod_btns {
                            if btn.touch(touch, rt) {
                                *clicked = true;
                                return Ok(true);
                            }
                        }
                    }
                }
            }
            return Ok(false);
        }
        if self.back_btn.touch(touch) {
            button_hit();
            self.next_scene = Some(NextScene::PopWithResult(Box::new(false)));
            return Ok(true);
        }
        if self.play_btn.touch(touch, t) {
            if self.local_path.is_some() {
                self.launch(GameMode::Normal, false)?;
            } else {
                self.start_download()?;
            }
            return Ok(true);
        }
        for (option, btn) in &mut self.menu_btns {
            if btn.touch(touch) {
                button_hit();
                self.menu_click = Some(*option);
                return Ok(true);
            }
        }
        if let Some(path) = &self.local_path {
            if self.edit_btn.touch(touch) {
                button_hit();
                let (info_name, bytes) = dir::read_chart_info(path)?;
                let mut info = dps::fs::parse_info_file(&info_name, &bytes)?;
                info.id = self.info.id;
                self.info_edit = Some(ChartInfoEdit::new(info));
                self.side_content = SideContent::Edit;
                self.side_enter_time = tm.real_time() as _;
                return Ok(true);
            }
            if self.mod_btn.touch(touch) {
                button_hit();
                self.side_content = SideContent::Mods;
                self.side_enter_time = tm.real_time() as _;
                return Ok(true);
            }
        }
        if self.info.id.is_some() && self.ldb_btn.touch(touch) {
            button_hit();
            self.side_content = SideContent::Leaderboard;
            self.side_enter_time = tm.real_time() as _;
        }
        if self.info_btn.touch(touch) {
            button_hit();
            if let Some(uploader) = &self.info.uploader {
                UserManager::request(uploader.id);
            }
            self.side_content = SideContent::Info;
            self.side_enter_time = tm.real_time() as _;
            return Ok(true);
        }

        Ok(false)
    }

    fn update(&mut self, tm: &mut TimeManager) -> Result<()> {
        let t = tm.now() as f32;
        self.illu.settle(t);
        let rt = tm.real_time() as f32;
        self.tags.update(rt);
        self.rate_dialog.update(rt);
        if self.tags.confirmed.take() == Some(true) {
            let mut tags = self.tags.tags.tags().to_vec();
            tags.push(self.tags.division.to_owned());
            if !self.side_enter_time.is_infinite() && matches!(self.side_content, SideContent::Edit) {
                self.info_edit.as_mut().unwrap().info.tags = tags;
            } else {
                let id = self.info.id.unwrap();
                self.entity.as_mut().unwrap().tags = tags.clone();
                self.edit_tags_task = Some(Task::new(async move {
                    recv_raw(Client::post(
                        format!("/chart/{id}/edit-tags"),
                        &json!({
                            "tags": tags,
                        }),
                    ))
                    .await?;
                    Ok(())
                }));
            }
        }
        if self.rate_dialog.confirmed.take() == Some(true) {
            if let Some(id) = self.info.id {
                let score = self.rate_dialog.rate.score;
                self.rate_task = Some(Task::new(async move {
                    recv_raw(Client::post(
                        format!("/chart/{id}/rate"),
                        &json!({
                            "score": score,
                        }),
                    ))
                    .await?;
                    Ok(())
                }));
            }
        }
        if self.side_enter_time < 0. && -tm.real_time() as f32 + EDIT_TRANSIT < self.side_enter_time {
            self.side_enter_time = f32::INFINITY;
        }
        if let Some(task) = &mut self.load_task {
            if let Some(res) = task.take() {
                match res {
                    Err(err) => {
                        show_error(err.context(tl!("load-charts-failed")));
                    }
                    Ok(chart) => {
                        if let Some(chart) = chart {
                            self.entity = Some(chart.as_ref().clone());
                            if self
                                .info
                                .updated
                                .map_or(chart.updated != chart.created, |local_updated| local_updated != chart.updated)
                                && self.local_path.is_some()
                            {
                                let chart_updated = self
                                    .info
                                    .chart_updated
                                    .map_or(chart.chart_updated != chart.created, |local_updated| local_updated != chart.chart_updated);
                                confirm_dialog(
                                    tl!("need-update"),
                                    if chart_updated {
                                        tl!("need-update-content")
                                    } else {
                                        tl!("need-update-info-only-content")
                                    },
                                    Arc::clone(&self.should_update),
                                );
                            }
                        } else if let Some(local) = &self.local_path {
                            let conf = format!("{}/{}", dir::chart_path(local)?, dir::chart_info_file(local));
                            let mut info: ChartInfo = match File::open(&conf) {
                                Ok(it) => serde_yaml::from_reader(it)?,
                                // 旧谱面可能只有 info.txt / info.csv，没有 info.yml
                                Err(_) => {
                                    let (name, bytes) = dir::read_chart_info(local)?;
                                    dps::fs::parse_info_file(&name, &bytes)?
                                }
                            };
                            info.id = None;
                            info.uploader = None;
                            info.created = None;
                            info.updated = None;
                            info.chart_updated = None;
                            serde_yaml::to_writer(File::create(conf)?, &info)?;
                            self.info = info.into();
                            self.update_chart_info()?;
                        }
                        self.update_menu();
                    }
                }
                self.load_task = None;
            }
        }
        if let Some(task) = &mut self.preview_task {
            if let Some(result) = task.take() {
                match result {
                    Err(err) => {
                        show_error(err.context(tl!("load-preview-failed")));
                    }
                    Ok(clip) => {
                        self.preview = Some(create_music(clip)?);
                    }
                }
                self.preview_task = None;
            }
        }
        if let Some(dl) = &mut self.downloading {
            if dl.check()?.is_some() {
                self.local_path = dl.local_path.take();
                self.update_menu();
                self.downloading = None;
            }
        }
        if let Some(task) = &mut self.scene_task {
            if let Some(res) = poll_future(task.as_mut()) {
                match res {
                    Err(err) => {
                        let error = format!("{err:?}");
                        Dialog::plain(tl!("failed-to-play"), error)
                            .buttons(vec![tl!("play-cancel").to_string(), tl!("play-switch-to-offline").to_string()])
                            .listener(move |pos| {
                                if pos == 1 {
                                    get_data_mut().config.offline_mode = true;
                                    let _ = save_data();
                                    show_message(tl!("switched-to-offline")).ok();
                                }
                            })
                            .show();
                    }
                    Ok(scene) => {
                        // 把这次游玩用的速度记回谱面（「记住谱面速度」关掉时不动）。
                        if get_data().config.remember_chart_speed {
                            let speed = f32::from_bits(dps::scene::LAST_PLAY_SPEED.load(std::sync::atomic::Ordering::Relaxed));
                            if speed > 0. {
                                let idx = self.local_path.as_deref().and_then(|path| get_data().find_chart_by_path(path));
                                if let Some(idx) = idx {
                                    get_data_mut().charts[idx].speed = Some(speed);
                                    save_data()?;
                                }
                            }
                        }
                        self.next_scene = Some(scene);
                    }
                }
                self.scene_task = None;
            }
        }
        if let Some(task) = &mut self.fetch_best_task {
            if let Some(res) = task.take() {
                match res {
                    Err(err) => {
                        warn!("failed to fetch best record: {:?}", err);
                    }
                    Ok(rec) => {
                        self.update_record(rec)?;
                    }
                }
                self.fetch_best_task = None;
            }
        }
        if let Some(option) = self.menu_click.take() {
            match option {
                "delete" => {
                    confirm_delete(self.should_delete.clone());
                }
                "rate" => {
                    self.rate_dialog.enter(tm.real_time() as _);
                }
                "exercise" => {
                    self.launch(GameMode::Exercise, false)?;
                }
                "offset" => {
                    self.launch(GameMode::TweakOffset, false)?;
                }
                "unlock" => {
                    self.launch(GameMode::Normal, true)?;
                }
                "review-approve" => {
                    let id = self.info.id.unwrap();
                    self.review_task = Some(Task::new(async move {
                        #[derive(Deserialize)]
                        struct Resp {
                            passed: bool,
                        }
                        let resp: Resp = recv_raw(Client::post(
                            format!("/chart/{id}/review"),
                            &json!({
                                "approve": true
                            }),
                        ))
                        .await?
                        .json()
                        .await?;
                        Ok((if resp.passed { tl!("review-passed") } else { tl!("review-approved") }).into_owned())
                    }));
                }
                "review-deny" => {
                    request_input("deny-reason", "", tl!("review-denied"));
                }
                "review-del" => {
                    confirm_delete(self.chart_should_delete.clone());
                }
                "review-edit-tags" => {
                    let Some(entity) = self.entity.as_ref() else {
                        show_message(tl!("review-not-loaded")).warn();
                        return Ok(());
                    };
                    self.tags.set(entity.tags.clone());
                    self.tags.enter(tm.real_time() as _);
                }
                "stabilize" => {
                    confirm_dialog(tl!("stabilize"), tl!("stabilize-warn"), Arc::clone(&self.should_stabilize));
                }
                "stabilize-approve" | "stabilize-approve-ranked" => {
                    let kind = if option == "stabilize-approve-ranked" { 1 } else { 0 };
                    let id = self.info.id.unwrap();
                    self.review_task = Some(Task::new(async move {
                        let resp: StableR = recv_raw(Client::post(
                            format!("/chart/{id}/stabilize"),
                            &json!({
                                "kind": kind,
                            }),
                        ))
                        .await?
                        .json()
                        .await?;
                        Ok((if resp.status == 0 {
                            tl!("stabilize-approved")
                        } else {
                            tl!("stabilize-approved-passed")
                        })
                        .into())
                    }));
                }
                "stabilize-comment" => {
                    request_input("stabilize-comment", "", tl!("stabilize-commented"));
                }
                "stabilize-deny" => {
                    request_input("stabilize-deny-reason", "", tl!("stabilize-denied"));
                }
                _ => {}
            }
        }
        if self.should_delete.fetch_and(false, Ordering::Relaxed) {
            self.next_scene = Some(NextScene::PopWithResult(Box::new(true)));
        }
        if self.chart_should_delete.fetch_and(false, Ordering::Relaxed) {
            let id = self.info.id.unwrap();
            self.review_task = Some(Task::new(async move {
                recv_raw(Client::delete(format!("/chart/{id}"))).await?;
                Ok(tl!("review-deleted").into_owned())
            }));
        }
        if self.should_stabilize.fetch_and(false, Ordering::Relaxed) {
            let id = self.info.id.unwrap();
            self.stabilize_task = Some(Task::new(async move {
                recv_raw(Client::post(format!("/chart/{id}/req-stabilize"), &())).await?;
                Ok(())
            }));
        }
        if let Some(task) = &mut self.save_task {
            if let Some(res) = task.take() {
                match res {
                    Err(err) => {
                        show_error(err.context(tl!("edit-save-failed")));
                    }
                    Ok((info, preview)) => {
                        if let Some(preview) = &mut self.preview {
                            preview.pause()?;
                        }
                        self.preview = Some(create_music(preview)?);
                        self.info = info.into();
                        self.update_chart_info()?;
                        show_message(tl!("edit-saved")).duration(1.).ok();
                    }
                }
                self.save_task = None;
            }
        }
        if let Some(task) = &mut self.upload_task {
            if let Some(res) = task.take() {
                match res {
                    Err(err) => {
                        show_error(err.context(tl!("upload-failed")));
                    }
                    Ok(info) => {
                        show_message(tl!("upload-success")).ok();
                        self.info = info;
                        self.update_chart_info()?;
                        self.side_enter_time = -tm.real_time() as _;
                    }
                }
                self.upload_task = None;
            }
        }
        match self.side_content {
            SideContent::Edit => {
                self.edit_scroll.update(t);
            }
            SideContent::Leaderboard => {
                if self.ldb_scroll.y_scroller.pulled {
                    self.ldb_scroll.y_scroller.offset = 0.;
                    self.load_ldb();
                }
                self.ldb_scroll.update(t);
            }
            SideContent::Info => {
                self.info_scroll.update(t);
            }
            SideContent::Mods => {
                self.mod_scroll.update(t);
            }
        }
        if CONFIRM_UPLOAD.fetch_and(false, Ordering::Relaxed) {
            let path = self.local_path.clone().unwrap();
            let info = self.info.clone();
            self.upload_task = Some(Task::new(async move {
                let root = dir::chart_path(&path)?;
                let root = Path::new(&root);
                let chart_bytes = {
                    let mut bytes = Vec::new();
                    let mut zip = ZipWriter::new(Cursor::new(&mut bytes));
                    let options = FileOptions::<()>::default()
                        .compression_method(CompressionMethod::Deflated)
                        .unix_permissions(0o755);
                    #[allow(deprecated)]
                    for entry in WalkDir::new(root) {
                        let entry = entry?;
                        let path = entry.path();
                        let name = path.strip_prefix(root)?;
                        if path.is_file() {
                            zip.start_file_from_path(name, options)?;
                            let mut f = File::open(path)?;
                            std::io::copy(&mut f, &mut zip)?;
                        } else if !name.as_os_str().is_empty() {
                            zip.add_directory_from_path(name, options)?;
                        }
                    }
                    zip.finish()?;
                    bytes
                };
                let file = Client::upload_file("chart.zip", chart_bytes)
                    .await
                    .with_context(|| tl!("upload-chart-failed"))?;
                if let Some(id) = info.id {
                    #[derive(Deserialize)]
                    #[serde(rename_all = "camelCase")]
                    struct Resp {
                        updated: DateTime<Utc>,
                        chart_updated: DateTime<Utc>,
                    }
                    let resp: Resp = recv_raw(Client::request(Method::PATCH, format!("/chart/{id}")).json(&json!({
                        "file": file,
                        "created": info.created.unwrap(),
                    })))
                    .await?
                    .json()
                    .await?;
                    let conf = root.join(dir::chart_info_file(&path));
                    let mut info: ChartInfo = serde_yaml::from_reader(File::open(&conf)?)?;
                    info.updated = Some(resp.updated);
                    info.chart_updated = Some(resp.chart_updated);
                    serde_yaml::to_writer(File::create(conf)?, &info)?;
                    Ok(info.into())
                } else {
                    #[derive(Deserialize)]
                    struct Resp {
                        id: i32,
                        created: DateTime<Utc>,
                    }
                    let resp: Resp = recv_raw(Client::post(
                        "/chart/upload",
                        &json!({
                            "file": file,
                        }),
                    ))
                    .await?
                    .json()
                    .await?;
                    let conf = root.join(dir::chart_info_file(&path));
                    let mut info: ChartInfo = serde_yaml::from_reader(File::open(&conf)?)?;
                    info.id = Some(resp.id);
                    info.created = Some(resp.created);
                    info.updated = Some(resp.created);
                    info.chart_updated = Some(resp.created);
                    info.uploader = Some(get_data().me.as_ref().unwrap().id);
                    serde_yaml::to_writer(File::create(conf)?, &info)?;
                    Ok(info.into())
                }
            }));
        }
        if let Some(task) = &mut self.ldb_task {
            if let Some(res) = task.take() {
                match res {
                    Err(err) => {
                        show_error(err.context(tl!("ldb-load-failed")));
                    }
                    Ok(items) => {
                        let rank = get_data()
                            .me
                            .as_ref()
                            .and_then(|me| items.iter().find(|it| it.inner.player.id == me.id).map(|it| it.rank));
                        for item in &items {
                            UserManager::request(item.inner.player.id);
                        }
                        self.ldb = Some((rank, items));
                        self.ldb_fader.sub(tm.real_time() as _);
                    }
                }
                self.ldb_task = None;
            }
        }
        if let Some((id, text)) = take_input() {
            match id.as_str() {
                "deny-reason" => {
                    let id = self.info.id.unwrap();
                    self.review_task = Some(Task::new(async move {
                        recv_raw(Client::post(
                            format!("/chart/{id}/review"),
                            &json!({
                                "approve": false,
                                "reason": text,
                            }),
                        ))
                        .await?;
                        Ok(tl!("review-denied").into_owned())
                    }));
                }
                "stabilize-comment" => {
                    let id = self.info.id.unwrap();
                    self.review_task = Some(Task::new(async move {
                        recv_raw(Client::post(
                            format!("/chart/{id}/stabilize-comment"),
                            &json!({
                                "comment": text,
                            }),
                        ))
                        .await?;
                        Ok(tl!("stabilize-commented").into())
                    }));
                }
                "stabilize-deny-reason" => {
                    let id = self.info.id.unwrap();
                    self.review_task = Some(Task::new(async move {
                        let resp: StableR = recv_raw(Client::post(
                            format!("/chart/{id}/stabilize"),
                            &json!({
                                "kind": -1,
                                "reason": text,
                            }),
                        ))
                        .await?
                        .json()
                        .await?;
                        Ok((if resp.status == 0 {
                            tl!("stabilize-denied")
                        } else {
                            tl!("stabilize-denied-passed")
                        })
                        .into())
                    }));
                }
                _ => return_input(id, text),
            }
        }
        if let Some(task) = &mut self.review_task {
            if let Some(res) = task.take() {
                match res {
                    Err(err) => {
                        show_error(err.context(tl!("review-action-failed")));
                    }
                    Ok(msg) => {
                        show_message(msg).ok();
                    }
                }
                self.review_task = None;
            }
        }
        if let Some(task) = &mut self.stabilize_task {
            if let Some(res) = task.take() {
                match res {
                    Err(err) => {
                        show_error(err.context(tl!("stabilize-failed")));
                    }
                    Ok(_) => {
                        show_message(tl!("stabilize-requested")).ok();
                    }
                }
                self.review_task = None;
            }
        }
        if let Some(task) = &mut self.edit_tags_task {
            if let Some(res) = task.take() {
                match res {
                    Err(err) => {
                        show_error(err.context(tl!("review-edit-tags-failed")));
                    }
                    Ok(_) => {
                        show_message(tl!("review-edit-tags-done")).ok();
                    }
                }
                self.edit_tags_task = None;
            }
        }
        if let Some(task) = &mut self.rate_task {
            if let Some(res) = task.take() {
                match res {
                    Err(err) => {
                        show_error(err.context(tl!("rate-failed")));
                    }
                    Ok(_) => {
                        show_message(tl!("rate-done")).ok();
                    }
                }
                self.rate_dialog.dismiss(rt);
                self.rate_task = None;
            }
        }
        if self.should_update.fetch_and(false, Ordering::Relaxed) {
            self.start_download()?;
        }
        if let Some(task) = &mut self.my_rating_task {
            if let Some(res) = task.take() {
                match res {
                    Err(err) => {
                        warn!("failed to fetch my rating status: {:?}", err);
                    }
                    Ok(score) => {
                        self.rate_dialog.rate.score = score;
                        self.my_rate_score = Some(score);
                    }
                }
                self.my_rating_task = None;
            }
        }
        if let Some(task) = &mut self.scene_task {
            if let Some(res) = poll_future(task.as_mut()) {
                self.next_scene = Some(res?);
                self.scene_task = None;
            }
        }
        Ok(())
    }

    fn is_overlay(&self) -> bool {
        false
    }

    fn render(&mut self, tm: &mut TimeManager, ui: &mut Ui) -> Result<()> {
        set_camera(&ui.camera());
        // 游玩相关的界面（选曲详情、打歌、成绩）用原尺寸字号，不跟菜单页一起缩小。
        ui.text_scale = 1.;
        let t = tm.now() as f32;
        // 详情页整屏、硬切换：不播展开/收起动画，封面压暗 50% 让前景文字可读。
        let rc = ui.screen_rect();
        ui.scissor(Some(rc));
        ui.fill_rect(rc, (*self.illu.texture.1, rc, ScaleType::CropCenter, WHITE));
        ui.fill_rect(rc, semi_black(0.5));

        let c = semi_white(1.);

        let r = Rect::new(rc.x + 0.04, rc.y + 0.04, 0.055, 0.055);
        ui.fill_rect(r, (*self.icons.back, r, ScaleType::Fit, WHITE));
        self.back_btn.set(ui, r);

        // 左上角一列：曲名、难度文本、曲师、画师、谱师。
        let lx = rc.x + 0.08;
        let pad = 0.07;
        let name = if self.info.name.trim().is_empty() { "-" } else { self.info.name.trim() };
        let name_size = 0.572;
        let name_y = rc.y + 0.13;
        let r = ui.text(name).pos(lx, name_y).max_width(rc.w * 0.6).size(name_size).color(c).draw();
        // 字体只有一份字重：粗体靠同色错开约 1px 再画一遍加厚笔画，中文同样有效。
        ui.text(name)
            .pos(lx + 0.0011, name_y + 0.0006)
            .max_width(rc.w * 0.6)
            .size(name_size)
            .color(c)
            .draw();

        // 难度文本由标识与定数拼出来，套 #545557 底色、白字。
        let level = self.info.composed_difficulty();
        let level = if level.trim().is_empty() { "-".to_owned() } else { level };
        let lt = ui
            .text(&level)
            .pos(lx + 0.014, r.bottom() + 0.035)
            .anchor(0., 0.)
            .max_width(rc.w * 0.4)
            .size(0.33)
            .no_baseline()
            .measure();
        ui.fill_rect(lt.nonuniform_feather(0.014, 0.008), Color { r: 0x54 as f32 / 255., g: 0x55 as f32 / 255., b: 0x57 as f32 / 255., a: c.a });
        let lb = ui
            .text(&level)
            .pos(lx + 0.014, r.bottom() + 0.035)
            .anchor(0., 0.)
            .max_width(rc.w * 0.4)
            .size(0.33)
            .no_baseline()
            .color(semi_white(c.a))
            .draw();

        // 曲师 / 画师 / 谱师：灰色标签 + 白色值，值从同一列开始。
        let label_w = 0.07;
        let composer = if self.info.composer.trim().is_empty() { "-" } else { self.info.composer.trim() };
        let illustrator = if self.info.illustrator.trim().is_empty() { "-" } else { self.info.illustrator.trim() };
        let charter = if self.info.charter.trim().is_empty() { "-" } else { self.info.charter.trim() };
        let info_line = |ui: &mut Ui, y: f32, label: &str, value: &str| -> Rect {
            ui.text(label).pos(lx, y).size(0.3).color(semi_white(0.55 * c.a)).draw();
            ui.text(value).pos(lx + label_w, y).max_width(rc.w * 0.45).size(0.3).color(c).draw()
        };
        let r = info_line(ui, lb.bottom() + 0.02, tl!("label-composer").as_ref(), composer);
        let r = info_line(ui, r.bottom() + 0.012, tl!("label-illustrator").as_ref(), illustrator);
        info_line(ui, r.bottom() + 0.012, tl!("label-charter").as_ref(), charter);

        // 右上角：简介（有才显示），右对齐、自动换行。
        if !self.info.intro.trim().is_empty() {
            ui.text(self.info.intro.trim())
                .pos(rc.right() - pad, rc.y + 0.14)
                .anchor(1., 0.)
                .max_width(rc.w * 0.45)
                .size(0.3)
                .color(semi_white(c.a * 0.9))
                .multiline()
                .draw();
        }

        // 开始按钮
        let w = 0.2;
        let r = Rect::new(rc.right() - pad - w, rc.bottom() - pad - w, w, w);
        let (r, _) = self.play_btn.render_shadow(ui, r, t, c.a, |_| semi_white(0.3 * c.a));
        let r = r.feather(-0.035);
        ui.fill_rect(
            r,
            (
                if self.local_path.is_some() {
                    *self.icons.play
                } else {
                    *self.icons.download
                },
                r,
                ScaleType::Fit,
                c,
            ),
        );

        // 左下角：评级图标、准确度、分数；分数与右侧开始按钮竖直居中平齐。
        let mid = r.center().y;
        let score = self.record.as_ref().map(|it| it.score).unwrap_or_default();
        let score = (score as f64 / 1_000_000.0 * self.info.score_total as f64) as u32;
        let accuracy = self.record.as_ref().map(|it| it.accuracy).unwrap_or_default();
        let icon = self.record.as_ref().map_or(7, |it| icon_index(it.score as _, it.full_combo));
        let col = lx + 0.17;
        let r = ui
            .text(format!("{score:07}"))
            .pos(col, mid)
            .anchor(0., 0.5)
            .size(0.44)
            .color(c)
            .draw();
        let s = 0.14;
        let ri = Rect::new(lx + 0.005, mid - s * 0.5, s, s);
        ui.fill_rect(ri, (*self.rank_icons[icon], ri, ScaleType::Fit, c));
        let r = ui
            .text(format!("{:.2}%", accuracy * 100.))
            .pos(col, r.top() - 0.006)
            .anchor(0., 1.)
            .size(0.28)
            .color(semi_white(0.7 * c.a))
            .draw();

        // 云端排名入口在准确度上方。
        self.ldb_btn.set(ui, Rect::new(0., 0., 0., 0.));
        if self.info.id.is_some() {
            let h = 0.045;
            if let Some((rank, _)) = &self.ldb {
                let label = rank.as_ref().map_or_else(|| tl!("ldb-no-rank").into_owned(), |rank| format!("#{rank}"));
                let r = ui.text(label).pos(col, r.y - 0.008).anchor(0., 1.).size(0.28).color(c).draw();
                let lr = Rect::new(r.right() + 0.012, r.center().y - h * 0.5, h, h);
                ui.fill_rect(lr, (*self.icons.ldb, lr, ScaleType::Fit, c));
                self.ldb_btn.set(ui, Rect::new(r.x, r.y - 0.01, lr.right() - r.x, r.h + 0.02));
            } else {
                ui.loading(
                    col + 0.03,
                    r.y - 0.03,
                    t,
                    c,
                    LoadingParams {
                        radius: 0.02,
                        width: 0.005,
                        ..Default::default()
                    },
                );
            }
        }

        // 右上角：删除 / 编辑 / 练习 / 调整延迟 四个图标 + 其余菜单项的文字按钮
        ui.scope(|ui| {
            ui.dx(rc.right() - 0.04);
            ui.dy(rc.y + 0.05);
            let s = 0.065;
            let cc = semi_white(c.a * 0.4);
            if self.menu_btns.len() != self.menu_options.len()
                || self
                    .menu_btns
                    .iter()
                    .zip(self.menu_options.iter())
                    .any(|((id, _), other)| id != other)
            {
                self.menu_btns = self
                    .menu_options
                    .iter()
                    .map(|it| (*it, RectButton::new()))
                    .collect();
            }
            let icons = self.icons.clone();
            let mut x = 0.;
            let mut click = None;
            // 从右往左的固定顺序：删除、编辑、练习、调整延迟；其余项（联网相关的评分、审核等）继续往左排文字按钮。
            // 点中的项：图标在 `touch` 里判、文字按钮在这里判，都在下一帧 update 里执行。
            if let Some(i) = self.menu_options.iter().position(|it| *it == "delete") {
                if let Some(icon) = menu_icon(&icons, "delete") {
                    let slot = Rect::new(x - s, 0., s, s);
                    ui.fill_rect(slot, (**icon, slot, ScaleType::Fit, c));
                    self.menu_btns[i].1.set(ui, slot);
                    x = slot.x - 0.014;
                }
            }
            let slot = Rect::new(x - s, 0., s, s);
            ui.fill_rect(slot, (*icons.edit, slot, ScaleType::Fit, if self.local_path.is_some() { c } else { cc }));
            self.edit_btn.set(ui, slot);
            x = slot.x - 0.014;
            for opt in ["exercise", "offset"] {
                if let Some(i) = self.menu_options.iter().position(|it| *it == opt) {
                    if let Some(icon) = menu_icon(&icons, opt) {
                        let slot = Rect::new(x - s, 0., s, s);
                        ui.fill_rect(slot, (**icon, slot, ScaleType::Fit, c));
                        self.menu_btns[i].1.set(ui, slot);
                        x = slot.x - 0.014;
                    }
                }
            }
            for &option in self.menu_options.iter().rev() {
                if matches!(option, "delete" | "exercise" | "offset") {
                    continue;
                }
                let label = tl!(option);
                let m = ui.text(label.as_ref()).pos(0., 0.).size(0.42).measure();
                let w = m.w + 0.05;
                let slot = Rect::new(x - w, 0., w, s);
                if ui.button(&format!("song-menu-{option}"), slot, label.as_ref()) {
                    click = Some(option);
                }
                x = slot.x - 0.014;
            }
            if click.is_some() {
                self.menu_click = click;
            }
            // MODS 扳手与信息页入口都已隐藏：按钮收成零尺寸，避免还能点到。
            self.mod_btn.set(ui, Rect::new(0., 0., 0., 0.));
            self.info_btn.set(ui, Rect::new(0., 0., 0., 0.));
        });
        ui.scissor(None);

        if let Some(dl) = &mut self.downloading {
            dl.render(ui, t);
        }

        let rt = tm.real_time() as f32;
        if self.side_enter_time.is_finite() {
            let p = ((rt - self.side_enter_time.abs()) / EDIT_TRANSIT).min(1.);
            let p = 1. - (1. - p).powi(3);
            let p = if self.side_enter_time < 0. { 1. - p } else { p };
            ui.fill_rect(ui.screen_rect(), semi_black(p * 0.6));
            let w = self.side_content.width();
            let lf = f32::tween(&1.04, &(1. - w), p);
            ui.scope(|ui| {
                ui.dx(lf);
                ui.dy(-ui.top);
                let r = Rect::new(-0.2, 0., 0.2 + w, ui.top * 2.);
                ui.fill_rect(r, (Color::default(), (r.x, r.y), Color::new(0., 0., 0., p * 0.7), (r.right(), r.y)));

                match self.side_content {
                    SideContent::Edit => self.side_chart_info(ui, rt),
                    SideContent::Leaderboard => {
                        self.side_ldb(ui, rt);
                        Ok(())
                    }
                    SideContent::Info => {
                        self.side_info(ui, rt);
                        Ok(())
                    }
                    SideContent::Mods => {
                        self.side_mods(ui, rt);
                        Ok(())
                    }
                }
            })?;
        }

        if self.save_task.is_some() {
            ui.full_loading(tl!("edit-saving"), t);
        }
        if self.upload_task.is_some() {
            ui.full_loading(tl!("uploading"), t);
        }
        if self.review_task.is_some() {
            ui.full_loading(tl!("review-doing"), t);
        }
        if self.edit_tags_task.is_some() || self.rate_task.is_some() {
            ui.full_loading("", t);
        }
        let rt = tm.real_time() as f32;
        self.tags.render(ui, rt);
        self.rate_dialog.render(ui, rt);

        self.sf.render(ui, t);

        Ok(())
    }

    fn next_scene(&mut self, tm: &mut TimeManager) -> NextScene {
        if let Some(scene) = self.next_scene.take().or_else(|| self.sf.next_scene(tm.now() as _)) {
            if let Some(music) = &mut self.preview {
                let _ = music.pause();
            }
            scene
        } else {
            NextScene::default()
        }
    }
}

/// 菜单项对应的图标；没有专门图标的项返回 `None`，改用文字按钮。
fn menu_icon<'a>(icons: &'a Icons, option: &str) -> Option<&'a SafeTexture> {
    match option {
        "delete" => Some(&icons.delete),
        "exercise" => Some(&icons.homework),
        "offset" => Some(&icons.clock),
        _ => None,
    }
}
