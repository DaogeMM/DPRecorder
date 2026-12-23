use super::{
    BlockArea, BlockAreaRenderer, BlockGroup, BpmList, Effect, JudgeLine, JudgeLineKind, Matrix, NextArea, NoiseLayer, NoteKind, Point, Resource, UIElement, Vector,
};
use crate::{
    core::Object,
    fs::FileSystem,
    judge::JudgeStatus,
    ui::{TextPainter, Ui},
};
use anyhow::{Context, Result};
use macroquad::prelude::*;
use nalgebra::Rotation2;
use rustc_hash::FxHashMap;
use sasa::AudioClip;
use std::cell::RefCell;

#[derive(Default)]
pub struct ChartExtra {
    pub effects: Vec<Effect>,
    pub global_effects: Vec<Effect>,
    #[cfg(feature = "video")]
    pub videos: Vec<(super::Video, Option<super::VideoAttach>)>,
}

#[derive(Default)]
pub struct ChartSettings {
    pub pe_alpha_extension: bool,
    pub line_reference_y_axis: bool,
}

pub type HitSoundMap = FxHashMap<String, AudioClip>;
const PROGRESS_BAR_COLOR: Color = Color::new(0.565, 0.565, 0.565, 1.0);

pub struct Chart {
    pub offset: f64,
    pub lines: Vec<JudgeLine>,
    /// Rizline 谱面的**原始数据**：只有 `chart.json` 谱面才有，画面由 [`crate::rizline`] 的
    /// 原生管线画，`lines` 只管判定与进度条。
    pub rizline: Option<crate::rizline::Chart>,
    /// Phigros 谱面附带的 Riztime（`riztime` 字段）：只负责背景圆与底色。
    pub riztime: Option<crate::core::riztime::Riztime>,
    pub bpm_list: RefCell<BpmList>,
    pub settings: ChartSettings,
    pub extra: ChartExtra,
    pub hitsounds: HitSoundMap,
    pub fonts: Vec<RefCell<TextPainter>>,
    /// Phigros 4.0 剧情遮挡区域（`blockAreaList`），时间单位是**秒**
    pub block_areas: Vec<BlockArea>,
    /// rpe-next v220 噪域（同一份 `blockAreaList` 里另一套字段的条目），时间单位是**全局 beat**，
    /// 解析时就靠谱面 BPM 表换算成秒了。
    pub next_block_areas: Vec<NextArea>,
    /// rpe-next v230 的噪域层（`noiseAreaLayers`）：每条噪域按 `layerId` 归到其中一层。
    ///
    /// 没有层字段的谱面只有一层 `default`（见 [`super::NoiseLayers`]），旧谱面的行为不变。
    pub next_noise_layers: Vec<NoiseLayer>,
    noise_reveal_texture: RefCell<Option<crate::ext::SafeTexture>>,
    pub(crate) noise_skins: Vec<Option<super::block_area::skin::Skin>>,
    /// rpe-next 噪域的遮挡规则：为真时层内只有**恰好一次**反转才算减掉覆盖（v230 的层模型
    /// 与 `noiseAreaOptions.ignoreTripleInversion` 都走这一套），为假时按奇偶规则。
    pub next_single_inversion: bool,
    /// 这一帧被噪域吞掉的触摸（`(手指 id, chart 坐标)`）：处于 `Active` 相位噪域里的手指。
    ///
    /// 官方语义：这些触点**不参与判定**（下面的按键打不中），同时噪域上会以它们为圆心
    /// 亮一圈 hover 光晕，手指不离开就一直亮。判定每帧重算，所以松手即清空。
    pub blocked_touches: Vec<(u64, Vector)>,
    /// 「噪域复用」的归组结果：每个「噪域」以及它各次出现的窗口（`BlockGroup`）。
    /// 解析时无条件算好；用不用它编号由 `config.block_area_reuse` 决定。
    pub block_groups: Vec<BlockGroup>,
    block_area_renderer: RefCell<BlockAreaRenderer>,

    order: Vec<usize>,
    /// 每种 UI 元素绑到了哪条判定线（下标 = `UIElement as usize - 1`）。
    ///
    /// 长度必须覆盖 `UIElement` 的最大编号：`with_element` 按 `element as usize - 1` 取，
    /// 加了新元素而没扩这里会直接越界 panic。
    attach_ui: [Option<usize>; 8],
    trs: Vec<Matrix>,
    /// 「谱面修改」是否已经落到这份谱面上。
    ///
    /// 渲染器为了先拿到改过的按键（离线打击音轨按它铺），会在交给 `GameScene` 之前先改一遍；
    /// 之后 `GameScene` 按同一份配置再改一遍就成了改两次（复制音符会变成平方）。
    /// 所以改过一次就在这里记下，`apply_chart_mods` 自己挡掉第二次。
    ///
    /// 配置里的改谱开关在这一趟之后**仍然保持打开**：纯配置谱面 / 定轨谱面的画面（拍平、噪域、
    /// 判定范围）渲染时还要读它们，清掉就没画面了。
    chart_mods_applied: bool,
    /// 「卡顿变速」是否已经落到这份谱面上：与 `chart_mods_applied` 同理，渲染器先改一遍、
    /// `GameScene` 再按同一份配置调一次时不能把曲线叠两层。
    stutter_speed_applied: bool,
    /// 「谱面倒放」是否已经翻过（同一份谱面只翻一次，见 [`Self::reverse`]）。
    pub reversed: bool,
    /// 「分数策略」：谱面包根上的 `strategy.json`（Editor 的分数计算器写进去的）。
    ///
    /// AUTOPLAY 判定时按它把点名的按键打成 Good / Bad / Miss（见 `crate::score`）；
    /// 为空表示这张谱面没有策略，一切照旧。
    pub score_strategy: Option<crate::score::ScoreStrategy>,
}

pub struct ElementTransform {
    pub model: Matrix,
    pub rotation: Matrix,
    pub color: Color,
}

impl ElementTransform {
    pub fn map_point(&self, x: f32, y: f32) -> Vector {
        let point = self.model.transform_point(&Point::new(x, y));
        Vector::new(point.x, point.y)
    }

    pub fn rigid_at(&self, x: f32, y: f32) -> Option<Matrix> {
        let col = self.model.column(1);
        let sy = (col[0] * col[0] + col[1] * col[1]).sqrt();
        if sy.abs() < f32::EPSILON {
            return None;
        }
        let head = Matrix::new_translation(&self.map_point(x, y))
            * self.rotation
            * Matrix::new_nonuniform_scaling(&Vector::new(1., sy));
        Some(self.model.try_inverse()? * head)
    }
}

/// 本帧真正参与判定的噪域：渲染画什么，判定就挡什么。
///
/// 渲染侧的噪域开关不止「总开关」一个（见 [`Chart::render_block_area`]），判定单独按谱面自带的
/// `block_areas` 算就会两头都错：画出来的合成噪域不挡，画不出来的原谱噪域反而挡。
pub struct TouchNoise {
    /// 谱面自带的 `block_areas` / `next_block_areas` 是否算噪域
    pub chart_areas: bool,
    /// 整屏算噪域，只有 `rects` 是能按的洞（强制定位）
    pub fullscreen: bool,
    /// `fullscreen` 时是洞，否则是噪域本体（反向强制定位、纯配置的按键噪域）
    pub rects: Vec<[f32; 4]>,
}

impl Chart {
    pub fn new(
        offset: f64,
        lines: Vec<JudgeLine>,
        bpm_list: BpmList,
        settings: ChartSettings,
        extra: ChartExtra,
        hitsounds: HitSoundMap,
        fonts: Vec<RefCell<TextPainter>>,
    ) -> Self {
        let mut attach_ui = [None; 8];
        let mut order = (0..lines.len())
            .filter(|it| {
                if let Some(element) = lines[*it].attach_ui {
                    attach_ui[element as usize - 1] = Some(*it);
                    false
                } else {
                    true
                }
            })
            .collect::<Vec<_>>();
        order.sort_unstable_by_key(|it| (lines[*it].z_index, *it));
        let trs = Vec::with_capacity(lines.len());
        Self {
            offset,
            lines,
            rizline: None,
            riztime: None,
            bpm_list: RefCell::new(bpm_list),
            settings,
            extra,

            order,
            attach_ui,
            hitsounds,
            fonts,
            block_areas: Vec::new(),
            next_block_areas: Vec::new(),
            next_noise_layers: Vec::new(),
            noise_skins: Vec::new(),
            noise_reveal_texture: RefCell::new(None),
            next_single_inversion: false,
            blocked_touches: Vec::new(),
            block_groups: Vec::new(),
            block_area_renderer: RefCell::new(BlockAreaRenderer::default()),
            trs,
            chart_mods_applied: false,
            stutter_speed_applied: false,
            reversed: false,
            score_strategy: None,
        }
    }

    /// 「谱面修改」的统一入口（见 `core::chart_mod`）：纯配置谱面、定轨谱面、旋转式谱面、扫线式谱面、
    /// 隐藏按键与按键那一层都在这里落到谱面上。**八类互斥**，同一时刻只有一类生效
    /// （见 `chart_mod::Mods::from_config`）；按键那一层的落地顺序就是用户勾选的先后（`mods.steps`）。
    ///
    /// 其中几步要改判定线布局，得在这里落地：「纯配置谱面」还会**新增**左右两条竖判定线，「旋转式谱面」
    /// 追加一条扫过的判定线，「扫线式谱面」追加扫动线与两条安全区界线，而 `render` / `render_pending_tint`
    /// 只遍历 `order`，所以新判定线要按 `new` 里同一套规则补进去；「陈列按键」会把整张谱面收到一条基准线
    /// 上、其余判定线删掉，所以落地之后要按同一条规则重建绘制顺序与 `attach_ui` 索引表 —— 界面判定线与
    /// 贴图 / 文字 / 画笔判定线一并保留。其余各项只动按键自己，交给 `chart_mod::apply_step`。
    ///
    /// 结尾统一收尾一次（重算双押提示、重建判定线缓存，见 `chart_mod::finish`）：缓存按 `above` /
    /// `speed` / 长按尾端分桶，这几样都可能被前面的功能改过。
    ///
    /// `aspect` 是屏幕纵横比（转换发生在 `GameScene` 里，`Resource` 已经建好，由调用方给）；
    /// `track_end` 是音乐结束的时刻（秒），长条延长把它前面的留白处当长按尾端。
    ///
    /// 同一份谱面只改一次：渲染器为了先拿到改过的按键（离线打击音轨按它铺）会提前改一遍，
    /// 之后 `GameScene` 再按同一份配置调一次就直接返回，不会改两遍。
    pub fn apply_chart_mods(&mut self, mods: &super::chart_mod::Mods, aspect: f32, track_end: f64) {
        if mods.is_empty() {
            return;
        }
        // 渲染器会先改一遍再交给 `GameScene`（见 `chart_mods_applied` 的说明），第二次直接跳过。
        if self.chart_mods_applied {
            return;
        }
        self.chart_mods_applied = true;
        let mut rng = super::chart_mod::rng();
        // 定轨谱面与纯配置谱面互斥，所以它出现时一定是单独一类，直接当第一步。
        if let Some(lanes) = &mods.lane {
            super::fixed_lane::apply(&mut self.lines, lanes, aspect);
        }
        // 旋转式谱面同理，并且会在末尾追加一条扫过的判定线，得补进绘制顺序里。
        if let Some(rotary) = &mods.rotary {
            let before = self.lines.len();
            super::rotary::apply(&mut self.lines, rotary, aspect);
            if self.lines.len() > before {
                self.order.extend(before..self.lines.len());
                self.order.sort_unstable_by_key(|it| (self.lines[*it].z_index, *it));
            }
        }
        // 扫线式谱面：末尾追加「扫动的判定线 + 两条安全区界线」三条，同样要补进绘制顺序。
        if let Some(sweep) = &mods.sweep {
            let before = self.lines.len();
            super::sweep::apply(&mut self.lines, sweep, aspect);
            if self.lines.len() > before {
                self.order.extend(before..self.lines.len());
                self.order.sort_unstable_by_key(|it| (self.lines[*it].z_index, *it));
            }
        }
        for step in &mods.steps {
            match step {
                super::chart_mod::Step::Pure(pure) => {
                    let before = self.lines.len();
                    // 方块列表要借给转换（判按键在不在噪域里），转换又要可变借用 `lines`，所以先搬出来再放回。
                    let areas = std::mem::take(&mut self.block_areas);
                    let noise = pure.noise.then(|| super::pure_config::Noise { areas: &areas });
                    super::pure_config::apply(&mut self.lines, pure.line_y, pure.speed, pure.side, noise, aspect);
                    self.block_areas = areas;
                    if self.lines.len() > before {
                        self.order.extend(before..self.lines.len());
                        self.order.sort_unstable_by_key(|it| (self.lines[*it].z_index, *it));
                    }
                }
                super::chart_mod::Step::Arrange(arrange) => {
                    if let Some(base) = super::chart_mod::arrange_notes(&mut self.lines, arrange) {
                        self.keep_line(base);
                    }
                }
                step => {
                    let mut bpm_list = self.bpm_list.borrow_mut();
                    super::chart_mod::apply_step(&mut self.lines, &mut bpm_list, step, track_end, &mut rng);
                }
            }
        }
        if mods.hide {
            super::chart_mod::hide_notes(&mut self.lines);
        }
        super::chart_mod::finish(&mut self.lines);
    }

    /// 全谱卡顿变速（见 `core::stutter_speed`）：谱面修改之后再整体叠一层。
    ///
    /// 它不算「谱面修改」，也不走 `Mods`，所以谱面修改开着时照样能叠；但同一份谱面只该生效一次，
    /// 渲染器先改一遍、`GameScene` 再调一次时由 `stutter_speed_applied` 挡掉。
    /// `track_end` 用来把曲线铺满整局（与谱面修改那份是同一个终点）。
    pub fn apply_stutter_speed(&mut self, interval: f64, freeze: f64, track_end: f64) {
        if self.stutter_speed_applied {
            return;
        }
        self.stutter_speed_applied = true;
        super::stutter_speed::apply(&mut self.lines, interval, freeze, track_end);
        super::chart_mod::finish(&mut self.lines);
    }

    /// 「谱面倒放」：把整张谱面沿时间轴翻过来，`t' = axis * 2 - t`，之后照常正向播放。
    ///
    /// 按键的判定时刻、长按两端、判定线 / 按键的全部动画、噪域与特效的生效区间、视频的出场时刻
    /// 都跟着镜像；按键的落点（判定线）不变 —— 倒着放的是「什么时候判」，不是「判在哪」。
    /// 音乐要按同一个镜像轴倒过来（渲染器负责），`axis` 里的 `- offset` 就是为了让两边逐样本对齐：
    /// 按键音在 `t + offset` 响，倒过来的音乐在 `2 * axis + 2 * offset - t` 处才是原来那段。
    ///
    /// 同一份谱面只翻一次：渲染器为了先拿到翻过的按键（离线打击音轨按它铺）会提前翻一遍，
    /// `GameScene` 之后按同一份配置再调时不重复翻。
    pub fn reverse(&mut self, axis: f64) {
        if self.reversed {
            return;
        }
        self.reversed = true;
        let total = axis * 2.;
        for line in &mut self.lines {
            line.reverse(total);
        }
        for effect in self.extra.effects.iter_mut().chain(self.extra.global_effects.iter_mut()) {
            effect.reverse(total);
        }
        for (video, _) in self.extra.videos.iter_mut() {
            video.reverse(total);
        }
        for area in &mut self.block_areas {
            area.reverse(total);
        }
    }

    /// 谱面里最晚的一个时间点（按键、动画关键帧、特效区间、视频出场），倒放选址用。
    ///
    /// 镜像轴要压在它后面，否则「写到音乐结束之后的按键」翻过来会变成负时间、整颗消失。
    pub fn max_time(&self) -> f64 {
        let mut max = 0.0f64;
        for line in &self.lines {
            max = max.max(line.max_time());
        }
        for effect in self.extra.effects.iter().chain(self.extra.global_effects.iter()) {
            max = max.max(effect.max_time());
        }
        for (video, _) in &self.extra.videos {
            max = max.max(video.max_time());
        }
        for area in &self.block_areas {
            max = max.max(area.disappear_time);
        }
        max
    }

    /// 谱面里最后一个按键结束的时刻：长条取尾端，其余取判定时刻；没有按键时为 `0`。
    ///
    /// 谱面允许按键写到音乐结束之后（长条尾端写成整曲长度之外很常见），而 `Resource::new` 把
    /// `track_length` 封顶在音乐长度。`GameScene` 与渲染器据此把这一局的结束时刻往后放，否则
    /// 最后那几个按键会播到一半就被切掉。
    pub fn last_note_time(&self) -> f64 {
        self.lines
            .iter()
            .flat_map(|it| it.notes.iter())
            .map(|note| match &note.kind {
                NoteKind::Hold { end_time, .. } => end_time.max(note.time),
                _ => note.time,
            })
            .filter(|time| time.is_finite())
            .fold(0., f64::max)
    }

    /// 只留 `base` 这一条判定线（「陈列按键」之后）：其余可改判定线连同按键一起丢掉，界面判定线与
    /// 贴图 / 文字 / 画笔判定线保留，再按 `new` 里那套规则重建 `order` 与 `attach_ui`。
    fn keep_line(&mut self, base: usize) {
        let mut index = 0;
        self.lines.retain(|line| {
            let keep = index == base || line.attach_ui.is_some() || !matches!(line.kind, JudgeLineKind::Normal);
            index += 1;
            keep
        });

        let mut attach_ui = [None; 8];
        let mut order = Vec::with_capacity(self.lines.len());
        for (index, line) in self.lines.iter().enumerate() {
            match line.attach_ui {
                Some(element) => attach_ui[element as usize - 1] = Some(index),
                None => order.push(index),
            }
        }
        order.sort_unstable_by_key(|it| (self.lines[*it].z_index, *it));
        self.attach_ui = attach_ui;
        self.order = order;

        // 视频挂载记的是判定线下标（`VideoAttach::line`），删过判定线之后要收回到范围内
        #[cfg(feature = "video")]
        for (_, attach) in self.extra.videos.iter_mut() {
            if let Some(attach) = attach {
                attach.line = attach.line.min(self.lines.len().saturating_sub(1));
            }
        }
    }

    /// 设置剧情遮挡区域的外观参数。
    pub fn with_block_area_style(self, f: impl FnOnce(&mut super::BlockAreaStyle)) -> Self {
        f(&mut self.block_area_renderer.borrow_mut().style);
        self
    }

    /// 这种 UI 元素是否绑到了某条判定线上。
    #[inline]
    pub fn has_element(&self, element: UIElement) -> bool {
        self.attach_ui[element as usize - 1].is_some()
    }

    /// 没绑定判定线时这种 UI 元素用的颜色。
    fn element_default_color(element: UIElement) -> Color {
        if matches!(element, UIElement::Bar) {
            PROGRESS_BAR_COLOR
        } else {
            WHITE
        }
    }

    fn element_transform(
        &self,
        res: &Resource,
        element: UIElement,
        scale_point: Option<(f32, f32)>,
        rotation_point: Option<(f32, f32)>,
    ) -> Option<ElementTransform> {
        let id = self.attach_ui[element as usize - 1]?;
        let lines = &self.lines;
        let line = &lines[id];
        let object = &line.object;
        let angle = -line.fetch_rot(lines).to_radians();
        let mut tr = line.fetch_pos(res, lines);
        tr.y *= -res.aspect_ratio;
        tr.x *= res.aspect_ratio;
        let scale = object.now_scale_wrt_point(scale_point.map_or_else(|| Vector::default(), |(x, y)| Vector::new(x, y)));
        let rotation = Object::new_rotation_wrt_point(
            Rotation2::new(angle),
            rotation_point.map_or_else(|| Vector::default(), |(x, y)| Vector::new(x, y)),
        );
        let mut color = line.color.now_opt().unwrap_or_else(|| Self::element_default_color(element));
        color.a *= object.now_alpha().max(0.);
        Some(ElementTransform {
            model: Matrix::new_translation(&tr) * rotation * scale,
            rotation: Object::new_rotation_wrt_point(Rotation2::new(angle), Vector::default()),
            color,
        })
    }

    #[inline]
    pub fn with_element<R>(
        &self,
        ui: &mut Ui,
        res: &Resource,
        element: UIElement,
        scale_point: Option<(f32, f32)>,
        rotation_point: Option<(f32, f32)>,
        f: impl FnOnce(&mut Ui, Color) -> R,
    ) -> R {
        self.with_element_transform(ui, res, element, scale_point, rotation_point, |ui, color, _| f(ui, color))
    }

    #[inline]
    pub fn with_element_transform<R>(
        &self,
        ui: &mut Ui,
        res: &Resource,
        element: UIElement,
        scale_point: Option<(f32, f32)>,
        rotation_point: Option<(f32, f32)>,
        f: impl FnOnce(&mut Ui, Color, &ElementTransform) -> R,
    ) -> R {
        let transform = self
            .element_transform(res, element, scale_point, rotation_point)
            .unwrap_or_else(|| ElementTransform { model: Matrix::identity(), rotation: Matrix::identity(), color: Self::element_default_color(element) });
        let color = transform.color;
        ui.with(transform.model, |ui| f(ui, color, &transform))
    }

    pub async fn load_textures(&mut self, fs: &mut dyn FileSystem) -> Result<()> {
        for line in &mut self.lines {
            if let JudgeLineKind::Texture(tex, path) = &mut line.kind {
                *tex = image::load_from_memory(&fs.load_file(path).await.with_context(|| format!("failed to load illustration {path}"))?)?.into();
            }
        }
        Ok(())
    }

    pub(crate) fn has_noise_skin(&self) -> bool {
        self.noise_skins.iter().any(Option::is_some)
    }

    fn reset_noise_skins(&self) {
        for skin in self.noise_skins.iter().flatten() {
            skin.reset();
        }
    }

    pub fn reset(&mut self) {
        self.reset_noise_skins();
        self.lines.iter_mut().flat_map(|it| it.notes.iter_mut()).for_each(|note| {
            note.judge = JudgeStatus::NotJudged;
            note.protected = false;
            note.object.set_time(0.0);
        });
        for line in &mut self.lines {
            line.cache.reset(&mut line.notes);
        }
        super::block_area::reset_native_block_effects();
    }

    /// 播放头被往回拖到 `time` 之后调用：等价于「从 `time` 处重新开局」——`time` 之前的音符
    /// 保持已经判定的样子（不参与判定、也不再出现在屏幕上），之后的音符回到「还没到来」。
    ///
    /// ⚠️ 不能改用 `reset()`：它把每个音符都改成 `NotJudged`、动画时刻归零，判定器重扫时会
    /// 把回退点之前的音符**一口气全判掉**，音符也会以开局那一刻的样子堆在判定线上。
    pub fn rewind_to(&mut self, time: f64) {
        self.reset_noise_skins();
        self.lines.iter_mut().flat_map(|it| it.notes.iter_mut()).for_each(|note| {
            if note.time >= time {
                note.judge = JudgeStatus::NotJudged;
            } else if matches!(note.judge, JudgeStatus::Hold(..)) {
                // 回退点落在一根长条中间：那根长条已经按不下去了，直接结束掉，
                // 免得它带着「正在按住」的状态挂在屏幕上。
                note.judge = JudgeStatus::Judged;
            }
            note.protected = false;
            note.object.set_time(time);
        });
        for line in &mut self.lines {
            line.cache.reset(&mut line.notes);
        }
        super::block_area::reset_native_block_effects();
    }

    pub fn update(&mut self, res: &mut Resource) {
        for line in &mut self.lines {
            line.object.set_time(res.time);
        }
        self.trs.clear();
        self.trs.extend(self.lines.iter().map(|it| it.now_transform(res, &self.lines)));
        let mut guard = self.bpm_list.borrow_mut();
        for (index, (line, tr)) in self.lines.iter_mut().zip(self.trs.drain(..)).enumerate() {
            line.update(res, tr, &mut guard, index);
        }
        drop(guard);
        // 旋转式谱面的按键位置是常量，可见性全靠烘焙好的 `object.alpha`。按键的动画时刻平时只由
        // `Note::update` 推进，而它只管还在 `update_order` 里的按键，判掉之后 alpha 会冻在旧时刻上
        //（见 `rotary::sync_visibility` 的说明），所以这里统一喂一遍当前时刻。扫线式谱面同理。
        if res.config.rotary_chart || res.config.sweep_chart {
            super::rotary::sync_visibility(&mut self.lines, res.time);
        }
        for effect in &mut self.extra.effects {
            effect.update(res);
        }
        #[cfg(feature = "video")]
        for (video, _) in &mut self.extra.videos {
            if let Err(err) = video.update(res.time) {
                tracing::warn!("video error: {err:?}");
            }
        }
    }

    // 只有 video 那条渲染路径（见下面的 `render`）用它，关掉 video 的构建里用不上。
    #[cfg(feature = "video")]
    fn hex_to_color(hex: &str, fallback: Color) -> Color {
        let hex = hex.strip_prefix('#').unwrap_or(hex);
        if hex.len() != 6 {
            return fallback;
        }
        match u8::from_str_radix(&hex[0..2], 16) {
            Ok(r) => {
                let g = u8::from_str_radix(&hex[2..4], 16).unwrap_or(fallback.g as u8 * 255);
                let b = u8::from_str_radix(&hex[4..6], 16).unwrap_or(fallback.b as u8 * 255);
                Color::new(r as f32 / 255., g as f32 / 255., b as f32 / 255., 1.0)
            }
            Err(_) => fallback,
        }
    }

    pub fn render(&self, ui: &mut Ui, res: &mut Resource) {
        // 「待判按键」：每帧重新收敛一次「判定时刻最靠前的那个还没判定的按键」
        //（`Note::render` 顺手往小里更新），染色那一趟靠它认出要染色的按键。
        res.pending_note_time.set(f64::INFINITY);
        res.riztime = self.riztime.clone();
        let chart_model = res.chart_model();
        res.apply_model_of(&chart_model, |res| {
            #[cfg(feature = "video")]
            for (video, attach) in &self.extra.videos {
                if let Some(attach) = attach {
                    let line = &self.lines[attach.line];
                    let hex_str = &res.config.linecolor;
                    let global_default_color = Self::hex_to_color(hex_str, res.judge_line_color);
                    let color = line.color.now_opt().unwrap_or(global_default_color);
                    let line_scale = line.object.scale.now_with_def(1.0, 1.0);
                    let mat = Rotation2::new(self.lines[attach.line].fetch_rot(&self.lines).to_radians() * attach.rotation_factor)
                        .to_homogeneous()
                        .append_translation(
                            &self.lines[attach.line]
                                .fetch_pos(res, &self.lines)
                                .component_mul(&Vector::new(attach.position_x_factor, attach.position_y_factor)),
                        );
                    res.apply_model_of(&mat.append_nonuniform_scaling(&Vector::new(1., -1.)), |res| {
                        video.render(res.time, res.aspect_ratio, color, Some((line_scale.x, line_scale.y, attach.scale_x_mode, attach.scale_y_mode)));
                    });
                } else {
                    res.apply_model_of(&Matrix::identity().append_nonuniform_scaling(&Vector::new(1., -1.)), |res| {
                        video.render(res.time, res.aspect_ratio, WHITE, None);
                    });
                }
            }

            // 「痉挛SP」：正中的插画垫在判定线与按键下面。
            crate::core::jingluan_sp::render(res);

            // 「もぺもぺSP」：整屏红色蒙板同样垫在判定线与按键下面（只压背景）。
            crate::core::mopemope_sp::render(res);

            // 「Clock Paradox」：正中的白线大表盘同样垫在判定线与按键下面。
            crate::core::clock_paradox_sp::render(res);

            // Riztime：挑战时段的背景圆同样垫在判定线与按键下面。
            if let Some(riztime) = &res.riztime {
                // 透明 / 鬼影背景不能画圆；纯色背景是整屏底色，也不叠圆。
                if !res.config.transparent_bg && !res.config.ghost_effect && res.config.solid_bg.is_none() {
                    riztime.render_background(res.time, res.aspect_ratio);
                }
            }

            // 「实时 BPM 染色」：每帧先统计一次全谱的「主流 BPM」——拥有按键最多的那个 BPM 值。
            // 统计口径是按键个数而不是时长：染色是按颗的，按键多的那个 BPM 才该算「主流」。
            // 放在渲染入口而不是按键里，是因为这个值要看全谱；每帧只多一次 O(按键数) 的遍历。
            let mut guard = self.bpm_list.borrow_mut();
            if res.config.chart_debug_ui && res.config.chart_debug_ui_bpm_color {
                let mut counted: Vec<(i64, f64, u32)> = Vec::new();
                for (line_id, line) in self.lines.iter().enumerate() {
                    for note in &line.notes {
                        if note.fake {
                            continue;
                        }
                        let bpm = guard.bpm_at(note.time, line_id);
                        let key = (bpm * 1000.).round() as i64;
                        match counted.iter_mut().find(|(k, _, _)| *k == key) {
                            Some((_, _, count)) => *count += 1,
                            None => counted.push((key, bpm, 1)),
                        }
                    }
                }
                let mut best = (0., 0u32);
                for (_, bpm, count) in counted {
                    if count > best.1 {
                        best = (bpm, count);
                    }
                }
                res.chart_debug_main_bpm.set(best.0);
            } else {
                res.chart_debug_main_bpm.set(f64::NAN);
            }
            for id in &self.order {
                // 「痉挛SP」：谱面里摆在正中、没有音符、只用来被插画顶替的判定线不画
                //（不管谱面把它们的 `alpha` 写成多少）；按键所在那根线照常显示。
                if res.config.jingluan_sp_mode && self.lines[*id].notes.is_empty() {
                    continue;
                }
                self.lines[*id].render(ui, res, &self.lines, &mut guard, &self.settings, *id);
            }
            drop(guard);

            res.note_buffer.borrow_mut().draw_all();

            if res.config.aggressive_note {
                res.note_pos_map.clear();
            }

            // 拖影不建 `chart_target`（见 `Resource::update_size`），这里也就没有
            // 多重采样需要解析。
            if res.config.sample_count > 1 && !res.keep_frame() {
                unsafe { get_internal_gl() }.flush();
                if let Some(target) = &res.chart_target {
                    target.blit();
                }
            }
        });
    }

    /// 只画判定线与按键（不画视频 / 背景附加层），由调用方设置深度过滤与渲染目标；
    /// 用于 `targetRange` 的透明对象层。
    pub(crate) fn render_masked_objects(&self, ui: &mut Ui, res: &mut Resource) {
        let chart_model = res.chart_model();
        res.apply_model_of(&chart_model, |res| {
            let mut guard = self.bpm_list.borrow_mut();
            for id in &self.order {
                if res.config.jingluan_sp_mode && self.lines[*id].notes.is_empty() {
                    continue;
                }
                self.lines[*id].render(ui, res, &self.lines, &mut guard, &self.settings, *id);
            }
            drop(guard);
            res.note_buffer.borrow_mut().draw_all();
        });
    }

    /// 谱面里判定线与按键实际用到的深度（去重）。`targetRange` 的深度段据此跳过空段，
    /// 避免把效果作用在完全没有对象的透明层上。
    pub(crate) fn object_depths(&self) -> Vec<f32> {
        let mut depths = Vec::new();
        for line in &self.lines {
            if !depths.contains(&line.depth) {
                depths.push(line.depth);
            }
            for note in &line.notes {
                if !depths.contains(&note.depth) {
                    depths.push(note.depth);
                }
            }
        }
        depths
    }

    /// 「待判按键」染色：把判定时刻最靠前的那个按键**用他自己的绘制代码**再画一遍，只换颜色。
    ///
    /// 为什么照抄 `Chart::render` 这一小段、而不是自己拿矩阵重画一份贴图：按键的绘制里还有
    /// 长条本体 / 头尾、双押提示贴图、淡出、旋转与移动时间等一大堆规则，自己复刻
    /// 必然对不上。这里只是把 `pending_tint` 打开，
    /// `Note::render` 就会跳过别的按键与判定范围 / 强制定位等副作用、`JudgeLine::render` 会跳过
    /// 判定线本体，于是同一段代码把目标按键按新颜色原样画一遍。
    ///
    /// 调用点在 `Game::render` 的噪域那一趟**之后**（相机与谱面那一趟完全一致），所以染色压在
    /// 噪域之上。注意这里**不能**再 `chart_target.blit()`：那次 blit 会把多重采样 FBO 解析回
    /// `output()`，正好把刚染好的按键盖掉。
    pub fn render_pending_tint(&self, ui: &mut Ui, res: &mut Resource) {
        res.pending_tint.set(true);
        let chart_model = res.chart_model();
        res.apply_model_of(&chart_model, |res| {
            let mut guard = self.bpm_list.borrow_mut();
            for id in &self.order {
                self.lines[*id].render(ui, res, &self.lines, &mut guard, &self.settings, *id);
            }
            drop(guard);

            res.note_buffer.borrow_mut().draw_all();
            if res.config.aggressive_note {
                res.note_pos_map.clear();
            }
        });
        res.pending_tint.set(false);
    }

    /// 方块（Phigros 4.0 剧情遮挡区域）图层。
    ///
    /// **调用点在 `Game::render` 的 UI 之后**，所以它压在所有东西上面：判定线、音符、
    /// 分数 / 连击 / 暂停键（`renderUiPause` 等）。原版 `index/` 里方块属于背景层
    /// （`render_scene(bg)` 里画、按键永远在上面），本仓库把它放在最高层。
    ///
    /// 注意必须在 MSAA `blit()` **之后**调用：blit 会把多重采样 FBO 解析成
    /// `chart_target.output()`，之后屏幕上显示的就是那张已经解析好的纹理，所以这里直接
    /// 写 `output()`，写进多重采样输入 FBO 反而会被丢掉。
    pub(crate) fn render_noise_reveal(&self, res: &Resource) {
        if !res.config.render_block_area || res.config.fixed_lane_chart || res.config.chart_mod_arrange
            || res.config.pure_config_chart || res.config.rotary_chart || res.config.sweep_chart
        {
            return;
        }
        use super::block_area::{next, reveal};
        let native = super::block_area::collect_zones(
            &self.block_areas,
            res.time,
            res.aspect_ratio,
            false,
            res.config.block_area_swap_activation,
        );
        if !res.config.block_area_reveal_cutouts {
            reveal::draw_individual(res, native.into_iter().chain(next::zones(&self.next_block_areas, res.time, res.aspect_ratio)));
            return;
        }
        let (_, _, vw, vh) = res.last_vp;
        let scale = (1280. / vw.max(vh).max(1) as f32).min(1.);
        let width = (vw as f32 * scale).round().max(1.) as usize;
        let height = (vh as f32 * scale).round().max(1.) as usize;
        let mut state = vec![0; width * height];
        reveal::combine(&mut state, width, height, res, &native, false);
        for areas in self.next_block_areas.chunk_by(|a, b| a.layer() == b.layer()) {
            let zones = next::zones(areas, res.time, res.aspect_ratio);
            reveal::combine(&mut state, width, height, res, &zones, self.next_single_inversion);
        }
        if !state.iter().any(|&value| value != 0) {
            return;
        }
        let rgba = reveal::outline(
            &state, width, height, res.config.block_area_normal_color,
            res.config.block_area_reveal_alpha.clamp(0., 1.), res.config.block_area_reveal_outline,
        );
        let mut cached = self.noise_reveal_texture.borrow_mut();
        if let Some(texture) = cached.as_ref().filter(|t| t.width() == width as f32 && t.height() == height as f32) {
            texture.update(&Image { bytes: rgba, width: width as u16, height: height as u16 });
        } else {
            let texture = Texture2D::from_rgba8(width as u16, height as u16, &rgba);
            texture.set_filter(FilterMode::Nearest);
            *cached = Some(texture.into());
        }
        let top = 1. / res.aspect_ratio;
        draw_texture_ex(
            **cached.as_ref().unwrap(), -1., -top, WHITE,
            DrawTextureParams { dest_size: Some(vec2(2., 2. * top)), ..Default::default() },
        );
    }

    /// 本帧的噪域口径：与 [`Self::render_block_area`] 的开关、提前返回条件一一对应。
    ///
    /// - 揭示模式不画噪域本体、只给谱面自带的方块描一圈轮廓，所以只有原谱方块算噪域；
    /// - 拍平类谱面（定轨 / 陈列 / 旋转 / 扫线）整层不画 ⇒ 没有噪域；
    /// - 纯配置谱面不画谱面自带的方块（拍平后坐标对不上），被标了噪域的按键周围那块矩形就是
    ///   噪域本体；
    /// - 强制定位铺整屏合成噪域、洞外全挡；「反向强制定位」反过来，只有按键那圈矩形算噪域；
    ///   「噪域总开关」关掉时整屏也不铺、不挡；
    /// - 「保留原噪域」决定原谱方块还画不画，也就决定它还算不算噪域；「噪域总开关」关掉时
    ///   原谱方块同样不算。
    pub fn touch_noise(&mut self, res: &Resource, t: f64) -> TouchNoise {
        let none = TouchNoise {
            chart_areas: false,
            fullscreen: false,
            rects: Vec::new(),
        };
        if res.config.fixed_lane_chart
            || res.config.chart_mod_arrange
            || res.config.rotary_chart
            || res.config.sweep_chart
        {
            return none;
        }
        let show_chart_noise = res.config.render_block_area || res.config.simplified_block_area;
        // 揭示模式不画噪域本体（`render_block_area` 在那之前就把合成噪域清空了），只把谱面
        // 自带的方块描一圈轮廓，所以这里只剩原谱方块算噪域，纯配置谱面没有轮廓可画。
        if res.config.block_area_reveal {
            return TouchNoise {
                chart_areas: res.config.render_block_area && !res.config.pure_config_chart,
                fullscreen: false,
                rects: Vec::new(),
            };
        }
        if res.config.pure_config_chart {
            if !res.config.pure_config_chart_noise {
                return none;
            }
            return TouchNoise {
                chart_areas: false,
                fullscreen: false,
                rects: self.position_rects(res, t, true).unwrap_or_default(),
            };
        }
        if res.config.block_area_force_position {
            // 「噪域总开关」关掉时整屏那块合成噪域也不铺（「噪域按键 / 判定线」只是贴在按键 /
            // 判定线上的贴图，不算噪域），于是整层都不挡。
            if !show_chart_noise {
                return none;
            }
            return TouchNoise {
                chart_areas: res.config.block_area_force_keep_noise,
                fullscreen: !res.config.block_area_force_invert,
                rects: self.position_rects(res, t, false).unwrap_or_default(),
            };
        }
        TouchNoise {
            chart_areas: show_chart_noise,
            fullscreen: false,
            rects: Vec::new(),
        }
    }

    /// 按键周围那些矩形的 chart 坐标 `(x_min, y_min, x_max, y_max)`：「强制定位」的洞与
    /// 「纯配置谱面」的按键噪域共用这一份几何。
    ///
    /// 中心取按键**在判定线上**的横坐标（判定线自身变换之后的 chart 坐标），不跟按键在屏幕上的
    /// 高度跑：手指按在判定线上，矩形跟着判定线走才有意义。半宽 / 半高、时间窗都与渲染侧同一组
    /// 配置（判定前 `*_time` 秒到判定后 `*_delay` 秒，长按按尾端算）；`noise` 选纯配置那组参数
    /// 与「被噪域盖住」的按键，否则用强制定位那组与 `force_position_drawn`。
    ///
    /// `None` = 半宽 / 半高不为正，一个矩形都画不出来。
    fn position_rects(&mut self, res: &Resource, t: f64, noise: bool) -> Option<Vec<[f32; 4]>> {
        let (width, height, before, after) = if noise {
            (
                res.config.pure_config_chart_noise_width,
                res.config.pure_config_chart_noise_height,
                res.config.pure_config_chart_noise_time as f64,
                res.config.pure_config_chart_noise_delay as f64,
            )
        } else {
            (
                res.config.block_area_force_width,
                res.config.block_area_force_height,
                res.config.block_area_force_time as f64,
                res.config.block_area_force_delay as f64,
            )
        };
        let screen_height = 2. / res.aspect_ratio;
        let hw = width * screen_height / 10.;
        let hh = height * screen_height * 0.5;
        if hw <= 0. || hh <= 0. {
            return None;
        }
        let mut rects = Vec::new();
        for index in 0..self.lines.len() {
            let xform = self.lines[index].now_transform(res, &self.lines);
            let len = self.lines[index].notes.len();
            for id in 0..len {
                let note = &mut self.lines[index].notes[id];
                // 时间窗与渲染侧一致：判定前 `*_time` 秒到判定后 `*_delay` 秒（长按按尾端算）
                let end_time = match note.kind {
                    NoteKind::Hold { end_time, .. } => end_time,
                    _ => note.time,
                };
                if note.time - t > before || t - end_time > after {
                    continue;
                }
                let selected = if noise {
                    note.pure_config_noise
                } else {
                    note.force_position_drawn(res)
                };
                // fake 不是按键；隐藏的按键不画矩形（`Note::render` 在这之前就返回了）
                if note.fake || note.hidden || !selected {
                    continue;
                }
                note.object.translation.0.set_time(t);
                let x = note.object.translation.0.now();
                let (mut x0, mut y0, mut x1, mut y1) = (f32::INFINITY, f32::INFINITY, f32::NEG_INFINITY, f32::NEG_INFINITY);
                for (dx, dy) in [(-hw, -hh), (hw, -hh), (hw, hh), (-hw, hh)] {
                    let p = xform.transform_point(&Point::new(x + dx, dy));
                    x0 = x0.min(p.x);
                    y0 = y0.min(p.y);
                    x1 = x1.max(p.x);
                    y1 = y1.max(p.y);
                }
                rects.push([x0, y0, x1, y1]);
            }
        }
        Some(rects)
    }

    pub fn render_block_area(&self, res: &mut Resource) {
        // 判定范围（`Chart::render` 里画的，在本函数之前）读的是**上一帧**烘出来的噪域掩码
        // 画布 + 判定范围材质；这里先清掉，等这一帧的管线跑完（`native/shader.rs` 里
        // `frame.uploaded_masks` 落笔那处）再重新填上。
        // 噪域整个关掉时它就一直保持 None，判定范围恢复原样。
        res.block_area_paint = None;
        res.judge_range_mat = None;
        if res.config.block_area_reveal {
            res.force_position_quads.borrow_mut().clear();
            res.note_noise_quads.borrow_mut().clear();
            res.line_noise_quads.borrow_mut().clear();
            return;
        }
        // 「定轨谱面」「旋转式谱面」「扫线式谱面」与「陈列按键」都不画噪域：谱面被拍平到轨道、盘到
        // 圆周上、摞到扫过的判定线上、或整张收成一条基准线之后，方块与「强制定位」的挖洞都失去几何
        // 意义，判定范围也一并让开（它要 `block_area_paint` / `judge_range_mat` 两个都非空才画）。
        // 开关只看配置，所以与是否真的转换过无关 —— 同时打开时同样不画。按键那边照样会往
        // `force_position_quads` 里推矩形，这里顺手清掉，免得越攒越多。
        if res.config.fixed_lane_chart
            || res.config.chart_mod_arrange
            || res.config.rotary_chart
            || res.config.sweep_chart
        {
            res.force_position_quads.borrow_mut().clear();
            res.note_noise_quads.borrow_mut().clear();
            res.line_noise_quads.borrow_mut().clear();
            return;
        }
        // 「强制定位」：**不理谱面自带的 `blockAreaList`**（谱面一条噪域都没有也照样生效），
        // 改铺一块合成的全屏噪域，再由每个按键周围的长方形把它挖出洞来。
        //
        // 「反向强制定位」（`block_area_force_invert`）正好反过来：不铺全屏噪域，只把那圈
        // 矩形**本身**当噪域画出来 ⇒ 这里传**空**方块列表，矩形由 `render_all` 直接从
        // `Resource::force_position_quads` 推成可绘制的 zone（不是合成块）。
        //
        // 「保留原噪域」（`block_area_force_keep_noise`）：谱面自带的噪域不换掉，与全屏那块
        // 合成噪域**叠着画**（见下面 `underlay` / `blocks` 两片参数）。
        let force = res.config.block_area_force_position;
        let force_invert = force && res.config.block_area_force_invert;
        let keep_noise = force && res.config.block_area_force_keep_noise;
        // 「简化噪域」单独勾选也要能出画面，所以两个开关任一打开就渲染
        //
        // 「纯配置谱面」下谱面自带的 `blockAreaList` 整层不画：判定线被拍平后那些方块都是按判定线原先
        // 的坐标定位的，画出来与画面上的按键完全对不上。本函数开头已经把 `block_area_paint` /
        // `judge_range_mat` 清成 `None`，所以判定范围（要这两个同时非空才画，见 `Note::render`）也跟着
        // 回到原样。
        //
        // 例外是标了噪域的按键：它们会在自己周围推出四边形（`Note::pure_config_noise`），这里改成传
        // **空**方块列表往下走 —— 与「反向强制定位」同一条通路，屏幕上于是只有那些矩形是噪域。没有这种
        // 按键时 `render_all` 会因为 `zones` 为空立刻返回，所以照旧等于不画。
        let pure_config_noise = res.config.pure_config_chart && res.config.pure_config_chart_noise;
        if pure_config_noise {
            let time = res.time;
            let flip_x = res.config.flip_x();
            let simplified = res.config.simplified_block_area || self.block_area_renderer.borrow().style.simplified;
            let reuse = res.config.block_area_reuse || self.block_area_renderer.borrow().style.reuse;
            super::block_area::render_native_block_areas(res, &[], &[], &[], time, flip_x, simplified, reuse, &self.blocked_touches);
            return;
        }
        // 「噪域按键」「噪域判定线」自己也要能出画面：谱面一条噪域都没有、噪域总开关也关着时，
        // 这一趟仍要跑（方块列表全空，`render_all` 只画按键 / 判定线推出来的那些矩形）。
        let noise_quads = res.config.noise_note || res.config.noise_line;
        if !noise_quads
            && (res.config.pure_config_chart
                || (!res.config.render_block_area && !res.config.simplified_block_area)
                || (!force && self.block_areas.is_empty() && self.next_block_areas.is_empty()))
        {
            return;
        }
        // 纯配置谱面、或噪域总开关关着时，谱面自带的噪域整层不画（纯配置下那些方块按判定线
        // 原先的坐标定位，画出来与拍平后的按键对不上）。「噪域按键」不受这条影响。
        let show_chart_noise =
            !res.config.pure_config_chart && (res.config.render_block_area || res.config.simplified_block_area);
        let time = res.time;
        let forced = [BlockArea::force_position_fullscreen()];
        // 全屏那块合成噪域铺在**下层**：`render_all` 先铺 `underlay`、再铺 `blocks`，所以
        // 勾了「保留原噪域」时谱面自带的方块画在它上面（编号、岩浆贴图、简化文字都照旧）。
        // 反向强制定位没有全屏块，`underlay` 是空的。「噪域总开关」关掉时同样不铺：那一层
        // 也是噪域，判定按「关了就没有」处理（见 `touch_noise`），两边保持一致。
        let underlay: &[BlockArea] = if force && !force_invert && show_chart_noise { &forced } else { &[] };
        // 谱面自带的方块：强制定位默认整层换掉，勾了「保留原噪域」才并进来（反向时同理）；
        // 噪域总开关关掉时也整层不画，只留「噪域按键」。
        let blocks: &[BlockArea] = if !show_chart_noise || (force && !keep_noise) { &[] } else { &self.block_areas };
        // 同上，rpe-next 那批噪域也算谱面自带的：跟着原版噪域一起保留或一起忽略。
        let next: &[NextArea] = if !show_chart_noise || (force && !keep_noise) { &[] } else { &self.next_block_areas };
        let flip_x = res.config.flip_x();
        // 噪域现在只有一条管线：Phira-Pro 的原生实现（掩码 + 原版 Unity 面元着色器）。
        // 「简化噪域」**不是另一条路**，而是让同一份官方材质退化成「纯色 × 不透明度」
        //（`block_area::native::shader::set_fill_style` 覆写一组 uniform），所以这里
        // 只是把开关往下传，界面开关与 API 的 `BlockAreaStyle::simplified` 任一为真即算简化。
        let simplified = res.config.simplified_block_area || self.block_area_renderer.borrow().style.simplified;
        // 「噪域复用」同理：只换「简化噪域文字」印的号（条目序号 → 噪域编号），不碰画面。
        let reuse = res.config.block_area_reuse || self.block_area_renderer.borrow().style.reuse;
        if force || simplified || res.keep_frame() || res.config.block_area_ignore_skin || !self.has_noise_skin() || res.chart_target.is_none() {
            super::block_area::render_native_block_areas(res, underlay, blocks, next, time, flip_x, simplified, reuse, &self.blocked_touches);
            return;
        }

        super::block_area::render_native_block_areas(res, underlay, blocks, &[], time, flip_x, simplified, reuse, &self.blocked_touches);
        let touches = if res.config.block_area_hover { self.blocked_touches.as_slice() } else { &[] };
        for (layer_index, skin) in self.noise_skins.iter().enumerate() {
            let start = next.partition_point(|area| area.layer() < layer_index);
            let end = next.partition_point(|area| area.layer() <= layer_index);
            let areas = &next[start..end];
            if areas.is_empty() {
                continue;
            }
            if let Some(skin) = skin {
                let mut zones = super::block_area::next::zones(areas, time, res.aspect_ratio);
                let [sx, sy] = res.block_area_chart_scale;
                let fx = if flip_x { -1. } else { 1. };
                let fy = if res.config.flip_chart { -1. } else { 1. };
                let transform = |point: Vector| {
                    let point = Vector::new(fx * point.x, fy * point.y);
                    res.mirror_angle().map_or(point, |angle| Resource::mirror_vector(-angle, point))
                };
                for zone in &mut zones {
                    zone.center = transform(zone.center).component_mul(&Vector::new(sx, sy));
                    zone.half = zone.half.component_mul(&Vector::new(sx, sy));
                    let dir = transform(Vector::new(zone.angle.cos(), zone.angle.sin()));
                    zone.angle = dir.y.atan2(dir.x);
                }
                let touches: Vec<_> = touches.iter().map(|&(id, p)| (id, transform(p).component_mul(&Vector::new(sx, sy)))).collect();
                if skin.render(res, &zones, &touches) {
                    continue;
                }
            }
            super::block_area::render_native_block_areas(res, &[], &[], areas, time, flip_x, simplified, reuse, &self.blocked_touches);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{ElementTransform, Matrix, Object, Point, Rotation2, Vector};
    use macroquad::prelude::WHITE;

    #[test]
    fn rigid_part_keeps_width_but_follows_y_scale() {
        let scale_point = Vector::new(-1., -0.98);
        let (sx, sy) = (2., 3.);
        let scale = Matrix::new_translation(&-scale_point)
            .append_nonuniform_scaling(&Vector::new(sx, sy))
            .append_translation(&scale_point);
        let rotation = Object::new_rotation_wrt_point(Rotation2::new(0.3), Vector::new(0., 0.5));
        let (tx, ty) = (0.2, -0.1);
        let model = Matrix::new_translation(&Vector::new(tx, ty)) * rotation * scale;
        let transform = ElementTransform {
            model,
            rotation: Object::new_rotation_wrt_point(Rotation2::new(0.3), Vector::default()),
            color: WHITE,
        };

        let (hw, height) = (0.003, 0.02);
        let center = Vector::new(-1. + 0.8, -0.98);
        let rigid = transform.rigid_at(center.x, center.y).unwrap();
        let drawn = |x: f32, y: f32| {
            let point = (model * rigid).transform_point(&Point::new(x, y));
            Vector::new(point.x, point.y)
        };

        let origin = drawn(0., 0.);
        let expected = transform.map_point(center.x, center.y);
        assert!((origin - expected).norm() < 1e-5, "{origin:?} != {expected:?}");

        let half_width = (drawn(hw, 0.) - origin).norm();
        let half_height = (drawn(0., height / 2.) - origin).norm();
        assert!((half_width - hw).abs() < 1e-5, "half width {half_width} != {hw}");
        let expected_half_height = height / 2. * sy;
        assert!((half_height - expected_half_height).abs() < 1e-5, "half height {half_height} != {expected_half_height}");

        let axis = drawn(1., 0.) - origin;
        let expected_axis = transform.rotation.transform_vector(&Vector::new(1., 0.));
        assert!((axis - expected_axis).norm() < 1e-5, "{axis:?} != {expected_axis:?}");
    }
}
