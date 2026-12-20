//! One catalogue drives palette discovery, shortcut preferences and dispatch.
//! The last two columns are GPUI keystrokes for macOS and other desktops.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Mode {
    Both,
    Browse,
    Media,
}

macro_rules! commands {
    ($($name:ident, $mode:ident, $label:literal, $mac:literal, $other:literal;)*) => {
        #[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, serde::Serialize, serde::Deserialize)]
        #[serde(rename_all = "snake_case")]
        pub enum Command { $($name,)* }

        impl Command {
            pub const ALL: &[Self] = &[$(Self::$name,)*];

            pub fn label(self) -> &'static str {
                match self { $(Self::$name => $label,)* }
            }

            pub fn default_key(self, mac: bool) -> &'static str {
                match self { $(Self::$name => if mac { $mac } else { $other },)* }
            }

            pub fn in_mode(self, media: bool) -> bool {
                let mode = match self { $(Self::$name => Mode::$mode,)* };
                mode == Mode::Both || mode == if media { Mode::Media } else { Mode::Browse }
            }
        }
    }
}

commands! {
    NarrowList, Both, "View: Narrow File List", "alt-shift-left", "ctrl-[";
    WidenList, Both, "View: Widen File List", "alt-shift-right", "ctrl-]";
    ToggleMediaMode, Both, "Toggle Media Mode", "cmd-shift-m", "ctrl-shift-m";
    OpenSettings, Both, "Open Settings", "cmd-,", "ctrl-,";
    Shortcuts, Both, "Keyboard Shortcuts…", "cmd-alt-k", "ctrl-shift-k";
    Palette, Both, "Command Palette", "cmd-shift-p", "ctrl-shift-p";
    FocusLeft, Both, "Focus Workspace Left", "alt-left", "alt-shift-left";
    FocusRight, Both, "Focus Workspace Right", "alt-right", "alt-shift-right";
    FocusUp, Both, "Focus Workspace Up", "alt-up", "alt-shift-up";
    FocusDown, Both, "Focus Workspace Down", "alt-down", "alt-shift-down";
    NewTab, Browse, "Tab: New Workspace", "cmd-t", "ctrl-t";
    SplitRight, Browse, "New Workspace to the Right", "cmd-alt-right", "ctrl-shift-d";
    SplitBelow, Browse, "New Workspace Below", "cmd-alt-down", "ctrl-shift-e";
    CloseTab, Browse, "Tab: Close Workspace", "cmd-w", "ctrl-w";
    MinimizeTab, Browse, "Tab: Minimize Workspace", "", "";
    RestoreTab, Browse, "Tab: Restore Minimized Workspace", "cmd-shift-t", "ctrl-shift-t";
    MoveTabLeft, Browse, "Tab: Move Left", "cmd-shift-left", "ctrl-shift-left";
    MoveTabRight, Browse, "Tab: Move Right", "cmd-shift-right", "ctrl-shift-right";
    NextTab, Browse, "Tab: Next in Group", "ctrl-tab", "ctrl-tab";
    PreviousTab, Browse, "Tab: Previous in Group", "ctrl-shift-tab", "ctrl-shift-tab";
    NextWorkspace, Browse, "Next Workspace Across All Groups", "", "";
    PreviousWorkspace, Browse, "Previous Workspace Across All Groups", "", "";
    Overview, Browse, "Workspace Overview", "cmd-shift-o", "ctrl-shift-o";
    Marker, Browse, "Choose Workspace Color", "", "";
    SaveWorkspaces, Both, "Save Workspaces…", "", "";
    OpenWorkspaces, Both, "Open Workspaces…", "", "";
    ResetWorkspaces, Both, "Reset Workspaces to One Home Folder", "", "";
    Address, Both, "Edit Address Bar Location", "cmd-l", "ctrl-l";
    Back, Both, "Go Back", "cmd-[", "alt-left";
    Forward, Both, "Go Forward", "cmd-]", "alt-right";
    Parent, Both, "Go to Parent Folder", "cmd-up", "alt-up";
    OpenFolder, Browse, "Open Selected Folder", "cmd-down", "alt-down";
    Refresh, Both, "Refresh Folder", "cmd-r", "f5";
    Find, Browse, "Find Files and Folders", "cmd-f", "ctrl-f";
    FindNext, Browse, "Find Next Match", "cmd-g", "ctrl-g";
    FindPrevious, Browse, "Find Previous Match", "cmd-shift-g", "ctrl-shift-g";
    ToggleHidden, Both, "Show or Hide Hidden Files", "cmd-shift-.", "ctrl-h";
    TogglePreview, Browse, "Toggle Preview Pane", "cmd-shift-y", "alt-p";
    Icons, Both, "View as Icons", "cmd-1", "ctrl-1";
    List, Both, "View as List", "cmd-2", "ctrl-2";
    Look, Both, "Quick Look or Compare Two Photos", "space", "space";
    FocusPreviousItem, Browse, "Focus Previous Item Without Selecting", "cmd-shift-up", "ctrl-up";
    FocusNextItem, Browse, "Focus Next Item Without Selecting", "cmd-shift-down", "ctrl-down";
    ToggleSelection, Browse, "Toggle Selection of Focused Item", "shift-space", "ctrl-space";
    SelectAll, Browse, "Select All", "cmd-a", "ctrl-a";
    Cut, Browse, "Cut Selection", "cmd-x", "ctrl-x";
    Copy, Browse, "Copy Selection", "cmd-c", "ctrl-c";
    Paste, Browse, "Paste Here", "cmd-v", "ctrl-v";
    Rename, Browse, "Rename…", "f2", "f2";
    NewFolder, Browse, "New Folder…", "cmd-shift-n", "ctrl-shift-n";
    ContextMenu, Both, "Show Context Menu", "shift-f10", "shift-f10";
    Info, Browse, "Get Info / Properties", "cmd-i", "ctrl-i";
    Delete, Browse, "Delete Selection…", "cmd-backspace", "delete";
    CopyWorkspace, Browse, "Copy to Workspace", "f8", "f8";
    ChooseWorkspace, Browse, "Copy to Workspace… Choose Destination", "shift-f8", "shift-f8";
    ShelfAdd, Browse, "Add Selection to Shelf", "cmd-shift-c", "ctrl-shift-c";
    ShelfShow, Browse, "View Shelf", "", "";
    ShelfPaste, Browse, "Copy Shelf Here…", "cmd-shift-v", "ctrl-shift-v";
    ShelfClear, Browse, "Clear Shelf", "", "";
    Diff, Browse, "Diff Mode · Compare Local Folders", "cmd-shift-d", "ctrl-alt-d";
    Compare, Browse, "Compare Workspaces", "", "";
    CompareHash, Browse, "Compare File Contents by SHA-256", "", "";
    Operations, Both, "Show File Operations and Transfers", "cmd-j", "ctrl-j";
    AiChat, Both, "AI Chat", "", "";
    History, Browse, "Operation History", "", "";
    Logs, Browse, "Toggle Workspace Logs", "cmd-shift-l", "ctrl-shift-l";
    Terminal, Browse, "Toggle Terminal", "ctrl-`", "ctrl-`";
    ChooseDestination, Media, "Choose Destination Folder", "", "";
    CopyMedia, Media, "Copy Media to Destination", "f8", "f8";
    UndoMedia, Media, "Undo Media Copy", "f7", "f7";
    Cinema, Media, "Toggle Cinema Mode", "f", "f";
    Strip, Media, "Toggle Filmstrip", "", "";
    Saved, Browse, "Browse Saved Connections", "", "";
    ConnectServer, Browse, "Connect to Server", "cmd-k", "ctrl-k";
}
