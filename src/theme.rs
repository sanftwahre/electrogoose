//! Semantic colors used by the shell. Additional themes can provide the same roles.
use gpui::{Hsla, rgb};

#[derive(Clone, Copy, PartialEq)]
pub struct Theme {
    pub font_size: f32,
    pub row_height: f32,
    pub motion: bool,
    pub amber: Hsla,
    pub background: Hsla,
    pub surface: Hsla,
    pub elevated: Hsla,
    pub text: Hsla,
    pub muted: Hsla,
    pub border: Hsla,
    pub divider: Hsla,
    pub accent: Hsla,
    pub active_dot: Hsla,
    pub danger: Hsla,
    pub selected: Hsla,
}

impl Default for Theme {
    fn default() -> Self {
        Self {
            font_size: 13.,
            row_height: 28.,
            motion: true,
            amber: rgb(0xf5a83b).into(),
            background: rgb(0xf5f7fa).into(),
            surface: rgb(0xffffff).into(),
            elevated: rgb(0xf1f4f8).into(),
            text: rgb(0x1d2939).into(),
            muted: rgb(0x596a7d).into(),
            border: rgb(0xd9e0e8).into(),
            divider: rgb(0xb7c2cf).into(),
            accent: rgb(0x2463eb).into(),
            active_dot: rgb(0x4f46e5).into(),
            danger: rgb(0xa32d35).into(),
            selected: rgb(0xe4eeff).into(),
        }
    }
}

pub(crate) struct EntryStyle {
    pub name: Hsla,
    pub icon_opacity: f32,
}

impl Theme {
    pub(crate) fn entry_style(self, hidden: bool, selected: bool) -> EntryStyle {
        // Keep the selection and search highlights at full contrast.
        EntryStyle {
            name: if hidden && !selected {
                self.muted
            } else {
                self.text
            },
            icon_opacity: match (hidden, selected) {
                (false, _) => 1.,
                (true, false) => 0.45,
                (true, true) => 0.65,
            },
        }
    }

    pub fn focused_workspace(self) -> Self {
        let tint = if self.surface.l < 0.5 {
            Hsla::from(rgb(0x00132a)).opacity(0.21)
        } else {
            Hsla::from(rgb(0x305a98)).opacity(0.035)
        };
        let focused = |color: Hsla| color.blend(tint).blend(Hsla::black().opacity(0.02));
        Self {
            surface: focused(self.surface),
            background: focused(self.background),
            elevated: focused(self.elevated),
            ..self
        }
    }

    pub fn resolve(settings: crate::Settings, appearance: gpui::WindowAppearance) -> Self {
        use electro_goose::settings::{Appearance, FontSize};
        use gpui::WindowAppearance::{Dark, VibrantDark};
        let font_size = match settings.font_size {
            FontSize::Small => 12.,
            FontSize::Medium => 13.,
            FontSize::Large => 15.,
        };
        let mut t = if matches!(settings.theme, Appearance::Dark | Appearance::Graphite)
            || (settings.theme == Appearance::System && matches!(appearance, Dark | VibrantDark))
        {
            Self {
                font_size,
                background: rgb(0x10141b).into(),
                surface: rgb(0x181e28).into(),
                elevated: rgb(0x273241).into(),
                text: rgb(0xe7edf6).into(),
                muted: rgb(0xaab9cd).into(),
                border: rgb(0x354153).into(),
                divider: rgb(0x52647c).into(),
                accent: rgb(0x76aaff).into(),
                active_dot: rgb(0xa5b4fc).into(),
                danger: rgb(0xff999f).into(),
                amber: rgb(0xffbc58).into(),
                selected: rgb(0x20385d).into(),
                ..Self::default()
            }
        } else {
            Self {
                font_size,
                ..Self::default()
            }
        };
        match settings.theme {
            Appearance::Graphite => {
                t.background = rgb(0x141414).into();
                t.surface = rgb(0x202020).into();
                t.elevated = rgb(0x303030).into();
                t.border = rgb(0x393939).into();
                t.selected = rgb(0x303e50).into();
            }
            Appearance::Arctic => {
                t.background = rgb(0xeaf5fc).into();
                t.surface = rgb(0xf7fcff).into();
                t.accent = rgb(0x026387).into();
                t.selected = rgb(0xd6edf8).into();
            }
            Appearance::GoldenHour => {
                t.background = rgb(0xf8f2e7).into();
                t.surface = rgb(0xfffcf6).into();
                t.elevated = rgb(0xf7efe2).into();
                t.accent = rgb(0x854403).into();
                t.selected = rgb(0xfbe6c2).into();
                t.border = rgb(0xe3d7c6).into();
            }
            _ => {}
        }
        use electro_goose::settings::Density;
        t.row_height = match settings.density {
            Density::Compact => 24.,
            Density::Comfortable => 28.,
            Density::Spacious => 38.,
        };
        t.motion = !settings.reduce_motion;
        t
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use electro_goose::settings::{Appearance, FontSize, Settings};
    use gpui::WindowAppearance;

    #[test]
    fn hidden_entries_keep_a_faded_icon_when_selected() {
        let theme = Theme::default();
        let regular = theme.entry_style(false, false);
        let hidden = theme.entry_style(true, false);
        let selected = theme.entry_style(true, true);
        assert_eq!(regular.name, theme.text);
        assert_eq!(regular.icon_opacity, 1.);
        assert_eq!(hidden.name, theme.muted);
        assert_eq!(selected.name, theme.text);
        assert!(hidden.icon_opacity > 0. && hidden.icon_opacity < selected.icon_opacity);
        assert!(selected.icon_opacity < regular.icon_opacity);
    }

    #[test]
    fn confirmation_labels_and_selected_text_have_sufficient_contrast() {
        fn luminance(color: Hsla) -> f32 {
            let c = gpui::Rgba::from(color);
            let linear = |channel: f32| {
                if channel <= 0.04045 {
                    channel / 12.92
                } else {
                    ((channel + 0.055) / 1.055).powf(2.4)
                }
            };
            0.2126 * linear(c.r) + 0.7152 * linear(c.g) + 0.0722 * linear(c.b)
        }
        for theme in [
            Appearance::Light,
            Appearance::Dark,
            Appearance::Graphite,
            Appearance::Arctic,
            Appearance::GoldenHour,
        ] {
            let t = Theme::resolve(
                Settings {
                    theme,
                    ..Settings::default()
                },
                WindowAppearance::Light,
            );
            let focused = t.focused_workspace();
            assert!(
                luminance(focused.surface) < luminance(t.surface),
                "{theme:?}"
            );
            assert!(
                luminance(focused.background) < luminance(t.background),
                "{theme:?}"
            );
            assert!(
                luminance(focused.elevated) < luminance(t.elevated),
                "{theme:?}"
            );
            for (label, background) in [
                (focused.text, focused.surface),
                (focused.muted, focused.surface),
                (focused.muted, focused.background),
                (t.surface, t.accent),
                (t.surface, t.danger),
                (t.active_dot, t.selected),
                (t.active_dot, t.elevated),
                (t.text, t.selected),
                (t.muted, t.selected),
                (t.muted, t.surface),
            ] {
                let a = luminance(label);
                let b = luminance(background);
                let ratio = (a.max(b) + 0.05) / (a.min(b) + 0.05);
                assert!(
                    ratio >= 4.5,
                    "{theme:?} {label:?} on {background:?} has contrast {ratio}"
                );
            }
        }
    }

    #[test]
    fn system_tracks_window_and_explicit_themes_override_it() {
        let mut settings = Settings {
            theme: Appearance::System,
            font_size: FontSize::Large,
            ..Settings::default()
        };
        let dark = Theme::resolve(settings, WindowAppearance::VibrantDark);
        let light = Theme::resolve(settings, WindowAppearance::Light);
        assert_ne!(dark.surface, light.surface);
        assert_eq!(dark.font_size, 15.);
        settings.theme = Appearance::Light;
        assert!(Theme::resolve(settings, WindowAppearance::Dark) == light);
        settings.theme = Appearance::Dark;
        assert!(Theme::resolve(settings, WindowAppearance::VibrantLight) == dark);
    }
}
