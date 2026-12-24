//! 设计令牌：取自 FigmaMake 原型的深色 / 浅色两套配色与布局尺寸。

use gpui::{rgb, App, Global, Hsla};

pub const HEADER_H: f32 = 52.0;
pub const TABS_H: f32 = 44.0;
pub const TOOLBAR_H: f32 = 64.0;
pub const GRID_HEAD_H: f32 = 43.0;
pub const FOOTER_H: f32 = 38.0;
pub const DETAIL_H: f32 = 190.0;
pub const DETAIL_MIN_H: f32 = 110.0;
pub const NUM_W: f32 = 58.0;
pub const SB_W: f32 = 10.0;
pub const SB_MIN_THUMB: f32 = 28.0;
pub const POPUP_W: f32 = 200.0;

#[derive(Clone, Copy)]
pub struct Palette {
    pub bg: Hsla,
    pub chrome: Hsla,
    pub deep: Hsla,
    pub head: Hsla,
    pub line: Hsla,
    pub border: Hsla,
    pub hover: Hsla,
    pub text: Hsla,
    pub bright: Hsla,
    pub muted: Hsla,
    pub accent: Hsla,
    pub tint: Hsla,
    /// 多选区域底色 / 选区边框 / 选中行号、表头底色
    pub sel: Hsla,
    pub sel_edge: Hsla,
    pub sel_head: Hsla,
    pub blue: Hsla,
    pub purple: Hsla,
    pub gold: Hsla,
    pub green: Hsla,
    pub primary_bg: Hsla,
    pub primary_hover: Hsla,
    pub primary_text: Hsla,
    pub overlay: Hsla,
    pub shadow: Hsla,
}

fn h(hex: u32) -> Hsla {
    rgb(hex).into()
}

impl Palette {
    pub fn dark() -> Self {
        Self {
            bg: h(0x15171b),
            chrome: h(0x1b1d22),
            deep: h(0x121418),
            head: h(0x202329),
            line: h(0x2a2d33),
            border: h(0x363a42),
            hover: h(0x2b2f36),
            text: h(0xcdd1da),
            bright: h(0xf0f2f6),
            muted: h(0x939ba9),
            accent: h(0x58dfbe),
            tint: h(0x203a36),
            sel: h(0x1d3f39),
            sel_edge: h(0x3fbf9f),
            sel_head: h(0x24443e),
            blue: h(0x82b6ff),
            purple: h(0xbca3ff),
            gold: h(0xefbc72),
            green: h(0x62d6a0),
            primary_bg: h(0x61e0c0),
            primary_hover: h(0x89efd4),
            primary_text: h(0x0d2823),
            overlay: gpui::rgba(0x00000073).into(),
            shadow: gpui::rgba(0x00000066).into(),
        }
    }

    pub fn light() -> Self {
        Self {
            bg: h(0xffffff),
            chrome: h(0xfafbfc),
            deep: h(0xeef1f4),
            head: h(0xf3f5f8),
            line: h(0xe4e7eb),
            border: h(0xd6dce2),
            hover: h(0xe9edf2),
            text: h(0x37404e),
            bright: h(0x13171d),
            muted: h(0x6e7683),
            accent: h(0x008b70),
            tint: h(0xe1f8f2),
            sel: h(0xd3f2e9),
            sel_edge: h(0x1a9e80),
            sel_head: h(0xc4ebdf),
            blue: h(0x2468c8),
            purple: h(0x7851c9),
            gold: h(0xab650c),
            green: h(0x00875d),
            primary_bg: h(0x61e0c0),
            primary_hover: h(0x89efd4),
            primary_text: h(0x0d2823),
            overlay: gpui::rgba(0x00000059).into(),
            shadow: gpui::rgba(0x00000033).into(),
        }
    }
}

#[derive(Clone)]
pub struct Theme {
    pub palette: Palette,
    pub light: bool,
}

impl Theme {
    pub fn dark() -> Self {
        Self { palette: Palette::dark(), light: false }
    }
    pub fn toggle(&mut self) {
        self.light = !self.light;
        self.palette = if self.light { Palette::light() } else { Palette::dark() };
    }
}

impl Global for Theme {}

pub trait ThemeExt {
    fn theme(&self) -> Theme;
}

impl ThemeExt for App {
    fn theme(&self) -> Theme {
        self.global::<Theme>().clone()
    }
}

/// 两色按 RGB 线性混合（不能在 HSL 里插值：白色色相为 0 即红色，
/// 与绿色混合会途经橙色，得到发灰的米黄色）。
pub fn mix(a: Hsla, b: Hsla, t: f32) -> Hsla {
    let (x, y) = (a.to_rgb(), b.to_rgb());
    gpui::Rgba {
        r: x.r + (y.r - x.r) * t,
        g: x.g + (y.g - x.g) * t,
        b: x.b + (y.b - x.b) * t,
        a: x.a + (y.a - x.a) * t,
    }
    .into()
}