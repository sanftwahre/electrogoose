use super::*;
use gpui::{Animation, AnimationExt, Div, FontWeight, Stateful, Transformation, radians};
use pattern::Kind;

#[derive(Clone, Copy)]
enum Control {
    Case,
    Regex,
    Word,
    Recursive,
    Kind(Kind),
    Previous,
    Next,
    Close,
}

impl Control {
    fn details(self, options: Options, recursive: bool) -> (&'static str, &'static str, bool) {
        match self {
            Self::Case => (
                "find-case",
                if options.case {
                    "Match case · On"
                } else {
                    "Match case · Off"
                },
                options.case,
            ),
            Self::Regex => ("find-regex", "Use regular expressions", options.regex),
            Self::Recursive => (
                "find-recursive",
                if recursive {
                    "Include subfolders · On"
                } else {
                    "Include subfolders · Off"
                },
                recursive,
            ),
            Self::Word => ("find-word", "Match whole words", options.word),
            Self::Kind(kind) => {
                let (key, hint) = match kind {
                    Kind::All => ("find-all", "Find files and folders"),
                    Kind::Files => ("find-files", "Find files only"),
                    Kind::Folders => ("find-folders", "Find folders only"),
                };
                (key, hint, options.kind == kind)
            }
            Self::Previous => ("find-previous", "Previous match · ↑", false),
            Self::Next => ("find-next", "Next match · ↓", false),
            Self::Close => ("find-close", "Close Find · Esc", false),
        }
    }

    fn apply(
        self,
        shell: &mut ExplorerShell,
        id: TabId,
        window: &mut Window,
        cx: &mut Context<ExplorerShell>,
    ) {
        let Some(bar) = shell.ux.searches.get_mut(&id) else {
            return;
        };
        bar.input.read(cx).focus.focus(window);
        match self {
            Self::Case => bar.options.case ^= true,
            Self::Regex => {
                bar.options.regex ^= true;
                bar.input.update(cx, |input, cx| {
                    input.regex = bar.options.regex;
                    input.placeholder = Some(if input.regex {
                        "Regular expression"
                    } else {
                        "File or folder name"
                    });
                    cx.notify();
                });
            }
            Self::Recursive => bar.recursive ^= true,
            Self::Word => bar.options.word ^= true,
            Self::Kind(kind) => bar.options.kind = kind,
            Self::Previous | Self::Next => {
                return shell.step_search(id, matches!(self, Self::Next), cx);
            }
            Self::Close => return shell.close_find(id, window, cx),
        }
        bar.scan = Scan::default();
        cx.notify();
    }
}

impl Bar {
    fn control(
        &self,
        id: TabId,
        control: Control,
        theme: Theme,
        cx: &mut Context<ExplorerShell>,
    ) -> Stateful<Div> {
        let (key, hint, active) = control.details(self.options, self.recursive);
        let disabled =
            matches!(control, Control::Previous | Control::Next) && self.scan.total() == 0;
        let base = div()
            .id(key)
            .debug_selector(move || key.to_owned())
            .flex()
            .items_center()
            .justify_center()
            .flex_shrink_0()
            .h(px(28.))
            .rounded(px(6.))
            .border_1()
            .border_color(gpui::transparent_black())
            .text_color(theme.muted)
            .when(active, |el| {
                el.bg(theme.selected)
                    .text_color(theme.text)
                    .border_color(theme.accent.opacity(0.45))
                    .font_weight(FontWeight::SEMIBOLD)
            })
            .when(!disabled, |el| {
                el.tab_index(0)
                    .cursor_pointer()
                    .hover(move |s| {
                        s.bg(if active {
                            theme.selected
                        } else {
                            theme.elevated
                        })
                        .border_color(theme.divider)
                        .text_color(theme.text)
                    })
                    .focus(move |s| s.border_color(theme.accent))
                    .active(move |s| s.bg(theme.selected))
                    .on_action(cx.listener(move |this, _: &Activate, window, cx| {
                        control.apply(this, id, window, cx)
                    }))
                    .on_click(
                        cx.listener(move |this, _, window, cx| control.apply(this, id, window, cx)),
                    )
            })
            .tooltip(move |_, cx| {
                cx.new(|_| TextTooltip {
                    text: hint.into(),
                    theme,
                })
                .into()
            });
        match control {
            Control::Previous | Control::Next => {
                let direction = if matches!(control, Control::Next) {
                    1.
                } else {
                    -1.
                };
                base.w(px(27.)).child(
                    svg()
                        .path(assets::CARET_RIGHT_ICON)
                        .size(px(16.))
                        .with_transformation(Transformation::rotate(radians(
                            direction * std::f32::consts::FRAC_PI_2,
                        )))
                        .text_color(if disabled { theme.divider } else { theme.text }),
                )
            }
            Control::Close => base.w(px(28.)).child(
                svg()
                    .path(assets::CLOSE_TAB_ICON)
                    .size(px(17.))
                    .text_color(theme.muted),
            ),
            _ => base
                .px(px(5.))
                .when(matches!(control, Control::Regex), |el| {
                    el.text_size(px(15.))
                })
                .child(match control {
                    Control::Case => "Aa",
                    Control::Regex => ".*",
                    Control::Word => "Word",
                    Control::Recursive => {
                        if self.recursive {
                            "✓ Subfolders"
                        } else {
                            "This folder"
                        }
                    }
                    Control::Kind(Kind::All) => "All",
                    Control::Kind(Kind::Files) => "Files",
                    Control::Kind(Kind::Folders) => "Folders",
                    _ => unreachable!(),
                }),
        }
    }

    fn status(&self, source: &Source<'_>) -> String {
        let scan = &self.scan;
        let partial_warning = match source {
            Source::Remote(s) => match s.listing {
                RemoteListing::Disconnected => return "Disconnected".into(),
                RemoteListing::Error(_) => return "Unavailable".into(),
                RemoteListing::Unloaded | RemoteListing::Loading => return "Loading…".into(),
                RemoteListing::Ready(_) => false,
            },
            Source::Local(s) => match &s.listing {
                Listing::Error(_) => return "Unavailable".into(),
                Listing::Unloaded | Listing::Loading(_) => return "Loading…".into(),
                Listing::Ready { warning, .. } => warning.is_some(),
            },
        };
        if scan.error.is_some() {
            return "Invalid".into();
        }
        if scan.query.is_empty() {
            return if scan.hidden {
                "All items"
            } else {
                "Visible only"
            }
            .into();
        }
        let n = scan.total();
        let partial_warning = partial_warning || scan.skipped > 0 || scan.limited;
        let busy = scan.job.is_some() || source.partial();
        let label = match (scan.current, n) {
            (_, 0) if busy => return "Searching…".into(),
            (_, 0) if partial_warning => return "Incomplete".into(),
            (_, 0) => return "No matches".into(),
            (Some(i), _) => format!("{} of {n}", i + 1),
            (_, 1) => "1 match".into(),
            _ => format!("{n} matches"),
        };
        if busy {
            format!("{n} found…")
        } else if partial_warning {
            format!("{label} · Partial")
        } else {
            label
        }
    }
}

impl ExplorerShell {
    pub(crate) fn find_bar(
        &self,
        id: TabId,
        theme: Theme,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        if self.media.active() {
            return None;
        }
        let bar = self.ux.searches.get(&id)?;
        let source = Source::new(self.tabs.get(id)?, &self.remote);
        let status = bar.status(&source);
        let scope = if bar.scan.hidden {
            "Including hidden items"
        } else {
            "Visible items only"
        };
        let scope = format!(
            "{} · {scope}",
            if bar.recursive {
                "This folder and subfolders"
            } else {
                "This folder"
            }
        );
        let hint = if bar.scan.query.is_empty() {
            scope
        } else {
            format!(
                "{status} · {} names checked · {scope}",
                bar.scan.checked_count()
            )
        };
        let input = bar.input.clone();
        let mut control = |action| bar.control(id, action, theme, cx);
        let group = || {
            div()
                .flex()
                .items_center()
                .flex_shrink_0()
                .text_size(px(12.))
                .gap(px(2.))
        };
        let flags = group()
            .child(control(Control::Case))
            .child(control(Control::Regex))
            .child(control(Control::Word));
        let kinds = group()
            .bg(theme.surface)
            .rounded(px(7.))
            .border_1()
            .border_color(theme.border)
            .children(
                [Kind::All, Kind::Files, Kind::Folders].map(|kind| control(Control::Kind(kind))),
            );
        let recursive = control(Control::Recursive);
        let navigation = group()
            .ml_auto()
            .max_w_full()
            .min_w_0()
            .child(
                crate::explorer_view::numeric(div())
                    .id("find-status")
                    .debug_selector(|| "find-status".into())
                    .min_w_0()
                    .truncate()
                    .px_1()
                    .text_size(px(12.))
                    .text_color(if bar.scan.error.is_some() {
                        theme.danger
                    } else {
                        theme.muted
                    })
                    .text_right()
                    .w(px(98.))
                    .child(status)
                    .tooltip(move |_, cx| {
                        cx.new(|_| TextTooltip {
                            text: hint.clone().into(),
                            theme,
                        })
                        .into()
                    }),
            )
            .child(control(Control::Previous))
            .child(control(Control::Next))
            .child(control(Control::Close));
        let field = div()
            .flex()
            .items_center()
            .gap_2()
            .flex_grow()
            .flex_basis(px(120.))
            .min_w_0()
            .child(div().font_weight(FontWeight::MEDIUM).child("Find"))
            .child(div().flex_1().min_w_0().child(input));
        let row = div()
            .id(("find-bar", id.value()))
            .debug_selector(move || format!("find-bar-{}", id.value()))
            .track_focus(&bar.focus)
            .key_context("FindBar")
            .tab_group()
            .flex()
            .flex_wrap()
            .items_center()
            .gap_x_2()
            .gap_y_1()
            .text_size(px(theme.font_size))
            .line_height(px(20.))
            .px_3()
            .py(px(6.))
            .bg(theme.background)
            .border_b_1()
            .border_color(theme.border)
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(move |this, _, _, cx| {
                    this.tabs.activate(id);
                    cx.stop_propagation();
                    cx.notify();
                }),
            )
            .on_key_down(cx.listener(move |_, event: &KeyDownEvent, window, cx| {
                let k = &event.keystroke;
                if k.key == "tab" && !k.modifiers.platform && !k.modifiers.control {
                    if k.modifiers.shift {
                        window.focus_prev()
                    } else {
                        window.focus_next()
                    }
                    window.prevent_default();
                    cx.stop_propagation();
                }
            }))
            .on_action(cx.listener(move |this, _: &RevealMatch, window, cx| {
                this.show_match(id, None, window, cx)
            }))
            .on_action(cx.listener(move |this, _: &ClosePalette, window, cx| {
                this.close_find(id, window, cx)
            }))
            .on_action(cx.listener(move |this, _: &Activate, window, cx| {
                if !this.reveal_nested_match(id, window, cx) {
                    this.step_search(id, true, cx);
                }
            }))
            .on_action(cx.listener(move |this, _: &NextCommand, _, cx| {
                this.step_search(id, true, cx);
            }))
            .on_action(cx.listener(move |this, _: &PreviousCommand, _, cx| {
                this.step_search(id, false, cx);
            }))
            .child(field)
            .child(flags)
            .child(recursive)
            .child(kinds)
            .child(navigation)
            .when_some(bar.scan.error.as_ref(), |el, error| {
                el.child(
                    div()
                        .w_full()
                        .text_size(px(12.))
                        .text_color(theme.danger)
                        .child(format!(
                            "{} · {error}",
                            if bar.options.regex {
                                "Invalid regular expression"
                            } else {
                                "Cannot search"
                            }
                        )),
                )
            });
        let row = if theme.motion {
            row.with_animation(
                ("find-open", id.value()),
                Animation::new(Duration::from_millis(120)),
                |el, t| el.opacity(0.5 + t * 0.5),
            )
            .into_any_element()
        } else {
            row.into_any_element()
        };
        Some(div().flex_shrink_0().child(row).into_any_element())
    }
}
