use super::*;

impl ExplorerShell {
    pub(super) fn toggle_look(&mut self, cx: &mut Context<Self>) {
        if self.ux.look.take().is_none() {
            let Some(id) = self.tabs.active_id() else {
                return;
            };
            if self.remote.contains(id) {
                self.file_message(id, "Download the file to preview it locally.".into(), cx);
                return;
            }
            self.ux.find = None;
            let source = self
                .tabs
                .all()
                .iter()
                .find(|t| self.media.role(t.id()) == Some(MediaRole::Source))
                .map(Tab::id)
                .unwrap_or(id);
            self.ux.look = Some(source);
            self.ux.look_path = None;
            self.ux.zoom = 1.;
            self.ux.pan = point(0.5, 0.5);
        }
        cx.notify();
    }
    pub(crate) fn sync_look(&mut self, cx: &mut Context<Self>) {
        if self
            .ux
            .look
            .is_some_and(|id| !self.media.active() && Some(id) != self.tabs.active_id())
        {
            self.ux.look = None;
        }
        let tab = self.tabs.active().filter(|t| {
            !self.media.active()
                && !self.remote.contains(t.id())
                && (self.ux.look.is_some() || t.preview_visible)
                && self.preferences.is_none()
        });
        let mut targets = Vec::new();
        if self.ux.look.is_none() {
            self.ux.look_path = None;
        }
        if let Some(t) =
            tab.filter(|t| t.explorer.selection_count() > 0 || self.ux.look_path.is_some())
        {
            let items: Vec<_> = if let Some(path) = &self.ux.look_path {
                t.explorer
                    .visible_entries()
                    .find(|e| &e.path == path)
                    .into_iter()
                    .collect()
            } else {
                t.explorer.selected_entries().take(2).collect()
            };
            let compare = self.ux.look.is_some()
                && t.explorer.selection_count() == 2
                && items.len() == 2
                && items
                    .iter()
                    .all(|e| e.media_kind() == Some(MediaKind::Photo));
            for e in items.into_iter().take(if compare { 2 } else { 1 }) {
                if let Some((identity, kind)) = e.identity.clone().zip(e.media_kind()) {
                    targets.push((
                        PreviewKey {
                            workspace: t.id(),
                            path: e.path.clone(),
                            identity,
                            generation: t.explorer.selection_generation(),
                        },
                        kind,
                    ));
                }
            }
        }
        for (i, entity) in self.ux.previews.iter().enumerate() {
            let target = targets.get(i).cloned();
            if entity.read(cx).target() != target.as_ref().map(|(k, _)| k) {
                entity.update(cx, |p, cx| p.select(target, cx));
            }
        }
    }
    pub(crate) fn normal_preview(&self, tab: &Tab, theme: Theme, cx: &App) -> AnyElement {
        if self.tabs.active_id() == Some(tab.id())
            && !self.remote.contains(tab.id())
            && self.ux.look.is_none()
        {
            return div()
                .relative()
                .size_full()
                .overflow_hidden()
                .bg(theme.elevated)
                .child(self.ux.previews[0].read(cx).content())
                .into_any_element();
        }
        div()
            .p_4()
            .text_color(theme.muted)
            .child(if self.remote.contains(tab.id()) {
                "Download to preview locally."
            } else {
                "Activate this workspace to preview."
            })
            .into_any_element()
    }
    pub(crate) fn look_overlay(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        if self.ux.about {
            let theme = self.theme;
            let icon = if self.ux.blink {
                assets::APP_ICON_BLINK
            } else {
                assets::APP_ICON
            };
            return Some(
                crate::modal::overlay("modal-about", theme)
                    .child(
                        crate::modal::surface(theme)
                            .id("about-goose")
                            .cursor_pointer()
                            .items_center()
                            .gap_3()
                            .p_6()
                            .overflow_y_scroll()
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.ux.blink = true;
                                cx.notify();
                                let timer =
                                    cx.background_executor().timer(Duration::from_millis(170));
                                cx.spawn(async move |this, cx| {
                                    timer.await;
                                    let _ = this.update(cx, |s, cx| {
                                        s.ux.blink = false;
                                        cx.notify();
                                    });
                                })
                                .detach();
                            }))
                            .child(gpui::img(icon).size(px(96.)))
                            .child(
                                div()
                                    .text_size(px(18.))
                                    .font_weight(gpui::FontWeight::SEMIBOLD)
                                    .child(env!("CARGO_PKG_NAME")),
                            )
                            .child(
                                div()
                                    .flex()
                                    .flex_col()
                                    .items_center()
                                    .gap_1()
                                    .child(format!(
                                        "Version {}",
                                        option_env!("EG_RELEASE_VERSION")
                                            .unwrap_or(env!("CARGO_PKG_VERSION"))
                                    ))
                                    .child(concat!("Author · ", env!("CARGO_PKG_AUTHORS")))
                                    .child(concat!("Licence · ", env!("CARGO_PKG_LICENSE"))),
                            )
                            .child(
                                div()
                                    .text_size(px(12.))
                                    .text_color(theme.muted)
                                    .child("Interface icons from Phosphor Icons (MIT License)"),
                            )
                            .child(div().text_color(theme.muted).child("Esc to close")),
                    )
                    .into_any_element(),
            );
        }
        let id = self.ux.look?;
        let tab = self.tabs.get(id)?;
        let zoom = self.ux.zoom;
        let mut stage = div()
            .id("quick-look")
            .absolute()
            .inset_0()
            .occlude()
            .flex()
            .p_4()
            .gap_3()
            .bg(gpui::black().opacity(0.96))
            .text_color(gpui::white())
            .on_mouse_move(cx.listener(|this, e: &gpui::MouseMoveEvent, window, cx| {
                if this.ux.zoom > 1. && e.pressed_button == Some(MouseButton::Left) {
                    let size = window.viewport_size();
                    let columns = if this.ux.previews[1].read(cx).target().is_some() {
                        2.
                    } else {
                        1.
                    };
                    this.ux.pan = point(
                        (columns * e.position.x / size.width).fract(),
                        (e.position.y / size.height).clamp(0., 1.),
                    );
                    cx.notify();
                }
            }))
            .on_scroll_wheel(cx.listener(|this, e: &gpui::ScrollWheelEvent, _, cx| {
                this.ux.zoom =
                    (this.ux.zoom + e.delta.pixel_delta(px(16.)).y / px(220.)).clamp(1., 6.);
                cx.stop_propagation();
                cx.notify();
            }));
        for i in 0..2 {
            let p = if self.media.active() {
                if i > 0 {
                    break;
                }
                self.media.preview.read(cx)
            } else {
                self.ux.previews[i].read(cx)
            };
            if i > 0 && p.target().is_none() {
                break;
            }
            let name = p
                .target()
                .map(|k| {
                    k.path
                        .file_name()
                        .unwrap_or_default()
                        .to_string_lossy()
                        .into_owned()
                })
                .unwrap_or_else(|| {
                    tab.explorer
                        .selected_entries()
                        .next()
                        .map(|e| e.name.to_string_lossy().into_owned())
                        .unwrap_or_else(|| tab.title())
                });
            let z = if p.is_picture() { zoom } else { 1. };
            let player = if self.media.active() {
                self.media.preview.clone()
            } else {
                self.ux.previews[i].clone()
            };
            stage = stage.child(
                div()
                    .flex_1()
                    .min_w_0()
                    .flex()
                    .flex_col()
                    .gap_2()
                    .child(
                        div()
                            .id(("zoom-region", i))
                            .flex_1()
                            .relative()
                            .overflow_hidden()
                            .when(p.playback().available, |el| {
                                el.cursor_pointer()
                                    .on_click(cx.listener(move |_, _, _, cx| {
                                        player.update(cx, |p, cx| p.toggle_playback(cx))
                                    }))
                            })
                            .child(
                                div()
                                    .absolute()
                                    .left(relative((1. - z) * self.ux.pan.x))
                                    .top(relative((1. - z) * self.ux.pan.y))
                                    .size(relative(z))
                                    .child(if self.media.active() {
                                        self.media.preview_content(self.theme, cx)
                                    } else {
                                        p.content()
                                    }),
                            ),
                    )
                    .child(div().text_center().child(format!(
                        "{name}   ·   {}   ·   {}   ·   Esc to close",
                        p.metadata(),
                        if p.playback().available {
                            "Click to play or pause"
                        } else if p.is_picture() {
                            "Scroll to zoom"
                        } else {
                            "Choose a photo or video"
                        }
                    ))),
            );
        }
        Some(
            stage
                .children(self.media.pass_notice(self.theme))
                .into_any_element(),
        )
    }
}

impl ExplorerShell {
    pub(crate) fn thumbnail(
        &self,
        id: TabId,
        e: &Entry,
        cx: &mut Context<Self>,
    ) -> Option<gpui::Div> {
        self.ux.thumbs.tile(
            PreviewKey {
                workspace: id,
                path: e.path.clone(),
                identity: e.identity.clone()?,
                generation: 0,
            },
            e.media_kind()?,
            cx,
        )
    }
    pub(crate) fn filmstrip(&self, tab: &Tab, cx: &mut Context<Self>) -> gpui::Stateful<gpui::Div> {
        let id = tab.id();
        let mut strip = div()
            .id("filmstrip")
            .flex()
            .gap_1()
            .p_1()
            .flex_shrink_0()
            .overflow_x_scroll()
            .bg(self.theme.background);
        let mut nearby = VecDeque::new();
        let mut after = None;
        for (i, e) in tab
            .explorer
            .visible_entries()
            .enumerate()
            .filter(|(_, e)| e.media_kind().is_some())
        {
            if tab.explorer.is_selected(&e.path) {
                after = Some(0);
            }
            nearby.push_back((i, e));
            if let Some(n) = &mut after {
                *n += 1;
                if *n == 4 {
                    break;
                }
            } else if nearby.len() > 3 {
                nearby.pop_front();
            }
        }
        for (i, e) in nearby {
            let selected = tab.explorer.is_selected(&e.path);
            let style = self.theme.entry_style(e.hidden, selected);
            let image = self
                .thumbnail(id, e, cx)
                .map(|tile| tile.opacity(style.icon_opacity));
            let path = e.path.clone();
            strip = strip.child(
                div()
                    .id(("frame", i))
                    .w(px(94.))
                    .h(px(60.))
                    .flex_shrink_0()
                    .flex()
                    .items_center()
                    .justify_center()
                    .rounded(px(6.))
                    .cursor_pointer()
                    .overflow_hidden()
                    .border_2()
                    .border_color(if selected {
                        self.theme.accent
                    } else {
                        self.theme.border
                    })
                    .child(image.unwrap_or_else(|| {
                        div()
                            .truncate()
                            .text_color(style.name)
                            .child(e.name.to_string_lossy().into_owned())
                    }))
                    .on_click(cx.listener(move |this, _, window, cx| {
                        if this
                            .tabs
                            .get(id)
                            .and_then(|t| t.explorer.visible_entry(i))
                            .is_some_and(|e| e.path == path)
                        {
                            this.focus_workspace(id, window, cx);
                            this.pick_file(id, i, cx);
                        }
                    })),
            );
        }
        strip
    }
}
