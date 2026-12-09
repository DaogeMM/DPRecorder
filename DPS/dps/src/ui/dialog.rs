crate::tl_file!("dialog");

use super::{theme, DRectButton, Scroll, Ui};
use crate::scene::show_message;
use anyhow::Error;
use macroquad::prelude::*;

/// 弹窗皮肤：与 DPRecorder 的 `design/dialog.css` 对齐 —— 32% 黑遮罩、88% 不透明的
/// 深底、1 px 描边、直角；标题居中不加粗，正文纯白，操作项是右对齐的纯文字按钮。
///
/// 常规提示框、评级框、标签框、下拉浮层都套这一套，改弹窗样式只改这里。
pub mod window {
    use super::*;
    use std::borrow::Cow;

    /// 遮罩透明度（DPR `.v-overlay__scrim` 的 32%）。
    pub const MASK_ALPHA: f32 = 0.32;
    /// 面板底色（DPR 弹窗卡片的 `#151517` 留 88%）。
    pub const PANEL: Color = Color {
        r: theme::BG_PAGE.r,
        g: theme::BG_PAGE.g,
        b: theme::BG_PAGE.b,
        a: 0.88,
    };
    /// 标题字号：比正文大一档，不加粗。
    pub const TITLE_SIZE: f32 = 0.62;
    /// 正文字号。
    pub const BODY_SIZE: f32 = 0.43;
    /// 操作项字号。
    pub const ACTION_SIZE: f32 = 0.45;
    /// 操作项行高。
    pub const ACTION_HEIGHT: f32 = 0.09;
    /// 面板左右内边距。
    pub const PAD: f32 = 0.05;

    pub fn mask(ui: &mut Ui, alpha: f32) {
        ui.fill_rect(ui.screen_rect(), Color::new(0., 0., 0., MASK_ALPHA * alpha));
    }

    pub fn panel(ui: &mut Ui, r: Rect, alpha: f32) {
        ui.fill_rect(r, Color { a: PANEL.a * alpha, ..PANEL });
        ui.outline(r, 0., theme::HAIRLINE, theme::with_alpha(theme::BORDER_2, alpha));
    }

    /// 居中标题，返回占用的矩形。
    pub fn title(ui: &mut Ui, wr: Rect, text: impl AsRef<str>, alpha: f32) -> Rect {
        ui.text(text.as_ref())
            .pos(wr.center().x, wr.y + 0.05)
            .anchor(0.5, 0.)
            .size(TITLE_SIZE)
            .max_width(wr.w - PAD * 2.)
            .no_baseline()
            .color(theme::with_alpha(theme::TEXT, alpha))
            .draw()
    }

    /// 正文：纯白、自动换行，从当前坐标开始画。
    pub fn body<'a>(ui: &mut Ui, text: impl Into<Cow<'a, str>>, width: f32, alpha: f32) -> Rect {
        ui.text(text)
            .pos(0., 0.)
            .size(BODY_SIZE)
            .max_width(width)
            .multiline()
            .color(theme::with_alpha(theme::TEXT, alpha))
            .draw()
    }

    /// 右对齐的一排纯文字操作项，`items` 的顺序即从左到右。
    pub fn actions<S: AsRef<str>>(ui: &mut Ui, wr: Rect, t: f32, alpha: f32, items: &mut [(&mut DRectButton, S)]) {
        let y = wr.bottom() - 0.02 - ACTION_HEIGHT;
        let mut x = wr.right() - PAD;
        for (btn, label) in items.iter_mut().rev() {
            let text = label.as_ref();
            let w = ui.text(text).size(ACTION_SIZE).measure().w + 0.036;
            let r = Rect::new(x - w, y, w, ACTION_HEIGHT);
            btn.render_plain(ui, r, t, alpha, text, ACTION_SIZE);
            x -= w;
        }
    }
}

#[must_use]
pub struct Dialog {
    title: String,
    message: String,
    buttons: Vec<String>,
    listener: Option<Box<dyn FnMut(i32)>>, // -1 for cancel

    scroll: Scroll,
    window_rect: Option<Rect>,
    rect_buttons: Vec<DRectButton>,
}

impl Default for Dialog {
    fn default() -> Self {
        Self {
            title: tl!("notice").to_string(),
            message: String::new(),
            buttons: vec![tl!("ok").to_string()],
            listener: None,

            scroll: Scroll::new(),
            window_rect: None,
            rect_buttons: vec![DRectButton::new()],
        }
    }
}

impl Dialog {
    pub fn simple(message: impl Into<String>) -> Self {
        Self {
            message: message.into(),
            ..Default::default()
        }
    }

    pub fn plain(title: impl Into<String>, message: impl Into<String>) -> Self {
        Self {
            title: title.into(),
            message: message.into(),
            ..Default::default()
        }
    }

    pub fn info(title: impl Into<String>, message: impl Into<String>) -> Self {
        let message: String = message.into();
        Self {
            title: title.into(),
            message: message.clone(),
            buttons: vec![tl!("info-copy").to_string(), tl!("ok").to_string()],
            listener: Some(Box::new(move |pos| {
                if pos == 0 {
                    unsafe { get_internal_gl() }.quad_context.clipboard_set(&message);
                    show_message(tl!("copied")).ok();
                }
            })),

            rect_buttons: vec![DRectButton::new(); 2],
            ..Default::default()
        }
    }

    pub fn error(error: Error) -> Self {
        let error = format!("{error:?}");
        Self {
            title: tl!("error").to_string(),
            message: error.clone(),
            buttons: vec![tl!("error-copy").to_string(), tl!("ok").to_string()],
            listener: Some(Box::new(move |pos| {
                if pos == 0 {
                    unsafe { get_internal_gl() }.quad_context.clipboard_set(&error);
                    show_message(tl!("copied")).ok();
                }
            })),

            rect_buttons: vec![DRectButton::new(); 2],
            ..Default::default()
        }
    }

    pub fn title(mut self, title: impl Into<String>) -> Self {
        self.title = title.into();
        self
    }

    pub fn message(mut self, message: impl Into<String>) -> Self {
        self.message = message.into();
        self
    }

    pub fn buttons(mut self, buttons: Vec<String>) -> Self {
        self.buttons = buttons;
        self.rect_buttons = vec![DRectButton::new(); self.buttons.len()];
        self
    }

    pub fn listener(mut self, f: impl FnMut(i32) + 'static) -> Self {
        self.listener = Some(Box::new(f));
        self
    }

    pub fn show(self) {
        crate::scene::DIALOG.with(|it| *it.borrow_mut() = Some(self));
    }

    pub fn touch(&mut self, touch: &Touch, t: f32) -> bool {
        self.scroll.touch(touch, t);
        let mut exit = false;
        for (index, btn) in self.rect_buttons.iter_mut().enumerate() {
            if btn.touch(touch, t) {
                if let Some(listener) = self.listener.as_mut() {
                    listener(index as i32);
                }
                exit = true;
            }
        }
        if exit {
            return false;
        }
        if self
            .window_rect
            .map_or(true, |rect| rect.contains(touch.position) || touch.phase != TouchPhase::Started)
        {
            true
        } else {
            if let Some(listener) = self.listener.as_mut() {
                listener(-1);
            }
            false
        }
    }

    pub fn update(&mut self, t: f32) {
        self.scroll.update(t);
    }

    pub fn render(&mut self, ui: &mut Ui, t: f32) {
        window::mask(ui, 1.);
        let wr = Ui::dialog_rect();
        self.window_rect = Some(ui.rect_to_global(wr));
        window::panel(ui, wr, 1.);

        let pad = window::PAD;
        let bh = window::ACTION_HEIGHT;
        let (title, message) = (&self.title, &self.message);
        ui.scope(|ui| {
            let title = window::title(ui, wr, title, 1.);
            let top = title.bottom() + 0.02;
            ui.dx(wr.x + pad);
            ui.dy(top);
            self.scroll.size((wr.w - pad * 2., wr.bottom() - top - bh - 0.04));
            self.scroll.render(ui, |ui| {
                let r = window::body(ui, message, wr.w - pad * 2., 1.);
                (r.w, r.h + 0.04)
            });
        });
        ui.scope(|ui| {
            let mut items: Vec<(&mut DRectButton, &str)> = self
                .rect_buttons
                .iter_mut()
                .zip(self.buttons.iter().map(|it| it.as_str()))
                .collect();
            window::actions(ui, wr, t, 1., &mut items);
        });
    }
}
