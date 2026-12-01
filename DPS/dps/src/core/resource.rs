use super::{MSRenderTarget, Matrix, Point, Vector, NOTE_WIDTH_RATIO_BASE};
use crate::{
    config::Config,
    core::tween::Tweenable,
    ext::{create_audio_manger, nalgebra_to_glm, tex_from_rgba, SafeTexture},
    fs::FileSystem,
    info::ChartInfo,
    particle::{AtlasConfig, ColorCurve, Curve, Emitter, EmitterConfig, Interpolation, ParticleShape},
    ui::{FontArc, TextPainter},
};
// 只有 `play` 构建里才有 `health` 字段（见下面的 `Resource`）。
#[cfg(feature = "play")]
use crate::health::Health;
use anyhow::{bail, Context, Result};
use macroquad::prelude::*;
use miniquad::{
    gl::{GLuint, GL_LINEAR},
    Texture, TextureWrap,
};
use rand_pcg::{rand_core::SeedableRng, Pcg32};
use rustc_hash::FxHashMap;
use sasa::{AudioClip, AudioManager, Sfx};
use serde::Deserialize;
use tracing::warn;
use std::{
    cell::RefCell,
    collections::{BTreeMap, HashMap, VecDeque},
    ops::DerefMut,
    path::Path,
    sync::atomic::AtomicU32,
};

pub const MAX_SIZE: usize = 256; // needs tweaking
pub static DPI_VALUE: AtomicU32 = AtomicU32::new(250);
pub const BUFFER_SIZE: usize = 1024;
pub const RNG_SEED: u64 = 0x7a_61_6b_6f;

#[inline]
fn default_scale() -> f32 {
    1.
}

#[inline]
fn default_duration() -> f32 {
    0.5
}

#[inline]
fn default_perfect_fx() -> (f32, f32, f32, f32) {
    (1.0, 0.9, 0.65, 0.9)
}

#[inline]
fn default_good_fx() -> (f32, f32, f32, f32) {
    (0.70, 0.9, 1.0, 0.9)
}

#[inline]
fn default_perfect_line() -> (f32, f32, f32, f32) {
    (1.0, 1.0, 0.7, 1.0)
}

#[inline]
fn default_good_line() -> (f32, f32, f32, f32) {
    (0.65, 0.94, 1.0, 1.0)
}

#[inline]
fn default_tinted() -> bool {
    true
}

#[inline]
fn default_particle_count() -> usize {
    4
}

/// 噪域皮肤的平铺密度默认值：屏幕高铺 16 格，与官方那两张 MC 贴图（16×16）的颗粒感一致。
#[inline]
fn default_noise_tiles() -> f32 {
    16.
}

/// 噪域皮肤贴图怎么铺（`info.yml` 的 `noiseMode`）。
///
/// 三档都**不是**「按噪域裁一块屏幕图」以外的东西，区别只在贴图坐标怎么算：
/// * [`NoiseMode::Tile`]：屏幕锚定的平铺，格子边长 = 屏幕高 / `noiseTiles`（官方岩浆噪域同款）。
/// * [`NoiseMode::Zone`]：整张图被拉伸进**每一个**噪域自己的矩形里（噪域多大图就多大，
///   长宽比跟着噪域变形，不重复）。
/// * [`NoiseMode::Screen`]：整张图被拉伸到**整个屏幕**，噪域像窗户一样露出它盖住的那一块
///   （图不动、不变形，噪域移动时从它下面滑过）。
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum NoiseMode {
    /// 平铺（默认）：屏幕锚定、`noiseTiles` 格。
    #[default]
    Tile,
    /// 拉伸进每个噪域：每个噪域各显示一整张图。
    Zone,
    /// 拉伸满整屏：一张图铺满屏幕，噪域露出自己那一块。
    Screen,
}

#[allow(dead_code)]
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ResPackInfo {
    pub name: String,
    pub author: String,

    pub hit_fx: (u32, u32),
    #[serde(default = "default_duration")]
    pub hit_fx_duration: f32,
    #[serde(default = "default_scale")]
    pub hit_fx_scale: f32,
    #[serde(default)]
    pub hit_fx_rotate: bool,
    #[serde(default)]
    pub hide_particles: bool,
    #[serde(default)]
    pub circle_particles: bool,
    #[serde(default = "default_particle_count")]
    pub particle_count: usize,
    #[serde(default = "default_tinted")]
    pub hit_fx_tinted: bool,
    #[serde(default = "default_tinted")]
    pub line_tinted: bool,

    pub hold_atlas: (u32, u32),
    #[serde(rename = "holdAtlasMH")]
    pub hold_atlas_mh: (u32, u32),

    #[serde(default)]
    pub hold_keep_head: bool,
    #[serde(default)]
    pub hold_repeat: bool,
    #[serde(default)]
    pub hold_compact: bool,

    #[serde(default = "default_perfect_fx")]
    pub color_perfect_fx: (f32, f32, f32, f32),
    #[serde(default = "default_good_fx")]
    pub color_good_fx: (f32, f32, f32, f32),

    #[serde(default = "default_perfect_line")]
    pub color_perfect_line: (f32, f32, f32, f32),
    #[serde(default = "default_good_line")]
    pub color_good_line: (f32, f32, f32, f32),

    /// 噪域皮肤（包里的 `noise_on.*` / `noise_off.*`）的平铺密度：屏幕高里铺几格
    #[serde(default = "default_noise_tiles")]
    pub noise_tiles: f32,

    /// 噪域皮肤贴图怎么铺（平铺 / 拉伸进每个噪域 / 拉伸满整屏），默认平铺。
    #[serde(default)]
    pub noise_mode: NoiseMode,

    #[serde(default)]
    pub description: String,
}

impl ResPackInfo {
    pub fn fx_perfect(&self) -> Color {
        if self.hit_fx_tinted {
            Color::new(self.color_perfect_fx.0, self.color_perfect_fx.1, self.color_perfect_fx.2, self.color_perfect_fx.3)
        } else {
            WHITE
        }
    }

    pub fn fx_good(&self) -> Color {
        if self.hit_fx_tinted {
            Color::new(self.color_good_fx.0, self.color_good_fx.1, self.color_good_fx.2, self.color_good_fx.3)
        } else {
            WHITE
        }
    }

    pub fn line_perfect(&self) -> Color {
        if self.line_tinted {
            Color::new(self.color_perfect_line.0, self.color_perfect_line.1, self.color_perfect_line.2, self.color_perfect_line.3)
        } else {
            WHITE
        }
    }

    pub fn line_good(&self) -> Color {
        if self.line_tinted {
            Color::new(self.color_good_line.0, self.color_good_line.1, self.color_good_line.2, self.color_good_line.3)
        } else {
            WHITE
        }
    }
}

pub struct NoteStyle {
    pub click: SafeTexture,
    pub hold: SafeTexture,
    pub flick: SafeTexture,
    pub drag: SafeTexture,
    pub hold_body: Option<SafeTexture>,
    pub hold_atlas: (u32, u32),
}

impl NoteStyle {
    pub fn verify(&self) -> Result<()> {
        if (self.hold_atlas.0 + self.hold_atlas.1) as f32 >= self.hold.height() {
            bail!("Invalid atlas");
        }
        Ok(())
    }

    #[inline]
    fn to_uv(&self, t: u32) -> f32 {
        t as f32 / self.hold.height()
    }

    pub fn hold_ratio(&self) -> f32 {
        self.hold.height() / self.hold.width()
    }

    pub fn hold_head_rect(&self) -> Rect {
        let sy = self.to_uv(self.hold_atlas.1);
        Rect::new(0., 1. - sy, 1., sy)
    }

    pub fn hold_body_rect(&self) -> Rect {
        let sy = self.to_uv(self.hold_atlas.0);
        let ey = 1. - self.to_uv(self.hold_atlas.1);
        Rect::new(0., sy, 1., ey - sy)
    }

    pub fn hold_tail_rect(&self) -> Rect {
        let ey = self.to_uv(self.hold_atlas.0);
        Rect::new(0., 0., 1., ey)
    }
}

/// 「报应SP」界面用的手绘贴图：数字 0-9、`COMBO`、`LV.`、`SP`、`?`、`WOW!` 与曲名 logo。
/// 只有带这批文件的资源包才有，其余包为 `None`，界面回退到普通文字。
#[derive(Clone)]
pub struct DigitStyle {
    pub digits: [SafeTexture; 10],
    pub combo: SafeTexture,
    pub lv: SafeTexture,
    pub sp: SafeTexture,
    pub question: SafeTexture,
    pub wow: SafeTexture,
    pub title: SafeTexture,
}

/// 「噪域皮肤」：资源包里自带的两档贴图，顶掉官方岩浆噪域那两张 MC 贴图
/// （`appendant/appendant.lava.zip` 里的 netherrock / lava）。
///
/// 两档都**必须**有，少一档就整包当没带噪域贴图（照旧用官方噪域）；每档可以是 `png`（静态）
/// 或 `gif`（动画，优先）。
pub struct NoiseSkin {
    /// 「已激活」那一档（`noise_on.*`）：生效中（`enable..disable`）。
    pub on: NoiseClip,
    /// 「未激活」那一档（`noise_off.*`）：还没生效（`appear..enable`）与生效结束后的淡出段
    /// （`disable..disappear`）。
    pub off: NoiseClip,
    /// 屏幕高铺几格（`info.yml` 的 `noiseTiles`）。
    pub tiles: f32,
    /// 贴图怎么铺（`info.yml` 的 `noiseMode`）。
    pub mode: NoiseMode,
}

/// 噪域皮肤里的一档：逐帧纹理 + 每帧的结束时刻。
pub struct NoiseClip {
    /// 逐帧纹理；静态图只有一帧。
    frames: Vec<Texture2D>,
    /// 每帧的结束时刻（秒，累积），长度与 `frames` 相同。静态图只有一项，且是 `INFINITY`。
    ends: Vec<f32>,
}

impl NoiseClip {
    /// 当前该绑哪一帧：按 GIF 自带的逐帧延时轮换，静态图永远是那一张。
    ///
    /// 用 `time`（渲染时钟）而不是自增计数，所以每一层噪域、每一次重绑都取到同一帧。
    pub fn texture(&self, time: f32) -> Texture2D {
        if self.frames.len() == 1 {
            return self.frames[0];
        }
        let total = self.ends.last().copied().unwrap_or(1.);
        let t = if total > 0. { time.rem_euclid(total) } else { 0. };
        let index = self.ends.iter().position(|end| t < *end).unwrap_or(self.frames.len() - 1);
        self.frames[index]
    }
}

pub struct ResourcePack {
    pub info: ResPackInfo,
    pub note_style: NoteStyle,
    pub note_style_mh: NoteStyle,
    pub sfx_click: AudioClip,
    pub sfx_drag: AudioClip,
    pub sfx_flick: AudioClip,
    pub endings: [AudioClip; 8],
    pub hit_fx: SafeTexture,
    pub digit_style: Option<DigitStyle>,
    /// 噪域皮肤贴图；包里没带齐 `noise_on.*` 与 `noise_off.*` 时是 `None`（= 官方噪域）。
    pub noise: Option<NoiseSkin>,
}

/// 皮肤包对应的文件系统：`None` 是内置那份（`respack/`），`Some` 是用户 / 演出指定的包。
///
/// 桌面端按磁盘路径读（zip 或目录）；浏览器里没有磁盘，所以把路径当成**内存文件表的目录名**
/// 用 —— DPDebugger 的预览会把包摊进 `__dprw_files`，键名就是 `<目录名>/<包内路径>`
/// （`respack/appendant.retri/info.yml` 这种），引擎只认这个名字，认不出就退回内置皮肤。
fn pack_fs<T: AsRef<Path>>(path: Option<T>) -> Result<Box<dyn FileSystem + Send + Sync + 'static>> {
    #[cfg(target_arch = "wasm32")]
    {
        // 内存文件表按「前缀原样拼路径」查（`WasmFileSystem::get` 只是字符串相接），
        // 所以这里得自己补上分隔符，否则查到的会是 `respackinfo.yml` 这种键。
        let name = match path {
            Some(path) => path.as_ref().to_string_lossy().replace('\\', "/"),
            None => default_skin_dir(),
        };
        crate::fs::fs_from_assets(format!("{}/", name.trim_end_matches('/')))
    }
    #[cfg(not(target_arch = "wasm32"))]
    {
        if let Some(path) = path {
            crate::fs::fs_from_file(path.as_ref())
        } else {
            crate::fs::fs_from_assets(format!("respack{}", std::path::MAIN_SEPARATOR))
        }
    }
}

/// 网页版没指定皮肤时用哪一份：内存表里摊了官方皮肤包（`appendant.official.zip`）就用它，
/// 没摊就退回编进 `assets` 的内置皮肤。
///
/// 官方包在桌面端本来就是默认皮肤（`common::default_respack_path`），网页版读不到 exe 旁边
/// 的 `appendant/`，只能靠预览窗口把包摊成 `respack/<包名>/…`，所以这里按内存表探一下。
#[cfg(target_arch = "wasm32")]
fn default_skin_dir() -> String {
    let official = format!("respack/{}/", crate::core::appendant::OFFICIAL);
    if crate::fs::memory_file(&format!("{official}info.yml")).is_some() {
        return official;
    }
    "respack/".to_owned()
}

impl ResourcePack {
    pub async fn from_path<T: AsRef<Path>>(path: Option<T>) -> Result<Self> {
        Self::load(pack_fs(path)?.deref_mut()).await
    }

    pub async fn load(fs: &mut dyn FileSystem) -> Result<Self> {
        macro_rules! load_tex {
            ($path:literal) => {
                SafeTexture::from(image::load_from_memory(&fs.load_file($path).await.with_context(|| format!("Missing {}", $path))?)?)
                    .with_filter(GL_LINEAR)
            };
        }
        let info: ResPackInfo = serde_yaml::from_str(&String::from_utf8(fs.load_file("info.yml").await.context("Missing info.yml")?)?)?;
        let mut note_style = NoteStyle {
            click: load_tex!("click.png"),
            hold: load_tex!("hold.png"),
            flick: load_tex!("flick.png"),
            drag: load_tex!("drag.png"),
            hold_body: None,
            hold_atlas: info.hold_atlas,
        };
        note_style.verify()?;
        let mut note_style_mh = NoteStyle {
            click: load_tex!("click_mh.png"),
            hold: load_tex!("hold_mh.png"),
            flick: load_tex!("flick_mh.png"),
            drag: load_tex!("drag_mh.png"),
            hold_body: None,
            hold_atlas: info.hold_atlas_mh,
        };
        note_style_mh.verify()?;
        if info.hold_repeat {
            fn get_body(style: &mut NoteStyle) {
                let pixels = style.hold.get_texture_data();
                let width = style.hold.width() as u16;
                let height = style.hold.height() as u16;
                let atlas = style.hold_atlas;
                let res = Texture2D::from_rgba8(
                    width,
                    height - atlas.0 as u16 - atlas.1 as u16,
                    &pixels.bytes[(atlas.0 as usize * width as usize * 4)..(pixels.bytes.len() - atlas.1 as usize * width as usize * 4)],
                );
                let context = unsafe { get_internal_gl() }.quad_context;
                res.raw_miniquad_texture_handle().set_wrap(context, TextureWrap::Repeat);
                style.hold_body = Some(res.into());
            }
            get_body(&mut note_style);
            get_body(&mut note_style_mh);
        }
        let hit_fx = image::load_from_memory(&fs.load_file("hit_fx.png").await.context("Missing hit_fx.png")?)?.into();

        // 可选贴图：文件不存在（或不是图片）时返回 None，不当作错误
        async fn load_tex_opt(fs: &mut dyn FileSystem, path: &str) -> Option<SafeTexture> {
            let data = fs.load_file(path).await.ok()?;
            let img = image::load_from_memory(&data).ok()?;
            Some(SafeTexture::from(img).with_filter(GL_LINEAR))
        }
        let mut digits: [Option<SafeTexture>; 10] = Default::default();
        for (index, slot) in digits.iter_mut().enumerate() {
            *slot = load_tex_opt(fs, &format!("digits/Result_4.1_{}.png", index)).await;
        }
        let digit_style = match (
            load_tex_opt(fs, "digits/Result_4.1_combo.png").await,
            load_tex_opt(fs, "digits/Result_4.1_lv.png").await,
            load_tex_opt(fs, "digits/Result_4.1_sp.png").await,
            load_tex_opt(fs, "digits/Result_4.1_question_mark.png").await,
            load_tex_opt(fs, "digits/Result_4.1_wow.png").await,
            load_tex_opt(fs, "title/retribution sp.png").await,
        ) {
            (Some(combo), Some(lv), Some(sp), Some(question), Some(wow), Some(title)) if digits.iter().all(Option::is_some) => {
                Some(DigitStyle { digits: digits.map(|it| it.unwrap()), combo, lv, sp, question, wow, title })
            }
            _ => None,
        };

        // 「噪域皮肤」：皮肤包里可选带 `noise_on.*`（已激活）与 `noise_off.*`（未激活）两档，
        // 每档可以是 `gif`（逐帧动画，优先）或 `png`（静态）。少一档就整包当没带，静默退回
        // `None`（噪域照旧用官方岩浆贴图）。
        async fn load_noise_clip(fs: &mut dyn FileSystem, base: &str) -> Option<NoiseClip> {
            let mut frames = Vec::new();
            let mut ends = Vec::new();
            if let Some(data) = fs.load_file(&format!("{base}.gif")).await.ok() {
                use image::AnimationDecoder;
                if let Ok(decoder) = image::codecs::gif::GifDecoder::new(std::io::Cursor::new(data)) {
                    if let Ok(decoded) = decoder.into_frames().collect_frames() {
                        let mut end = 0.;
                        for frame in decoded {
                            // 帧延时按百分之一秒记在 gif 里；0 按浏览器的惯例当 100ms，
                            // 不这么兜的话这类 gif（很常见）会永远停在第一帧。
                            let (numer, denom) = frame.delay().numer_denom_ms();
                            let seconds = if numer == 0 || denom == 0 { 0.1 } else { numer as f32 / denom as f32 };
                            frames.push(tex_from_rgba(frame.buffer(), TextureWrap::Repeat));
                            end += seconds.max(0.01);
                            ends.push(end);
                        }
                    }
                }
            }
            if frames.is_empty() {
                // 没有（或读不出）gif 才退回 png；两样都没有就是 `None`。
                let still = fs
                    .load_file(&format!("{base}.png"))
                    .await
                    .ok()
                    .and_then(|data| image::load_from_memory(&data).ok())
                    .map(|image| tex_from_rgba(&image.to_rgba8(), TextureWrap::Repeat))?;
                frames.push(still);
                ends.push(f32::INFINITY);
            }
            Some(NoiseClip { frames, ends })
        }
        async fn load_noise(fs: &mut dyn FileSystem, tiles: f32, mode: NoiseMode) -> Option<NoiseSkin> {
            let on = load_noise_clip(fs, "noise_on").await?;
            let off = load_noise_clip(fs, "noise_off").await?;
            Some(NoiseSkin { on, off, tiles, mode })
        }
        // 密度填 0 或负数就等于「不铺」，那还不如用默认值；包里的 `noiseTiles` 才是作者意图。
        let noise_tiles = if info.noise_tiles > 0. { info.noise_tiles } else { default_noise_tiles() };
        let noise = load_noise(&mut *fs, noise_tiles, info.noise_mode).await;

        macro_rules! load_clip {
            ($path:literal) => {
                if let Some(sfx) = fs
                    .load_file(format!("{}.ogg", $path).as_str())
                    .await
                    .ok()
                    .map(|it| AudioClip::new(it))
                    .transpose()?
                {
                    sfx
                } else if let Some(sfx) = fs
                    .load_file(format!("{}.wav", $path).as_str())
                    .await
                    .ok()
                    .map(|it| AudioClip::new(it))
                    .transpose()?
                {
                    sfx
                } else if let Some(sfx) = fs
                    .load_file(format!("{}.mp3", $path).as_str())
                    .await
                    .ok()
                    .map(|it| AudioClip::new(it))
                    .transpose()?
                {
                    sfx
                } else {
                    AudioClip::new(load_file(format!("{}.ogg", $path).as_str()).await?)?
                }
            };
        }

        macro_rules! load_ending {
            ($suffix:literal) => {
                if let Some(sfx) = fs
                    .load_file(format!("ending{}.ogg", $suffix).as_str())
                    .await
                    .ok()
                    .map(|it| AudioClip::new(it))
                    .transpose()?
                {
                    sfx
                } else if let Some(sfx) = fs
                    .load_file(format!("ending{}.mp3", $suffix).as_str())
                    .await
                    .ok()
                    .map(|it| AudioClip::new(it))
                    .transpose()?
                {
                    sfx
                } else if let Some(sfx) = fs
                    .load_file(format!("ending.ogg").as_str())
                    .await
                    .ok()
                    .map(|it| AudioClip::new(it))
                    .transpose()?
                {
                    sfx
                } else if let Some(sfx) = fs
                    .load_file(format!("ending.mp3").as_str())
                    .await
                    .ok()
                    .map(|it| AudioClip::new(it))
                    .transpose()?
                {
                    sfx
                } else if let Ok(file) = load_file(format!("ending{}.ogg", $suffix).as_str()).await {
                    AudioClip::new(file)?
                } else {
                    AudioClip::new(load_file(format!("ending.ogg").as_str()).await?)?
                }
            };
        }
        Ok(Self {
            info,
            note_style,
            note_style_mh,
            sfx_click: load_clip!("click"),
            sfx_drag: load_clip!("drag"),
            sfx_flick: load_clip!("flick"),
            endings: [
                load_ending!("_ap"),
                load_ending!("_fc"),
                load_ending!("_v"),
                load_ending!("_s"),
                load_ending!("_a"),
                load_ending!("_b"),
                load_ending!("_c"),
                load_ending!(""),
            ],
            hit_fx,
            digit_style,
            noise,
        })
    }
}

pub struct ParticleEmitter {
    pub scale: f32,
    pub emitter: Emitter,
    pub emitter_square: Emitter,
    pub hide_particles: bool,
    pub particle_count: usize,
}

/// 粒子发射器封装类
/// 用于生成击中特效粒子，包含两种发射器：
/// 1. emitter：中心标记小粒子（1个）
/// 2. emitter_square：扩散散落特效粒子（批量）
impl ParticleEmitter {
    /// 创建粒子发射器实例
    /// # 参数
    /// - res_pack：资源包，存放贴图、时长、粒子数量、缩放等配置资源
    /// - scale：外部传入全局缩放系数，控制粒子整体大小、初速度
    /// - config：可选自定义粒子配置，为空则使用默认配置
    pub fn new(res_pack: &ResourcePack, scale: f32, config: Option<Config>) -> Self {
        // 粒子生命周期颜色渐变曲线：白→半透白→完全透明
        let colors_curve = {
            let start = WHITE; // 生命周期0%：不透明白色
            let mut mid = start; // 生命周期50%：半透明白色
            let mut end = start; // 生命周期100%：完全透明
            mid.a *= 0.7;
            end.a = 0.;
            ColorCurve { start, mid, end }
        };

        // 粒子尺寸变化曲线：随生命周期缓慢缩小
        let size_curve = Some(Curve {
            // (生命周期进度, 尺寸系数)
            points: vec![
                (0.0, 1.0), // 出生时尺寸100%
                (0.5, 0.9), // 生命周期一半缩小至90%
                (0.8, 0.8), // 80%进度缩小至80%
                (1.0, 0.7), // 消亡前缩小至70%
            ],
            interpolation: Interpolation::Linear, // 线性插值渐变
            resolution: 10,                       // 曲线采样精度
        });

        // 读取自定义配置，无传入则使用默认配置
        let config_default = Config::default();
        let config = config.unwrap_or(config_default);

        // 「Rr」演出的调试倍率乘在资源包自带的值上：大小直接放大，速度按「时长除以倍率」折算
        let (fx_scale, fx_lifetime) = if config.rr_sp {
            (
                res_pack.info.hit_fx_scale * config.rr_hit_fx_scale.max(0.),
                res_pack.info.hit_fx_duration / config.rr_hit_fx_speed.max(0.01),
            )
        } else {
            (res_pack.info.hit_fx_scale, res_pack.info.hit_fx_duration)
        };
        // 全局打击特效大小倍率，叠在资源包与 Rr 之上。
        let fx_scale = fx_scale * config.hit_fx_scale.clamp(0., 10.);
        // 全局打击特效大小倍率，叠在资源包与 Rr 之上。
        let fx_scale = fx_scale * config.hit_fx_scale.clamp(0., 10.);

        // --------------------------
        // 基础发射器配置（单颗标记粒子）
        // 仅生成1个静态标记粒子，无扩散、无随机速度
        // --------------------------
        let emitter_config = EmitterConfig {
            max_particles: config.max_particles,     // 最大存活粒子上限
            local_coords: false,                     // 使用世界坐标而非局部坐标
            texture: Some(*res_pack.hit_fx),         // 击中特效贴图
            lifetime: fx_lifetime,                   // 粒子总存活时长
            lifetime_randomness: 0.0,                // 生命周期无随机浮动
            initial_rotation_randomness: 0.0,        // 初始旋转无随机
            initial_direction_spread: 0.0,           // 发射方向无扩散（固定朝向）
            initial_velocity: 0.0,                   // 初速度为0，停留在生成点
            // 贴图图集配置：行列取自资源包信息
            atlas: Some(AtlasConfig::new(res_pack.info.hit_fx.0 as _, res_pack.info.hit_fx.1 as _, ..)),
            // 打击特效随机反转：按配置的概率把每颗标记粒子的贴图做中心对称翻转
            flip_center_chance: if config.hit_fx_random_flip { config.hit_fx_random_flip_chance.clamp(0., 1.) } else { 0. },
            emitting: false,      // 创建时不自动持续发射
            colors_curve,         // 复用统一透明度渐变曲线
            ..Default::default()  // 其余字段使用默认值
        };

        // 根据资源配置选择粒子渲染形状：圆形/矩形
        let shape = if res_pack.info.circle_particles {
            // 圆形粒子，16段细分保证圆滑
            ParticleShape::Circle { subdivisions: 16 }
        } else {
            // 矩形粒子，宽高比1:1正方形
            ParticleShape::Rectangle { aspect_ratio: 1.0 }
        };

        // --------------------------
        // 扩散粒子发射器配置（批量散落特效）
        // 一次性生成大量向外扩散、带衰减加速度的粒子
        // --------------------------
        let emitter_square_config = EmitterConfig {
            // 最大粒子数 = 基础上限 * 每击生成粒子数量
            max_particles: config.max_particles * res_pack.info.particle_count,
            rng: Some(Pcg32::seed_from_u64(RNG_SEED)),           // 固定随机种子，保证特效表现一致
            local_coords: false,                                 // 世界坐标
            lifetime: fx_lifetime,                               // 统一生命周期时长
            lifetime_randomness: 0.0,                            // 寿命无随机
            initial_direction_spread: 2. * std::f32::consts::PI, // 360°全方向随机扩散
            size_randomness: 0.3,                                // 粒子尺寸±30%随机浮动
            emitting: false,                                     // 不持续自动发射
            initial_velocity: 2.0 * scale,                       // 基础扩散初速度，受全局scale缩放
            initial_velocity_randomness: 0.3 * scale,            // 初速度±30%随机浮动
            // 线性加速度函数：随生命周期四次方快速衰减，模拟减速消散
            linear_accel: |t| -(f32::tween(&1.6, &0.0, t.powi(4)).powi(2)),
            shape: shape.clone(),           // 圆形/矩形粒子形状
            colors_curve,                   // 统一透明度渐变
            size_curve: size_curve.clone(), // 尺寸缩小曲线
            ..Default::default()            // 剩余配置默认填充
        };

        // 初始化发射器结构体
        let mut res = Self {
            scale: fx_scale,                                     // 资源内置粒子基础缩放（含调试倍率）
            emitter: Emitter::new(emitter_config),               // 单点标记粒子发射器
            emitter_square: Emitter::new(emitter_square_config), // 批量扩散粒子发射器
            hide_particles: !config.particle_square || res_pack.info.hide_particles, // 全局开关或资源包要求时关闭
            particle_count: res_pack.info.particle_count,        // 单次发射扩散粒子数量
        };
        // 根据外部传入scale重新计算两个发射器的基础粒子尺寸
        res.set_scale(scale);
        res
    }

    /// 在指定坐标生成击中粒子特效
    /// # 参数
    /// - pt：粒子生成世界坐标点
    /// - rotation：标记粒子初始旋转角度
    /// - color：粒子叠加基础染色
    pub fn emit_at(&mut self, pt: Vec2, rotation: f32, color: Color) {
        // 配置单点标记粒子参数并发射1个
        self.emitter.config.initial_rotation = rotation;
        self.emitter.config.base_color = color;
        self.emitter.emit(pt, 1);

        // 未开启隐藏粒子时，批量生成扩散散落粒子
        if self.hide_particles {
            return;
        }

        self.emitter_square.config.base_color = color;
        self.emitter_square.emit(pt, self.particle_count);
    }

    /// 更新并绘制所有粒子
    /// # 参数
    /// - dt：帧间隔时间（delta time），用于粒子运动更新
    /// 传入原点vec2(0.,0.)，粒子使用世界坐标，偏移由发射器内部处理
    pub fn draw(&mut self, dt: f32) {
        self.emitter.draw(vec2(0., 0.), dt);
        self.emitter_square.draw(vec2(0., 0.), dt);
    }

    /// 设置全局缩放，分别修正两套发射器的粒子基础尺寸
    /// # 参数
    /// - scale：外部全局缩放系数
    /// 两套发射器使用不同除数区分视觉大小：标记粒子更大、扩散粒子更小
    pub fn set_scale(&mut self, scale: f32) {
        // 单点标记粒子尺寸：资源基础缩放 * 外部全局缩放 / 5
        self.emitter.config.size = self.scale * scale / 5.;
        // 批量扩散粒子尺寸：资源基础缩放 * 外部全局缩放 / 44（更小）
        self.emitter_square.config.size = self.scale * scale / 44.;
    }
}

#[derive(Default)]
pub struct NoteBuffer(BTreeMap<(i8, GLuint), Vec<(Vec<Vertex>, Vec<u16>)>>);
pub type SfxMap = HashMap<String, Sfx>;

impl NoteBuffer {
    pub fn push(&mut self, key: (i8, GLuint), vertices: [Vertex; 4]) {
        let meshes = self.0.entry(key).or_default();
        if meshes.last().map_or(true, |it| it.0.len() + 4 > MAX_SIZE * 4) {
            meshes.push((Vec::with_capacity(MAX_SIZE * 4), Vec::with_capacity(MAX_SIZE * 6)));
        }
        let last = meshes.last_mut().unwrap();
        let i = last.0.len() as u16;
        last.0.extend_from_slice(&vertices);
        last.1.extend_from_slice(&[i, i + 1, i + 2, i, i + 2, i + 3]);
    }

    pub fn draw_all(&mut self) {
        let mut gl = unsafe { get_internal_gl() };
        gl.flush();
        let gl = gl.quad_gl;
        gl.draw_mode(DrawMode::Triangles);
        for ((_, tex_id), meshes) in &self.0 {
            gl.texture(Some(Texture2D::from_miniquad_texture(unsafe { Texture::from_raw_id(*tex_id, miniquad::TextureFormat::RGBA8) })));
            for mesh in meshes {
                if !mesh.0.is_empty() {
                    gl.geometry(&mesh.0, &mesh.1);
                }
            }
        }
        // 清空数据但保留缓冲区容量
        for (_, meshes) in &mut self.0 {
            for mesh in meshes.iter_mut() {
                mesh.0.clear();
                mesh.1.clear();
            }
        }
    }
}

pub(crate) struct LineDebugLabel {
    pub text: String,
    pub model: Matrix,
    pub size: f32,
    pub color: Color,
}

pub struct Resource {
    pub config: Config,
    pub info: ChartInfo,
    pub aspect_ratio: f32,
    pub dpi: u32,
    pub last_vp: (i32, i32, i32, i32),
    pub note_width: f32,

    pub time: f64,

    pub alpha: f32,
    pub judge_line_color: Color,

    pub camera: Camera2D,

    pub background: SafeTexture,
    pub illustration: SafeTexture,
    pub icons: [SafeTexture; 8],
    pub challenge_icons: [SafeTexture; 6],
    pub res_pack: ResourcePack,
    pub player: SafeTexture,
    pub icon_back: SafeTexture,
    pub icon_retry: SafeTexture,
    pub icon_resume: SafeTexture,
    pub icon_proceed: SafeTexture,

    /// 「Milthm 界面」的字体。只在开关打开时加载（字体约 6 MB）；放 `RefCell` 是因为界面
    /// 绘制借的是 `&Resource`（见 `Chart::with_element`），要能从这里借出可变画笔。
    pub milthm_font: RefCell<Option<TextPainter>>,
    /// 「Milthm 界面」的暂停键圆底图标；包里没带时为 `None`（那一块不画）。
    pub milthm_pause: Option<SafeTexture>,
    /// 「Milthm 界面」顶部进度条用的横向渐隐贴图；包里没带时为 `None`。
    pub milthm_pro: Option<SafeTexture>,

    pub emitter: ParticleEmitter,

    pub audio: AudioManager,
    pub music: AudioClip,
    pub track_length: f64,
    pub sfx_click: Sfx,
    pub sfx_drag: Sfx,
    pub sfx_flick: Sfx,
    pub extra_sfxs: SfxMap,
    pub fonts: Vec<RefCell<TextPainter>>,
    pub frame_times: VecDeque<f64>, // frame interval time
    pub disable_hit_fx: bool,

    pub chart_target: Option<MSRenderTarget>,
    pub(super) effect_input: Option<super::effect::EffectInput>,

    /// 「拖影效果」专用的一张整屏缓冲：它自己就是上一帧的画面。
    ///
    /// 这两种模式要求「上一帧还在」，所以不能像平时那样在一帧结束时把画好的谱面丢给屏幕
    /// 就完事 —— 屏幕每帧都被整屏覆盖，压不住历史。这里改成一个乒乓：每帧先把
    /// `old()`（上一帧的成品）整屏拷回来，再往上画本帧的谱面，本帧结束后 `swap()`
    /// 把它变成下一帧的 `old()`。
    ///
    /// 为什么不用现有的 `chart_target`（多重采样那张）：那张只在 `sample_count > 1` 时存在，
    /// 而且实测它并不保留上一帧的内容（开了抗锯齿时残影毫无残留），拿它充当累积缓冲不可靠。
    /// 这里显式「拷回上一帧」，不依赖渲染目标清不清屏。
    pub keep_target: Option<MSRenderTarget>,

    pub no_effect: bool,
    pub(crate) has_noise_skin: bool,

    pub note_buffer: RefCell<NoteBuffer>,

    /// 「噪域着色覆盖度」画布（1 = 该像素被噪域涂上了颜色），判定范围据此让位。
    /// 由 `Chart::render_block_area` 每帧更新 —— 判定范围在它之前绘制，读的是上一帧那张。
    /// 原生噪域管线里它就是掩码纹理本身（R 通道 = 方块覆盖度），见 `native\shader.rs`。
    pub block_area_paint: Option<Texture2D>,
    /// 判定范围「按覆盖度让位」用的材质（`core/shaders/judge_range.glsl`），
    /// 和上一条一起由 block area 管线给出；任一缺失就退回默认材质（判定范围原样绘制）。
    pub judge_range_mat: Option<Material>,
    /// 「强制定位」挖洞用的四边形集合：每个元素是按键矩形变换到 **chart 世界坐标**后的四个
    /// 角点 + 覆盖度（这里恒为 1.0，即「完全挖掉」）。
    ///
    /// 由 `core::note::Note::render`（非 fake 音符）在开着「强制定位」时每帧推入，
    /// `core::block_area::native::render_all` 消费后清空（`native\mask.rs` 的 `judge_cover`）。
    pub force_position_quads: RefCell<Vec<([[f32; 2]; 4], f32)>>,
    /// 「噪域按键」用的四边形集合：每个元素是**按键本体**变换到 chart 世界坐标后的四个角点
    /// （覆盖度恒为 1.0，噪域那一趟照原样画成方块，不挖洞），外加这颗按键**本来要画的颜色**。
    ///
    /// 由 `core::note::Note::render` 在开着 `noise_note` 时每帧推入（普通按键是贴图那块矩形、
    /// 长按是从头到尾的整条），`core::block_area::native::render_all` 消费后清空。
    pub note_noise_quads: RefCell<Vec<([[f32; 2]; 4], f32, [f32; 3])>>,
    /// 「噪域判定线」用的四边形集合：每个元素是**判定线本体**变换到 chart 世界坐标后的四个角点
    /// （覆盖度恒为 1.0，噪域那一趟照原样画成方块，不挖洞），外加这条判定线**本来要画的颜色**。
    ///
    /// 由 `core::line::JudgeLine::render` 在开着 `noise_line` 时每帧推入，
    /// `core::block_area::native::render_all` 消费后清空。
    pub line_noise_quads: RefCell<Vec<([[f32; 2]; 4], f32, [f32; 3])>>,
    /// 「待判按键」：**还没判定、且判定时刻最早**的那个按键的判定时刻（没有则为 `f64::INFINITY`）。
    ///
    /// 由 `core::note::Note::render` 在开着 `render_pending_note` 时逐帧收敛（普通那一趟顺手
    /// 记下最小的 `time >= res.time`），`Chart::render` 每帧开头重置。染色那一趟
    ///（`Chart::render_pending_tint`）靠它认出「就是这一个按键」，于是可以让按键用**自己的**
    /// 绘制代码再画一遍、只换颜色 —— 旋转 / 移动时间 / 长条头尾 / 双押贴图全都天然一致。
    pub pending_note_time: std::cell::Cell<f64>,
    /// 当前是否正在跑「待判按键」染色那一趟。
    ///
    /// 打开时：`Note::render` 只画 `pending_note_time` 对应的那一个按键、跳过判定范围 /
    /// 强制定位挖洞等副作用，`JudgeLine::render` 跳过判定线本体。
    pub pending_tint: std::cell::Cell<bool>,
    /// 「实时 BPM 染色」这一帧的「主流 BPM」：拥有按键最多的那个 BPM 值。
    ///
    /// `Chart::render` 每帧按「非 fake 按键各按自己的判定时刻取 `now_bpm`」统计一次（没开染色时置
    /// `NaN`）；`Note::render` 拿它区分主流 BPM 的按键（保持原色）与其余按键（按 BPM 取深色）。
    /// 统计口径是**按键个数**而不是时长，因为染色是按颗的，按键多的那个 BPM 才该算「主流」。
    pub chart_debug_main_bpm: std::cell::Cell<f64>,
    /// 「谱面缩放」(`chart_ratio`) 的当前值（进入动画期间是插值中的那个 `ratio`）。
    ///
    /// 噪域图层是拿**当前相机**的投影矩阵反解出 `chart_to_base` 的，等于把相机缩放整个
    /// 抵消掉 —— 结果就是谱面会因为 `chartRatio` 放大/缩小，噪域却纹丝不动。`Game::render`
    /// 在设置谱面相机时把这个系数记下来，噪域图层再乘回去就跟着谱面一起缩放了。
    /// `chart_ratio == 1.` 时它恒为 `[1., 1.]`，即与原行为逐像素一致。
    pub block_area_chart_scale: [f32; 2],

    /// 「落点模拟」（`config.touch_sim`）当前按住中的长条各自的落点：`(谱面坐标 x, y, 半宽, 已断连)`。
    ///
    /// 由 `Judge` 每帧重填，`Chart::render` 画完按键之后把它们画出来。用谱面坐标系（不含谱面整体的
    /// 左右 / 上下翻转），与按键同域：落点跟着谱面缩放，但不跟着长条移动。断连之后手指不松，
    /// 落点一直画到长条结束，只是换成断连的颜色。
    pub sim_touch_points: Vec<(f32, f32, f32, bool)>,


    pub model_stack: Vec<Matrix>,
    pub(crate) line_debug_labels: Vec<LineDebugLabel>,
    #[cfg(feature = "play")]
    pub shake_play_mode_deque: VecDeque<(f64, f32)>, // time, acceleration
    #[cfg(feature = "play")]
    pub shake_play_paused: bool,

    particle_pos_map: FxHashMap<(i32, i32), VecDeque<f64>>,
    pub note_pos_map: FxHashMap<(i32, i32), u8>,
    pub played_hitsounds_count: FxHashMap<String, u8>,
    #[cfg(feature = "play")]
    pub health: Health,
}

impl Resource {
    pub async fn load_icons() -> Result<[SafeTexture; 8]> {
        macro_rules! loads {
            ($($path:literal),*) => {
                [$(loads!(@detail $path)),*]
            };

            (@detail $path:literal) => {
                Texture2D::from_image(&load_image($path).await?).into()
            };
        }
        Ok(loads![
            "rank/phi.png",
            "rank/FC.png",
            "rank/V.png",
            "rank/S.png",
            "rank/A.png",
            "rank/B.png",
            "rank/C.png",
            "rank/F.png"
        ])
    }

    pub async fn load_challenge_icons() -> Result<[SafeTexture; 6]> {
        macro_rules! loads {
            ($($path:literal),*) => {
                [$(loads!(@detail $path)),*]
            };

            (@detail $path:literal) => {
                Texture2D::from_image(&load_image($path).await?).into()
            };
        }
        Ok(loads![
            "rank/white.png",
            "rank/green.png",
            "rank/blue.png",
            "rank/red.png",
            "rank/golden.png",
            "rank/rainbow.png"
        ])
    }

    pub async fn new(
        config: Config,
        info: ChartInfo,
        mut fs: Box<dyn FileSystem>,
        player: Option<SafeTexture>,
        background: SafeTexture,
        illustration: SafeTexture,
        has_no_effect: bool,
    ) -> Result<Self> {
        macro_rules! load_tex {
            ($path:literal) => {
                SafeTexture::from(Texture2D::from_image(&load_image($path).await?))
            };
        }
        let res_pack = ResourcePack::from_path(config.res_pack_path.as_ref())
            .await
            .context("Failed to load resource pack")?;
        let vec2_ratio = vec2(1., -config.aspect_ratio.unwrap_or(info.aspect_ratio));
        let camera = Camera2D {
            target: vec2(0., 0.),
            zoom: vec2_ratio,
            ..Default::default()
        };

        let mut audio = create_audio_manger(&config)?;
        let music = AudioClip::new(fs.load_file(&info.music).await?)?;
        let music_length = music.length();
        let track_length = config.play_end_time.unwrap_or(music_length).min(music_length);
        let buffer_size = Some(BUFFER_SIZE);
        let sfx_click = audio.create_sfx(res_pack.sfx_click.clone(), buffer_size)?;
        let sfx_drag = audio.create_sfx(res_pack.sfx_drag.clone(), buffer_size)?;
        let sfx_flick = audio.create_sfx(res_pack.sfx_flick.clone(), buffer_size)?;
        let frame_times: VecDeque<f64> = VecDeque::new();

        let aspect_ratio = config.aspect_ratio.unwrap_or(info.aspect_ratio);
        let note_width = config.note_scale * NOTE_WIDTH_RATIO_BASE as f32;
        let note_scale = config.note_scale;

        let no_effect = !config.render_extra || has_no_effect;

        let emitter = ParticleEmitter::new(&res_pack, note_scale, Some(config.clone()));

        // aggressive 401 × 401 = 160,801
        let particle_pos_map = if config.aggressive_particle {
            FxHashMap::with_capacity_and_hasher(160801, Default::default())
        } else {
            FxHashMap::default()
        };
        let note_pos_map = if config.aggressive_note {
            FxHashMap::with_capacity_and_hasher(160801, Default::default())
        } else {
            FxHashMap::default()
        };
        let hitsounds_map = FxHashMap::with_capacity_and_hasher(4, Default::default());
        #[cfg(feature = "play")]
        let health = Health::new(config.health_mode.clone().unwrap_or_default());

        // 「Milthm 界面」的资源全部随皮肤包走：优先从当前选的包里读，没选包时再试附带包
        // `appendant.milthm`。字体约 6 MB，这些只在开关打开时读；任何一项缺失都退回默认
        // 外观，不因为一个界面选项让整局加载失败。
        let pack_entry = |name: &str| {
            config
                .res_pack_path
                .as_ref()
                .and_then(|path| crate::core::appendant::entry_file(std::path::Path::new(path), name))
                .or_else(|| crate::core::appendant::entry(crate::core::appendant::MILTHM, name))
        };
        let load_milthm_tex = |name: &str| {
            pack_entry(name)
                .and_then(|bytes| image::load_from_memory(&bytes).ok())
                .map(|img| SafeTexture::from(img).with_filter(GL_LINEAR))
        };
        let milthm_font = if config.render_ui_milthm {
            pack_entry("milthm.ttf").and_then(|bytes| match FontArc::try_from_vec(bytes) {
                Ok(font) => Some(TextPainter::new(font)),
                Err(err) => {
                    warn!("Failed to parse milthm.ttf: {err}");
                    None
                }
            })
        } else {
            None
        };
        let milthm_pause = config.render_ui_milthm.then(|| load_milthm_tex("milthm_pause.png")).flatten();
        let milthm_pro = config.render_ui_milthm.then(|| load_milthm_tex("milthm_pro.png")).flatten();

        macroquad::window::gl_set_drawcall_buffer_capacity(MAX_SIZE * 4, MAX_SIZE * 6);
        Ok(Self {
            config,
            info,
            aspect_ratio,
            dpi: DPI_VALUE.load(std::sync::atomic::Ordering::SeqCst),
            last_vp: (0, 0, 0, 0),
            note_width,

            time: 0.,

            alpha: 1.,
            judge_line_color: res_pack.info.line_perfect(),

            camera,

            background,
            illustration,
            icons: Self::load_icons().await?,
            challenge_icons: Self::load_challenge_icons().await?,
            res_pack,
            player: if let Some(player) = player { player } else { load_tex!("player.png") },
            icon_back: load_tex!("back.png"),
            icon_retry: load_tex!("retry.png"),
            icon_resume: load_tex!("resume.png"),
            icon_proceed: load_tex!("proceed.png"),

            milthm_font: RefCell::new(milthm_font),
            milthm_pause,
            milthm_pro,

            emitter,

            audio,
            music,
            track_length,
            sfx_click,
            sfx_drag,
            sfx_flick,
            extra_sfxs: SfxMap::new(),
            fonts: Vec::new(),
            frame_times,
            disable_hit_fx: false,

            chart_target: None,
            effect_input: None,
            keep_target: None,
            no_effect,
            has_noise_skin: false,

            note_buffer: RefCell::new(NoteBuffer::default()),

            block_area_paint: None,
            judge_range_mat: None,
            force_position_quads: RefCell::new(Vec::new()),
            note_noise_quads: RefCell::new(Vec::new()),
            line_noise_quads: RefCell::new(Vec::new()),
            pending_note_time: std::cell::Cell::new(f64::INFINITY),
            pending_tint: std::cell::Cell::new(false),
            chart_debug_main_bpm: std::cell::Cell::new(f64::NAN),
            block_area_chart_scale: [1., 1.],
            sim_touch_points: Vec::new(),

            model_stack: vec![Matrix::identity()],
            line_debug_labels: Vec::new(),
            #[cfg(feature = "play")]
            shake_play_mode_deque: VecDeque::new(),
            #[cfg(feature = "play")]
            shake_play_paused: false,

            particle_pos_map,
            note_pos_map,
            played_hitsounds_count: hitsounds_map,
            #[cfg(feature = "play")]
            health,
        })
    }

    pub fn reset(&mut self) {
        self.judge_line_color = self.res_pack.info.line_perfect();
        self.emitter.emitter_square.config.rng = Some(Pcg32::seed_from_u64(RNG_SEED));
        #[cfg(feature = "play")]
        self.health.reset();
    }

    /// 只发射「扩散散落粒子」（小方块），**不**发射中心标记粒子。
    ///
    /// 「屏幕进水」的溺水死亡只要散落的白色粒子、不要中心特效，
    /// 所以这里刻意不调用 `self.emitter.emit_at(...)`（那一下正是中心那颗粒子）。
    pub fn emit_squares_at_origin(&mut self, color: Color) {
        if !self.config.particle {
            return;
        }
        let pt = self.world_to_screen(Point::default());
        // `world_to_screen` 给的是谱面坐标（y 朝上），交给粒子世界前要把 y 翻成屏幕方向；
        // 「颠倒界面」把谱面沿水平中线镜像后，这个方向也要跟着反过来。
        let pt = self.mirror_point(vec2(
            if self.config.flip_x() { -pt.x } else { pt.x },
            if self.config.flip_chart { pt.y } else { -pt.y },
        ));
        self.emitter.emitter_square.config.base_color = color;
        let count = self.emitter.particle_count;
        self.emitter.emitter_square.emit(pt, count);
    }

    pub fn emit_at_origin(&mut self, rotation: f32, color: Color) {
        self.emit_at_origin_with_flip(rotation, color, true);
    }

    /// 同 [`Self::emit_at_origin`]，但由调用方指定这一次发射**允不允许**做中心对称翻转。
    ///
    /// Tap / Drag / Flick 的判定特效走 [`Self::emit_at_origin`]：一次判定只发一颗标记粒子，
    /// 于是「每颗 note 翻一次」。Hold 按住期间是隔几拍连续发的，一串粒子各自掷骰会让同一条长条
    /// 上正反夹杂，所以它传 `false`（Hold 的打击特效不反转）。
    pub fn emit_at_origin_with_flip(&mut self, rotation: f32, color: Color, allow_flip: bool) {
        if !self.config.particle {
            return;
        }
        // 全局打击特效不透明度，乘在按键颜色自带的 alpha 上。
        let color = Color::new(
            color.r,
            color.g,
            color.b,
            color.a * self.config.hit_fx_alpha.clamp(0., 1.),
        );
        let pt = self.world_to_screen(Point::default());

        if self.config.aggressive_particle {
            if pt.x.abs() > 1.2 * self.config.chart_ratio || pt.y.abs() * self.config.chart_ratio * self.aspect_ratio > 1.2 {
                return;
            }
            let roughly_pos = ((pt.x * 200.0).round() as i32, (pt.y * 200.0).round() as i32);
            let now = self.time;
            let duration = self.res_pack.info.hit_fx_duration as f64;

            let queue = self.particle_pos_map.entry(roughly_pos).or_default();

            while queue.front().is_some_and(|&t| now - t > duration) {
                queue.pop_front();
            }

            let recent_count = queue.iter().rev().take_while(|&&t| (t - now).abs() < duration * 0.1).count();

            if queue.len() < 10 || recent_count < 2 {
                queue.push_back(now);
            } else {
                return;
            }
        }

        // 不允许翻转的一次发射（Hold 的持续粒子）：临时把概率压成 0，发完再还原，
        // 免得影响别的发射器 / 后续的判定特效。
        let chance = self.emitter.emitter.config.flip_center_chance;
        if !allow_flip {
            self.emitter.emitter.config.flip_center_chance = 0.0;
        }
        // 与 `emit_squares_at_origin` 同理：y 的方向由「颠倒界面」决定；镜像还会把
        // 粒子的朝向翻成 -rotation（左右手互换），所以旋转角也要跟着取反。
        let flip_y = self.config.flip_chart;
        self.emitter.emit_at(
            self.mirror_point(vec2(
                if self.config.flip_x() { -pt.x } else { pt.x },
                if flip_y { pt.y } else { -pt.y },
            )),
            if self.res_pack.info.hit_fx_rotate {
                self.mirror_rotation(if flip_y { -rotation } else { rotation }).to_radians()
            } else {
                0.
            },
            color,
        );
        self.emitter.emitter.config.flip_center_chance = chance;
    }

    /// 是否处于「拖影」模式 —— 要求上一帧的画面留在这一帧上。
    pub fn keep_frame(&self) -> bool {
        self.config.preserve_framebuffer
    }

    /// 谱面这一帧该画到哪张缓冲。拖影时是专用累积缓冲的当前面，
    /// 否则沿用 `chart_target`（多重采样）或相机自带的渲染目标。
    pub fn chart_onto(&self) -> Option<macroquad::texture::RenderTarget> {
        if let Some(target) = &self.keep_target {
            return Some(target.output());
        }
        self.chart_target.as_ref().map(|it| it.output()).or(self.camera.render_target)
    }

    /// 保证累积缓冲存在且尺寸对得上（只有换分辨率时才重建）。
    pub fn ensure_keep_target(&mut self, dim: (u32, u32)) {
        if self.keep_target.as_ref().map(|it| it.dim()) != Some(dim) {
            self.keep_target = Some(MSRenderTarget::new(dim, 1));
        }
    }

    pub fn update_size(&mut self, vp: (i32, i32, i32, i32)) -> bool {
        if self.last_vp == vp {
            return false;
        }
        self.last_vp = vp;
        let vp = {
            let render_scale = self.config.render_scale_factor();
            if render_scale < 1. {
                let scale = |v: i32| (v as f32 * render_scale).round() as i32;
                (scale(vp.0), scale(vp.1), scale(vp.2), scale(vp.3))
            } else {
                vp
            }
        };
        // 拖影走的是单采样的 `keep_target`，多重采样那张既用不上也不该建
        // （建了只会白占一份整屏显存），所以拖影下一律不建 `chart_target`，
        // 之前建过的也一并释放。
        if self.keep_frame() {
            self.chart_target = None;
        } else if self.has_noise_skin || !self.no_effect || self.config.sample_count != 1 || self.config.render_scale_factor() < 1. {
            self.chart_target = Some(MSRenderTarget::new((vp.2 as u32, vp.3 as u32), self.config.sample_count));
        } else {
            self.chart_target = None;
        }
        fn viewport(aspect_ratio: f32, (x, y, w, h): (i32, i32, i32, i32)) -> (i32, i32, i32, i32) {
            let w = w as f32;
            let h = h as f32;
            let (rw, rh) = {
                let ew = h * aspect_ratio;
                if ew > w {
                    let eh = w / aspect_ratio;
                    (w, eh)
                } else {
                    (ew, h)
                }
            };
            (x + ((w - rw) / 2.).round() as i32, y + ((h - rh) / 2.).round() as i32, rw as i32, rh as i32)
        }
        let aspect_ratio = self.config.aspect_ratio.unwrap_or(self.info.aspect_ratio);
        if self.info.force_aspect_ratio {
            self.aspect_ratio = aspect_ratio;
            self.camera.viewport = Some(viewport(aspect_ratio, vp));
        } else {
            self.aspect_ratio = aspect_ratio.min(vp.2 as f32 / vp.3 as f32);
            self.camera.zoom.y = -self.aspect_ratio;
            self.camera.viewport = Some(viewport(self.aspect_ratio, vp));
        };
        true
    }

    pub fn world_to_screen(&self, pt: Point) -> Point {
        self.model_stack.last().unwrap().transform_point(&pt)
    }

    /// 「镜像角度」归一化到 [0, 360)；0 表示不镜像。
    pub fn mirror_angle(&self) -> Option<f32> {
        let angle = self.config.mirror_angle.rem_euclid(360.);
        (angle != 0.).then_some(angle)
    }

    /// 屏幕空间（y 朝下）里沿夹角 `angle`（度，顺时针为正）的镜面矩阵。
    ///
    /// θ = 0 时是 `diag(1, -1)`（与 `flip_chart` 同效），θ = 90° 时是 `diag(-1, 1)`
    /// （与 `flip_x` 同效）。`angle` 由调用方保证已归一化到 (0, 360)。
    pub fn mirror_matrix(angle: f32) -> Matrix {
        let (sin, cos) = (2. * angle).to_radians().sin_cos();
        Matrix::new(cos, sin, 0., sin, -cos, 0., 0., 0., 1.)
    }

    /// 把方向 `v` 按「镜像角度」`angle`（度，顺时针为正）镜像。
    pub fn mirror_vector(angle: f32, v: Vector) -> Vector {
        let (sin, cos) = (2. * angle).to_radians().sin_cos();
        Vector::new(cos * v.x + sin * v.y, sin * v.x - cos * v.y)
    }

    /// 谱面本身的模型矩阵：x 由 `flip_x`（水平镜像）、y 由 `flip_chart`（「颠倒界面」，
    /// 沿屏幕水平中线镜像）决定，「镜像角度」`mirror_angle` 再叠在两者之后。
    /// `Chart::render` 用它画谱面；谱面之外那些按谱面坐标摆放的绘制（坏键标记等）
    /// 也要乘上它，才能跟镜面对齐。
    pub fn chart_model(&self) -> Matrix {
        let model = Matrix::identity().append_nonuniform_scaling(&Vector::new(
            if self.config.flip_x() { -1. } else { 1. },
            if self.config.flip_chart { 1. } else { -1. },
        ));
        match self.mirror_angle() {
            Some(angle) => Self::mirror_matrix(angle) * model,
            None => model,
        }
    }

    /// 把屏幕空间（y 朝下）里的点按「镜像角度」镜像；未开启时原样返回。
    fn mirror_point(&self, pt: Vec2) -> Vec2 {
        match self.mirror_angle() {
            Some(angle) => {
                let (sin, cos) = (2. * angle).to_radians().sin_cos();
                vec2(cos * pt.x + sin * pt.y, sin * pt.x - cos * pt.y)
            }
            None => pt,
        }
    }

    /// 把屏幕空间里的朝向（度）按「镜像角度」镜像；未开启时原样返回。
    ///
    /// 镜面把角度 α 映到 2θ - α，所以粒子贴着镜面转过去之后，自身的旋转也要跟着取反方向。
    fn mirror_rotation(&self, rotation: f32) -> f32 {
        match self.mirror_angle() {
            Some(angle) => 2. * angle - rotation,
            None => rotation,
        }
    }

    pub fn screen_to_world(&self, pt: Point) -> Point {
        self.model_stack.last().unwrap().try_inverse().unwrap().transform_point(&pt)
    }

    #[inline]
    pub fn with_model(&mut self, model: Matrix, f: impl FnOnce(&mut Self)) {
        let model = self.model_stack.last().unwrap() * model;
        self.model_stack.push(model);
        f(self);
        self.model_stack.pop();
    }

    #[inline]
    pub fn apply_model(&mut self, f: impl FnOnce(&mut Self)) {
        self.apply_model_of(&self.model_stack.last().unwrap().clone(), f);
    }

    #[inline]
    pub fn apply_model_of(&mut self, mat: &Matrix, f: impl FnOnce(&mut Self)) {
        unsafe { get_internal_gl() }.quad_gl.push_model_matrix(nalgebra_to_glm(mat));
        f(self);
        unsafe { get_internal_gl() }.quad_gl.pop_model_matrix();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// `noiseTiles` 可以不写：缺省 16 格，写了就按写的来（噪域皮肤贴图的平铺密度）。
    #[test]
    fn respack_info_noise_tiles_is_optional() {
        let head = "name: a\nauthor: b\nhitFx: [1, 1]\nholdAtlas: [0, 0]\nholdAtlasMH: [0, 0]\n";
        let info: ResPackInfo = serde_yaml::from_str(head).unwrap();
        assert_eq!(info.noise_tiles, 16.);

        let info: ResPackInfo = serde_yaml::from_str(&format!("{head}noiseTiles: 8\n")).unwrap();
        assert_eq!(info.noise_tiles, 8.);
    }

    /// `noiseMode` 决定噪域贴图怎么铺：缺省平铺，可写 `zone`（拉伸进每个噪域）与
    /// `screen`（拉伸满整屏）。
    #[test]
    fn respack_info_noise_mode_is_optional() {
        let head = "name: a\nauthor: b\nhitFx: [1, 1]\nholdAtlas: [0, 0]\nholdAtlasMH: [0, 0]\n";
        let info: ResPackInfo = serde_yaml::from_str(head).unwrap();
        assert_eq!(info.noise_mode, NoiseMode::Tile);

        let info: ResPackInfo = serde_yaml::from_str(&format!("{head}noiseMode: zone\n")).unwrap();
        assert_eq!(info.noise_mode, NoiseMode::Zone);

        let info: ResPackInfo = serde_yaml::from_str(&format!("{head}noiseMode: screen\n")).unwrap();
        assert_eq!(info.noise_mode, NoiseMode::Screen);
    }
}
