//! Phigros 谱面里的 Riztime 扩展：挑战时段、主题色与背景圆。
//!
//! 数据写在 Phigros 谱面 JSON 的 `riztime` 字段里，时间单位是秒（已按 Rizline 的
//! 变速表换算好）。渲染规则参考 Rizline 原生谱面：背景圆随时间展开/收拢；
//! 只影响背景，不改按键与打击特效的配色。

use macroquad::prelude::*;
use serde::{Deserialize, Deserializer, Serialize};

/// 一个 0~255 的 RGB 颜色。Rizline 的 `themes` 用 `[r, g, b]` 数组，也兼容对象写法。
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize)]
pub struct RiztimeColor {
    pub r: u32,
    pub g: u32,
    pub b: u32,
    #[serde(default = "full_alpha")]
    pub a: u32,
}

fn full_alpha() -> u32 {
    255
}

impl<'de> Deserialize<'de> for RiztimeColor {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        #[derive(Deserialize)]
        #[serde(untagged)]
        enum Raw {
            List(Vec<u32>),
            Map {
                r: u32,
                g: u32,
                b: u32,
                #[serde(default = "full_alpha")]
                a: u32,
            },
        }
        let raw = Raw::deserialize(deserializer)?;
        Ok(match raw {
            Raw::List(list) => Self {
                r: list.first().copied().unwrap_or(0),
                g: list.get(1).copied().unwrap_or(0),
                b: list.get(2).copied().unwrap_or(0),
                a: list.get(3).copied().unwrap_or(255),
            },
            Raw::Map { r, g, b, a } => Self { r, g, b, a },
        })
    }
}

impl RiztimeColor {
    pub fn to_color(&self) -> Color {
        Color::new(
            self.r as f32 / 255.,
            self.g as f32 / 255.,
            self.b as f32 / 255.,
            self.a as f32 / 255.,
        )
    }
}

/// 一套主题色，顺序与 Rizline 一致：0 背景圆，1 按键，2 打击特效。
#[derive(Clone, Debug, Default, Deserialize, Serialize)]
pub struct RiztimeTheme {
    #[serde(default, alias = "colorsList", alias = "colors")]
    pub colors_list: Vec<RiztimeColor>,
}

/// 一个挑战时段，秒。
#[derive(Clone, Debug, Default, Deserialize, Serialize)]
#[serde(default)]
pub struct RiztimeChallenge {
    #[serde(alias = "checkPoint", alias = "check_point")]
    pub check_point: f64,
    pub start: f64,
    pub end: f64,
    #[serde(alias = "transTime", alias = "trans_time")]
    pub trans_time: f64,
    /// 退出过渡时长（秒）。Rizline 的 transTime 同时用于进入与退出，但变速段里
    /// 同一段 tick 数换算出来的秒数可能不同，所以合并时会分开写。
    #[serde(default, alias = "transTimeEnd", alias = "trans_time_end")]
    pub trans_time_end: Option<f64>,
}

/// 一张谱面附带的 Riztime 数据。
#[derive(Clone, Debug, Default, Deserialize, Serialize)]
#[serde(default)]
pub struct Riztime {
    /// Riztime 相对谱面时间的偏移（秒），正值让挑战整体后移
    pub offset: f64,
    #[serde(alias = "challengeTimes", alias = "challenge_times")]
    pub challenges: Vec<RiztimeChallenge>,
    pub themes: Vec<RiztimeTheme>,
    /// 非 Riztime 时段是否也铺主题底色；false 时退回谱面原背景（虚化曲绘）
    #[serde(
        default = "default_true",
        alias = "nonRiztimeBg",
        alias = "nonRiztimeBackground",
        alias = "non_riztime_background"
    )]
    pub non_riztime_bg: bool,
}

fn default_true() -> bool {
    true
}

// Rizline 的背景圆画布：640x1920，圆心纵向基准偏移 480。
const RIZLINE_CANVAS_HEIGHT: f32 = 1920.;
const RIZLINE_OFFSET_Y: f32 = 480.;
const RIZLINE_BASE_Y: f32 = 150.;

impl Riztime {
    fn time(&self, chart_time: f64) -> f64 {
        chart_time - self.offset
    }

    fn theme_color(&self, index: usize, slot: usize) -> Option<Color> {
        self.themes
            .get(index)
            .and_then(|theme| theme.colors_list.get(slot))
            .map(RiztimeColor::to_color)
    }

    /// 谱面的默认背景色：第一套主题的第一个颜色，没有主题时给深灰。
    pub fn background_color(&self) -> Color {
        self.theme_color(0, 0)
            .unwrap_or_else(|| Color::new(0.05, 0.05, 0.05, 1.0))
    }

    /// 在谱面局部坐标里画 Riztime 背景圆。
    ///
    /// Phigros 的谱面局部坐标以屏幕中心为原点、纵向 2 单位 = 屏高；把 Rizline 的
    /// 640 宽画布等比缩到 Phigros 的横向单位里。
    pub fn render_background(&self, chart_time: f64, aspect_ratio: f32) {
        let t = self.time(chart_time);
        let aspect = aspect_ratio.max(0.01);
        let scale = 1. / (960. * aspect);
        // 谱面局部坐标横向可见 [-1, 1]，纵向可见 [-1/aspect, 1/aspect]。圆要盖住整个
        // 可见区才算切屏，从退出动画的起点（屏幕上沿中心）到下方远角的距离就是所需半径，
        // 宽屏下横向更长，半径要跟着横向尺寸走。
        let base_r = 1.08 * (1. + (2. / aspect).powi(2)).sqrt();
        let base_y = -(RIZLINE_BASE_Y * (RIZLINE_CANVAS_HEIGHT / 640.) + RIZLINE_OFFSET_Y) * scale;
        let exit_y_canvas = -RIZLINE_CANVAS_HEIGHT / 2. - RIZLINE_OFFSET_Y;
        let exit_y = -(exit_y_canvas + RIZLINE_OFFSET_Y) * scale;
        // 所有仍在生效的时段按顺序叠着画：后开始的在上层，先开始的那层不会在切换时
        // 直接消失；转场各自从整屏半径独立计算。
        for (index, ct) in self.challenges.iter().enumerate() {
            let trans_end = ct.trans_time_end.unwrap_or(ct.trans_time);
            if t < ct.start || t > ct.end + trans_end.max(0.) {
                continue;
            }
            let Some(color) = self.theme_color(index + 1, 0) else {
                continue;
            };
            let mut radius = base_r;
            let mut y = base_y;
            // 进入过渡最晚在 end 前 2.2 秒结束，退出开始前整屏已经是挑战主题色。
            let entry_dur = ct.trans_time.max(0.).min((ct.end - 2.2 - ct.start).max(0.));
            if ct.trans_time > 0.
                && entry_dur > 0.
                && t >= ct.start
                && t <= ct.start + entry_dur
            {
                let progress = ((t - ct.start) / entry_dur).clamp(0., 1.);
                radius = base_r * crate::rizline::ease::EASE_FUNCS[2](progress) as f32;
            } else if trans_end > 0. && t >= ct.end && t <= ct.end + trans_end {
                let progress = ((t - ct.end) / trans_end).clamp(0., 1.);
                radius = base_r * (1. - crate::rizline::ease::EASE_FUNCS[3](progress) as f32);
                y = exit_y;
            }
            draw_smooth_circle(0., y, radius, color);
        }
    }
}

/// 用足够多的边数画圆：macroquad 的 `draw_circle` 边数固定，半径大时会看出多边形棱角。
pub fn draw_smooth_circle(x: f32, y: f32, radius: f32, color: Color) {
    if radius <= 0. {
        return;
    }
    // `draw_poly` 内部用 `u8` 存边数并循环 `0..sides + 1`，传 255 会溢出崩溃，最大只能 254。
    draw_poly(x, y, 254, radius, 0., color);
}
