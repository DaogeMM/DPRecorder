use super::{Anim, Resource, Tweenable};
use crate::ext::{get_viewport, screen_aspect};
use anyhow::{anyhow, bail, Result};
use macroquad::prelude::*;
use macroquad::texture::RenderTarget;
use miniquad::{BlendFactor, BlendState, BlendValue, Equation, PipelineParams, UniformType};
use once_cell::sync::Lazy;
use phf::phf_map;
use regex::Regex;
use std::{collections::HashSet, ops::Range};

static SHADERS: phf::Map<&'static str, &'static str> = phf_map! {
    "chromatic" => include_str!("shaders/chromatic.glsl"),
    "circleBlur" => include_str!("shaders/circle_blur.glsl"),
    "fisheye" => include_str!("shaders/fisheye.glsl"),
    "glitch" => include_str!("shaders/glitch.glsl"),
    "grayscale" => include_str!("shaders/grayscale.glsl"),
    "noise" => include_str!("shaders/noise.glsl"),
    "pixel" => include_str!("shaders/pixel.glsl"),
    "radialBlur" => include_str!("shaders/radial_blur.glsl"),
    "shockwave" => include_str!("shaders/shockwave.glsl"),
    "vignette" => include_str!("shaders/vignette.glsl"),
};

static RPE_SHADERS: phf::Map<&'static str, &'static str> = phf_map! {
    "bokeh_pr" => include_str!("shaders/rpe/bokeh_pr.glsl"),
    "burn_pr" => include_str!("shaders/rpe/burn_pr.glsl"),
    "camera_pr" => include_str!("shaders/rpe/camera_pr.glsl"),
    "color_shift_pr" => include_str!("shaders/rpe/color_shift_pr.glsl"),
    "distortion_pr" => include_str!("shaders/rpe/distortion_pr.glsl"),
    "emboss_pr" => include_str!("shaders/rpe/emboss_pr.glsl"),
    "flare_pr" => include_str!("shaders/rpe/flare_pr.glsl"),
    "flip_pr" => include_str!("shaders/rpe/flip_pr.glsl"),
    "flowing_pr" => include_str!("shaders/rpe/flowing_pr.glsl"),
    "fog_pr" => include_str!("shaders/rpe/fog_pr.glsl"),
    "glow_effect_pr" => include_str!("shaders/rpe/glow_effect_pr.glsl"),
    "heat_distortion_pr" => include_str!("shaders/rpe/heat_distortion_pr.glsl"),
    "hologram_pr" => include_str!("shaders/rpe/hologram_pr.glsl"),
    "image_noise_pr" => include_str!("shaders/rpe/image_noise_pr.glsl"),
    "kaleidoscope_pr" => include_str!("shaders/rpe/kaleidoscope_pr.glsl"),
    "lightning_pr" => include_str!("shaders/rpe/lightning_pr.glsl"),
    "liquid_pr" => include_str!("shaders/rpe/liquid_pr.glsl"),
    "neon_pr" => include_str!("shaders/rpe/neon_pr.glsl"),
    "night_vision_pr" => include_str!("shaders/rpe/night_vision_pr.glsl"),
    "oil_painting_pr" => include_str!("shaders/rpe/oil_painting_pr.glsl"),
    "old_tv_pr" => include_str!("shaders/rpe/old_tv_pr.glsl"),
    "rain_pr" => include_str!("shaders/rpe/rain_pr.glsl"),
    "rainbow_pr" => include_str!("shaders/rpe/rainbow_pr.glsl"),
    "rays_pr" => include_str!("shaders/rpe/rays_pr.glsl"),
    "scanline_pr" => include_str!("shaders/rpe/scanline_pr.glsl"),
    "snow_pr" => include_str!("shaders/rpe/snow_pr.glsl"),
    "sobel_pr" => include_str!("shaders/rpe/sobel_pr.glsl"),
    "two_tone_pr" => include_str!("shaders/rpe/two_tone_pr.glsl"),
    "underwater_pr" => include_str!("shaders/rpe/underwater_pr.glsl"),
    "wave_pr" => include_str!("shaders/rpe/wave_pr.glsl"),
};

pub trait UniformValue: Clone + Default {
    const UNIFORM_TYPE: UniformType;
}

impl UniformValue for f32 {
    const UNIFORM_TYPE: UniformType = UniformType::Float1;
}

impl UniformValue for Vec2 {
    const UNIFORM_TYPE: UniformType = UniformType::Float2;
}

impl UniformValue for Vec3 {
    const UNIFORM_TYPE: UniformType = UniformType::Float3;
}

impl UniformValue for i32 {
    const UNIFORM_TYPE: UniformType = UniformType::Int1;
}

impl UniformValue for Color {
    const UNIFORM_TYPE: UniformType = UniformType::Float4;
}

pub trait Uniform {
    fn uniform_pair(&self) -> (String, UniformType);
    fn set_time(&mut self, t: f64);
    fn apply(&self, material: &Material);
    /// 「谱面倒放」：把带时间轴的参数镜像到 `total - t`。常量参数不用管，默认什么都不做。
    fn reverse(&mut self, _total: f64) {}
}

impl<T: UniformValue> Uniform for (String, T) {
    fn uniform_pair(&self) -> (String, UniformType) {
        (self.0.clone(), T::UNIFORM_TYPE)
    }

    fn set_time(&mut self, _t: f64) {}

    fn apply(&self, material: &Material) {
        material.set_uniform(&self.0, self.1.clone());
    }
}

impl<T: UniformValue + Tweenable> Uniform for (String, Anim<T>) {
    fn uniform_pair(&self) -> (String, UniformType) {
        (self.0.clone(), T::UNIFORM_TYPE)
    }

    fn set_time(&mut self, t: f64) {
        self.1.set_time(t);
    }

    fn apply(&self, material: &Material) {
        material.set_uniform(&self.0, self.1.now());
    }

    fn reverse(&mut self, total: f64) {
        self.1.reverse(total);
    }
}

/// 布尔参数单独实现：GLSL 的 `bool` uniform 在 GL 里按整数上传，
/// 而 `bool` 本身只有一个字节，走不了按字节大小匹配的通用分支。
impl Uniform for (String, Anim<bool>) {
    fn uniform_pair(&self) -> (String, UniformType) {
        (self.0.clone(), UniformType::Int1)
    }

    fn set_time(&mut self, t: f64) {
        self.1.set_time(t);
    }

    fn apply(&self, material: &Material) {
        material.set_uniform(&self.0, i32::from(self.1.now()));
    }

    fn reverse(&mut self, total: f64) {
        self.1.reverse(total);
    }
}

/// 着色器源码里写的布尔默认值（`uniform bool x; // %true%`），同样是按整数上传。
impl Uniform for (String, bool) {
    fn uniform_pair(&self) -> (String, UniformType) {
        (self.0.clone(), UniformType::Int1)
    }

    fn set_time(&mut self, _t: f64) {}

    fn apply(&self, material: &Material) {
        material.set_uniform(&self.0, i32::from(self.1));
    }
}

pub(super) struct EffectInput {
    size: (i32, i32),
    target: RenderTarget,
    output: RenderTarget,
}

impl Drop for EffectInput {
    fn drop(&mut self) {
        self.target.delete();
        self.output.delete();
    }
}

pub struct Effect {
    time_range: Range<f64>,
    t: f64,
    material: Material,
    defaults: Vec<Box<dyn Uniform>>,
    uniforms: Vec<Box<dyn Uniform>>,
    pub global: bool,
    pub(crate) chart_only: bool,
    /// PhiZone 的 `targetRange`：只让深度落在 `[min, max)` 的对象受这个着色器影响。
    pub target_range: Option<(f32, f32)>,
}

/// 把一张透明层按预乘 alpha 叠回谱面画面的合成材质。
pub(super) struct LayerCompositor {
    pub material: Material,
}

impl LayerCompositor {
    pub fn new() -> Self {
        let blend = BlendState::new(
            Equation::Add,
            BlendFactor::One,
            BlendFactor::OneMinusValue(BlendValue::SourceAlpha),
        );
        let material = load_material(
            VERTEX_SHADER,
            LAYER_COMPOSITE_FRAGMENT_SHADER,
            MaterialParams {
                pipeline_params: PipelineParams {
                    color_blend: Some(blend),
                    alpha_blend: Some(blend),
                    ..Default::default()
                },
                uniforms: vec![
                    ("UVScale".to_owned(), UniformType::Float2),
                    ("ChartInputUV".to_owned(), UniformType::Float4),
                ],
                textures: vec!["layerTexture".to_owned()],
            },
        )
        .expect("failed to load layer composite material");
        Self { material }
    }
}

impl Drop for LayerCompositor {
    fn drop(&mut self) {
        self.material.delete();
    }
}

impl Effect {
    pub fn get_preset(name: &str) -> Option<&'static str> {
        SHADERS.get(name).copied()
    }

    pub fn get_rpe_preset(name: &str) -> Option<&'static str> {
        RPE_SHADERS.get(name).copied()
    }

    /// 「谱面倒放」：生效区间镜像到 `total - end .. total - start`，着色器里带时间轴的参数一起翻。
    ///
    /// 区间没有右端点（整段生效的特效，比如内置的 FXAA）就没有时间轴可翻，原样留着。
    pub fn reverse(&mut self, total: f64) {
        if !self.time_range.end.is_finite() {
            return;
        }
        self.time_range = (total - self.time_range.end)..(total - self.time_range.start);
        for uniform in &mut self.uniforms {
            uniform.reverse(total);
        }
    }

    /// 这个特效最晚的生效时刻，倒放选址用；整段生效的特效不参与。
    pub fn max_time(&self) -> f64 {
        let mut max = if self.time_range.end.is_finite() { self.time_range.end } else { 0. };
        if self.time_range.start.is_finite() {
            max = max.max(self.time_range.start);
        }
        max
    }

    pub fn new(time_range: Range<f64>, shader: &str, uniforms: Vec<Box<dyn Uniform>>, global: bool) -> Result<Self> {
        // 默认值写在声明行的注释里（`uniform vec2 x; // %0.1, 0.2%`）。rpe-next 的谱面自带
        // 着色器允许类型前加 precision 限定符、`;` 与 `%` 之间还有别的注释内容，这两种写法
        // 都要认；认不出的类型（`mat4` 之类）直接跳过，不能让整张谱面加载失败。
        static DEF_REGEX: Lazy<Regex> = Lazy::new(|| Regex::new(r"uniform\s+(?:(?:lowp|mediump|highp)\s+)?(\w+)\s+(\w+)\s*;[^\r\n]*?%([^%\r\n]+)%").unwrap());
        let defaults = DEF_REGEX
            .captures_iter(shader)
            .filter_map(|caps| -> Option<Result<Box<dyn Uniform>>> {
                let type_name = caps.get(1).unwrap().as_str();
                if !matches!(type_name, "float" | "int" | "bool" | "vec2" | "vec3" | "vec4") {
                    return None;
                }
                let name = caps.get(2).unwrap().as_str().to_owned();
                let value = caps.get(3).unwrap().as_str();
                Some(
                    (|| -> Result<Box<dyn Uniform>> {
                        let numbers = || -> Result<Vec<f32>> { value.split(',').map(|it| Ok(it.trim().parse::<f32>()?)).collect() };
                        Ok(match type_name {
                            "float" => Box::new((name, value.trim().parse::<f32>()?)),
                            "int" => Box::new((name, value.trim().parse::<i32>()?)),
                            "bool" => Box::new((name, matches!(value.trim(), "true" | "1" | "1.0"))),
                            "vec2" => {
                                let (x, y) = value.split_once(',').ok_or_else(|| anyhow!("Expected x,y"))?;
                                Box::new((name, vec2(x.trim().parse()?, y.trim().parse()?)))
                            }
                            "vec3" => {
                                let values = numbers()?;
                                if values.len() != 3 {
                                    bail!("Expected x,y,z");
                                }
                                Box::new((name, vec3(values[0], values[1], values[2])))
                            }
                            "vec4" => {
                                let values = numbers()?;
                                if values.len() != 4 {
                                    bail!("Expected r,g,b,a");
                                }
                                Box::new((name, Color::new(values[0], values[1], values[2], values[3])))
                            }
                            _ => unreachable!(),
                        })
                    })(),
                )
            })
            .collect::<Result<Vec<Box<dyn Uniform>>>>()?;
        // PhiZone 的后期着色器常只写 `gl_FragColor.rgb`（灰度、亮度、色散等），
        // alpha 保持未赋值。原模拟器最后画到不透明画布上看不出问题，但这里谱面 /
        // 界面是带 alpha 的渲染目标，按 alpha 合成时未赋值的 0 会把目标对象变成
        // 透明（屏幕上就是黑色剪影）。先把输出初始化为输入贴图，让没写到的通道
        // 保留来源值；显式写入 alpha 的着色器（invis、patch 等）不受影响。
        static MAIN_REGEX: Lazy<Regex> = Lazy::new(|| Regex::new(r"void\s+main\s*\(").unwrap());
        let main_renamed = MAIN_REGEX.replacen(shader, 1, "void dpr_effect_main(");
        let wrapped_shader = format!(
            "{main_renamed}\nvoid main() {{ gl_FragColor = texture2D(screenTexture, uv); dpr_effect_main(); }}\n"
        );
        let mut ocurred_uniforms = HashSet::new();
        let mut new_uniforms = Vec::new();
        let mut add_uniform = |(name, its_type): (String, UniformType)| {
            if ocurred_uniforms.insert(name.clone()) {
                new_uniforms.push((name, its_type));
            }
        };
        for def in &defaults {
            add_uniform(def.uniform_pair());
        }
        add_uniform(("time".to_owned(), UniformType::Float1));
        add_uniform(("screenSize".to_owned(), UniformType::Float2));
        add_uniform(("UVScale".to_owned(), UniformType::Float2));
        add_uniform(("ChartInputUV".to_owned(), UniformType::Float4));
        for u in &uniforms {
            add_uniform(u.uniform_pair());
        }
        Ok(Self {
            time_range,
            t: f64::NEG_INFINITY,
            defaults,
            material: load_material(
                VERTEX_SHADER,
                &wrapped_shader,
                MaterialParams {
                    uniforms: new_uniforms,
                    textures: vec!["screenTexture".to_owned()],
                    ..Default::default()
                },
            )?,
            uniforms,
            global,
            chart_only: false,
            target_range: None,
        })
    }

    pub fn update(&mut self, res: &Resource) {
        let t = res.time;
        self.t = t;
        if self.time_range.contains(&t) {
            for uniform in &mut self.uniforms {
                uniform.set_time(t);
            }
        }
    }

    pub(crate) fn is_active(&self) -> bool {
        self.time_range.contains(&self.t)
    }

    /// 是否把界面层（深度 `8..16`）当作 `targetRange` 的目标之一。
    pub(crate) fn targets_ui(&self) -> bool {
        self.target_range.is_some_and(|(min, max)| min < 16. && max > 8.)
    }

    /// 是否把判定线 / 音符层（深度 `2..8`）当作 `targetRange` 的目标之一。
    pub(crate) fn targets_chart(&self) -> bool {
        self.target_range.is_none_or(|(min, max)| min < 8. && max > 2.)
    }

    /// 把效果整层作用于当前渲染目标，不按 `targetRange` 掩码合成。
    /// 界面层单独绘制时用它：整个界面层就是目标，不存在掩码。
    pub(crate) fn render_unmasked(&self, res: &mut Resource, chart_rect: (i32, i32, i32, i32)) {
        self.render_inner(res, chart_rect);
    }

    pub fn render(&self, res: &mut Resource, chart_rect: (i32, i32, i32, i32)) {
        self.render_inner(res, chart_rect);
    }

    fn render_inner(&self, res: &mut Resource, chart_rect: (i32, i32, i32, i32)) {
        if !self.is_active() {
            return;
        }
        let mut gl = unsafe { get_internal_gl() };
        gl.flush();

        for def in &self.defaults {
            def.apply(&self.material);
        }
        for uniform in &self.uniforms {
            uniform.apply(&self.material);
        }
        self.material.set_uniform("time", self.t as f32);
        // 拖影下不建 `chart_target`（谱面走 `keep_target` 那张累积缓冲）。
        // 这套演出 shader 靠 `swap()` 拿「上一帧」的画面当输入，而累积缓冲的乒乓
        // 留给整帧的残影用；在它上面 swap 会把本帧已经画好的内容换成上一帧，
        // 所以拖影下这套演出直接跳过。
        let Some(target) = res.chart_target.as_mut() else {
            return;
        };
        let (width, height) = target.dim();
        let (x, y, w, h) = chart_rect;
        let x0 = x.clamp(0, width as i32);
        let y0 = y.clamp(0, height as i32);
        let x1 = (x + w).clamp(x0, width as i32);
        let y1 = (y + h).clamp(y0, height as i32);
        let clip = (res.config.effect_chart_input && self.chart_only && !cfg!(target_arch = "wasm32")
            && self.target_range.is_none()
            && (x0, y0, x1, y1) != (0, 0, width as i32, height as i32))
            .then_some((x0, height as i32 - y1, x1 - x0, y1 - y0));
        if clip.is_some_and(|(_, _, w, h)| w == 0 || h == 0) {
            return;
        }
        target.swap();
        let mut tex = target.old().texture;
        let full_output = target.output();
        let mut output = full_output;
        gl.quad_gl.render_pass(Some(full_output.render_pass));
        let vp = get_viewport();
        let saved_viewport = gl.quad_gl.get_viewport();
        if let Some((_, _, w, h)) = clip {
            let source = super::internal_id(target.old());
            let destination = super::internal_id(full_output);
            let size = (w, h);
            if res.effect_input.as_ref().is_none_or(|input| input.size != size) {
                res.effect_input = Some(EffectInput {
                    size,
                    target: render_target(w as u32, h as u32),
                    output: render_target(w as u32, h as u32),
                });
            }
            let input = res.effect_input.as_ref().unwrap();
            tex = input.target.texture;
            output = input.output;
            let input_fbo = super::internal_id(input.target);
            let output_fbo = super::internal_id(output);
            // Preserve the full frame and initialize the local output for blending.
            let copied = unsafe {
                use miniquad::gl::*;
                glDisable(GL_SCISSOR_TEST);
                let result = super::copy_fbo(source, destination, target.dim())
                    && super::render::copy_fbo_region(source, input_fbo, (x0, y0), (0, 0), size)
                    && super::copy_fbo(input_fbo, output_fbo, (w as u32, h as u32));
                glEnable(GL_SCISSOR_TEST);
                result
            };
            if !copied {
                target.swap();
                gl.quad_gl.render_pass(Some(target.output().render_pass));
                return;
            }
            gl.quad_gl.viewport(None);
        }
        self.material.set_texture("screenTexture", tex);
        let screen_dim = vec2(tex.width(), tex.height());
        self.material.set_uniform("screenSize", screen_dim);
        gl.quad_gl.render_pass(Some(output.render_pass));

        self.material.set_uniform("UVScale", vec2(vp.2 as _, vp.3 as _) / screen_dim);
        // The viewport and the copied rectangle both use framebuffer coordinates.
        // Map viewport-relative coordinates to the cropped texture's pixel grid.
        let chart_uv = clip.map_or(Vec4::ZERO, |(_, _, w, h)| {
            vec4(
                (vp.0 - x0) as f32 / w as f32,
                (vp.1 - y0) as f32 / h as f32,
                vp.2 as f32 / w as f32,
                vp.3 as f32 / h as f32,
            )
        });
        self.material.set_uniform("ChartInputUV", chart_uv);

        gl_use_material(self.material);
        let top = 1. / if self.global { screen_aspect() } else { res.aspect_ratio };
        draw_rectangle(-1., -top, 2., top * 2., WHITE);
        gl_use_default_material();
        if let Some((_, _, w, h)) = clip {
            gl.flush();
            gl.quad_gl.viewport(saved_viewport);
            let copied = unsafe {
                use miniquad::gl::*;
                glDisable(GL_SCISSOR_TEST);
                let result = super::render::copy_fbo_region(
                    super::internal_id(output), super::internal_id(full_output), (0, 0), (x0, y0), (w, h),
                );
                glEnable(GL_SCISSOR_TEST);
                result
            };
            if !copied {
                target.swap();
            }
            gl.quad_gl.render_pass(Some(target.output().render_pass));
        }
    }
}

/// `targetRange` 作用到界面层时使用的一张透明界面层缓冲，以及把它按预乘
/// alpha 混回谱面画面的合成材质。
pub(crate) struct UiLayer {
    pub dim: (u32, u32),
    pub target: super::MSRenderTarget,
    pub material: Material,
}

impl UiLayer {
    pub fn new(dim: (u32, u32)) -> Self {
        let blend = BlendState::new(
            Equation::Add,
            BlendFactor::One,
            BlendFactor::OneMinusValue(BlendValue::SourceAlpha),
        );
        let material = load_material(
            VERTEX_SHADER,
            UI_COMPOSITE_FRAGMENT_SHADER,
            MaterialParams {
                pipeline_params: PipelineParams {
                    color_blend: Some(blend),
                    alpha_blend: Some(blend),
                    ..Default::default()
                },
                uniforms: vec![
                    ("UVScale".to_owned(), UniformType::Float2),
                    ("ChartInputUV".to_owned(), UniformType::Float4),
                ],
                textures: vec!["uiTexture".to_owned()],
            },
        )
        .expect("failed to load UI layer composite material");
        Self {
            dim,
            target: super::MSRenderTarget::new(dim, 1),
            material,
        }
    }
}

const UI_COMPOSITE_FRAGMENT_SHADER: &str = r#"#version 100
precision mediump float;
varying vec2 uv;
uniform sampler2D uiTexture;

void main() {
    gl_FragColor = texture2D(uiTexture, uv);
}"#;

impl Drop for Effect {
    fn drop(&mut self) {
        self.material.delete();
    }
}

const LAYER_COMPOSITE_FRAGMENT_SHADER: &str = r#"#version 100
precision mediump float;
varying vec2 uv;
uniform sampler2D layerTexture;

void main() {
    gl_FragColor = texture2D(layerTexture, uv);
}"#;

const VERTEX_SHADER: &str = r#"#version 100
attribute vec3 position;
attribute vec2 texcoord;
attribute vec4 color0;

varying vec2 uv;

uniform mat4 Model;
uniform mat4 Projection;
uniform vec2 UVScale;
uniform vec4 ChartInputUV;

void main() {
    gl_Position = Projection * Model * vec4(position, 1);
    if (ChartInputUV.z > 0.0) {
        vec2 viewportUV = gl_Position.xy / gl_Position.w * 0.5 + vec2(0.5);
        uv = ChartInputUV.xy + viewportUV * ChartInputUV.zw;
        gl_Position.xy = (uv * 2.0 - vec2(1.0)) * gl_Position.w;
    } else {
        uv = (texcoord - vec2(0.5)) * UVScale + vec2(0.5);
    }
}"#;
