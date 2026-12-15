use super::{Slider, slider};
use crate::{
    ExplorerShell, TextTooltip, assets,
    media_preview::{Playback, PreviewKey},
    theme::Theme,
};
use gpui::{BoxShadow, Context, Div, IntoElement, Stateful, div, point, prelude::*, px, svg};

pub(super) fn render(
    playback: Playback,
    key: &PreviewKey,
    theme: Theme,
    cx: &mut Context<ExplorerShell>,
) -> impl IntoElement {
    let long_duration = playback.duration.unwrap_or(playback.elapsed) >= 3600.0;
    let time_width = if long_duration { px(52.) } else { px(36.) };
    div()
        .flex()
        .flex_col()
        .flex_shrink_0()
        .gap_1()
        .px_3()
        .py_2()
        .bg(theme.background)
        .child(
            div()
                .flex()
                .items_center()
                .child(
                    div()
                        .min_w(time_width)
                        .whitespace_nowrap()
                        .child(time_label(playback.elapsed)),
                )
                .child(div().min_w_0().flex_1().child(slider(
                    Slider::Playhead,
                    playback.elapsed,
                    playback.duration,
                    false,
                    key,
                    theme,
                    cx,
                )))
                .child(
                    div()
                        .min_w(time_width)
                        .text_right()
                        .whitespace_nowrap()
                        .text_color(theme.muted)
                        .child(playback.duration.map_or_else(|| "—".into(), time_label)),
                ),
        )
        .child(
            div()
                .flex()
                .items_center()
                .justify_between()
                .flex_wrap()
                .gap_2()
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap_2()
                        .child(button(Action::PlayPause, playback, key, theme, cx))
                        .child(button(Action::Stop, playback, key, theme, cx)),
                )
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap_1()
                        .w(px(156.))
                        .max_w_full()
                        .child(button(Action::Mute, playback, key, theme, cx))
                        .child(div().min_w_0().flex_1().child(slider(
                            Slider::Volume,
                            f64::from(playback.volume),
                            Some(1.),
                            playback.muted,
                            key,
                            theme,
                            cx,
                        )))
                        .child(
                            div()
                                .min_w(px(32.))
                                .text_right()
                                .text_color(theme.muted)
                                .child(format!("{:.0}%", playback.volume * 100.0)),
                        ),
                ),
        )
}

fn time_label(seconds: f64) -> String {
    let seconds = seconds.max(0.0) as u64;
    if seconds >= 3600 {
        format!(
            "{}:{:02}:{:02}",
            seconds / 3600,
            seconds / 60 % 60,
            seconds % 60
        )
    } else {
        format!("{}:{:02}", seconds / 60, seconds % 60)
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Action {
    PlayPause,
    Stop,
    Mute,
}

impl Action {
    fn run(self, shell: &mut ExplorerShell, key: &PreviewKey, cx: &mut Context<ExplorerShell>) {
        if shell.media.preview_key.as_ref() != Some(key) {
            return;
        }
        shell.media.preview.update(cx, |preview, cx| match self {
            Self::PlayPause => preview.toggle_playback(cx),
            Self::Stop => preview.stop(cx),
            Self::Mute => preview.set_muted(!preview.playback().muted, cx),
        });
    }
}

fn button(
    action: Action,
    playback: Playback,
    key: &PreviewKey,
    theme: Theme,
    cx: &mut Context<ExplorerShell>,
) -> Stateful<Div> {
    let (id, label, icon) = match action {
        Action::PlayPause if playback.playing => ("media-play-pause", "Pause", assets::PAUSE_ICON),
        Action::PlayPause => ("media-play-pause", "Play", assets::PLAY_ICON),
        Action::Stop => ("media-stop", "Stop and return to start", assets::STOP_ICON),
        Action::Mute if playback.muted => ("media-mute", "Unmute", assets::SPEAKER_SLASH_ICON),
        Action::Mute => (
            "media-mute",
            "Mute",
            match playback.volume {
                0.0 => assets::SPEAKER_NONE_ICON,
                level if level < 0.5 => assets::SPEAKER_LOW_ICON,
                _ => assets::SPEAKER_HIGH_ICON,
            },
        ),
    };
    let enabled = action == Action::Mute || playback.available;
    let primary = action == Action::PlayPause;
    let click_key = key.clone();
    div()
        .id(id)
        .debug_selector(move || id.into())
        .size(if primary { px(38.) } else { px(32.) })
        .flex_shrink_0()
        .flex()
        .items_center()
        .justify_center()
        .rounded_full()
        .bg(if enabled { theme.text } else { theme.elevated })
        .tooltip(move |_, cx| {
            cx.new(|_| TextTooltip {
                text: label.into(),
                theme,
            })
            .into()
        })
        .when(enabled, |el| {
            el.tab_index(0)
                .cursor_pointer()
                .hover(move |el| el.bg(theme.muted))
                .active(move |el| el.bg(theme.accent))
                .focus(move |el| {
                    el.shadow(vec![BoxShadow {
                        color: theme.accent,
                        offset: point(px(0.), px(0.)),
                        blur_radius: px(0.),
                        spread_radius: px(2.),
                    }])
                })
                .on_click(cx.listener(move |shell, _, _, cx| action.run(shell, &click_key, cx)))
        })
        .child(
            svg()
                .path(icon)
                .size(if primary { px(17.) } else { px(16.) })
                .text_color(if enabled { theme.surface } else { theme.muted }),
        )
}
