use gpui::{
    App, Bounds, Context, DisplayId, Pixels, Window, WindowBounds, WindowOptions, point, px,
};
use serde::{Deserialize, Serialize};
use std::{
    cell::Cell,
    fs, io,
    path::{Path, PathBuf},
    rc::Rc,
};

#[derive(Clone, Copy, Debug, Default, Deserialize, PartialEq, Serialize)]
enum Mode {
    #[default]
    Windowed,
    Maximized,
    Fullscreen,
}

#[derive(Debug, Deserialize, PartialEq, Serialize)]
pub(super) struct WindowPlacement {
    bounds: Bounds<Pixels>,
    display_uuid: Option<String>,
    #[serde(default)]
    mode: Mode,
}

impl WindowPlacement {
    pub(super) const FILE_NAME: &str = "window.json";

    pub(super) fn load(path: &Path) -> io::Result<Option<Self>> {
        let bytes = match fs::read(path) {
            Ok(bytes) => bytes,
            Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(None),
            Err(error) => return Err(error),
        };
        let placement: Self = serde_json::from_slice(&bytes)
            .map_err(|error| io::Error::new(io::ErrorKind::InvalidData, error))?;
        let Bounds { origin, size } = placement.bounds;
        if ![origin.x, origin.y, size.width, size.height]
            .into_iter()
            .all(|value| f32::from(value).is_finite())
            || size.width <= px(0.)
            || size.height <= px(0.)
        {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "invalid window bounds",
            ));
        }
        Ok(Some(placement))
    }

    pub(super) fn window_options(&self, cx: &App) -> Option<WindowOptions> {
        let display = match &self.display_uuid {
            Some(saved_uuid) => cx.displays().into_iter().find(|display| {
                display
                    .uuid()
                    .is_ok_and(|uuid| uuid.to_string() == *saved_uuid)
            }),
            None => cx.primary_display(),
        };
        let same_display = display.is_some();
        let display = display.or_else(|| cx.primary_display())?;
        let bounds = self.visible_bounds(display.bounds(), same_display);
        Some(WindowOptions {
            window_bounds: Some(match self.mode {
                Mode::Windowed => WindowBounds::Windowed(bounds),
                Mode::Maximized => WindowBounds::Maximized(bounds),
                Mode::Fullscreen => WindowBounds::Fullscreen(bounds),
            }),
            display_id: Some(display.id()),
            ..WindowOptions::default()
        })
    }

    fn visible_bounds(&self, display: Bounds<Pixels>, same_display: bool) -> Bounds<Pixels> {
        let size = self.bounds.size.min(&display.size);
        let title_bar = point(
            self.bounds.origin.x + size.width / 2.,
            self.bounds.origin.y + px(16.),
        );
        if same_display && display.contains(&title_bar) {
            Bounds::new(self.bounds.origin, size)
        } else {
            Bounds::centered_at(display.center(), size)
        }
    }

    pub(super) fn remember<T: 'static>(
        path: PathBuf,
        saved: Option<Self>,
        window: &mut Window,
        cx: &Context<T>,
    ) {
        let last = Rc::new(Cell::new(snapshot(window, cx, None)));
        let moved = last.clone();
        cx.observe_window_bounds(window, move |_, window, cx| {
            if let Some(snapshot) = snapshot(window, cx, moved.get()) {
                moved.set(Some(snapshot));
            }
        })
        .detach();

        let handle = window.window_handle();
        App::on_app_quit(cx, move |cx| {
            // Closing the last window removes it before the application quits.
            let current = handle
                .update(cx, |_, window, cx| snapshot(window, cx, last.get()))
                .ok()
                .flatten();
            let placement = current.or_else(|| last.get()).map(|snapshot| Self {
                bounds: snapshot.bounds,
                mode: snapshot.mode,
                display_uuid: snapshot
                    .display_id
                    .and_then(|id| cx.find_display(id)?.uuid().ok())
                    .map(|uuid| uuid.to_string()),
            });
            let placement = placement.filter(|current| saved.as_ref() != Some(current));
            let path = path.clone();
            cx.background_executor().spawn(async move {
                if let Some(placement) = placement
                    && let Err(error) = placement.save(&path)
                {
                    eprintln!("Could not save the window to {} · {error}", path.display());
                }
            })
        })
        .detach();
    }

    fn save(&self, path: &Path) -> io::Result<()> {
        crate::session::write_atomic(path, &serde_json::to_vec_pretty(self)?)
    }
}

#[derive(Clone, Copy)]
struct Snapshot {
    bounds: Bounds<Pixels>,
    mode: Mode,
    display_id: Option<DisplayId>,
}

fn snapshot(window: &Window, cx: &App, previous: Option<Snapshot>) -> Option<Snapshot> {
    let (mode, bounds) = match window.inner_window_bounds() {
        WindowBounds::Windowed(bounds) => {
            // AppKit opens windows with a content size but reports the outer frame.
            #[cfg(target_os = "macos")]
            let bounds = Bounds::new(bounds.origin, window.viewport_size());
            (Mode::Windowed, bounds)
        }
        WindowBounds::Maximized(bounds) => (Mode::Maximized, bounds),
        WindowBounds::Fullscreen(bounds) => (
            Mode::Fullscreen,
            previous.map_or(bounds, |last| last.bounds),
        ),
    };
    (bounds.size.width > px(0.) && bounds.size.height > px(0.)).then(|| Snapshot {
        mode,
        bounds,
        display_id: window.display(cx).map(|display| display.id()),
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use gpui::{Empty, TestAppContext, size};

    #[gpui::test]
    fn closing_the_last_window_saves_its_latest_resize(cx: &mut TestAppContext) {
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join(WindowPlacement::FILE_NAME);
        let (_, cx) = cx.add_window_view(|window, cx| {
            WindowPlacement::remember(path.clone(), None, window, cx);
            Empty
        });

        let resized = size(px(830.), px(510.));
        cx.simulate_resize(resized);
        cx.update(|window, _| window.remove_window());
        cx.cx.update(App::shutdown);

        let placement = WindowPlacement::load(&path).unwrap().unwrap();
        assert_eq!(placement.bounds.size, resized);
    }

    #[test]
    fn updates_window_state_without_rewriting_user_settings() {
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join(WindowPlacement::FILE_NAME);
        let config = directory.path().join("config.yml");
        let user_settings = "# My preferences\nfile_view: icons\n";
        fs::write(&config, user_settings).unwrap();
        assert_eq!(WindowPlacement::load(&path).unwrap(), None);

        let mut placement = WindowPlacement {
            bounds: Bounds::new(point(px(-40.), px(50.)), size(px(760.), px(540.))),
            mode: Mode::Fullscreen,
            display_uuid: Some("00000000-0000-0000-0000-000000000001".into()),
        };
        placement.save(&path).unwrap();
        assert_eq!(
            WindowPlacement::load(&path).unwrap().as_ref(),
            Some(&placement)
        );

        placement.bounds.origin.x = px(420.);
        placement.bounds.size.height = px(600.);
        placement.save(&path).unwrap();
        assert_eq!(WindowPlacement::load(&path).unwrap(), Some(placement));
        assert_eq!(fs::read_to_string(config).unwrap(), user_settings);
    }

    #[test]
    fn older_window_files_default_to_windowed() {
        let placement: WindowPlacement = serde_json::from_str(
            r#"{"bounds":{"origin":{"x":10,"y":15},"size":{"width":640,"height":500}}}"#,
        )
        .unwrap();
        assert_eq!(placement.mode, Mode::Windowed);
    }

    #[test]
    fn rejects_malformed_or_empty_bounds() {
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join(WindowPlacement::FILE_NAME);
        for contents in [
            "{",
            r#"{"bounds":{"origin":{"x":0,"y":0},"size":{"width":0,"height":500}}}"#,
        ] {
            fs::write(&path, contents).unwrap();
            assert_eq!(
                WindowPlacement::load(&path).unwrap_err().kind(),
                io::ErrorKind::InvalidData
            );
        }
    }

    #[test]
    fn preserves_visible_bounds_and_recenters_unreachable_windows() {
        let display = Bounds::new(point(px(0.), px(0.)), size(px(1440.), px(900.)));
        let mut placement = WindowPlacement {
            bounds: Bounds::new(point(px(-40.), px(50.)), size(px(760.), px(540.))),
            mode: Mode::Windowed,
            display_uuid: None,
        };
        assert_eq!(placement.visible_bounds(display, true), placement.bounds);
        let centered = Bounds::new(point(px(340.), px(180.)), placement.bounds.size);
        assert_eq!(placement.visible_bounds(display, false), centered);

        placement.bounds.origin.x = px(2400.);
        assert_eq!(placement.visible_bounds(display, true), centered);
    }
}
