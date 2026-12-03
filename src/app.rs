//! Application classification from Wayland / GNOME `wm_class`.

/// Category of the currently focused window.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[repr(u8)]
pub enum AppKind {
    /// Regular GUI app (GTK, Qt, Electron, Chromium, VS Code, Files, etc.).
    Gui = 0,
    /// Terminal emulator: physical Ctrl passes through untouched; Cmd+C/V/T/W/etc. use Ctrl+Shift.
    Terminal = 1,
    /// Firefox / Gecko browsers: same as Gui except Cmd+1..9 uses Alt+1..9 for tabs.
    Firefox = 2,
    /// Emacs: physical Ctrl passes through untouched; Cmd still does copy/paste/window ops.
    Emacs = 3,
    /// Kukka terminal: physical Ctrl passes through untouched; full iTerm2 Cmd shortcuts.
    Kukka = 4,
}

impl AppKind {
    pub fn from_u8(v: u8) -> Self {
        match v {
            1 => Self::Terminal,
            2 => Self::Firefox,
            3 => Self::Emacs,
            4 => Self::Kukka,
            _ => Self::Gui,
        }
    }

    pub fn from_wm_class(wm_class: &str) -> Self {
        let lower = wm_class.trim().to_ascii_lowercase();
        if lower.is_empty() {
            return Self::Gui;
        }

        if lower == "kukka" || lower == "dev.kukka.kukka" || lower.contains("dev.kukka.kukka") {
            return Self::Kukka;
        }

        if TERMINAL_PATTERNS
            .iter()
            .any(|p| lower == *p || lower.contains(p))
        {
            return Self::Terminal;
        }

        if FIREFOX_PATTERNS
            .iter()
            .any(|p| lower == *p || lower.contains(p))
        {
            return Self::Firefox;
        }

        if lower == "emacs" || lower.starts_with("emacs-") || lower.ends_with(".emacs") {
            return Self::Emacs;
        }

        Self::Gui
    }

    pub fn is_terminal(self) -> bool {
        matches!(self, Self::Terminal | Self::Kukka)
    }

    /// True when physical Control keys should pass straight through instead of Cocoa/Emacs remapping.
    pub fn passthrough_ctrl(self) -> bool {
        matches!(self, Self::Terminal | Self::Kukka | Self::Emacs)
    }
}

const TERMINAL_PATTERNS: &[&str] = &[
    "org.gnome.ptyxis",
    "ptyxis",
    "org.gnome.terminal",
    "gnome-terminal",
    "org.gnome.console",
    "kgx",
    "alacritty",
    "com.mitchellh.ghostty",
    "ghostty",
    "kitty",
    "org.wezfurlong.wezterm",
    "wezterm",
    "foot",
    "org.kde.konsole",
    "konsole",
    "tilix",
    "terminator",
    "xfce4-terminal",
    "urxvt",
    "xterm",
    "st-256color",
    "rio",
    "contour",
];

const FIREFOX_PATTERNS: &[&str] = &[
    "firefox",
    "org.mozilla.firefox",
    "librewolf",
    "waterfox",
    "zen-browser",
    "app.zen_browser.zen",
    "floorp",
];

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn classifies_terminals() {
        assert_eq!(
            AppKind::from_wm_class("org.gnome.Ptyxis"),
            AppKind::Terminal
        );
        assert_eq!(AppKind::from_wm_class("Alacritty"), AppKind::Terminal);
        assert_eq!(
            AppKind::from_wm_class("com.mitchellh.ghostty"),
            AppKind::Terminal
        );
        assert_eq!(AppKind::from_wm_class("dev.kukka.Kukka"), AppKind::Kukka);
        assert_eq!(AppKind::from_wm_class("kukka"), AppKind::Kukka);
        assert!(AppKind::Kukka.is_terminal());
        assert!(AppKind::Kukka.passthrough_ctrl());
        assert_eq!(AppKind::from_wm_class("kitty"), AppKind::Terminal);
    }

    #[test]
    fn classifies_firefox() {
        assert_eq!(AppKind::from_wm_class("firefox"), AppKind::Firefox);
        assert_eq!(
            AppKind::from_wm_class("org.mozilla.firefox"),
            AppKind::Firefox
        );
    }

    #[test]
    fn classifies_emacs_and_gui() {
        assert_eq!(AppKind::from_wm_class("emacs"), AppKind::Emacs);
        assert_eq!(AppKind::from_wm_class("org.gnome.Nautilus"), AppKind::Gui);
        assert_eq!(AppKind::from_wm_class("code"), AppKind::Gui);
        assert_eq!(AppKind::from_wm_class("google-chrome"), AppKind::Gui);
        assert_eq!(AppKind::from_wm_class(""), AppKind::Gui);
    }
}
