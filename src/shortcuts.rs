//! Keep text input separate from explorer accelerators. Resolve each chord
//! against the active mode, so a shared key like F8 has exactly one meaning.
use super::*;
mod dispatch;
use gpui::Keystroke;
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

type Overrides = BTreeMap<Command, String>;

#[derive(Clone, Debug, PartialEq)]
pub(crate) struct Shortcuts(BTreeMap<Command, Keystroke>);

fn default_key(command: Command) -> Option<Keystroke> {
    let key = command.default_key(cfg!(target_os = "macos"));
    (!key.is_empty()).then(|| Keystroke::parse(key).expect("valid built-in shortcut"))
}

impl Default for Shortcuts {
    fn default() -> Self {
        Self(
            Self::commands()
                .filter_map(|c| Some((c, default_key(c)?)))
                .collect(),
        )
    }
}

impl Serialize for Shortcuts {
    fn serialize<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        Self::commands()
            .filter(|&c| self.changed(c))
            .map(|c| {
                (
                    c,
                    self.0.get(&c).map(Keystroke::unparse).unwrap_or_default(),
                )
            })
            .collect::<Overrides>()
            .serialize(serializer)
    }
}

impl<'de> Deserialize<'de> for Shortcuts {
    fn deserialize<D: serde::Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        use serde::de::Error;
        let overrides = Overrides::deserialize(deserializer)?;
        let mut map = Self::default();
        // Release all overridden defaults first, allowing two keys to swap.
        for &command in overrides.keys() {
            map.clear(command);
        }
        // An older preferences file may already use a newly introduced shortcut.
        // Give explicit assignments priority over these new defaults only.
        let new_defaults = [
            Command::FocusPreviousItem,
            Command::FocusNextItem,
            Command::ToggleSelection,
        ]
        .into_iter()
        .filter(|c| !overrides.contains_key(c))
        .collect::<Vec<_>>();
        for &command in &new_defaults {
            map.clear(command);
        }
        for (command, text) in overrides {
            if !text.is_empty() {
                let stroke = Keystroke::parse(&text).map_err(D::Error::custom)?;
                if stroke.key_char.is_some() {
                    return Err(D::Error::custom("Expected a single shortcut"));
                }
                map.assign(command, &stroke).map_err(D::Error::custom)?;
            }
        }
        for command in new_defaults {
            // A conflict leaves this command available through the palette.
            let _ = map.reset(command);
        }
        Ok(map)
    }
}

impl Shortcuts {
    pub(crate) fn commands() -> impl Iterator<Item = Command> {
        Command::ALL.iter().copied()
    }

    pub(crate) fn label(&self, command: Command) -> String {
        self.0.get(&command).map(display).unwrap_or_default()
    }

    pub(crate) fn changed(&self, command: Command) -> bool {
        self.0.get(&command) != default_key(command).as_ref()
    }

    pub(crate) fn clear(&mut self, command: Command) {
        self.0.remove(&command);
    }

    pub(crate) fn reset(&mut self, command: Command) -> Result<(), String> {
        if let Some(key) = default_key(command) {
            self.assign(command, &key)
        } else {
            self.clear(command);
            Ok(())
        }
    }

    pub(crate) fn assign(&mut self, command: Command, key: &Keystroke) -> Result<(), String> {
        let key = normalized(key);
        let k = key.key.as_str();
        let m = key.modifiers;
        let function = k
            .strip_prefix('f')
            .and_then(|n| n.parse::<u8>().ok())
            .is_some_and(|n| (1..=24).contains(&n) && k == format!("f{n}"));
        let printable =
            k.chars().count() == 1 && !k.contains(|ch: char| ch.is_control() || ch.is_whitespace());
        let modified = m.platform || m.control || m.alt;
        if !(function
            || printable
            || matches!(
                k,
                "up" | "down"
                    | "left"
                    | "right"
                    | "delete"
                    | "backspace"
                    | "tab"
                    | "space"
                    | "home"
                    | "end"
                    | "pageup"
                    | "pagedown"
                    | "insert"
            ))
            || m.function
            || (k == "tab" && !m.control)
            || matches!(
                key.unparse().as_str(),
                "cmd-q"
                    | "ctrl-q"
                    | "cmd-shift-w"
                    | "ctrl-shift-w"
                    | "alt-f4"
                    | "cmd-tab"
                    | "cmd-space"
            )
        {
            return Err("This key is reserved or unsupported. Choose another shortcut.".into());
        }
        if !modified
            && !function
            && !(command == Command::Cinema && k == "f" && !m.shift)
            && !(k == "space" && command == Command::Look && !m.shift)
            && !(k == "space" && command == Command::ToggleSelection && m.shift)
            && !(k == "delete" && command == Command::Delete && !m.shift)
        {
            return Err(
                "Use a modifier or function key to keep typing and navigation available.".into(),
            );
        }
        if let Some((&other, _)) = self.0.iter().find(|&(&other, existing)| {
            other != command
                && existing == &key
                && [false, true]
                    .into_iter()
                    .any(|media| command.in_mode(media) && other.in_mode(media))
        }) {
            return Err(format!(
                "{} is assigned to {}. Clear it there first.",
                display(&key),
                other.label()
            ));
        }
        self.0.insert(command, key);
        Ok(())
    }

    pub(crate) fn resolve(
        &self,
        input: &Keystroke,
        media: bool,
        shifted_period: Option<char>,
    ) -> Option<Command> {
        let key = self.event_key(input, shifted_period);
        self.0.iter().find_map(|(&command, stroke)| {
            (command.in_mode(media) && stroke == &key).then_some(command)
        })
    }

    pub(crate) fn event_key(&self, input: &Keystroke, shifted_period: Option<char>) -> Keystroke {
        let mut key = normalized(input);
        // GPUI folds Shift into punctuation. Swiss German sends ⌘: for ⇧⌘.
        // Preserve any explicit binding recorded for the local glyph.
        if key.modifiers.platform
            && shifted_period.is_some_and(|glyph| key.key.chars().eq([glyph]))
            && !self.0.values().any(|existing| existing == &key)
        {
            key.key = ".".into();
            key.modifiers.shift = true;
        }
        key
    }
}

pub(crate) fn shifted_period(cx: &App) -> Option<char> {
    let equivalents = cx.keyboard_mapper().get_key_equivalents()?;
    equivalents.get(&'>').copied()
}

fn normalized(input: &Keystroke) -> Keystroke {
    let mut key = input.clone();
    key.key_char = None;
    // Cocoa may supply the shifted glyph instead of the base punctuation.
    if cfg!(target_os = "macos") && key.key == ">" {
        key.key = ".".into();
        key.modifiers.shift = true;
    }
    key
}

fn display(key: &Keystroke) -> String {
    let mac = cfg!(target_os = "macos");
    let m = key.modifiers;
    let mut parts = vec![];
    for (on, symbol, name) in [
        (m.control, "⌃", "Ctrl"),
        (m.alt, "⌥", "Alt"),
        (m.shift, "⇧", "Shift"),
        (m.platform, "⌘", if cfg!(windows) { "Win" } else { "Super" }),
    ] {
        if on {
            parts.push(if mac { symbol } else { name });
        }
    }
    let text = match key.key.as_str() {
        "up" => "↑".into(),
        "down" => "↓".into(),
        "left" => "←".into(),
        "right" => "→".into(),
        "backspace" if mac => "⌫".into(),
        k if k.len() == 1 || k.starts_with('f') => k.to_uppercase(),
        k => {
            let mut s = k.to_string();
            if let Some(c) = s.get_mut(..1) {
                c.make_ascii_uppercase();
            }
            s
        }
    };
    parts.push(&text);
    parts.join(if mac { "" } else { "+" })
}

// Native menu accelerators and fixed, focus-specific dialog keys use GPUI actions.
// Workspace commands use KeyDownEvent so held keys cannot repeat a mutation.
pub(crate) fn apply_shortcuts(map: &Shortcuts, cx: &mut App) {
    cx.clear_key_bindings();
    cx.bind_keys([
        KeyBinding::new("shift-enter", PreviousCommand, Some("FindBar")),
        KeyBinding::new("secondary-enter", RevealMatch, Some("FindBar")),
        KeyBinding::new(
            "secondary-q",
            Quit,
            Some("!Settings && !WorkspaceCopy && !Terminal"),
        ),
        KeyBinding::new(
            "secondary-shift-w",
            CloseWindow,
            Some("!Settings && !WorkspaceCopy"),
        ),
        KeyBinding::new("enter", Activate, Some("!WorkspaceCopy")),
        KeyBinding::new("escape", ClosePalette, Some("!WorkspaceCopy")),
        KeyBinding::new("down", NextCommand, Some("!WorkspaceCopy")),
        KeyBinding::new("up", PreviousCommand, Some("!WorkspaceCopy")),
    ]);
    fn bind(
        map: &Shortcuts,
        cx: &mut App,
        command: Command,
        action: impl gpui::Action,
        context: &'static str,
    ) {
        if let Some(key) = map.0.get(&command) {
            cx.bind_keys([KeyBinding::new(&key.unparse(), action, Some(context))]);
        }
    }
    bind(
        map,
        cx,
        Command::OpenSettings,
        OpenSettings,
        "FileWorkspace || MediaWorkspace",
    );
    bind(
        map,
        cx,
        Command::Shortcuts,
        OpenShortcuts,
        "FileWorkspace || MediaWorkspace",
    );
    bind(
        map,
        cx,
        Command::Palette,
        OpenPalette,
        "FileWorkspace || MediaWorkspace",
    );
    bind(map, cx, Command::Find, OpenFind, "FileWorkspace || FindBar");
    bind(
        map,
        cx,
        Command::OpenWorkspaces,
        OpenWorkspaces,
        "FileWorkspace || MediaWorkspace",
    );
    bind(
        map,
        cx,
        Command::SaveWorkspaces,
        SaveWorkspaces,
        "FileWorkspace || MediaWorkspace",
    );
    cx.set_menus(vec![
        Menu {
            name: env!("CARGO_PKG_NAME").into(),
            items: vec![
                MenuItem::action("Settings…", OpenSettings),
                MenuItem::action(Command::Shortcuts.label(), OpenShortcuts),
                MenuItem::action(Command::Palette.label(), OpenPalette),
                MenuItem::separator(),
                MenuItem::action(concat!("Quit ", env!("CARGO_PKG_NAME")), Quit),
            ],
        },
        Menu {
            name: "File".into(),
            items: vec![
                MenuItem::action(Command::Find.label(), OpenFind),
                MenuItem::separator(),
                MenuItem::action(Command::OpenWorkspaces.label(), OpenWorkspaces),
                MenuItem::action(Command::SaveWorkspaces.label(), SaveWorkspaces),
            ],
        },
        Menu {
            name: "Help".into(),
            items: vec![MenuItem::action(
                concat!("About ", env!("CARGO_PKG_NAME")),
                About,
            )],
        },
    ]);
}

#[cfg(test)]
mod tests {
    use super::*;
    fn stroke(key: &str) -> Keystroke {
        Keystroke::parse(key).unwrap()
    }

    #[test]
    fn each_platform_has_one_action_per_chord_in_each_mode() {
        for mac in [false, true] {
            for media in [false, true] {
                let mut seen = HashMap::new();
                for c in Shortcuts::commands().filter(|c| c.in_mode(media)) {
                    let key = c.default_key(mac);
                    if !key.is_empty() {
                        assert_eq!(seen.insert(stroke(key), c), None, "{c:?} {key}");
                    }
                }
            }
        }
        let mut keys = Shortcuts::default();
        for cmd in Shortcuts::commands() {
            keys.reset(cmd).unwrap();
        }
        assert_eq!(
            keys.resolve(&stroke("f8"), false, None),
            Some(Command::CopyWorkspace)
        );
        assert_eq!(
            keys.resolve(&stroke("f8"), true, None),
            Some(Command::CopyMedia)
        );
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn hidden_files_respects_the_active_layout_and_custom_bindings() {
        let mut keys = Shortcuts::default();
        let swiss = Some(':');
        let colon = stroke("cmd-:");
        for media in [false, true] {
            assert_eq!(
                keys.resolve(&colon, media, swiss),
                Some(Command::ToggleHidden)
            );
            assert_eq!(keys.resolve(&colon, media, None), None);
            assert_eq!(keys.resolve(&stroke("cmd-."), media, swiss), None);
            assert_eq!(
                keys.resolve(&stroke("cmd->"), media, None),
                Some(Command::ToggleHidden)
            );
        }
        keys.clear(Command::ToggleHidden);
        assert_eq!(keys.resolve(&colon, false, swiss), None);
        keys.assign(Command::Refresh, &stroke("cmd-shift-."))
            .unwrap();
        assert_eq!(keys.resolve(&colon, false, swiss), Some(Command::Refresh));
        keys.assign(Command::NewTab, &colon).unwrap();
        assert_eq!(keys.resolve(&colon, false, swiss), Some(Command::NewTab));
    }

    #[test]
    fn existing_bindings_take_priority_over_new_selection_defaults() {
        let key = default_key(Command::FocusPreviousItem).unwrap();
        let json = serde_json::json!({"new_tab": key.unparse()});
        let keys: Shortcuts = serde_json::from_value(json).unwrap();
        assert_eq!(keys.resolve(&key, false, None), Some(Command::NewTab));
        assert_eq!(keys.label(Command::FocusPreviousItem), "");
        assert!(!keys.changed(Command::FocusNextItem));
        let saved = serde_json::to_string(&keys).unwrap();
        assert_eq!(serde_json::from_str::<Shortcuts>(&saved).unwrap(), keys);
    }

    #[test]
    fn rebindings_are_atomic_and_swaps_round_trip() {
        let mut keys = Shortcuts::default();
        let old = keys.clone();
        for invalid in [
            "ctrl-tab",
            "f8",
            "escape",
            "space",
            "a",
            "shift-y",
            "shift-f10",
            "down",
            "cmd-q",
            "ctrl-banana",
        ] {
            assert!(
                keys.assign(Command::NewTab, &stroke(invalid)).is_err(),
                "{invalid}"
            );
            assert_eq!(keys, old);
        }
        keys.clear(Command::CopyWorkspace);
        keys.assign(Command::NewTab, &stroke("f8")).unwrap();
        keys.assign(Command::CopyWorkspace, &stroke("secondary-t"))
            .unwrap();
        assert!(keys.reset(Command::CopyWorkspace).is_err());
        let json = serde_json::to_string(&keys).unwrap();
        assert_eq!(serde_json::from_str::<Shortcuts>(&json).unwrap(), keys);
        assert!(serde_json::from_str::<Shortcuts>(r#"{"new_tab":"f8"}"#).is_err());
        assert!(serde_json::from_str::<Shortcuts>(r#"{"new_tab":"ctrl-x ctrl-c"}"#).is_err());
    }
}
