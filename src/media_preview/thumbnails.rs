//! Small, versioned thumbnails. Requests are made only for visible tiles and strips.
use super::*;
use crate::ExplorerShell;
use gpui::{px, relative};
use std::{
    cell::RefCell,
    collections::{HashSet, VecDeque},
    rc::Rc,
};

#[derive(Clone, PartialEq, Eq, Hash)]
enum Key {
    Media(PathBuf, FileIdentity, u8),
    Folder(PathBuf, electro_goose::media::DirectoryIdentity, u64),
}
#[derive(Clone)]
struct Frame {
    image: Arc<RenderImage>,
    duration: Option<f64>,
}
#[derive(Default)]
struct State {
    ready: VecDeque<(Key, Option<Frame>)>,
    loading: HashSet<Key>,
    visible: HashSet<Key>,
    scrub: Option<(PathBuf, u8)>,
}
#[derive(Default)]
pub(crate) struct Cache(RefCell<State>);
fn decode(input: &PreviewKey, kind: MediaKind, _slot: u8) -> Option<Frame> {
    let file = open_file(input).ok()?;
    match kind {
        MediaKind::Photo => Some(Frame {
            image: photo::sized(input, file, 192).ok()?,
            duration: None,
        }),
        #[cfg(target_os = "macos")]
        MediaKind::Video => {
            let (pixels, duration) = macos::thumbnail(&input.path, (f64::from(_slot) + 0.5) / 10.)?;
            validate_file(input, &file).ok()?;
            Some(Frame {
                image: Arc::new(RenderImage::new([image::Frame::new(pixels)])),
                duration: Some(duration),
            })
        }
        #[cfg(not(target_os = "macos"))]
        MediaKind::Video => None,
    }
}
impl Cache {
    pub(crate) fn begin_frame(&self) {
        self.0.borrow_mut().visible.clear();
    }
    fn get(
        &self,
        key: &PreviewKey,
        kind: MediaKind,
        slot: u8,
        cx: &mut Context<ExplorerShell>,
    ) -> Option<Frame> {
        let id = Key::Media(key.path.clone(), key.identity.clone(), slot);
        let input = key.clone();
        self.request(id, move || decode(&input, kind, slot), cx)
    }
    pub(crate) fn folder(
        &self,
        tab: &electro_goose::Tab,
        entry: &electro_goose::explorer::Entry,
        theme: crate::Theme,
        cx: &mut Context<ExplorerShell>,
    ) -> Option<gpui::Div> {
        let path = entry.path.clone();
        let identity = entry.directory_identity.clone()?;
        let id = Key::Folder(
            path.clone(),
            identity.clone(),
            tab.explorer.listing_generation(),
        );
        let workspace = tab.id();
        let frame = self.request(
            id,
            move || {
                let unchanged = || {
                    fs::symlink_metadata(&path).is_ok_and(|m| {
                        m.is_dir()
                            && electro_goose::media::DirectoryIdentity::from_metadata(&m)
                                == identity
                    })
                };
                if !unchanged() {
                    return None;
                }
                for item in fs::read_dir(&path).ok()?.take(24).flatten() {
                    if MediaKind::from_path(&item.path()) != Some(MediaKind::Photo) {
                        continue;
                    }
                    let Ok(meta) = item.metadata() else { continue };
                    if !meta.is_file()
                        || electro_goose::file_operations::is_hidden(&item.file_name(), &meta)
                    {
                        continue;
                    }
                    let key = PreviewKey {
                        workspace,
                        path: item.path(),
                        identity: FileIdentity::from_metadata(&meta),
                        generation: 0,
                    };
                    let frame = decode(&key, MediaKind::Photo, 0)?;
                    return unchanged().then_some(frame);
                }
                None
            },
            cx,
        )?;
        Some(
            div()
                .relative()
                .debug_selector(|| "folder-cover".into())
                .w(px(70.))
                .h(px(54.))
                .child(
                    gpui::svg()
                        .path(crate::assets::FOLDER_ICON)
                        .size_full()
                        .text_color(theme.accent),
                )
                .child(
                    img(frame.image)
                        .absolute()
                        .top(px(19.))
                        .left(px(16.))
                        .w(px(38.))
                        .h(px(23.))
                        .object_fit(ObjectFit::Contain),
                ),
        )
    }
    fn request(
        &self,
        id: Key,
        decode: impl FnOnce() -> Option<Frame> + Send + 'static,
        cx: &mut Context<ExplorerShell>,
    ) -> Option<Frame> {
        let mut s = self.0.borrow_mut();
        // Keep the visible working set within capacity even on huge monitors.
        if s.visible.len() >= 192 && !s.visible.contains(&id) {
            return None;
        }
        s.visible.insert(id.clone());
        if let Some(i) = s.ready.iter().position(|(k, _)| *k == id) {
            let item = s.ready.remove(i)?;
            let frame = item.1.clone();
            s.ready.push_back(item);
            return frame;
        }
        if s.loading.len() >= 2 || !s.loading.insert(id.clone()) {
            return None;
        }
        let task = cx.background_executor().spawn(async move { decode() });
        cx.spawn(async move |this, cx| {
            let result = task.await;
            let _ = this.update(cx, |shell, cx| {
                let mut state = shell.ux.thumbs.0.borrow_mut();
                if !state.loading.remove(&id) {
                    return;
                }
                state.ready.push_back((id, result));
                if state.ready.len() > 192
                    && let Some((_, Some(old))) = state.ready.pop_front()
                {
                    cx.defer(move |cx| cx.drop_image(old.image, None));
                }
                cx.notify();
            });
        })
        .detach();
        None
    }
    pub(crate) fn tile(
        &self,
        key: PreviewKey,
        kind: MediaKind,
        cx: &mut Context<ExplorerShell>,
    ) -> Option<gpui::Div> {
        let slot = self
            .0
            .borrow()
            .scrub
            .as_ref()
            .filter(|(p, _)| p == &key.path)
            .map_or(0, |(_, i)| *i);
        let base = self.get(&key, kind, 0, cx)?;
        let frame = if slot == 0 {
            base
        } else {
            self.get(&key, kind, slot, cx).unwrap_or(base)
        };
        let mut tile = div()
            .relative()
            .w(px(88.))
            .h(px(54.))
            .rounded(px(5.))
            .overflow_hidden()
            .child(img(frame.image).size_full().object_fit(ObjectFit::Contain));
        if let Some(seconds) = frame.duration {
            let path = key.path;
            let bounds = Rc::new(std::cell::Cell::new(None::<gpui::Bounds<gpui::Pixels>>));
            let record = bounds.clone();
            let time = seconds.round() as u64;
            tile = tile
                .child(
                    div()
                        .absolute()
                        .right_0()
                        .bottom_0()
                        .px_1()
                        .text_size(px(10.))
                        .text_color(gpui::white())
                        .bg(gpui::black().opacity(0.78))
                        .child(format!("{}:{:02}", time / 60, time % 60)),
                )
                .child(
                    gpui::canvas(move |b, _, _| record.set(Some(b)), |_, _, _, _| {})
                        .absolute()
                        .inset_0(),
                )
                .on_mouse_move(cx.listener(move |shell, e: &gpui::MouseMoveEvent, _, cx| {
                    if let Some(b) = bounds.get() {
                        let slot = (((e.position.x - b.left()) / b.size.width) * 10.) as u8;
                        let mut state = shell.ux.thumbs.0.borrow_mut();
                        let next = Some((path.clone(), slot.min(9)));
                        if state.scrub != next {
                            state.scrub = next;
                            cx.notify();
                        }
                    }
                }));
        }
        Some(tile)
    }
    pub(crate) fn timeline(
        &self,
        key: &PreviewKey,
        start: f64,
        end: f64,
        cx: &mut Context<ExplorerShell>,
    ) -> gpui::Div {
        let mut row = div()
            .flex()
            .relative()
            .w_full()
            .h(px(36.))
            .overflow_hidden()
            .bg(gpui::black());
        for slot in 0..10 {
            let f = self.get(key, MediaKind::Video, slot, cx);
            row = row.child(div().flex_1().min_w_0().h_full().when_some(f, |el, f| {
                el.child(img(f.image).size_full().object_fit(ObjectFit::Cover))
            }));
        }
        row.child(
            div()
                .absolute()
                .top_0()
                .bottom_0()
                .left(relative(start as f32))
                .w(relative((end - start) as f32))
                .border_2()
                .border_color(gpui::white()),
        )
    }
}
