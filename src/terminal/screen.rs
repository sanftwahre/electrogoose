use gpui::{FontWeight, HighlightStyle, Hsla, StyledText, div, prelude::*, px, rgb};
use vt100::{Color, Screen};

fn color(value: Color, default: u32) -> Hsla {
    let value = match value {
        Color::Default => default,
        Color::Rgb(r, g, b) => u32::from_be_bytes([0, r, g, b]),
        Color::Idx(i @ 0..=15) => [
            0x24292e, 0xf97583, 0x85e89d, 0xffdf5d, 0x79b8ff, 0xb392f0, 0x56d4dd, 0xd1d5da,
            0x6a737d, 0xffa198, 0xb3f5bc, 0xffea7f, 0xb3d7ff, 0xd8bcff, 0x9be9f0, 0xffffff,
        ][i as usize],
        Color::Idx(i @ 16..=231) => {
            let i = i - 16;
            let level = |n: u8| if n == 0 { 0 } else { 55 + 40 * n };
            u32::from_be_bytes([0, level(i / 36), level(i / 6 % 6), level(i % 6)])
        }
        Color::Idx(i) => u32::from(8 + (i - 232) * 10) * 0x010101,
    };
    rgb(value).into()
}

pub(super) fn render(screen: &Screen) -> impl IntoElement {
    let (rows, cols) = screen.size();
    let family = if cfg!(target_os = "macos") {
        "Menlo"
    } else if cfg!(windows) {
        "Consolas"
    } else {
        "monospace"
    };
    let cursor = screen.cursor_position();
    let visible = !screen.hide_cursor() && screen.scrollback() == 0;
    let mut text = String::new();
    let mut runs = Vec::new();
    let mut previous = HighlightStyle::default();
    let mut start = 0;
    for row in 0..rows {
        if row > 0 {
            text.push('\n');
        }
        for col in 0..cols {
            let Some(cell) = screen.cell(row, col) else {
                continue;
            };
            if cell.is_wide_continuation() {
                continue;
            }
            let mut fg = color(cell.fgcolor(), 0xe6edf3);
            let mut bg = color(cell.bgcolor(), 0x161b22);
            if cell.inverse() {
                std::mem::swap(&mut fg, &mut bg);
            }
            if visible && cursor == (row, col) {
                fg = rgb(0x161b22).into();
                bg = rgb(0x94c2ff).into();
            }
            let style = HighlightStyle {
                color: Some(fg),
                background_color: Some(bg),
                font_weight: cell.bold().then_some(FontWeight::BOLD),
                ..Default::default()
            };
            if style != previous {
                if start < text.len() {
                    runs.push((start..text.len(), previous));
                }
                previous = style;
                start = text.len();
            }
            text.push_str(if cell.has_contents() {
                cell.contents()
            } else {
                " "
            });
        }
    }
    if start < text.len() {
        runs.push((start..text.len(), previous));
    }
    div()
        .font_family(family)
        .text_size(px(13.))
        .line_height(px(18.))
        .whitespace_nowrap()
        .child(StyledText::new(text).with_highlights(runs))
}
