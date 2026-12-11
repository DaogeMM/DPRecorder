use crate::{
    config::Config,
    core::{Matrix, Point, Vector},
    ui::Ui,
};
use anyhow::{anyhow, Context, Result};
use image::DynamicImage;
use lyon::{
    math::Box2D,
    path::{builder::BorderRadii, Path, Winding},
};
use macroquad::prelude::*;
use miniquad::{gl::GLenum, BlendFactor, BlendState, BlendValue, CompareFunc, Equation, PrimitiveType, StencilFaceState, StencilOp, StencilState, TextureWrap};
use once_cell::sync::Lazy;
use ordered_float::{Float, NotNan};
use sasa::AudioManager;
use serde::Deserialize;
use std::{
    collections::VecDeque, future::Future, ops::Deref, pin::Pin, sync::{atomic::{AtomicBool, Ordering}, Arc, Mutex}, task::{Poll, RawWaker, RawWakerVTable, Waker}
};
use tracing::{debug, info_span};

pub type LocalTask<R> = Option<Pin<Box<dyn Future<Output = R>>>>;

pub trait JoinToString {
    fn join(self, sep: &str) -> String;
}

impl<V: AsRef<str>, T: Iterator<Item = V>> JoinToString for T {
    fn join(mut self, sep: &str) -> String {
        let mut result = String::new();
        if let Some(first) = self.next() {
            result += first.as_ref();
            for element in self {
                result += sep;
                result += element.as_ref();
            }
        }
        result
    }
}

pub trait NotNanExt: Sized {
    fn not_nan(self) -> NotNan<Self>;
}

impl<T: Sized + Float> NotNanExt for T {
    fn not_nan(self) -> NotNan<Self> {
        NotNan::new(self).unwrap()
    }
}

pub trait RectExt: Sized {
    fn feather(&self, radius: f32) -> Self;
    fn nonuniform_feather(&self, x: f32, y: f32) -> Self;
    fn to_euclid(&self) -> Box2D;
    fn rounded(&self, radius: f32) -> Path;
}

impl RectExt for Rect {
    fn feather(&self, radius: f32) -> Self {
        Self::new(self.x - radius, self.y - radius, self.w + radius * 2., self.h + radius * 2.)
    }

    fn nonuniform_feather(&self, x: f32, y: f32) -> Self {
        Self::new(self.x - x, self.y - y, self.w + x * 2., self.h + y * 2.)
    }

    fn to_euclid(&self) -> Box2D {
        Box2D::new(lyon::math::point(self.x, self.y), lyon::math::point(self.right(), self.bottom()))
    }

    fn rounded(&self, radius: f32) -> Path {
        let mut path = Path::builder();
        path.add_rounded_rectangle(&self.to_euclid(), &BorderRadii::new(radius), Winding::Positive);
        path.build()
    }
}

struct SafeTextureInner(Texture2D);
impl Drop for SafeTextureInner {
    fn drop(&mut self) {
        self.0.delete()
    }
}

pub struct SafeTexture(Arc<SafeTextureInner>);
impl SafeTexture {
    pub fn into_inner(self) -> Texture2D {
        let arc = self.0;
        let res = arc.0;
        std::mem::forget(arc);
        res
    }

    pub fn with_mipmap(self) -> Self {
        let id = self.0 .0.raw_miniquad_texture_handle().gl_internal_id();
        unsafe {
            use miniquad::gl::*;
            glBindTexture(GL_TEXTURE_2D, id);
            glGenerateMipmap(GL_TEXTURE_2D);
            glTexParameteri(GL_TEXTURE_2D, GL_TEXTURE_MIN_FILTER, GL_LINEAR_MIPMAP_LINEAR as _);
        }
        self
    }

    pub fn with_filter(self, filter: GLenum) -> Self{
        let id = self.0 .0.raw_miniquad_texture_handle().gl_internal_id();
        unsafe {
            use miniquad::gl::*;
            glBindTexture(GL_TEXTURE_2D, id);
            glTexParameteri(GL_TEXTURE_2D, GL_TEXTURE_MIN_FILTER, filter as _);
            glTexParameteri(GL_TEXTURE_2D, GL_TEXTURE_MAG_FILTER, filter as _);
        }
        self
    }

}

impl Clone for SafeTexture {
    fn clone(&self) -> Self {
        Self(Arc::clone(&self.0))
    }
}

/// 把一张已解码的 RGBA 图变成「点采样 + 指定环绕」的纹理。
///
/// 导出的 PNG / GIF 行序自顶向下，而采样这类素材时以 (0, 0) 为左下，所以这里翻一次；
/// 点采样让像素风贴图不被线性过滤糊掉，环绕则是为了能平铺。
pub fn tex_from_rgba(source: &image::RgbaImage, wrap: TextureWrap) -> Texture2D {
    let source = image::imageops::flip_vertical(source);
    let texture = Texture2D::from_rgba8(source.width() as u16, source.height() as u16, source.as_raw());
    texture.set_filter(FilterMode::Nearest);
    texture
        .raw_miniquad_texture_handle()
        .set_wrap(unsafe { get_internal_gl() }.quad_context, wrap);
    texture
}

impl Deref for SafeTexture {
    type Target = Texture2D;

    fn deref(&self) -> &Self::Target {
        &self.0.as_ref().0
    }
}

impl PartialEq for SafeTexture {
    fn eq(&self, other: &Self) -> bool {
        Arc::ptr_eq(&self.0, &other.0)
    }
}
impl Eq for SafeTexture {}

impl From<Texture2D> for SafeTexture {
    fn from(tex: Texture2D) -> Self {
        Self(Arc::new(SafeTextureInner(tex)))
    }
}

impl From<DynamicImage> for SafeTexture {
    fn from(image: DynamicImage) -> Self {
        Texture2D::from_rgba8(image.width() as _, image.height() as _, &image.into_rgba8()).into()
    }
}

pub static BLACK_TEXTURE: Lazy<SafeTexture> = Lazy::new(|| Texture2D::from_rgba8(1, 1, &[0, 0, 0, 255]).into());
// 1x1 纯白贴图：判定范围矩形这类「只用顶点色」的色块直接拿它当贴图用
pub static WHITE_TEXTURE: Lazy<SafeTexture> = Lazy::new(|| Texture2D::from_rgba8(1, 1, &[255, 255, 255, 255]).into());

pub fn nalgebra_to_glm(mat: &Matrix) -> Mat4 {
    /*
        [11] [12]  0  [13]
        [21] [22]  0  [23]
          0    0   1    0
        [31] [32]  0  [33]
    */
    Mat4::from_cols_array(&[
        mat.m11, mat.m21, 0., mat.m31, mat.m12, mat.m22, 0., mat.m32, 0., 0., 1., 0., mat.m13, mat.m23, 0., mat.m33,
    ])
}

pub fn get_viewport() -> (i32, i32, i32, i32) {
    let gl = unsafe { get_internal_gl() };
    gl.quad_gl.get_viewport().unwrap_or_else(|| {
        let (w, h) = gl
            .quad_gl
            .get_active_render_pass()
            .map(|it| {
                let tex = it.texture(gl.quad_context);
                (tex.width as i32, tex.height as i32)
            })
            .unwrap_or_else(|| (screen_width() as _, screen_height() as _));
        (0, 0, w, h)
    })
}

#[inline]
pub fn draw_text_aligned(ui: &mut Ui, text: &str, x: f32, y: f32, anchor: (f32, f32), scale: f32, color: Color) -> Rect {
    ui.text(text).pos(x, y).anchor(anchor.0, anchor.1).size(scale).color(color).multiline().draw()
}
pub fn draw_text_aligned_opt_width(ui: &mut Ui, text: &str, x: f32, y: f32, anchor: (f32, f32), mut scale: f32, color: Color, max_width: f32) -> Rect {
    let text_width = ui.text(text).size(scale).multiline().measure().w;
    if text_width > max_width {
        scale *= max_width / text_width
    }
    ui.text(text).pos(x, y).anchor(anchor.0, anchor.1).size(scale).color(color).multiline().draw()
}

pub fn draw_text_aligned_opt(ui: &mut Ui, text: &str, x: f32, y: f32, anchor: (f32, f32), mut scale: f32, color: Color, max_width: f32, max_height: f32) -> Rect {
    let r = ui.text(text).size(scale).multiline().measure();
    let (text_width, text_height) = (r.w, r.h);
    if text_width > max_width {
        scale *= max_width / text_width
    }
    if text_height > max_height {
        scale *= max_height / text_height
    }
    ui.text(text).pos(x, y).anchor(anchor.0, anchor.1).size(scale).color(color).multiline().draw()
}

#[derive(Debug, Default, Clone, Copy, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum ScaleType {
    #[default]
    CropCenter,
    Inside,
    Fit,
}

pub fn source_of_image(tex: &Texture2D, rect: Rect, scale_type: ScaleType) -> Option<Rect> {
    match scale_type {
        ScaleType::CropCenter => {
            let exp = rect.w / rect.h;
            let act = tex.width() / tex.height();
            Some(if exp > act {
                let h = act / exp;
                Rect::new(0., 0.5 - h / 2., 1., h)
            } else {
                let w = exp / act;
                Rect::new(0.5 - w / 2., 0., w, 1.)
            })
        }
        ScaleType::Inside => {
            let exp = rect.w / rect.h;
            let act = tex.width() / tex.height();
            Some(if exp > act {
                let w = exp / act;
                Rect::new(0.5 - w / 2., 0., w, 1.)
            } else {
                let h = act / exp;
                Rect::new(0., 0.5 - h / 2., 1., h)
            })
        }
        ScaleType::Fit => None,
    }
}

pub fn draw_image(tex: Texture2D, rect: Rect, scale_type: ScaleType) {
    let source = source_of_image(&tex, rect, scale_type);
    let (w, h) = (tex.width(), tex.height());
    draw_texture_ex(
        tex,
        rect.x,
        rect.y,
        WHITE,
        DrawTextureParams {
            source: source.map(|it| Rect::new(it.x * w, it.y * h, it.w * w, it.h * h)),
            dest_size: Some(rect.size()),
            ..Default::default()
        },
    );
}

pub const PARALLELOGRAM_SLOPE: f32 = 15.0 * std::f32::consts::PI / 180.0;

pub fn draw_parallelogram(rect: Rect, texture: Option<(Texture2D, Rect)>, color: Color, shadow: bool) {
    draw_parallelogram_ex(rect, texture, color, color, shadow);
}

pub fn draw_parallelogram_ex(rect: Rect, texture: Option<(Texture2D, Rect)>, top: Color, bottom: Color, shadow: bool) {
    let l = rect.h * PARALLELOGRAM_SLOPE;
    let gl = unsafe { get_internal_gl() }.quad_gl;
    let p = [
        Point::new(rect.x + l, rect.y),
        Point::new(rect.right(), rect.y),
        Point::new(rect.x, rect.bottom()),
        Point::new(rect.right() - l, rect.bottom()),
    ];
    let v = if let Some((tex, tex_rect)) = texture {
        let lt = tex_rect.h * tex.height() * PARALLELOGRAM_SLOPE / tex.width();
        gl.texture(Some(tex));
        [
            Vertex::new(p[0].x, p[0].y, 0., tex_rect.x + lt, tex_rect.y, top),
            Vertex::new(p[1].x, p[1].y, 0., tex_rect.right(), tex_rect.y, top),
            Vertex::new(p[2].x, p[2].y, 0., tex_rect.x, tex_rect.bottom(), bottom),
            Vertex::new(p[3].x, p[3].y, 0., tex_rect.right() - lt, tex_rect.bottom(), bottom),
        ]
    } else {
        gl.texture(None);
        [
            Vertex::new(p[0].x, p[0].y, 0., 0., 0., top),
            Vertex::new(p[1].x, p[1].y, 0., 0., 0., top),
            Vertex::new(p[2].x, p[2].y, 0., 0., 0., bottom),
            Vertex::new(p[3].x, p[3].y, 0., 0., 0., bottom),
        ]
    };
    gl.draw_mode(DrawMode::Triangles);
    gl.geometry(&v, &[0, 2, 3, 0, 1, 3]);
    if shadow {
        drop_shadow(p, top.a.min(bottom.a));
        //drop_shadow(p, 1.0);
    }
}

pub fn draw_illustration(tex: Texture2D, x: f32, y: f32, w: f32, h: f32, color: Color, shadow: bool) -> Rect {
    let scale = 0.076;
    let w = scale * 13. * w;
    let h = scale * 7. * h;
    let r = Rect::new(x - w / 2., y - h / 2., w, h);
    let tr = {
        let exp = w / h;
        let act = tex.width() / tex.height();
        if exp > act {
            let h = act / exp;
            Rect::new(0., 0.5 - h / 2., 1., h)
        } else {
            let w = exp / act;
            Rect::new(0.5 - w / 2., 0., w, 1.)
        }
    };
    crate::ext::draw_parallelogram(r, Some((tex, tr)), color, shadow);
    r
}


fn drop_shadow(p: [Point; 4], alpha: f32) {
    const RADIUS: f32 = 0.018;
    let len = (PARALLELOGRAM_SLOPE * PARALLELOGRAM_SLOPE + 1.).sqrt();
    let n1 = Vector::new(PARALLELOGRAM_SLOPE / len - 1., -1. / len) * RADIUS;
    let n2 = Vector::new(n1.x + RADIUS * 2., n1.y);
    let c1 = Color::new(0., 0., 0., alpha * 0.06);
    //let c2 = Color::default();
    let c2 = Color::new(0., 0., 0., 0.);
    let v = |p: Point, c: Color| Vertex::new(p.x, p.y, 0., 0., 0., c);
    let p = [
        v(p[0], c1),
        v(p[0] + n1, c2),
        v(p[1], c1),
        v(p[1] + n2, c2),
        v(p[2], c1),
        v(p[2] - n2, c2),
        v(p[3], c1),
        v(p[3] - n1, c2),
    ];
    let gl = unsafe { get_internal_gl() }.quad_gl;
    gl.texture(None);
    gl.draw_mode(DrawMode::Triangles);
    gl.geometry(&p, &[0, 1, 2, 1, 2, 3, 0, 1, 5, 0, 5, 4, 4, 5, 6, 5, 6, 7, 6, 7, 2, 7, 2, 3]);
}

pub fn rect_shadow(r: Rect, radius: f32, alpha: f32) {
    let t = r.feather(radius);
    let v = |x: f32, y: f32, c: Color| Vertex::new(x, y, 0., 0., 0., c);
    let a = Color::new(0., 0., 0., alpha);
    let b = Color::default();
    let p = [
        v(t.x, t.y, b),
        v(t.right(), t.y, b),
        v(r.x, r.y, a),
        v(r.right(), r.y, a),
        v(r.x, r.bottom(), a),
        v(r.right(), r.bottom(), a),
        v(t.x, t.bottom(), b),
        v(t.right(), t.bottom(), b),
    ];
    let gl = unsafe { get_internal_gl() }.quad_gl;
    gl.texture(None);
    gl.draw_mode(DrawMode::Triangles);
    gl.geometry(&p, &[0, 1, 2, 1, 2, 3, 0, 2, 4, 4, 0, 6, 4, 5, 6, 5, 6, 7, 1, 3, 5, 5, 1, 7]);
}

pub fn thread_as_future<R: Send + 'static>(f: impl FnOnce() -> R + Send + 'static) -> impl Future<Output = R> {
    struct DummyFuture<R>(Arc<Mutex<Option<R>>>);
    impl<R> Future for DummyFuture<R> {
        type Output = R;

        fn poll(self: std::pin::Pin<&mut Self>, _: &mut std::task::Context<'_>) -> Poll<Self::Output> {
            match self.0.lock().unwrap().take() {
                Some(res) => Poll::Ready(res),
                None => Poll::Pending,
            }
        }
    }
    let arc = Arc::new(Mutex::new(None));
    std::thread::spawn({
        let arc = Arc::clone(&arc);
        move || {
            let res = f();
            *arc.lock().unwrap() = Some(res);
        }
    });
    DummyFuture(arc)
}

pub fn poll_future<R>(future: Pin<&mut (impl Future<Output = R> + ?Sized)>) -> Option<R> {
    fn waker() -> Waker {
        unsafe fn clone(data: *const ()) -> RawWaker {
            RawWaker::new(data, &VTABLE)
        }
        unsafe fn wake(_data: *const ()) {
            // panic!()
        }
        unsafe fn wake_by_ref(data: *const ()) {
            wake(data)
        }
        unsafe fn drop(_data: *const ()) {}
        const VTABLE: RawWakerVTable = RawWakerVTable::new(clone, wake, wake_by_ref, drop);
        let raw_waker = RawWaker::new(std::ptr::null(), &VTABLE);
        unsafe { Waker::from_raw(raw_waker) }
    }
    let waker = waker();
    let mut futures_context = std::task::Context::from_waker(&waker);
    match future.poll(&mut futures_context) {
        Poll::Ready(val) => Some(val),
        Poll::Pending => None,
    }
}

pub fn screen_aspect() -> f32 {
    let vp = get_viewport();
    vp.2 as f32 / vp.3 as f32
}

/// 渲染期间把「实时播放」整条通路静音。
///
/// 渲染器会把整张谱按尽可能快的速度跑完；如果照常出声，用户在渲染时就会从音箱里听到
/// 一片实时声音（AUTOPLAY 的按键音、进水受击 / 死亡音效、BGM……），而这些东西**本来
/// 只该出现在成片里**。渲染出的视频音轨全部是**离线合成**的（谱面音头 + 进水事件日志
/// + 音乐轨 / 结尾曲），与实时播放无关 ⇒ 关掉实时播放不影响成片一个采样。
///
/// 由渲染器（`dpr --render`，见 `DPR/src-tauri/src/render.rs`）在开跑前
/// 打开；游戏内试玩 / 预览不会打开它，声音照旧。
static AUDIO_SILENT: AtomicBool = AtomicBool::new(false);

pub fn set_audio_silent(silent: bool) {
    AUDIO_SILENT.store(silent, Ordering::SeqCst);
}

pub fn audio_silent() -> bool {
    AUDIO_SILENT.load(Ordering::SeqCst)
}

/// wasm 上最终用的是不是浏览器的 WebAudio 后端。
///
/// 页面侧的音效桥（用 `wm_take_hitsounds()` 取名字再用 WebAudio 播）只在引擎自己
/// 出不了声时才该打开，否则同一批按键音会被播两遍（引擎一次、页面一次）。
#[cfg(target_arch = "wasm32")]
static WASM_AUDIO_NATIVE: AtomicBool = AtomicBool::new(false);

#[cfg(target_arch = "wasm32")]
pub fn wasm_audio_native() -> bool {
    WASM_AUDIO_NATIVE.load(Ordering::SeqCst)
}

/// 浏览器端没有可以驱动的音频设备时，这里给 sasa 一个空后端。
///
/// 混音命令留在队列里没人消费，而谱面时间来自 `TimeManager` 的
/// `performance.now()`，所以静音不影响判定、动画与进度。
/// 只有在拿不到 WebAudio 设备（`create_audio_manger` 里的 cpal 分支失败）时才会用到它。
#[cfg(target_arch = "wasm32")]
mod wasm_audio {
    use sasa::backend::{Backend, BackendSetup};

    struct SilentBackend;

    impl Backend for SilentBackend {
        fn setup(&mut self, _setup: BackendSetup) -> anyhow::Result<()> {
            Ok(())
        }

        fn start(&mut self) -> anyhow::Result<()> {
            Ok(())
        }

        fn consume_broken(&self) -> bool {
            false
        }
    }

    pub fn create_audio_manger() -> sasa::AudioManager {
        sasa::AudioManager::new(SilentBackend).expect("wasm 空音频后端不该失败")
    }
}

pub fn create_audio_manger(config: &Config) -> Result<AudioManager> {
    #[cfg(target_arch = "wasm32")]
    {
        // 浏览器里用 cpal 的 WebAudio 后端：cpal 自己建 AudioContext、自己喂 `AudioBufferSourceNode`，
        // 混音与出声都交给浏览器，不需要我们再写 worklet。只有拿不到音频设备时才退回静音后端。
        use sasa::backend::cpal::*;
        let settings = CpalSettings {
            buffer_size: config.audio_buffer_size,
        };
        return match AudioManager::new(CpalBackend::new(settings)) {
            Ok(audio) => {
                WASM_AUDIO_NATIVE.store(true, Ordering::SeqCst);
                Ok(audio)
            }
            Err(err) => {
                tracing::warn!("[audio] wasm 上拿不到音频设备，退回静音：{err:?}");
                Ok(wasm_audio::create_audio_manger())
            }
        };
    }
    #[cfg(target_os = "android")]
    {
        use sasa::backend::oboe::*;
        let sharing_mode = if config.audio_compatibility {
            SharingMode::Shared
        } else {
            SharingMode::Exclusive
        };
        let usage = if config.audio_compatibility {
            Usage::Media
        } else {
            Usage::Game
        };
        AudioManager::new(OboeBackend::new(OboeSettings {
            buffer_size: config.audio_buffer_size,
            performance_mode: PerformanceMode::LowLatency,
            sharing_mode,
            usage,
            ..Default::default()
        }))
    }
    // wasm 走上面那个分支（它自己 `return`），这里只给剩下的桌面平台兜底。
    #[cfg(not(any(target_os = "android", target_arch = "wasm32")))]
    {
        use sasa::backend::cpal::*;
        Ok(AudioManager::new(CpalBackend::new(CpalSettings {
            buffer_size: config.audio_buffer_size,
        }))
        .expect("Failed to play sound"))
    }
}

pub fn make_pipeline(write_color: bool, pass_op: StencilOp, test_func: CompareFunc, test_ref: i32) -> GlPipeline {
    let InternalGlContext {
        quad_gl: gl,
        quad_context: context,
    } = unsafe { get_internal_gl() };
    gl.make_pipeline(
        context,
        shader::VERTEX,
        shader::FRAGMENT,
        PipelineParams {
            color_write: (write_color, write_color, write_color, write_color),
            color_blend: Some(BlendState::new(
                Equation::Add,
                BlendFactor::Value(BlendValue::SourceAlpha),
                BlendFactor::OneMinusValue(BlendValue::SourceAlpha),
            )),
            stencil_test: {
                let state = StencilFaceState {
                    fail_op: StencilOp::Keep,
                    depth_fail_op: StencilOp::Keep,
                    pass_op,
                    test_func,
                    test_ref,
                    test_mask: u32::MAX,
                    write_mask: u32::MAX,
                };
                Some(StencilState { front: state, back: state })
            },
            primitive_type: PrimitiveType::Triangles,
            ..Default::default()
        },
        Vec::new(),
        Vec::new(),
    )
    .unwrap()
}

#[inline]
pub fn semi_black(alpha: f32) -> Color {
    Color { a: alpha, ..BLACK }
}

#[inline]
pub fn semi_white(alpha: f32) -> Color {
    Color { a: alpha, ..WHITE }
}

pub fn open_url(url: &str) -> Result<()> {
    cfg_if::cfg_if! {
        if #[cfg(target_os = "android")] {
            unsafe {
                let env = miniquad::native::attach_jni_env();
                let ctx = ndk_context::android_context().context();
                let class = (**env).GetObjectClass.unwrap()(env, ctx);
                let method =
                    (**env).GetMethodID.unwrap()(env, class, b"openUrl\0".as_ptr() as _, b"(Ljava/lang/String;)V\0".as_ptr() as _);
                let url = std::ffi::CString::new(url.to_owned()).unwrap();
                (**env).CallVoidMethod.unwrap()(
                    env,
                    ctx,
                    method,
                    (**env).NewStringUTF.unwrap()(env, url.as_ptr()),
                );
            }
        } else if #[cfg(target_os = "ios")] {
            unsafe {
                use crate::objc::*;

                let application: ObjcId = msg_send![class!(UIApplication), sharedApplication];
                let url: ObjcId = msg_send![class!(NSURL), URLWithString: str_to_ns(url)];
                let _: () = msg_send![application, openURL: url];
            }
        } else if #[cfg(target_arch = "wasm32")] {
            // wasm 里没有 shell，开链接只能用浏览器自己那一套
            web_sys::window()
                .ok_or_else(|| anyhow::anyhow!("open_url: no window"))?
                .open_with_url(url)
                .map_err(|err| anyhow::anyhow!("open_url: {err:?}"))?;
        } else {
            open::that(url)?;
        }
    }

    Ok(())
}


pub fn unzip_into<R: std::io::Read + std::io::Seek>(reader: R, dir: &crate::dir::Dir, strip_root: bool) -> Result<()> {
    let mut zip = zip::ZipArchive::new(reader)?;
    let root = if strip_root {
        if let Some(root) = zip.file_names().min_by_key(|it| it.len()) {
            if root.ends_with('/') && zip.file_names().all(|it| it.starts_with(root)) {
                root.to_owned()
            } else {
                String::new()
            }
        } else {
            String::new()
        }
    } else {
        String::new()
    };
    let _span = info_span!("unzip").entered();
    debug!("root is {root}");
    for i in 0..zip.len() {
        let mut entry = zip.by_index(i)?;
        let path = entry.enclosed_name().ok_or_else(|| anyhow!("invalid zip"))?;
        let path = path.display().to_string();
        debug!("entry: {path}");
        if entry.is_dir() && entry.name() != root {
            if let Some(after) = path.strip_prefix(&root) {
                debug!("mkdir: {after}");
                dir.create_dir_all(after)?;
            }
        } else if entry.is_file() {
            if let Some(after) = path.strip_prefix(&root) {
                if let Some(p) = std::path::Path::new(after).parent() {
                    if !dir.exists(p)? {
                        debug!("mkdir {}", p.display());
                        dir.create_dir_all(p)?;
                    }
                }
                debug!("create {}", after);
                let mut file = dir.create(after)?;
                std::io::copy(&mut entry, &mut file)?;
            }
        }
    }
    Ok(())
}

pub fn parse_time(s: &str) -> Option<f64> {
    if s.is_empty() {
        return None;
    }
    let r = s.split(':').collect::<Vec<_>>();
    if r.len() > 3 {
        return None;
    }
    let mut iter = r.into_iter().rev();
    let mut res = iter.next().unwrap().parse::<f64>().ok()?;
    if res < 0. {
        return None;
    }
    if let Some(mins) = iter.next() {
        res += mins.parse::<u32>().ok()? as f64 * 60.;
    }
    if let Some(hrs) = iter.next() {
        res += hrs.parse::<u32>().ok()? as f64 * 3600.;
    }
    Some(res)
}

pub fn parse_alpha(alpha: f32, force_alpha: f32, min_alpha: f32, chart_debug: bool) -> f32 {
    if chart_debug {
        (min_alpha + (1. - min_alpha) * alpha) * force_alpha
    } else {
        alpha * force_alpha
    }
}

pub fn ease_in_out_cubic(t: f32) -> f32 {
    if t < 0.5 {
        4.0 * t * t * t
    } else {
        let t = t * 2.0 - 2.0;
        0.5 * t * t * t + 1.0
    }
}

pub fn ease_in_out_quartic(t: f32) -> f32 {
    if t < 0.5 {
        8.0 * t * t * t * t
    } else {
        let t = t * 2.0 - 2.0;
        1.0 - 0.5 * t * t * t * t
    }
}

pub fn ease_in_out_quintic(t: f32) -> f32 {
    if t < 0.5 {
        16.0 * t * t * t * t * t
    } else {
        let t = t * 2.0 - 2.0;
        0.5 * t * t * t * t * t + 1.0
    }
}

/// COMBO 的每个字母还能写成哪些字：大小写、全角，以及西里尔 / 希腊 / 数字这类同形字。
fn combo_letter(c: char) -> Option<char> {
    Some(match c {
        'c' | 'C' | 'с' | 'С' | 'ϲ' | 'Ϲ' | 'ⅽ' | 'Ⅽ' | 'ｃ' | 'Ｃ' => 'C',
        'o' | 'O' | 'о' | 'О' | 'օ' | 'Օ' | 'ο' | 'Ο' | '0' | 'ȯ' | 'Ȯ' | 'ό' | 'Ό' | 'ｏ' | 'Ｏ' => 'O',
        'm' | 'M' | 'м' | 'М' | 'ⅿ' | 'Ⅿ' | 'ϻ' | 'Ϻ' | 'ｍ' | 'Ｍ' => 'M',
        'b' | 'B' | 'в' | 'В' | 'ь' | 'Ь' | '8' | 'Ɓ' | 'β' | 'Β' | 'ｂ' | 'Ｂ' => 'B',
        _ => return None,
    })
}

/// `combo` 这格文本是不是在冒充游戏原本的「COMBO」字样。
///
/// 只看字母：大小写、全角、同形字都折算成大写 ASCII，标点 / 空格 / 其他文字直接忽略 ——
/// `combo`、`Combo`、`ｃｏｍｂｏ`、`ＣＯＭＢＯ`、`сΟМВΟ`、`C.O.M.B.O`、`combo!` 都算冒充（命中时改画 `AUTOPLAY`）。
/// `AUTOPLAY` / `RECORD` 本来就是允许的写法（前者还是默认值），不算冒充。超长的文本不受这里管，渲染侧另有长度上限。
pub fn validate_combo(value: &String) -> bool {
    if value.eq_ignore_ascii_case("AUTOPLAY") || value.eq_ignore_ascii_case("RECORD") {
        return false;
    }

    let folded = value.chars().filter_map(combo_letter).collect::<String>();
    folded == "COMBO"
}

pub fn get_latency(audio: &AudioManager, frame_times: &VecDeque<f64>) -> f64 {
    let avg_frame_time = (1.0 / frame_times.len() as f64).min(0.25);
    audio.estimate_latency().max(0.) + avg_frame_time
}

pub fn push_frame_time(frame_times: &mut VecDeque<f64>, real_time: f64) {
    frame_times.push_back(real_time);
    while frame_times.front().is_some_and(|it| real_time - it > 1.0) {
        frame_times.pop_front();
    }
}

pub fn round_to_step(value: f32, step: f32) -> f32 {
    let aligned = (value / step).round() * step;
    let digits = (-step.log10()).ceil() as i32;
    let factor = 10_f32.powi(digits);
    (aligned * factor).round() / factor
}

pub fn blur_image(image: DynamicImage, blur: f32) -> Result<SafeTexture> {
    let (w, h) = (image.width(), image.height());
    let size = w as usize * h as usize;
    let mut blurred_rgb = image.to_rgb8();
    let mut vec = unsafe { Vec::from_raw_parts(std::mem::transmute(blurred_rgb.as_mut_ptr()), size, size) };
    fastblur::gaussian_blur(&mut vec, w as _, h as _, blur);
    std::mem::forget(vec);
    let mut blurred = Vec::with_capacity(size * 4);
    for input in blurred_rgb.chunks_exact(3) {
        //blurred.extend_from_slice(input);
        blurred.push(input[0]);
        blurred.push(input[1]);
        blurred.push(input[2]);
        blurred.push(255);
    }
    Ok((
        Texture2D::from_image(&Image {
            width: w as _,
            height: h as _,
            bytes: blurred,
        })
    ).into())

}


/// 玩家头像的最大边长。
///
/// `Texture2D` 的边长是 u16，尺寸碰上限的图还会超过 GL 的纹理上限；而结算界面里头像只占
/// 半个屏幕的零头，缩小了画反而更省显存。
const AVATAR_MAX_SIDE: u32 = 2048;

/// 读文件里的一张玩家头像（PNG / JPG / WebP / BMP / GIF 等常见格式都认）。
///
/// 不能用 `Texture2D::from_file_with_format`：它在解码失败时直接 `panic!`，而 macroquad
/// 自带的那份 `image` 只开了 png / tga —— 选一张 JPG 头像就会把整个进程崩掉。这里用引擎
/// 自己的 `image`（默认 feature 全开）解码，解不开就返回错误，由调用方决定怎么报。
pub fn load_avatar(path: impl AsRef<std::path::Path>) -> Result<SafeTexture> {
    let path = path.as_ref();
    let bytes = std::fs::read(path)
        .with_context(|| format!("读不到头像文件：{}", path.display()))?;
    decode_avatar(&bytes).with_context(|| format!("头像解码失败：{}", path.display()))
}

/// 图片字节 → 头像纹理：`load_avatar` 的最后一步，已经拿到字节时直接用它。
pub fn decode_avatar(bytes: &[u8]) -> Result<SafeTexture> {
    let image = image::load_from_memory(bytes).context("不是能解码的图片")?;
    let image = if image.width() > AVATAR_MAX_SIDE || image.height() > AVATAR_MAX_SIDE {
        image.resize(AVATAR_MAX_SIDE, AVATAR_MAX_SIDE, image::imageops::FilterType::Lanczos3)
    } else {
        image
    };
    Ok(image.into())
}

mod shader {
    pub const VERTEX: &str = r#"#version 100
attribute vec3 position;
attribute vec2 texcoord;
attribute vec4 color0;

varying lowp vec2 uv;
varying lowp vec4 color;

uniform mat4 Model;
uniform mat4 Projection;

void main() {
    gl_Position = Projection * Model * vec4(position, 1);
    color = color0 / 255.0;
    uv = texcoord;
}"#;

    pub const FRAGMENT: &str = r#"#version 100
varying lowp vec4 color;
varying lowp vec2 uv;

uniform sampler2D Texture;

void main() {
    gl_FragColor = color * texture2D(Texture, uv);
}"#;
}

#[cfg(test)]
mod tests {
    use super::validate_combo;

    #[test]
    fn combo_text_impersonation() {
        for value in ["COMBO", "combo", "Combo", "ｃｏｍｂｏ", "ＣＯＭＢＯ", "сΟМВΟ", "C.O.M.B.O", "combo!", "连击combo"] {
            assert!(validate_combo(&value.to_string()), "{value}");
        }
        for value in ["RECALL", "", "COMBOO", "mycombo", "连击", "bomb", "AUTOPLAY", "autoplay", "RECORD", "record"] {
            assert!(!validate_combo(&value.to_string()), "{value}");
        }
    }
}
