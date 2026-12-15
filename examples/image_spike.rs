//! Run with `cargo run --example image_spike -- /absolute/path/to/image`.
use std::path::PathBuf;

use gpui::{
    App, Application, Bounds, Context, Window, WindowBounds, WindowOptions, div, img, prelude::*,
    px, rgb, size,
};

struct ImageSpike(PathBuf);

impl Render for ImageSpike {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        div()
            .size_full()
            .bg(rgb(0x171b22))
            .text_color(rgb(0xe8edf5))
            .flex()
            .flex_col()
            .p_4()
            .gap_3()
            .child("GPUI image experiment")
            .child(
                img(self.0.clone())
                    .size_full()
                    .with_loading(|| div().child("Loading image…").into_any_element())
                    .with_fallback(|| div().child("Could not load image").into_any_element()),
            )
    }
}

fn main() {
    let Some(path) = std::env::args_os().nth(1).map(PathBuf::from) else {
        eprintln!("Usage: cargo run --example image_spike -- /path/to/image");
        std::process::exit(2);
    };
    Application::new().run(move |cx: &mut App| {
        cx.on_window_closed(|cx| {
            if cx.windows().is_empty() {
                cx.quit();
            }
        })
        .detach();
        let bounds = Bounds::centered(None, size(px(800.0), px(600.0)), cx);
        if let Err(error) = cx.open_window(
            WindowOptions {
                window_bounds: Some(WindowBounds::Windowed(bounds)),
                ..Default::default()
            },
            |_, cx| {
                cx.activate(false);
                cx.new(|_| ImageSpike(path))
            },
        ) {
            eprintln!("Could not open window: {error}");
            cx.quit();
        }
    });
}
