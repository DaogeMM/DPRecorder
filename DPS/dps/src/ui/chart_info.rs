crate::tl_file!("chart_info");

use super::{theme, Ui};
use crate::{
    ext::parse_time,
    info::{compose_difficulty, format_level_text, ChartInfo},
    scene::show_message,
};
use anyhow::Result;
use macroquad::prelude::Rect;
use std::{borrow::Cow, collections::HashMap};

#[derive(Clone)]
pub struct ChartInfoEdit {
    pub info: ChartInfo,
    pub chart: Option<String>,
    pub music: Option<String>,
    pub illustration: Option<String>,
}

impl ChartInfoEdit {
    pub fn new(info: ChartInfo) -> Self {
        Self {
            info,
            chart: None,
            music: None,
            illustration: None,
        }
    }

    pub async fn to_patches(&self) -> Result<HashMap<String, Vec<u8>>> {
        let mut res = HashMap::new();
        res.insert("info.yml".to_owned(), serde_yaml::to_string(&self.info)?.into_bytes());
        #[cfg(not(target_arch = "wasm32"))]
        {
            if let Some(chart) = &self.chart {
                res.insert(self.info.chart.clone(), tokio::fs::read(chart).await?);
            }
            if let Some(music) = &self.music {
                res.insert(self.info.music.clone(), tokio::fs::read(music).await?);
            }
            if let Some(illustration) = &self.illustration {
                res.insert(self.info.illustration.clone(), tokio::fs::read(illustration).await?);
            }
        }
        Ok(res)
    }
}

fn format_time(t: f64) -> String {
    use std::fmt::Write;
    let mut s = String::new();
    let it = t as u32;
    write!(&mut s, "{:02}:{:02}:{:05.2}", it / 3600, (it / 60) % 60, t % 60.).unwrap();
    s
}

pub fn render_chart_info(ui: &mut Ui, edit: &mut ChartInfoEdit, width: f32) -> (f32, f32) {
    let mut sy = 0.02;
    // 面板里所有文本（标题 / 标签 / 输入框 / 文件名按钮）统一缩小 12%，画完恢复原来的比例。
    let prev_scale = ui.text_scale;
    ui.text_scale = prev_scale * 0.88;
    ui.scope(|ui| {
        let s = 0.01;
        ui.dx(0.01);
        ui.dy(sy);
        macro_rules! dy {
            ($dy:expr) => {{
                let dy = $dy;
                sy += dy;
                ui.dy(dy);
            }};
        }
        let r = ui.text(tl!("edit-chart")).size(0.8).draw();
        dy!(r.h + 0.04);
        let rt = 0.22;
        ui.dx(rt);
        let len = width - rt - 0.04;
        let info = &mut edit.info;
        let r = ui.input(tl!("chart-name"), &mut info.name, len);
        dy!(r.h + s);
        let r = ui.input(tl!("author"), &mut info.charter, len);
        dy!(r.h + s);
        let r = ui.input(tl!("composer"), &mut info.composer, len);
        dy!(r.h + s);
        let r = ui.input(tl!("illustrator"), &mut info.illustrator, len);
        dy!(r.h + s + 0.02);

        // 难度拆成「值 / 标识 / 文本」三项：文本由前两项拼出来，这里只读展示。
        let mut string = format_level_text(info.lvl);
        let mut changed = false;
        let r = ui.input(tl!("diff-value"), &mut string, (len, &mut changed));
        if changed {
            match string.trim().parse::<f32>() {
                Ok(value) if value.is_finite() && value >= 0. => {
                    info.lvl = value;
                    info.difficulty = compose_difficulty(&info.diff, info.lvl);
                }
                _ => {
                    show_message(tl!("illegal-input")).error();
                }
            }
        }
        dy!(r.h + s);
        let r = ui.input(tl!("diff-tag"), &mut info.diff, len);
        info.difficulty = compose_difficulty(&info.diff, info.lvl);
        dy!(r.h + s);
        let r = ui.text(tl!("diff-text")).anchor(1., 0.).size(0.47).draw();
        let r = Rect::new(0.02, r.y - 0.01, len, r.h + 0.02);
        ui.fill_rect(r, ui.background());
        ui.text(&info.difficulty)
            .pos(r.center().x, r.center().y)
            .anchor(0.5, 0.5)
            .max_width(r.w)
            .size(0.42)
            .no_baseline()
            .color(theme::TEXT_SECONDARY)
            .draw();
        dy!(r.h + s + 0.01);

        let mut string = format!("{} - {}", format_time(info.preview_start), format_time(info.preview_end.unwrap_or(info.preview_start + 15.)));
        let mut changed = false;
        let r = ui.input(tl!("preview-time"), &mut string, (len, &mut changed));
        dy!(r.h + s);
        if changed {
            match || -> Result<(f64, f64), Cow<'static, str>> {
                let (st, en) = string.split_once(['-', '—']).ok_or_else(|| tl!("illegal-input"))?;
                let st = parse_time(st.trim()).ok_or_else(|| tl!("invalid time"))?;
                let en = parse_time(en.trim()).ok_or_else(|| tl!("invalid time"))?;
                if st + 1. > en {
                    return Err(tl!("preview-too-short"));
                }
                if st + 20. < en {
                    return Err(tl!("preview-too-long"));
                }
                Ok((st, en))
            }() {
                Err(err) => {
                    show_message(err).error();
                }
                Ok((st, en)) => {
                    info.preview_start = st;
                    info.preview_end = Some(en);
                }
            }
        }

        let mut string = format!("{:.3}", info.offset);
        let mut changed = false;
        let r = ui.input(tl!("offset"), &mut string, (len, &mut changed));
        dy!(r.h + s);
        if changed {
            match string.parse::<f64>() {
                Err(_) => {
                    show_message(tl!("illegal-input")).error();
                }
                Ok(value) => {
                    info.offset = value;
                }
            }
        }

        let mut string = format!("{:.5}", info.aspect_ratio);
        let mut changed = false;
        let r = ui.input(tl!("aspect-ratio"), &mut string, (len, &mut changed));
        dy!(r.h + s);
        if changed {
            match || -> Result<f32> {
                if let Some((w, h)) = string.split_once([':', '：']) {
                    Ok(w.trim().parse::<f32>()? / h.trim().parse::<f32>()?)
                } else {
                    Ok(string.parse()?)
                }
            }() {
                Err(_) => {
                    show_message(tl!("illegal-input")).error();
                }
                Ok(value) => {
                    if value.is_finite() && value > 0.0 {
                        info.aspect_ratio = value;
                    } else {
                        show_message(tl!("illegal-input")).error();
                    }
                }
            }
        }

        // 参数区（总分 / 判定线长度 / 特效倍率 / 各开关 / 背景亮度）不再显示。

        #[cfg(not(target_arch = "wasm32"))]
        {
            use crate::scene::{request_file, return_file, take_file};
            use macroquad::prelude::Rect;
            let mut choose_file = |id: &str, label: Cow<'static, str>, value: &str| {
                let r = ui.text(label).size(0.47).anchor(1., 0.).draw();
                let r = Rect::new(0.02, r.y - 0.01, len, r.h + 0.02);
                if ui.button(id, r, value) {
                    request_file(id);
                }
                dy!(r.h + s);
            };
            choose_file("chart", tl!("chart-file"), &info.chart);
            choose_file("music", tl!("music-file"), &info.music);
            choose_file("illustration", tl!("illu-file"), &info.illustration);
            if let Some((id, file)) = take_file() {
                match id.as_str() {
                    "chart" => {
                        edit.chart = Some(file);
                    }
                    "music" => {
                        edit.music = Some(file);
                    }
                    "illustration" => {
                        edit.illustration = Some(file);
                    }
                    _ => return_file(id, file),
                }
            }
        }

        let mut string = info.tip.clone().unwrap_or_default();
        let r = ui.input(tl!("tip"), &mut string, len);

        dy!(r.h + s);
        info.tip = if string.is_empty() { None } else { Some(string) };

        ui.input(tl!("intro"), &mut info.intro, len);
        ui.dx(-0.02);
    });
    ui.text_scale = prev_scale;
    (width, sy)
}
