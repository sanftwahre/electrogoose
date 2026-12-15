use super::*;
use gpui::{HighlightStyle, StyledText, uniform_list};

/// A reveal is valid only for the navigation that opened the containing folder.
pub(in crate::ux) struct Target {
    pub(super) name: Vec<u8>,
    revision: (u64, bool),
    selection: u64,
    scanned: usize,
}

impl ExplorerShell {
    pub(crate) fn reveal_nested_match(
        &mut self,
        id: TabId,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        let Some(bar) = self.ux.searches.get(&id) else {
            return false;
        };
        let Some(row) = bar.scan.current_nested() else {
            return false;
        };
        self.show_match(id, Some(row), window, cx);
        true
    }

    pub(super) fn show_match(
        &mut self,
        id: TabId,
        row: Option<usize>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(bar) = self.ux.searches.get(&id) else {
            return;
        };
        let input = bar.input.read(cx);
        let scan = &bar.scan;
        if input.is_composing() || scan.query != input.text() {
            return;
        }
        let row = row.or_else(|| scan.current_nested());
        let Some(hit) = row.and_then(|i| scan.nested.get(i)) else {
            if scan.current.is_some() {
                self.close_find(id, window, cx);
            }
            return;
        };
        let name = hit.name.clone();
        let parent = hit.parent.clone();
        self.focus_workspace(id, window, cx);
        match &*parent {
            Address::Local(path) => self.navigate(id, path.clone(), cx),
            Address::Remote(path) => self.load_remote(id, Some(path.clone()), cx),
        }
        if let Some(tab) = self.tabs.get(id) {
            let source = Source::new(tab, &self.remote);
            self.ux.find_targets.insert(
                id,
                Target {
                    name,
                    revision: source.revision(),
                    selection: source.selection(),
                    scanned: 0,
                },
            );
        }
    }

    pub(super) fn sync_find_targets(&mut self, cx: &mut Context<Self>) {
        for (id, mut target) in std::mem::take(&mut self.ux.find_targets) {
            let Some(tab) = self.tabs.get(id) else {
                continue;
            };
            let source = Source::new(tab, &self.remote);
            if target.revision != source.revision() || target.selection != source.selection() {
                continue;
            }
            match &source {
                Source::Local(s) if matches!(s.listing, Listing::Loading(_)) => {}
                Source::Remote(s) if matches!(s.listing, RemoteListing::Loading) => {}
                _ => {
                    let count = source.count();
                    let index = (target.scanned..count).find(|&i| match &source {
                        Source::Local(s) => s
                            .visible_entry(i)
                            .is_some_and(|e| e.name.as_encoded_bytes() == target.name),
                        Source::Remote(s) => {
                            s.visible_entry(i).is_some_and(|e| e.name == target.name)
                        }
                    });
                    if let Some(index) = index {
                        self.pick_file(id, index, cx);
                        continue;
                    }
                    if !source.partial() {
                        self.file_message(
                            id,
                            format!(
                                "Could not locate “{}” in this folder",
                                String::from_utf8_lossy(&target.name)
                            ),
                            cx,
                        );
                        continue;
                    }
                    target.scanned = count;
                    if self.remote.contains(id) {
                        self.load_more_remote(id, cx);
                    } else {
                        self.load_more(id, cx);
                    }
                }
            }
            self.ux.find_targets.insert(id, target);
        }
    }

    pub(crate) fn subfolder_results(
        &self,
        id: TabId,
        theme: Theme,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        if self.media.active() {
            return None;
        }
        let scan = &self.ux.searches.get(&id)?.scan;
        let count = scan.nested.len();
        if count == 0 {
            return None;
        }
        let shell = cx.weak_entity();
        let rows = uniform_list(("find-results", id.value()), count, move |range, _, cx| {
            shell
                .update(cx, |shell, cx| {
                    let Some(bar) = shell.ux.searches.get(&id) else {
                        return Vec::new();
                    };
                    let scan = &bar.scan;
                    let Some(tab) = shell.tabs.get(id) else {
                        return Vec::new();
                    };
                    let source = Source::new(tab, &shell.remote);
                    range
                        .filter_map(|i| scan.result_row(id, i, &source, theme, cx))
                        .collect()
                })
                .unwrap_or_default()
        })
        .track_scroll(scan.scroll.clone())
        .flex_1()
        .min_h_0();
        Some(
            div()
                .flex()
                .flex_col()
                .flex_shrink_0()
                .overflow_hidden()
                .h(px(27. + theme.row_height * count.min(6) as f32))
                .max_h(relative(0.4))
                .bg(theme.surface)
                .border_b_1()
                .border_color(theme.divider)
                .child(
                    div()
                        .flex()
                        .items_center()
                        .h(px(26.))
                        .px_3()
                        .gap_2()
                        .flex_shrink_0()
                        .text_size(px(12.))
                        .text_color(theme.muted)
                        .child(
                            div()
                                .flex_shrink_0()
                                .child(format!("In subfolders · {count}")),
                        )
                        .child(
                            div()
                                .min_w_0()
                                .ml_auto()
                                .truncate()
                                .child("Show in folder · Click or Enter"),
                        ),
                )
                .child(rows)
                .into_any_element(),
        )
    }
}

impl Scan {
    fn current_nested(&self) -> Option<usize> {
        self.current?.checked_sub(self.hits.len())
    }

    fn result_row(
        &self,
        id: TabId,
        i: usize,
        source: &Source<'_>,
        theme: Theme,
        cx: &mut Context<ExplorerShell>,
    ) -> Option<gpui::Stateful<gpui::Div>> {
        let row = self.nested.get(i)?;
        let path = match (&*row.parent, source) {
            (Address::Local(path), Source::Local(s)) => {
                path.strip_prefix(&s.path).ok()?.to_string_lossy()
            }
            (Address::Remote(path), Source::Remote(s)) => {
                let relative = path.as_bytes().strip_prefix(s.path.as_bytes())?;
                String::from_utf8_lossy(relative.strip_prefix(b"/").unwrap_or(relative))
            }
            _ => return None,
        };
        let path = path.replace(['\n', '\r', '\t'], " ");
        let name = String::from_utf8_lossy(&row.name).replace(['\n', '\r', '\t'], " ");
        let hint = format!("Show in folder · {path}/{name}");
        let highlight = HighlightStyle {
            color: Some(theme.text),
            background_color: Some(theme.amber.opacity(0.35)),
            ..Default::default()
        };
        let name = StyledText::new(name)
            .with_highlights(row.ranges.iter().cloned().map(|r| (r, highlight)));
        let selected = self.current == Some(self.hits.len() + i);
        let style = theme.entry_style(row.hidden, selected);
        Some(
            div()
                .id(("nested-match", i))
                .debug_selector(move || format!("nested-match-{}-{i}", id.value()))
                .flex()
                .items_center()
                .h(px(theme.row_height))
                .px_3()
                .gap_2()
                .text_size(px(theme.font_size))
                .text_color(style.name)
                .border_l_2()
                .border_color(gpui::transparent_black())
                .when(selected, |el| {
                    el.bg(theme.selected).border_color(theme.accent)
                })
                .when(!selected, |el| el.hover(move |el| el.bg(theme.elevated)))
                .cursor_pointer()
                .child(
                    svg()
                        .path(assets::file_icon(&row.name, row.dir))
                        .opacity(style.icon_opacity)
                        .size(px(17.))
                        .flex_shrink_0()
                        .text_color(if row.dir { theme.accent } else { theme.muted }),
                )
                .child(div().flex_1().min_w_0().truncate().child(name))
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .truncate()
                        .text_size(px(12.))
                        .text_color(theme.muted)
                        .child(path),
                )
                .child(
                    svg()
                        .path(assets::CARET_RIGHT_ICON)
                        .size(px(14.))
                        .flex_shrink_0()
                        .text_color(theme.muted),
                )
                .tooltip(move |_, cx| {
                    cx.new(|_| TextTooltip {
                        text: hint.clone().into(),
                        theme,
                    })
                    .into()
                })
                .on_click(
                    cx.listener(move |this, _, window, cx| {
                        this.show_match(id, Some(i), window, cx)
                    }),
                ),
        )
    }
}
