//! Rizline 谱面渲染器。
//!
//! 从独立的 macroquad 参考实现（`re-ch-rzl-rust`，MIT，© CHCAT1320）逐行搬入，
//! 只把模块路径改成 `crate::rizline::xxx`；绘制逻辑、坐标公式、颜色算法与缓动表都是原样的。
//!
//! 与 DPS 原生谱面的接法：[`Chart`] 只负责「判定与进度条」（解析器会另外造一份 Phigros 模型，
//! 由 DPS 照常判定），**画面完全由这里的管线画**。管线带状态（哪些按键已经出过手、命中特效还剩多久），
//! 所以挂在场景上，不塞进 [`Chart`]。

use std::cell::RefCell;

use macroquad::prelude::*;
use macroquad::window::InternalGlContext;

use crate::ext::SafeTexture;

pub mod audio;
pub mod chart;
pub mod ease;
pub mod render;
pub mod time_conv;

pub use chart::Chart;
pub use render::{PhiHitFx, RenderPipeline, RenderSettings};

/// 「Phi 样式」下由引擎交给 Rizline 相机自己铺的背景。
///
/// 引擎那层背景画在另一个渲染目标上（谱面层是离屏 FBO，背景在 MSAA 解析前就写完了），
/// 从这里的相机看过去是空的，所以纯色 / 曲绘都要在这里重画一遍，尺寸与引擎一致。
pub struct PhiBackground<'a> {
    /// 用户填的纯色（`config.solidBg`），有就整屏铺它，不看曲绘。
    pub solid: Option<[f32; 3]>,
    /// 曲绘（引擎已经模糊过的那张）。
    pub texture: Option<&'a SafeTexture>,
    /// 是否压一层 0.5 黑，对应引擎的「背景暗淡」。
    pub dim: bool,
}

/// 一份 Rizline 谱面的原生渲染状态：原始数据 + 有状态的绘制管线 + 设置与音效。
pub struct RizlineRender {
    pub chart: Chart,
    pub pipeline: RefCell<RenderPipeline>,
    pub settings: RenderSettings,
    pub audio: RefCell<audio::AudioController>,
}

impl RizlineRender {
    pub fn new(chart: Chart) -> Self {
        let pipeline = RenderPipeline::new(&chart);
        let settings = RenderSettings {
            // 相机把 y 轴翻过来，文字会上下镜像，预览里只画图形、不画文字。
            show_text: false,
            ..Default::default()
        };
        Self {
            chart,
            pipeline: RefCell::new(pipeline),
            settings,
            audio: RefCell::new(audio::AudioController::default()),
        }
    }

    /// 画一帧。`gl` 是 macroquad 的 GL 上下文，`target` 是当前谱面画到的目标（`chartTarget` /
    /// 拖影累积缓冲，没有就是屏幕），`viewport` 是绘制区（屏幕像素），`time` 是谱面时间（秒）。
    ///
    /// 相机按参考实现的屏幕相机配方搭：世界坐标 1080×1920，判定线在 `y = 0` 且位于绘制区
    /// 75% 高处（`OFFSET_Y` 把世界原点抬到那里），y 轴向下。上游在 tick 空间绘制，
    /// 所以这里先按谱面自己的 `bPM` / `bpmShifts` 把秒换算回 tick。
    ///
    /// 世界按**高度**等比缩放（`1920` 世界单位 = 绘制区高），横向多出来的部分留给空白：
    /// Rizline 是竖屏 1080×1920，直接铺满 16:9 会把轨道横向拉宽一倍多。
    ///
    /// 两处必须动手的收尾：
    /// - `gl_use_default_material()`：谱面这一层前面可能刚用过自定义着色器（谱面层合成、噪域），
    ///   不换回默认材质的话后面画的全是普通矩形，却走别人的管线，屏幕上什么都看不到。
    /// - 目标必须走相机的 `render_target` 字段：只调 `gl.quad_gl.render_pass()` 不会立刻生效，
    ///   绘制要等到下一次 `set_camera` 触发的 flush 才落盘，那时目标可能已经被换回屏幕，
    ///   画面就落到合成前的屏幕上、被之后整块合成的谱面层盖掉。
    ///
    /// 字体传 `None`：`draw_lines` / `draw_notes` 只在绘制轨道线文字与按键数字时才用字体，
    /// 关掉就只剩图形；连击、分数这些 HUD 不开「Phi 样式」时整块不画（见 `scene::game::ui`）。
    ///
    /// `skin` 是「Phi 样式」要的按键皮肤：`Some` 时按键换成 Phigros 的 TAP / HOLD / DRAG 材质，
    /// 位置、大小、下落与镜头缩放全用这里算出来的值，一点不动。
    pub fn render(
        &self,
        _gl: &mut InternalGlContext,
        target: Option<RenderTarget>,
        viewport: (i32, i32, i32, i32),
        time: f64,
        skin: Option<&crate::core::NoteStyle>,
        background: Option<PhiBackground<'_>>,
        hit_fx: Option<PhiHitFx<'_>>,
        transparent: bool,
    ) {
        gl_use_default_material();
        // 绘制区取渲染目标自己的像素尺寸：预览窗口的大小和谱面目标（配置里的分辨率）不是一回事，
        // 跟着窗口走会把谱面挤到目标的左上角一小块。
        let area = match &target {
            Some(it) => (0, 0, it.texture.width() as i32, it.texture.height() as i32),
            None => viewport,
        };
        // 世界按**高度**等比缩放：`CANVAS_HEIGHT` 世界单位 = 绘制区高，横向按同一比例铺开。
        // Rizline 的谱面是竖屏 `CANVAS_WIDTH` 宽，放在 16:9 里谱面之外的两侧用背景色填满。
        // 「Phi 样式」也走这一套：谱面仍然摆在画面中间一块区域里，只是按键换成 Phigros 的材质。
        let phi = skin.is_some();
        let scale = area.3 as f32 / render::CANVAS_HEIGHT;
        let vw = area.2 as f32 / scale;
        let vh = area.3 as f32 / scale;
        // 相机照参考实现那一套：`rect` 的 y 取 `-0.75 * 高`，把世界原点（判定线）抬到绘制区
        // 75% 处，可见世界纵向是 `[-0.75h, +0.25h]`；zoom 两轴都不动 —— 这样画出来的画面和
        // 参考渲染器的成片逐像素一致（`zoom.y` 取反会整幅上下翻转）。
        let mut camera = Camera2D::from_display_rect(Rect::new(-vw / 2.0, -vh * 0.75, vw, vh));
        camera.viewport = Some(area);
        camera.render_target = target;
        set_camera(&camera);

        // 「Phi 样式」下背景默认交给引擎那套（纯色或曲绘）；谱面带 Riztime 且没有
        // 强制纯色底时改铺主题色底，Riztime 圆在下面统一画。引擎的背景画在另一个
        // 渲染目标上，这里看不到，所以按同样的口径自己再铺一遍。
        let has_riztime = !self.chart.challengeTimes.is_empty() && !self.chart.themes.is_empty();
        if let Some(bg) = &background {
            if let Some(c) = bg.solid {
                draw_rectangle(
                    -vw / 2.0,
                    -vh * 0.75,
                    vw,
                    vh,
                    Color::new(c[0], c[1], c[2], 1.0),
                );
            } else if has_riztime {
                draw_rectangle(
                    -vw / 2.0,
                    -vh * 0.75,
                    vw,
                    vh,
                    render::RenderPipeline::background_color(&self.chart),
                );
            } else if let Some(tex) = bg.texture {
                draw_cover(tex, -vw / 2.0, -vh * 0.75, vw, vh);
                if bg.dim {
                    draw_rectangle(
                        -vw / 2.0,
                        -vh * 0.75,
                        vw,
                        vh,
                        Color::new(0.0, 0.0, 0.0, 0.5),
                    );
                }
            }
        } else if !phi && !transparent {
            // 谱面左右两侧（16:9 比 1080 宽出来的部分）先铺一层背景色，免得露出黑边。
            draw_rectangle(
                -vw / 2.0,
                -vh * 0.75,
                vw,
                vh,
                render::RenderPipeline::background_color(&self.chart),
            );
        }

        let tick = time_conv::seconds_to_tick(time, &self.chart);
        let pipeline = &mut *self.pipeline.borrow_mut();
        for canvas in &mut pipeline.canvases {
            canvas.update(tick, &self.chart, &self.settings);
        }
        // 换成 Phigros 皮肤时，上游那套连击数字与轨道文字会跟 DPS 的 HUD 重复，一并关掉；
        // 判定线改成 Phigros 那种细线（谱面自己的短判定线照画），缩放与轨迹不动。
        let mut settings = self.settings.clone();
        // 剔除边界用相机实际看到的宽高，不是谱面画布：16:9 下相机横向比 1080 画布宽得多，
        // 拿画布当边界会把画面里看得见的按键和长条剔掉。
        settings.view_width = vw as f64;
        settings.view_height = vh as f64;
        if phi {
            settings.show_text = false;
            settings.phi_line = true;
            // Phigros 的按键宽度是屏宽的 `0.13175016 / 2`（它的世界 x 是 `[-1, 1]`），
            // 换到这里的世界宽度 `vw` 上；高度由贴图自己换算。
            settings.note_width = vw as f64 * 0.13175016 / 2.0;
        }
        if !transparent && (!phi || (has_riztime && background.as_ref().is_some_and(|bg| bg.solid.is_none()))) {
            pipeline.draw_background(&self.chart, tick, vw as f64, vh as f64);
        }
        // 两种样式都画谱面的判定线：Rizline 的线本身就是一段段短线段（带颜色、随画布移动），
        // 换成 Phigros 的外观后正好是「一根根断开的判定线」，缩放演出也照旧。
        // 「Phi 样式」下 `phi_line` 把线宽压到一条边、并且不画判定圈。
        pipeline.draw_lines(&self.chart, tick, &settings, None);
        pipeline.draw_notes(
            &self.chart,
            tick,
            &settings,
            &mut self.audio.borrow_mut(),
            None,
            skin,
            hit_fx.as_ref(),
        );
    }
}

/// 把曲绘按「填满并裁掉多余部分」铺到世界矩形上，与引擎 `draw_background` 的
/// `ScaleType::CropCenter` 同口径。`source` 用像素坐标，所以要自己算裁剪区。
fn draw_cover(tex: &SafeTexture, x: f32, y: f32, w: f32, h: f32) {
    let tw = tex.width();
    let th = tex.height();
    if tw <= 0.0 || th <= 0.0 || w <= 0.0 || h <= 0.0 {
        return;
    }
    let tex_aspect = tw / th;
    let dst_aspect = w / h;
    let (sw, sh) = if tex_aspect > dst_aspect {
        (th * dst_aspect, th)
    } else {
        (tw, tw / dst_aspect)
    };
    draw_texture_ex(
        **tex,
        x,
        y,
        WHITE,
        DrawTextureParams {
            dest_size: Some(vec2(w, h)),
            source: Some(Rect::new((tw - sw) / 2.0, (th - sh) / 2.0, sw, sh)),
            ..Default::default()
        },
    );
}
