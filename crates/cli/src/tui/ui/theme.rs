use ratatui::{buffer::Buffer, style::Color};
use std::sync::OnceLock;

pub(super) const BORDER_COLOR: Color = Color::Rgb(71, 85, 105);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum GradientMode {
    NoColor,
    Ansi,
    Indexed256,
    Truecolor,
}

pub(super) fn gradient_mode() -> GradientMode {
    static MODE: OnceLock<GradientMode> = OnceLock::new();
    *MODE.get_or_init(|| {
        let no_color = std::env::var_os("NO_COLOR").is_some_and(|v| !v.is_empty())
            || std::env::var("TERM").is_ok_and(|v| v == "dumb");
        let truecolor = std::env::var("COLORTERM")
            .is_ok_and(|v| v.eq_ignore_ascii_case("truecolor") || v.eq_ignore_ascii_case("24bit"))
            || std::env::var_os("WT_SESSION").is_some_and(|v| !v.is_empty());
        detect_gradient_mode(
            no_color,
            truecolor,
            crossterm::style::available_color_count(),
        )
    })
}

pub(super) fn detect_gradient_mode(
    no_color: bool,
    truecolor: bool,
    color_count: u16,
) -> GradientMode {
    if no_color {
        GradientMode::NoColor
    } else if truecolor || color_count == u16::MAX {
        GradientMode::Truecolor
    } else if color_count >= 256 {
        GradientMode::Indexed256
    } else {
        GradientMode::Ansi
    }
}

pub(super) fn apply_theme(buffer: &mut Buffer, mode: GradientMode) {
    for cell in buffer.content.iter_mut() {
        cell.fg = theme_color(cell.fg, mode);
        cell.bg = theme_color(cell.bg, mode);
    }
}

fn theme_color(color: Color, mode: GradientMode) -> Color {
    if mode == GradientMode::NoColor {
        return Color::Reset;
    }
    if mode == GradientMode::Ansi {
        // Nearest-color matching can turn soft status hues into neutral gray.
        return match color {
            Color::DarkGray => Color::Gray,
            Color::Cyan => Color::LightCyan,
            Color::Magenta => Color::LightMagenta,
            Color::Blue => Color::LightBlue,
            Color::Green => Color::LightGreen,
            Color::Yellow => Color::LightYellow,
            Color::Red => Color::LightRed,
            Color::Rgb(..) => Color::DarkGray,
            other => other,
        };
    }
    let color = match color {
        Color::Black => Color::Rgb(15, 23, 42),
        Color::DarkGray => Color::Rgb(148, 163, 184),
        Color::Gray => Color::Rgb(203, 213, 225),
        Color::White => Color::Rgb(226, 232, 240),
        Color::Cyan | Color::LightCyan => Color::Rgb(56, 189, 248),
        Color::Magenta | Color::LightMagenta => Color::Rgb(192, 132, 252),
        Color::Blue | Color::LightBlue => Color::Rgb(129, 140, 248),
        Color::Green | Color::LightGreen => Color::Rgb(74, 222, 128),
        Color::Yellow | Color::LightYellow => Color::Rgb(251, 191, 36),
        Color::Red | Color::LightRed => Color::Rgb(251, 113, 133),
        other => other,
    };
    match (mode, color) {
        (GradientMode::Indexed256, Color::Rgb(r, g, b)) => rgb_to_indexed(r, g, b),
        _ => color,
    }
}

pub(super) fn rgb_to_indexed(r: u8, g: u8, b: u8) -> Color {
    const LEVELS: [u8; 6] = [0, 95, 135, 175, 215, 255];
    let channel = |v: u8| {
        [48, 115, 155, 195, 235]
            .iter()
            .filter(|&&edge| v >= edge)
            .count()
    };
    let (ri, gi, bi) = (channel(r), channel(g), channel(b));
    let cube = (LEVELS[ri], LEVELS[gi], LEVELS[bi]);
    let gray_index = (((r as f32 + g as f32 + b as f32) / 3.0 - 8.0) / 10.0)
        .round()
        .clamp(0.0, 23.0) as u8;
    let gray = 8 + gray_index * 10;
    if color_distance((r, g, b), (gray, gray, gray)) < color_distance((r, g, b), cube) {
        Color::Indexed(232 + gray_index)
    } else {
        Color::Indexed((16 + 36 * ri + 6 * gi + bi) as u8)
    }
}

fn color_distance(a: (u8, u8, u8), b: (u8, u8, u8)) -> i32 {
    (a.0 as i32 - b.0 as i32).pow(2)
        + (a.1 as i32 - b.1 as i32).pow(2)
        + (a.2 as i32 - b.2 as i32).pow(2)
}
