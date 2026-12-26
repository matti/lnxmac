//! Pure, deterministic macOS-on-Linux remapper state machine.
//!
//! Operates on raw Linux evdev key events `(code, value)` where `value` is:
//! - `0`: release
//! - `1`: press
//! - `2`: repeat
//!
//! No I/O or syscalls here so every chord, modifier release order, repeat, and
//! application context can be exhaustively unit-tested.

use std::time::{Duration, SystemTime};

use crate::app::AppKind;
use crate::keycode::*;

/// An output key event to emit to uinput (followed by `SYN_REPORT` when `sync` is true).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct KeyOut {
    pub code: u16,
    pub value: i32,
    pub sync: bool,
}

impl KeyOut {
    pub const fn press(code: u16) -> Self {
        Self {
            code,
            value: 1,
            sync: true,
        }
    }

    pub const fn release(code: u16) -> Self {
        Self {
            code,
            value: 0,
            sync: true,
        }
    }

    pub const fn repeat(code: u16) -> Self {
        Self {
            code,
            value: 2,
            sync: true,
        }
    }
}

/// Exact set of virtual modifier keys currently held on the uinput keyboard.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub struct VirtMods {
    pub lctrl: bool,
    pub rctrl: bool,
    pub lalt: bool,
    pub ralt: bool,
    pub lmeta: bool,
    pub rmeta: bool,
    pub lshift: bool,
    pub rshift: bool,
    pub capslock: bool,
}

impl VirtMods {
    pub const EMPTY: Self = Self {
        lctrl: false,
        rctrl: false,
        lalt: false,
        ralt: false,
        lmeta: false,
        rmeta: false,
        lshift: false,
        rshift: false,
        capslock: false,
    };

    pub const fn ctrl() -> Self {
        Self {
            lctrl: true,
            ..Self::EMPTY
        }
    }

    pub const fn ctrl_shift() -> Self {
        Self {
            lctrl: true,
            lshift: true,
            ..Self::EMPTY
        }
    }

    pub const fn alt() -> Self {
        Self {
            lalt: true,
            ..Self::EMPTY
        }
    }

    pub const fn altgr() -> Self {
        Self {
            ralt: true,
            ..Self::EMPTY
        }
    }

    pub const fn shift() -> Self {
        Self {
            lshift: true,
            ..Self::EMPTY
        }
    }

    pub const fn super_key() -> Self {
        Self {
            lmeta: true,
            ..Self::EMPTY
        }
    }

    pub const fn super_shift() -> Self {
        Self {
            lmeta: true,
            lshift: true,
            ..Self::EMPTY
        }
    }

    pub const fn ctrl_alt() -> Self {
        Self {
            lctrl: true,
            lalt: true,
            ..Self::EMPTY
        }
    }

    pub const fn ctrl_shift_alt() -> Self {
        Self {
            lctrl: true,
            lshift: true,
            lalt: true,
            ..Self::EMPTY
        }
    }

    pub const fn ctrl_super() -> Self {
        Self {
            lctrl: true,
            lmeta: true,
            ..Self::EMPTY
        }
    }

    pub const fn ctrl_shift_super() -> Self {
        Self {
            lctrl: true,
            lshift: true,
            lmeta: true,
            ..Self::EMPTY
        }
    }

    pub const fn hyper() -> Self {
        Self {
            capslock: true,
            ..Self::EMPTY
        }
    }

    pub const fn hyper_shift() -> Self {
        Self {
            capslock: true,
            lshift: true,
            ..Self::EMPTY
        }
    }

    pub const fn with_shift(mut self, lshift: bool, rshift: bool) -> Self {
        self.lshift = lshift;
        self.rshift = rshift;
        self
    }

    pub const fn with_any_shift(mut self, shift: bool) -> Self {
        if shift {
            self.lshift = true;
        }
        self
    }

    fn as_pairs(self) -> [(u16, bool); 9] {
        [
            (KEY_LEFTCTRL, self.lctrl),
            (KEY_RIGHTCTRL, self.rctrl),
            (KEY_LEFTALT, self.lalt),
            (KEY_RIGHTALT, self.ralt),
            (KEY_LEFTMETA, self.lmeta),
            (KEY_RIGHTMETA, self.rmeta),
            (KEY_LEFTSHIFT, self.lshift),
            (KEY_RIGHTSHIFT, self.rshift),
            (KEY_CAPSLOCK, self.capslock),
        ]
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
enum ActiveKey {
    Chord { mods: VirtMods, key: u16 },
    Switcher { key: u16 },
    Swallow,
}

/// Direct virtual terminal switch request emitted by the remapper state machine.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum VtCommand {
    SwitchTo(u32),
    Previous,
    Next,
    Surface,
    Return,
}

#[derive(Debug, Clone, PartialEq, Eq)]
enum Action {
    Chord { mods: VirtMods, key: u16 },
    Sequence(&'static [(VirtMods, u16)]),
    Switcher { key: u16 },
    Vt(VtCommand),
    Swallow,
}

const SEQ_KILL_TO_LINE_START: &[(VirtMods, u16)] = &[
    (VirtMods::shift(), KEY_HOME),
    (VirtMods::EMPTY, KEY_BACKSPACE),
];

const SEQ_KILL_TO_LINE_END: &[(VirtMods, u16)] = &[
    (VirtMods::shift(), KEY_END),
    (VirtMods::EMPTY, KEY_BACKSPACE),
];

const SEQ_DELETE_TO_LINE_END: &[(VirtMods, u16)] =
    &[(VirtMods::shift(), KEY_END), (VirtMods::EMPTY, KEY_DELETE)];

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum InputSource {
    Keyboard,
    ThinkPadButtons,
}

const DOUBLE_TAP_WINDOW: Duration = Duration::from_millis(350);

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TapAction {
    Lock,
    FreezeWatch,
    SummonWindow,
    ScreenWtf,
}

impl TapAction {
    fn for_key(source: InputSource, code: u16) -> Option<Self> {
        match (source, code) {
            (InputSource::Keyboard, KEY_F12) | (InputSource::ThinkPadButtons, KEY_BOOKMARKS) => {
                Some(Self::Lock)
            }
            (InputSource::Keyboard, KEY_F9 | KEY_SYSRQ)
            | (InputSource::ThinkPadButtons, KEY_SELECTIVE_SCREENSHOT | KEY_NOTIFICATION_CENTER) => {
                Some(Self::FreezeWatch)
            }
            (InputSource::Keyboard, KEY_F11)
            | (
                InputSource::ThinkPadButtons,
                KEY_KEYBOARD | KEY_HANGUP_PHONE | KEY_LINK_PHONE | KEY_FN_F11,
            ) => Some(Self::SummonWindow),
            (InputSource::Keyboard, KEY_F7)
            | (InputSource::ThinkPadButtons, KEY_SWITCHVIDEOMODE | KEY_DISPLAYTOGGLE | KEY_FN_F7) => {
                Some(Self::ScreenWtf)
            }
            _ => None,
        }
    }
}

#[derive(Debug)]
struct PendingTap {
    action: TapAction,
    source: InputSource,
    started: SystemTime,
    code: u16,
    app: AppKind,
    released: bool,
}

/// Stateful evdev-to-uinput remapper.
#[derive(Debug, Default)]
pub struct Remapper {
    // Physical modifier state
    phys_lctrl: bool,
    phys_rctrl: bool,
    phys_lalt: bool,
    phys_ralt: bool,
    phys_lmeta: bool,
    phys_rmeta: bool,
    phys_lshift: bool,
    phys_rshift: bool,

    // Virtual modifier state currently pressed on uinput
    virt: VirtMods,

    // Special latched modes while a physical modifier stays held
    switcher_active: bool,
    copilot_active: bool,

    // Active non-modifier physical keys -> what we emitted for them (in press order)
    active: Vec<(u16, ActiveKey)>,

    // Pending VT switch requested by the latest key press
    pending_vt: Option<VtCommand>,
    pending_tap: Option<PendingTap>,
}

impl Remapper {
    pub fn new() -> Self {
        Self::default()
    }

    /// Take any pending VT switch command produced by the latest `handle_key` call.
    pub fn take_vt_command(&mut self) -> Option<VtCommand> {
        self.pending_vt.take()
    }

    fn phys_shift(&self) -> bool {
        self.phys_lshift || self.phys_rshift
    }

    /// Resting virtual modifiers when no remapped chord is actively overriding them.
    fn resting_mods(&self) -> VirtMods {
        if self.copilot_active {
            return VirtMods::super_key();
        }
        if self.switcher_active {
            return VirtMods {
                lalt: true,
                lshift: self.phys_lshift,
                rshift: self.phys_rshift,
                ..VirtMods::EMPTY
            };
        }
        VirtMods {
            // LeftAlt (Cmd) holds virtual LeftCtrl at rest so Cmd+Click = Ctrl+Click
            // and Cmd+Scroll = Ctrl+Scroll work everywhere automatically.
            lctrl: self.phys_lctrl || self.phys_lalt,
            rctrl: self.phys_rctrl,
            // LeftMeta (Option) does NOT emit bare Alt or Super at rest, avoiding
            // GNOME Overview pops and Firefox Alt-menu flickers.
            lalt: false,
            ralt: self.phys_ralt,
            lmeta: false,
            rmeta: self.phys_rmeta,
            lshift: self.phys_lshift,
            rshift: self.phys_rshift,
            capslock: false,
        }
    }

    fn sync_mods(&mut self, target: VirtMods, out: &mut Vec<KeyOut>) {
        let cur = self.virt.as_pairs();
        let next = target.as_pairs();

        // Release unwanted modifiers first so apps never see transient illegal combos.
        let mut changed = false;
        for i in 0..cur.len() {
            if cur[i].1 && !next[i].1 {
                out.push(KeyOut {
                    code: cur[i].0,
                    value: 0,
                    sync: false,
                });
                changed = true;
            }
        }
        for i in 0..cur.len() {
            if !cur[i].1 && next[i].1 {
                out.push(KeyOut {
                    code: cur[i].0,
                    value: 1,
                    sync: false,
                });
                changed = true;
            }
        }
        if changed {
            if let Some(last) = out.last_mut() {
                last.sync = true;
            }
            self.virt = target;
        }
    }

    fn active_get(&self, code: u16) -> Option<&ActiveKey> {
        self.active
            .iter()
            .find(|(c, _)| *c == code)
            .map(|(_, ak)| ak)
    }

    fn active_insert(&mut self, code: u16, ak: ActiveKey) {
        self.active.retain(|(c, _)| *c != code);
        self.active.push((code, ak));
    }

    fn active_remove(&mut self, code: u16) -> Option<ActiveKey> {
        let pos = self.active.iter().position(|(c, _)| *c == code)?;
        Some(self.active.remove(pos).1)
    }

    fn active_chord_mods(&self) -> Option<VirtMods> {
        self.active.iter().rev().find_map(|(_, ak)| match ak {
            ActiveKey::Chord { mods, .. } => Some(*mods),
            ActiveKey::Switcher { .. } | ActiveKey::Swallow => None,
        })
    }

    /// Release every currently pressed virtual key and modifier (used on shutdown).
    pub fn release_all(&mut self) -> Vec<KeyOut> {
        self.pending_tap = None;
        let mut out = Vec::new();
        let keys: Vec<ActiveKey> = self.active.drain(..).map(|(_, v)| v).collect();
        for ak in keys {
            match ak {
                ActiveKey::Chord { key, .. } | ActiveKey::Switcher { key } => {
                    out.push(KeyOut::release(key));
                }
                ActiveKey::Swallow => {}
            }
        }
        self.phys_lctrl = false;
        self.phys_rctrl = false;
        self.phys_lalt = false;
        self.phys_ralt = false;
        self.phys_lmeta = false;
        self.phys_rmeta = false;
        self.phys_lshift = false;
        self.phys_rshift = false;
        self.switcher_active = false;
        self.copilot_active = false;
        self.sync_mods(VirtMods::EMPTY, &mut out);
        out
    }

    pub fn tap_window_left(&self, now: SystemTime) -> Option<Duration> {
        let tap = self.pending_tap.as_ref()?;
        // A backwards wall clock step invalidates the tap.
        let elapsed = now.duration_since(tap.started).unwrap_or(DOUBLE_TAP_WINDOW);
        Some(DOUBLE_TAP_WINDOW.saturating_sub(elapsed))
    }

    fn finish_single_tap(&mut self) -> Vec<KeyOut> {
        let mut out = Vec::new();
        if let Some(tap) = self.pending_tap.take()
            && tap.source == InputSource::Keyboard
        {
            self.handle_key_press(tap.app, tap.code, &mut out);
            if tap.released {
                self.handle_key_release(tap.code, &mut out);
            }
        }
        out
    }

    pub fn expire_tap(&mut self, now: SystemTime) -> Vec<KeyOut> {
        if self.tap_window_left(now) == Some(Duration::ZERO) {
            return self.finish_single_tap();
        }
        Vec::new()
    }

    /// Return virtual events and a shortcut on the second matching physical press.
    pub fn handle_input(
        &mut self,
        app: AppKind,
        source: InputSource,
        code: u16,
        value: i32,
        now: SystemTime,
    ) -> (Vec<KeyOut>, Option<TapAction>) {
        let mut out = self.expire_tap(now);
        let action = TapAction::for_key(source, code);

        if let Some(tap) = &mut self.pending_tap
            && action == Some(tap.action)
        {
            if value == 1 && tap.released {
                self.pending_tap = None;
                return (out, action);
            }
            if code == tap.code {
                if value == 0 {
                    tap.released = true;
                }
                return (out, None);
            }
        }

        if value == 1 {
            // Replay the first tap before any unrelated press or modifier.
            out.extend(self.finish_single_tap());
            if let Some(action) = action
                && self.active.is_empty()
                && !self.phys_lmeta
                && self.resting_mods() == VirtMods::EMPTY
            {
                self.pending_tap = Some(PendingTap {
                    action,
                    source,
                    started: now,
                    code,
                    app,
                    released: false,
                });
                return (out, None);
            }
        }

        if source == InputSource::Keyboard {
            if out.is_empty() {
                return (self.handle_key(app, code, value), None);
            }
            out.extend(self.handle_key(app, code, value));
        }
        (out, None)
    }

    /// Process one ordinary keyboard event after gesture handling.
    pub fn handle_key(&mut self, app: AppKind, code: u16, value: i32) -> Vec<KeyOut> {
        let mut out = Vec::new();

        // Physical Caps Lock is reserved for onair push-to-talk (read via IPC before remapping);
        // never emit KEY_CAPSLOCK from the physical key so it cannot toggle Caps Lock or Rektangel.
        if code == KEY_CAPSLOCK {
            return out;
        }

        // Handle physical modifier transitions first.
        if self.is_modifier(code) {
            self.handle_modifier(code, value, &mut out);
            return out;
        }

        match value {
            1 => self.handle_key_press(app, code, &mut out),
            2 => self.handle_key_repeat(code, &mut out),
            0 => self.handle_key_release(code, &mut out),
            _ => {}
        }

        out
    }

    fn is_modifier(&self, code: u16) -> bool {
        matches!(
            code,
            KEY_LEFTCTRL
                | KEY_RIGHTCTRL
                | KEY_LEFTALT
                | KEY_RIGHTALT
                | KEY_LEFTMETA
                | KEY_RIGHTMETA
                | KEY_LEFTSHIFT
                | KEY_RIGHTSHIFT
        )
    }

    fn handle_modifier(&mut self, code: u16, value: i32, out: &mut Vec<KeyOut>) {
        // Ignore auto-repeat on modifier keys.
        if value == 2 {
            return;
        }
        let down = value != 0;
        match code {
            KEY_LEFTCTRL => self.phys_lctrl = down,
            KEY_RIGHTCTRL => self.phys_rctrl = down,
            KEY_LEFTALT => {
                self.phys_lalt = down;
                if !down {
                    self.switcher_active = false;
                }
            }
            KEY_RIGHTALT => self.phys_ralt = down,
            KEY_LEFTMETA => self.phys_lmeta = down,
            KEY_RIGHTMETA => self.phys_rmeta = down,
            KEY_LEFTSHIFT => self.phys_lshift = down,
            KEY_RIGHTSHIFT => self.phys_rshift = down,
            _ => return,
        }

        if self.copilot_active
            && !self.phys_lmeta
            && !self.phys_rmeta
            && !self.phys_lshift
            && !self.phys_rshift
        {
            self.copilot_active = false;
        }

        let target = if self.phys_lalt {
            self.active_chord_mods()
                .unwrap_or_else(|| self.resting_mods())
        } else {
            self.resting_mods()
        };
        self.sync_mods(target, out);
    }

    fn handle_key_press(&mut self, app: AppKind, code: u16, out: &mut Vec<KeyOut>) {
        // Copilot key: firmware sends (LWin+LShift+F23) or (RWin+RShift+F23).
        if code == KEY_F23
            && ((self.phys_lmeta && self.phys_lshift) || (self.phys_rmeta && self.phys_rshift))
        {
            self.copilot_active = true;
            let target = self.resting_mods();
            self.sync_mods(target, out);
            self.active_insert(code, ActiveKey::Swallow);
            return;
        }

        let action = self.resolve_action(app, code);
        match action {
            Action::Chord { mods, key } => {
                self.sync_mods(mods, out);
                out.push(KeyOut::press(key));
                self.active_insert(code, ActiveKey::Chord { mods, key });
            }
            Action::Sequence(steps) => {
                for &(step_mods, step_key) in steps {
                    self.sync_mods(step_mods, out);
                    out.push(KeyOut::press(step_key));
                    out.push(KeyOut::release(step_key));
                }
                let rest = self.resting_mods();
                self.sync_mods(rest, out);
                self.active_insert(code, ActiveKey::Swallow);
            }
            Action::Switcher { key } => {
                self.switcher_active = true;
                let target = self.resting_mods();
                self.sync_mods(target, out);
                out.push(KeyOut::press(key));
                self.active_insert(code, ActiveKey::Switcher { key });
            }
            Action::Vt(cmd) => {
                // Release virtual modifiers cleanly before switching VTs so the outgoing
                // session never sees stuck Ctrl/Alt keys.
                self.sync_mods(VirtMods::EMPTY, out);
                self.pending_vt = Some(cmd);
                self.active_insert(code, ActiveKey::Swallow);
            }
            Action::Swallow => {
                self.active_insert(code, ActiveKey::Swallow);
            }
        }
    }

    fn handle_key_repeat(&mut self, code: u16, out: &mut Vec<KeyOut>) {
        let Some(ak) = self.active_get(code).cloned() else {
            return;
        };
        match ak {
            ActiveKey::Chord { mods, key } => {
                self.sync_mods(mods, out);
                out.push(KeyOut::repeat(key));
            }
            ActiveKey::Switcher { key } => {
                let target = self.resting_mods();
                self.sync_mods(target, out);
                out.push(KeyOut::repeat(key));
            }
            ActiveKey::Swallow => {}
        }
    }

    fn handle_key_release(&mut self, code: u16, out: &mut Vec<KeyOut>) {
        let Some(ak) = self.active_remove(code) else {
            return;
        };
        match ak {
            ActiveKey::Chord { key, .. } => {
                out.push(KeyOut::release(key));
                let target = self
                    .active_chord_mods()
                    .unwrap_or_else(|| self.resting_mods());
                self.sync_mods(target, out);
            }
            ActiveKey::Switcher { key } => {
                out.push(KeyOut::release(key));
                // Keep switcher_active until LeftAlt is released.
            }
            ActiveKey::Swallow => {}
        }
    }

    fn resolve_action(&self, app: AppKind, code: u16) -> Action {
        let shift = self.phys_shift();

        // While Cmd+Tab / Cmd+Above_Tab switcher is open, pass navigation keys with Alt held.
        if self.switcher_active {
            return Action::Switcher { key: code };
        }

        // AltGr (RightAlt) is always passed straight through for Finnish PC layout.
        if self.phys_ralt {
            return Action::Chord {
                mods: self.resting_mods(),
                key: code,
            };
        }

        // Global VT switching (handled directly via logind, bypassing GNOME/Wayland):
        // - Physical Ctrl + Alt (LeftMeta) + F1..F12 -> direct jump to vt1..vt12
        // - Physical Ctrl + Left / Right (macOS Mission Control style) -> previous / next VT
        // - Physical Ctrl + Up -> surface to Wayland (vt2) from any VT
        // - Physical Ctrl + Down -> return from Wayland (vt2) to the VT we surfaced from
        let phys_ctrl = self.phys_lctrl || self.phys_rctrl;
        if phys_ctrl && !self.phys_lalt && !self.phys_rmeta && !shift {
            if self.phys_lmeta {
                if let Some(vt) = f_key_to_vt(code) {
                    return Action::Vt(VtCommand::SwitchTo(vt));
                }
            } else if code == KEY_LEFT {
                return Action::Vt(VtCommand::Previous);
            } else if code == KEY_RIGHT {
                return Action::Vt(VtCommand::Next);
            } else if code == KEY_UP {
                return Action::Vt(VtCommand::Surface);
            } else if code == KEY_DOWN {
                return Action::Vt(VtCommand::Return);
            }
        }

        // Option + Cmd (LeftMeta + LeftAlt) combos (DevTools, browser tab nav, PyTTY pane nav).
        if self.phys_lmeta && self.phys_lalt && !self.phys_lctrl {
            return self.resolve_opt_cmd(app, code, shift);
        }

        // Rektangel quarter tiling & previous-display: Ctrl + Shift + Cmd -> <Hyper><Shift> (<Mod3><Shift>).
        if self.phys_lctrl
            && self.phys_lalt
            && shift
            && !self.phys_lmeta
            && matches!(
                code,
                KEY_LEFT | KEY_RIGHT | KEY_UP | KEY_DOWN | KEY_APOSTROPHE | KEY_BACKSLASH
            )
        {
            return Action::Chord {
                mods: VirtMods::hyper_shift(),
                key: code,
            };
        }

        // Ctrl + Cmd (LeftCtrl + LeftAlt) combos in PyTTY (pane resize, equalize, fullscreen).
        if self.phys_lctrl && self.phys_lalt && !self.phys_lmeta && app == AppKind::Pytty {
            return self.resolve_ctrl_cmd_pytty(code, shift);
        }

        // Cmd (LeftAlt) combos.
        if self.phys_lalt && !self.phys_lctrl && !self.phys_lmeta {
            return self.resolve_cmd(app, code, shift);
        }

        // Physical Control (LeftCtrl) combos.
        if self.phys_lctrl && !self.phys_lalt && !self.phys_lmeta {
            return self.resolve_ctrl(app, code, shift);
        }

        // Option (LeftMeta) combos.
        if self.phys_lmeta && !self.phys_lalt && !self.phys_lctrl {
            return self.resolve_option(app, code, shift);
        }

        // Default: pass through with resting modifiers (plain typing, Shift, CapsLock/Hyper, etc.).
        Action::Chord {
            mods: self.resting_mods(),
            key: code,
        }
    }

    fn resolve_opt_cmd(&self, app: AppKind, code: u16, shift: bool) -> Action {
        if app == AppKind::Pytty {
            return self.resolve_opt_cmd_pytty(code, shift);
        }

        match code {
            // DevTools / Console / Inspector (macOS Opt+Cmd+I/J/C -> Ctrl+Shift+I/J/C)
            KEY_I => Action::Chord {
                mods: VirtMods::ctrl_shift(),
                key: KEY_I,
            },
            KEY_J => Action::Chord {
                mods: VirtMods::ctrl_shift(),
                key: KEY_J,
            },
            KEY_C => Action::Chord {
                mods: VirtMods::ctrl_shift(),
                key: KEY_C,
            },
            // Find and Replace (macOS Opt+Cmd+F -> Ctrl+H)
            KEY_F => Action::Chord {
                mods: VirtMods::ctrl(),
                key: KEY_H,
            },
            // Previous / Next tab (macOS Opt+Cmd+Left/Right -> Ctrl+PageUp/PageDown)
            KEY_LEFT => Action::Chord {
                mods: VirtMods::ctrl(),
                key: KEY_PAGEUP,
            },
            KEY_RIGHT => Action::Chord {
                mods: VirtMods::ctrl(),
                key: KEY_PAGEDOWN,
            },
            // Fallback: Ctrl+Alt+key (preserves Shift if held)
            _ => Action::Chord {
                mods: VirtMods {
                    lctrl: true,
                    lalt: true,
                    lshift: self.phys_lshift,
                    rshift: self.phys_rshift,
                    ..VirtMods::EMPTY
                },
                key: code,
            },
        }
    }

    fn resolve_opt_cmd_pytty(&self, code: u16, shift: bool) -> Action {
        match code {
            // Directional pane focus (iTerm2 Cmd+Opt+Arrows; GNOME steals Ctrl+Alt+Arrows)
            KEY_LEFT | KEY_RIGHT | KEY_UP | KEY_DOWN if !shift => Action::Chord {
                mods: VirtMods::ctrl_shift_super(),
                key: code,
            },
            // Close window (iTerm2 Cmd+Opt+W)
            KEY_W if !shift => Action::Chord {
                mods: VirtMods::ctrl_shift(),
                key: KEY_Q,
            },
            // Pin pane (pytty Cmd+Opt+P)
            KEY_P if !shift => Action::Chord {
                mods: VirtMods::ctrl_shift_alt(),
                key: KEY_P,
            },
            // Open config file (pytty Cmd+Opt+,)
            KEY_COMMA if !shift => Action::Chord {
                mods: VirtMods::ctrl_alt(),
                key: KEY_COMMA,
            },
            // Finnish Mac Cmd+[ / Cmd+] (Cmd+Opt+8 / Cmd+Opt+9) -> previous / next pane
            KEY_8 if !shift => Action::Chord {
                mods: VirtMods::ctrl_alt(),
                key: KEY_8,
            },
            KEY_9 if !shift => Action::Chord {
                mods: VirtMods::ctrl_alt(),
                key: KEY_9,
            },
            // Finnish Mac Cmd+Shift+[ / Cmd+Shift+] (Cmd+Opt+Shift+8 / 9) -> previous / next tab
            KEY_8 if shift => Action::Chord {
                mods: VirtMods::ctrl(),
                key: KEY_PAGEUP,
            },
            KEY_9 if shift => Action::Chord {
                mods: VirtMods::ctrl(),
                key: KEY_PAGEDOWN,
            },
            _ => Action::Swallow,
        }
    }

    fn resolve_ctrl_cmd_pytty(&self, code: u16, shift: bool) -> Action {
        match code {
            // Resize pane (iTerm2 Cmd+Ctrl+Arrows -> pytty LINUX_DEFAULTS Ctrl+Super+Arrows)
            KEY_LEFT | KEY_RIGHT | KEY_UP | KEY_DOWN if !shift => Action::Chord {
                mods: VirtMods::ctrl_super(),
                key: code,
            },
            // Equalize panes (Cmd+Ctrl+= on US, Cmd+Ctrl+Shift+0 or Cmd+Ctrl++ on Finnish ISO)
            KEY_EQUAL | KEY_MINUS => Action::Chord {
                mods: VirtMods::ctrl_super(),
                key: KEY_0,
            },
            KEY_0 if shift => Action::Chord {
                mods: VirtMods::ctrl_super(),
                key: KEY_0,
            },
            // Toggle fullscreen (macOS Cmd+Ctrl+F -> F11)
            KEY_F if !shift => Action::Chord {
                mods: VirtMods::EMPTY,
                key: KEY_F11,
            },
            _ => Action::Swallow,
        }
    }

    fn resolve_cmd(&self, app: AppKind, code: u16, shift: bool) -> Action {
        // System / GNOME shortcuts that work identically everywhere (including terminals).
        match code {
            KEY_TAB | KEY_GRAVE => return Action::Switcher { key: code },
            KEY_SPACE if !shift => {
                // Petlauncher is bound to <Control><Alt>space on GNOME so apps with Alt-tap menu
                // bars (e.g. PyTTY, Firefox) never see a bare Alt tap when Mutter consumes Space
                // asynchronously.
                return Action::Chord {
                    mods: VirtMods::ctrl_alt(),
                    key: KEY_SPACE,
                };
            }
            KEY_V if shift => {
                // Leike clipboard history is bound to <Control><Alt>v on GNOME for the same reason.
                return Action::Chord {
                    mods: VirtMods::ctrl_alt(),
                    key: KEY_V,
                };
            }
            c if shift && is_rektangel_key(c) => {
                // Rektangel Hyper (<Mod3>, bound via Caps Lock XKB map) on Shift + Cmd globally.
                return Action::Chord {
                    mods: VirtMods::hyper(),
                    key: c,
                };
            }
            KEY_LEFTBRACE if shift => {
                // Rektangel top-left (<Mod3><Shift>Left) on Finnish Shift + Cmd + Å.
                return Action::Chord {
                    mods: VirtMods::hyper_shift(),
                    key: KEY_LEFT,
                };
            }
            KEY_RIGHTBRACE if shift => {
                // Rektangel top-right (<Mod3><Shift>Up) on Finnish Shift + Cmd + ¨.
                return Action::Chord {
                    mods: VirtMods::hyper_shift(),
                    key: KEY_UP,
                };
            }
            KEY_APOSTROPHE if shift => {
                // Rektangel bottom-left (<Mod3><Shift>Down) on Finnish Shift + Cmd + Ä.
                return Action::Chord {
                    mods: VirtMods::hyper_shift(),
                    key: KEY_DOWN,
                };
            }
            KEY_BACKSLASH if shift => {
                // Rektangel bottom-right (<Mod3><Shift>Right) on Finnish Shift + Cmd + '.
                return Action::Chord {
                    mods: VirtMods::hyper_shift(),
                    key: KEY_RIGHT,
                };
            }
            KEY_H | KEY_M if !shift => {
                // Hide / minimize window (GNOME minimize = <Super>h).
                return Action::Chord {
                    mods: VirtMods::super_key(),
                    key: KEY_H,
                };
            }
            // macOS screenshots: Cmd+Shift+4 -> Print (interactive UI), Cmd+Shift+3 -> Shift+Print
            KEY_4 if shift => {
                return Action::Chord {
                    mods: VirtMods::EMPTY,
                    key: KEY_SYSRQ,
                };
            }
            KEY_3 if shift => {
                return Action::Chord {
                    mods: VirtMods::shift(),
                    key: KEY_SYSRQ,
                };
            }
            _ => {}
        }

        if app == AppKind::Pytty {
            return self.resolve_cmd_pytty(code, shift);
        }

        if app.is_terminal() {
            return self.resolve_cmd_terminal(code, shift);
        }

        // GUI / Firefox / Emacs:
        match code {
            // Line / document navigation
            KEY_LEFT => Action::Chord {
                mods: VirtMods::EMPTY.with_shift(self.phys_lshift, self.phys_rshift),
                key: KEY_HOME,
            },
            KEY_RIGHT => Action::Chord {
                mods: VirtMods::EMPTY.with_shift(self.phys_lshift, self.phys_rshift),
                key: KEY_END,
            },
            KEY_UP => Action::Chord {
                mods: VirtMods::ctrl().with_shift(self.phys_lshift, self.phys_rshift),
                key: KEY_HOME,
            },
            KEY_DOWN => Action::Chord {
                mods: VirtMods::ctrl().with_shift(self.phys_lshift, self.phys_rshift),
                key: KEY_END,
            },
            // Line deletion
            KEY_BACKSPACE if !shift => Action::Sequence(SEQ_KILL_TO_LINE_START),
            KEY_DELETE if !shift => Action::Sequence(SEQ_DELETE_TO_LINE_END),
            // Tab switching: Firefox on Linux uses Alt+1..9; Chrome/VS Code use Ctrl+1..9.
            c if !shift && is_digit_1_to_9(c) && app == AppKind::Firefox => Action::Chord {
                mods: VirtMods::alt(),
                key: c,
            },
            // Profile switcher: macOS Chrome-style Cmd+Shift+M opens Firefox's Profiles menu (Alt+P).
            KEY_M if shift && app == AppKind::Firefox => Action::Chord {
                mods: VirtMods::alt(),
                key: KEY_P,
            },
            // All other Cmd+key -> Ctrl+[Shift]+key (C, V, X, A, Z, S, F, T, W, Q, L, R, N, P, O, K, etc.)
            _ => Action::Chord {
                mods: VirtMods::ctrl().with_shift(self.phys_lshift, self.phys_rshift),
                key: code,
            },
        }
    }

    fn resolve_cmd_pytty(&self, code: u16, shift: bool) -> Action {
        match code {
            // Splits (iTerm2 Cmd+D / Cmd+Shift+D -> pytty LINUX_DEFAULTS Super+D / Super+Shift+D)
            KEY_D if !shift => Action::Chord {
                mods: VirtMods::super_key(),
                key: KEY_D,
            },
            KEY_D if shift => Action::Chord {
                mods: VirtMods::super_shift(),
                key: KEY_D,
            },
            // Windows, tabs, panes, clipboard, find, clear scrollback -> Ctrl+Shift+<key>
            KEY_N | KEY_T | KEY_W | KEY_C | KEY_V | KEY_A | KEY_F | KEY_K if !shift => {
                Action::Chord {
                    mods: VirtMods::ctrl_shift(),
                    key: code,
                }
            }
            // Quit (Cmd+Q -> Super+Q in pytty config)
            KEY_Q if !shift => Action::Chord {
                mods: VirtMods::super_key(),
                key: KEY_Q,
            },
            // Cmd+Shift+<key> actions bound in pytty config (no Linux default)
            KEY_T | KEY_W | KEY_A | KEY_E if shift => Action::Chord {
                mods: VirtMods::super_shift(),
                key: code,
            },
            // Tab switching & moving (iTerm2 Cmd+Left/Right, Cmd+Shift+Left/Right)
            KEY_LEFT if !shift => Action::Chord {
                mods: VirtMods::ctrl(),
                key: KEY_PAGEUP,
            },
            KEY_RIGHT if !shift => Action::Chord {
                mods: VirtMods::ctrl(),
                key: KEY_PAGEDOWN,
            },
            KEY_LEFT if shift => Action::Chord {
                mods: VirtMods::ctrl_shift(),
                key: KEY_PAGEUP,
            },
            KEY_RIGHT if shift => Action::Chord {
                mods: VirtMods::ctrl_shift(),
                key: KEY_PAGEDOWN,
            },
            // US layout Cmd+[ / Cmd+] (focus prev/next pane)
            KEY_LEFTBRACE if !shift => Action::Chord {
                mods: VirtMods::ctrl_alt(),
                key: KEY_8,
            },
            KEY_RIGHTBRACE if !shift => Action::Chord {
                mods: VirtMods::ctrl_alt(),
                key: KEY_9,
            },
            // Select tab 1..8 and last tab (Cmd+9)
            c if !shift && is_digit_1_to_9(c) => Action::Chord {
                mods: VirtMods::alt(),
                key: c,
            },
            // Pane zoom (Cmd+Shift+Enter) and fullscreen (Cmd+Enter)
            KEY_ENTER if shift => Action::Chord {
                mods: VirtMods::ctrl_shift(),
                key: KEY_ENTER,
            },
            KEY_ENTER if !shift => Action::Chord {
                mods: VirtMods::EMPTY,
                key: KEY_F11,
            },
            // Copy last command and output (Cmd+Shift+C / Cmd+Shift+L -> Ctrl+Shift+L)
            KEY_C | KEY_L if shift => Action::Chord {
                mods: VirtMods::ctrl_shift(),
                key: KEY_L,
            },
            // Find next / previous (Cmd+G / Cmd+Shift+G -> F3 / Shift+F3)
            KEY_G if !shift => Action::Chord {
                mods: VirtMods::EMPTY,
                key: KEY_F3,
            },
            KEY_G if shift => Action::Chord {
                mods: VirtMods::shift(),
                key: KEY_F3,
            },
            // Find globally (Cmd+Shift+F -> Ctrl+Shift+Alt+F)
            KEY_F if shift => Action::Chord {
                mods: VirtMods::ctrl_shift_alt(),
                key: KEY_F,
            },
            // Broadcast toggle / chooser (Cmd+Shift+I) and command palette (Cmd+Shift+P)
            KEY_I | KEY_P if shift => Action::Chord {
                mods: VirtMods::ctrl_shift(),
                key: code,
            },
            // Scroll line up / down (Cmd+Up / Cmd+Down -> Super+Shift+U / J in pytty config, because
            // physical Ctrl+Shift+Up / Down moves the tab to first / last there) and jump prompt
            // (Cmd+Shift+Up / Down)
            KEY_UP if !shift => Action::Chord {
                mods: VirtMods::super_shift(),
                key: KEY_U,
            },
            KEY_DOWN if !shift => Action::Chord {
                mods: VirtMods::super_shift(),
                key: KEY_J,
            },
            KEY_UP if shift => Action::Chord {
                mods: VirtMods::ctrl_shift(),
                key: KEY_Z,
            },
            KEY_DOWN if shift => Action::Chord {
                mods: VirtMods::ctrl_shift(),
                key: KEY_X,
            },
            // Scroll page / top / bottom
            KEY_PAGEUP | KEY_PAGEDOWN if !shift => Action::Chord {
                mods: VirtMods::shift(),
                key: code,
            },
            KEY_HOME | KEY_END if !shift => Action::Chord {
                mods: VirtMods::ctrl_shift(),
                key: code,
            },
            // Font zoom (+ is KEY_MINUS on Finnish ISO, - is KEY_SLASH, 0 is KEY_0; = on US)
            KEY_MINUS | KEY_SLASH | KEY_0 if !shift => Action::Chord {
                mods: VirtMods::ctrl(),
                key: code,
            },
            KEY_EQUAL => Action::Chord {
                mods: VirtMods::ctrl().with_shift(self.phys_lshift, self.phys_rshift),
                key: KEY_EQUAL,
            },
            // Preferences (Cmd+,) and Reload config (Cmd+Shift+,)
            KEY_COMMA if !shift => Action::Chord {
                mods: VirtMods::ctrl(),
                key: KEY_COMMA,
            },
            KEY_COMMA if shift => Action::Chord {
                mods: VirtMods::ctrl_shift(),
                key: KEY_COMMA,
            },
            // Keyboard shortcuts (Finnish Cmd+/ = Cmd+Shift+7 -> Ctrl+Shift+7)
            KEY_7 if shift => Action::Chord {
                mods: VirtMods::ctrl_shift(),
                key: KEY_7,
            },
            // Pass unmapped Cmd+Shift+<key> through as Ctrl+Shift+<key> so any
            // global GNOME shortcut works identically in PyTTY and GUI apps.
            _ if shift => Action::Chord {
                mods: VirtMods::ctrl().with_shift(self.phys_lshift, self.phys_rshift),
                key: code,
            },
            // Swallow unmapped unshifted Cmd+<key> so accidental chords never leak to the shell.
            _ => Action::Swallow,
        }
    }

    fn resolve_cmd_terminal(&self, code: u16, shift: bool) -> Action {
        match code {
            // Clipboard & terminal tab/window/search/select actions -> Ctrl+Shift+<key>
            KEY_C | KEY_V | KEY_X | KEY_T | KEY_W | KEY_N | KEY_Q | KEY_F | KEY_A if !shift => {
                Action::Chord {
                    mods: VirtMods::ctrl_shift(),
                    key: code,
                }
            }
            // Cmd+K clears terminal screen (Ctrl+L in bash/zsh/fish)
            KEY_K if !shift => Action::Chord {
                mods: VirtMods::ctrl(),
                key: KEY_L,
            },
            // Tab switching in Ptyxis: <alt>1..9
            c if !shift && is_digit_1_to_9(c) => Action::Chord {
                mods: VirtMods::alt(),
                key: c,
            },
            // Zoom (+ is KEY_MINUS on Finnish ISO, - is KEY_SLASH, 0 is KEY_0) + Preferences
            KEY_MINUS | KEY_EQUAL | KEY_SLASH | KEY_0 | KEY_COMMA => Action::Chord {
                mods: VirtMods::ctrl(),
                key: code,
            },
            // Pass unmapped Cmd+Shift+<key> through as Ctrl+Shift+<key> so any
            // global GNOME shortcut works identically in terminals and GUI apps.
            _ if shift => Action::Chord {
                mods: VirtMods::ctrl().with_shift(self.phys_lshift, self.phys_rshift),
                key: code,
            },
            // Swallow unmapped unshifted Cmd+<key> in terminals so accidental Cmd+D never sends
            // Ctrl+D (EOF) and accidental Cmd+Z never suspends a foreground job.
            _ => Action::Swallow,
        }
    }

    fn resolve_ctrl(&self, app: AppKind, code: u16, shift: bool) -> Action {
        // In terminals and Emacs, physical Ctrl passes straight through untouched.
        if app.passthrough_ctrl() {
            return Action::Chord {
                mods: VirtMods::ctrl().with_shift(self.phys_lshift, self.phys_rshift),
                key: code,
            };
        }

        // macOS Cocoa / Emacs text editing in GUI apps (Firefox URL bar, text inputs, editors, etc.)
        match code {
            KEY_A => Action::Chord {
                mods: VirtMods::EMPTY.with_shift(self.phys_lshift, self.phys_rshift),
                key: KEY_HOME,
            },
            KEY_E => Action::Chord {
                mods: VirtMods::EMPTY.with_shift(self.phys_lshift, self.phys_rshift),
                key: KEY_END,
            },
            KEY_B => Action::Chord {
                mods: VirtMods::EMPTY.with_shift(self.phys_lshift, self.phys_rshift),
                key: KEY_LEFT,
            },
            KEY_F => Action::Chord {
                mods: VirtMods::EMPTY.with_shift(self.phys_lshift, self.phys_rshift),
                key: KEY_RIGHT,
            },
            KEY_P => Action::Chord {
                mods: VirtMods::EMPTY.with_shift(self.phys_lshift, self.phys_rshift),
                key: KEY_UP,
            },
            KEY_N => Action::Chord {
                mods: VirtMods::EMPTY.with_shift(self.phys_lshift, self.phys_rshift),
                key: KEY_DOWN,
            },
            KEY_D if !shift => Action::Chord {
                mods: VirtMods::EMPTY,
                key: KEY_DELETE,
            },
            KEY_H if !shift => Action::Chord {
                mods: VirtMods::EMPTY,
                key: KEY_BACKSPACE,
            },
            KEY_K if !shift => Action::Sequence(SEQ_KILL_TO_LINE_END),
            KEY_U if !shift => Action::Sequence(SEQ_KILL_TO_LINE_START),
            KEY_W if !shift => Action::Chord {
                mods: VirtMods::ctrl(),
                key: KEY_BACKSPACE,
            },
            // Other Ctrl combos (Ctrl+Tab, Ctrl+PageUp/Down, Ctrl+Space, etc.) pass through.
            _ => Action::Chord {
                mods: VirtMods::ctrl().with_shift(self.phys_lshift, self.phys_rshift),
                key: code,
            },
        }
    }

    fn resolve_option(&self, app: AppKind, code: u16, shift: bool) -> Action {
        // Mac Finnish Option special characters (available in both GUI and Terminal,
        // alongside untouched PC AltGr!).
        if let Some(action) = self.resolve_finnish_option_char(code, shift) {
            return action;
        }

        if app.is_terminal() {
            return match code {
                // Readline / Zsh / Fish word movement & deletion
                KEY_LEFT if !shift => Action::Chord {
                    mods: VirtMods::alt(),
                    key: KEY_B,
                },
                KEY_RIGHT if !shift => Action::Chord {
                    mods: VirtMods::alt(),
                    key: KEY_F,
                },
                KEY_BACKSPACE if !shift => Action::Chord {
                    mods: VirtMods::alt(),
                    key: KEY_BACKSPACE,
                },
                // Any other Option+<key> in terminal acts as real Linux Alt (Alt+d, Alt+., etc.)
                _ => Action::Chord {
                    mods: VirtMods::alt().with_shift(self.phys_lshift, self.phys_rshift),
                    key: code,
                },
            };
        }

        // GUI / Firefox / Emacs: macOS Option word navigation & deletion, plus real Linux Alt fallback.
        match code {
            KEY_LEFT => Action::Chord {
                mods: VirtMods::ctrl().with_shift(self.phys_lshift, self.phys_rshift),
                key: KEY_LEFT,
            },
            KEY_RIGHT => Action::Chord {
                mods: VirtMods::ctrl().with_shift(self.phys_lshift, self.phys_rshift),
                key: KEY_RIGHT,
            },
            KEY_BACKSPACE if !shift => Action::Chord {
                mods: VirtMods::ctrl(),
                key: KEY_BACKSPACE,
            },
            KEY_DELETE if !shift => Action::Chord {
                mods: VirtMods::ctrl(),
                key: KEY_DELETE,
            },
            // Real Linux Alt fallback (Alt+F4, Alt+Enter, Alt+F2, Alt+F10, app menus, etc.)
            _ => Action::Chord {
                mods: VirtMods::alt().with_shift(self.phys_lshift, self.phys_rshift),
                key: code,
            },
        }
    }

    /// Mac Finnish Option character layer mapped onto Finnish XKB (`fi`) AltGr positions.
    fn resolve_finnish_option_char(&self, code: u16, shift: bool) -> Option<Action> {
        let (mods, key) = match (code, shift) {
            (KEY_2, false) => (VirtMods::altgr(), KEY_2),     // @
            (KEY_3, false) => (VirtMods::altgr(), KEY_3),     // £
            (KEY_4, false) => (VirtMods::altgr(), KEY_4),     // $
            (KEY_E, false) => (VirtMods::altgr(), KEY_E),     // €
            (KEY_7, false) => (VirtMods::altgr(), KEY_102ND), // |
            (KEY_7, true) => (VirtMods::altgr(), KEY_MINUS),  // \ (Finnish <AE11>)
            (KEY_8, false) => (VirtMods::altgr(), KEY_8),     // [
            (KEY_9, false) => (VirtMods::altgr(), KEY_9),     // ]
            (KEY_8, true) => (VirtMods::altgr(), KEY_7),      // {
            (KEY_9, true) => (VirtMods::altgr(), KEY_0),      // }
            (KEY_RIGHTBRACE, false) => (VirtMods::altgr(), KEY_RIGHTBRACE), // ~ (dead tilde)
            (KEY_SLASH, false) => (VirtMods::altgr(), KEY_SLASH), // en dash
            (KEY_SLASH, true) => (VirtMods::altgr().with_any_shift(true), KEY_M), // em dash
            _ => return None,
        };
        Some(Action::Chord { mods, key })
    }
}

fn is_rektangel_key(code: u16) -> bool {
    matches!(
        code,
        KEY_LEFT
            | KEY_RIGHT
            | KEY_UP
            | KEY_DOWN
            | KEY_ENTER
            | KEY_SPACE
            | KEY_DOT
            | KEY_MINUS
            | KEY_SLASH
            | KEY_EQUAL
            | KEY_BACKSPACE
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    fn at(ms: u64) -> SystemTime {
        SystemTime::UNIX_EPOCH + Duration::from_millis(ms)
    }

    fn input(r: &mut Remapper, ms: u64, code: u16, value: i32) -> (Vec<KeyOut>, Option<TapAction>) {
        let source = if matches!(
            code,
            KEY_BOOKMARKS
                | KEY_SELECTIVE_SCREENSHOT
                | KEY_NOTIFICATION_CENTER
                | KEY_KEYBOARD
                | KEY_HANGUP_PHONE
                | KEY_LINK_PHONE
                | KEY_FN_F11
                | KEY_SWITCHVIDEOMODE
                | KEY_DISPLAYTOGGLE
                | KEY_FN_F7
        ) {
            InputSource::ThinkPadButtons
        } else {
            InputSource::Keyboard
        };
        r.handle_input(AppKind::Firefox, source, code, value, at(ms))
    }

    #[test]
    fn lock_on_second_press_with_either_fn_mode_or_a_mode_change() {
        for first in [KEY_F12, KEY_BOOKMARKS] {
            for second in [KEY_F12, KEY_BOOKMARKS] {
                let mut r = Remapper::new();
                assert_eq!(input(&mut r, 0, first, 1), (vec![], None));
                assert_eq!(input(&mut r, 30, first, 0), (vec![], None));
                assert_eq!(
                    input(&mut r, 180, second, 1),
                    (vec![], Some(TapAction::Lock))
                );
                assert_eq!(input(&mut r, 190, second, 2), (vec![], None));
                assert_eq!(input(&mut r, 210, second, 0), (vec![], None));
                assert_eq!(r.tap_window_left(at(211)), None);
                assert!(r.release_all().is_empty());
            }
        }
    }

    #[test]
    fn double_f9_or_print_starts_one_capture_without_replaying_print() {
        let keys = [
            KEY_F9,
            KEY_SYSRQ,
            KEY_SELECTIVE_SCREENSHOT,
            KEY_NOTIFICATION_CENTER,
        ];
        for first in keys {
            for second in keys {
                let mut r = Remapper::new();
                assert_eq!(input(&mut r, 0, first, 1), (vec![], None));
                assert_eq!(input(&mut r, 20, first, 2), (vec![], None));
                assert_eq!(input(&mut r, 40, first, 0), (vec![], None));
                assert_eq!(
                    input(&mut r, 200, second, 1),
                    (vec![], Some(TapAction::FreezeWatch))
                );
                assert_eq!(input(&mut r, 240, second, 0), (vec![], None));
                assert!(r.expire_tap(at(700)).is_empty());
                assert!(r.release_all().is_empty());
            }
        }
    }

    #[test]
    fn single_print_and_f9_are_replayed_and_shift_print_is_immediate() {
        for code in [KEY_SYSRQ, KEY_F9] {
            let mut r = Remapper::new();
            input(&mut r, 0, code, 1);
            input(&mut r, 40, code, 0);
            assert_eq!(
                r.expire_tap(at(350)),
                vec![KeyOut::press(code), KeyOut::release(code)]
            );
            input(&mut r, 400, KEY_LEFTSHIFT, 1);
            assert_eq!(
                input(&mut r, 420, code, 1),
                (vec![KeyOut::press(code)], None)
            );
        }
    }

    #[test]
    fn f9_and_f12_do_not_combine_into_a_shortcut() {
        for (first, second) in [(KEY_F9, KEY_F12), (KEY_F12, KEY_F9)] {
            let mut r = Remapper::new();
            input(&mut r, 0, first, 1);
            input(&mut r, 20, first, 0);
            assert_eq!(
                input(&mut r, 60, second, 1),
                (vec![KeyOut::press(first), KeyOut::release(first)], None)
            );
            input(&mut r, 80, second, 0);
            assert_eq!(
                r.expire_tap(at(500)),
                vec![KeyOut::press(second), KeyOut::release(second)]
            );
        }
    }

    #[test]
    fn double_f7_or_fn_f7_marks_screenwtf_without_replaying_f7() {
        let keys = [KEY_F7, KEY_SWITCHVIDEOMODE, KEY_DISPLAYTOGGLE, KEY_FN_F7];
        for first in keys {
            for second in keys {
                let mut r = Remapper::new();
                assert_eq!(input(&mut r, 0, first, 1), (vec![], None));
                assert_eq!(input(&mut r, 20, first, 2), (vec![], None));
                assert_eq!(input(&mut r, 40, first, 0), (vec![], None));
                assert_eq!(
                    input(&mut r, 200, second, 1),
                    (vec![], Some(TapAction::ScreenWtf))
                );
                assert_eq!(input(&mut r, 240, second, 0), (vec![], None));
                assert!(r.expire_tap(at(700)).is_empty());
                assert!(r.release_all().is_empty());
            }
        }
    }

    #[test]
    fn single_f7_is_replayed_and_modified_f7_is_immediate() {
        let mut r = Remapper::new();
        input(&mut r, 0, KEY_F7, 1);
        input(&mut r, 40, KEY_F7, 0);
        assert_eq!(
            r.expire_tap(at(350)),
            vec![KeyOut::press(KEY_F7), KeyOut::release(KEY_F7)]
        );

        // Next unrelated key replays a pending single F7 first.
        input(&mut r, 400, KEY_F7, 1);
        input(&mut r, 420, KEY_F7, 0);
        assert_eq!(
            input(&mut r, 450, KEY_A, 1),
            (
                vec![
                    KeyOut::press(KEY_F7),
                    KeyOut::release(KEY_F7),
                    KeyOut::press(KEY_A)
                ],
                None
            )
        );
        input(&mut r, 470, KEY_A, 0);

        // Shift+F7 goes through immediately.
        input(&mut r, 500, KEY_LEFTSHIFT, 1);
        assert_eq!(
            input(&mut r, 520, KEY_F7, 1),
            (vec![KeyOut::press(KEY_F7)], None)
        );
        input(&mut r, 540, KEY_F7, 0);
        input(&mut r, 560, KEY_LEFTSHIFT, 0);

        // Ctrl+Alt+F7 switches VT immediately without entering tap hold.
        input(&mut r, 600, KEY_LEFTCTRL, 1);
        input(&mut r, 610, KEY_LEFTMETA, 1);
        let (_, action) = input(&mut r, 620, KEY_F7, 1);
        assert_eq!(action, None);
        assert_eq!(r.take_vt_command(), Some(VtCommand::SwitchTo(7)));
    }

    #[test]
    fn double_f11_summons_pinned_window_without_replaying_f11() {
        let keys = [
            KEY_F11,
            KEY_KEYBOARD,
            KEY_HANGUP_PHONE,
            KEY_LINK_PHONE,
            KEY_FN_F11,
        ];
        for first in keys {
            for second in keys {
                let mut r = Remapper::new();
                assert_eq!(input(&mut r, 0, first, 1), (vec![], None));
                assert_eq!(input(&mut r, 20, first, 2), (vec![], None));
                assert_eq!(input(&mut r, 40, first, 0), (vec![], None));
                assert_eq!(
                    input(&mut r, 200, second, 1),
                    (vec![], Some(TapAction::SummonWindow))
                );
                assert_eq!(input(&mut r, 240, second, 0), (vec![], None));
                assert!(r.expire_tap(at(700)).is_empty());
                assert!(r.release_all().is_empty());
            }
        }
    }

    #[test]
    fn single_f11_is_replayed_and_modified_f11_is_immediate() {
        let mut r = Remapper::new();
        input(&mut r, 0, KEY_F11, 1);
        input(&mut r, 40, KEY_F11, 0);
        assert_eq!(
            r.expire_tap(at(350)),
            vec![KeyOut::press(KEY_F11), KeyOut::release(KEY_F11)]
        );

        // Shift+F11 goes through immediately.
        input(&mut r, 400, KEY_LEFTSHIFT, 1);
        assert_eq!(
            input(&mut r, 420, KEY_F11, 1),
            (vec![KeyOut::press(KEY_F11)], None)
        );
        input(&mut r, 440, KEY_F11, 0);
        input(&mut r, 450, KEY_LEFTSHIFT, 0);

        // Ctrl+Alt+F11 triggers VT 11 immediately without waiting for tap expiry.
        input(&mut r, 500, KEY_LEFTCTRL, 1);
        input(&mut r, 510, KEY_LEFTMETA, 1);
        assert!(input(&mut r, 520, KEY_F11, 1).1.is_none());
        assert_eq!(r.take_vt_command(), Some(VtCommand::SwitchTo(11)));
        input(&mut r, 540, KEY_F11, 0);
        input(&mut r, 550, KEY_LEFTMETA, 0);
        input(&mut r, 560, KEY_LEFTCTRL, 0);

        // Cmd+Ctrl+F in PyTTY still emits F11 immediately.
        r.handle_input(
            AppKind::Pytty,
            InputSource::Keyboard,
            KEY_LEFTALT,
            1,
            at(600),
        );
        r.handle_input(
            AppKind::Pytty,
            InputSource::Keyboard,
            KEY_LEFTCTRL,
            1,
            at(610),
        );
        assert_eq!(
            r.handle_input(AppKind::Pytty, InputSource::Keyboard, KEY_F, 1, at(620)),
            (
                vec![KeyOut::release(KEY_LEFTCTRL), KeyOut::press(KEY_F11)],
                None
            )
        );
    }

    #[test]
    fn f11_does_not_combine_with_f9_or_f12() {
        for (first, second) in [
            (KEY_F11, KEY_F9),
            (KEY_F9, KEY_F11),
            (KEY_F11, KEY_F12),
            (KEY_F12, KEY_F11),
        ] {
            let mut r = Remapper::new();
            input(&mut r, 0, first, 1);
            input(&mut r, 20, first, 0);
            assert_eq!(
                input(&mut r, 60, second, 1),
                (vec![KeyOut::press(first), KeyOut::release(first)], None)
            );
            input(&mut r, 80, second, 0);
            assert_eq!(
                r.expire_tap(at(500)),
                vec![KeyOut::press(second), KeyOut::release(second)]
            );
        }
    }

    #[test]
    fn single_f12_is_replayed_once_and_slow_taps_do_not_lock() {
        let mut r = Remapper::new();
        let tap = vec![KeyOut::press(KEY_F12), KeyOut::release(KEY_F12)];
        input(&mut r, 0, KEY_F12, 1);
        input(&mut r, 40, KEY_F12, 0);
        assert!(r.expire_tap(at(349)).is_empty());
        assert_eq!(input(&mut r, 350, KEY_F12, 1), (tap.clone(), None));
        input(&mut r, 410, KEY_F12, 0);
        assert_eq!(r.expire_tap(at(700)), tap);
        assert!(r.expire_tap(at(701)).is_empty());
    }

    #[test]
    fn holding_f12_requires_a_release_before_a_second_tap() {
        let mut r = Remapper::new();
        input(&mut r, 0, KEY_F12, 1);
        assert_eq!(input(&mut r, 10, KEY_F12, 1), (vec![], None));
        assert_eq!(input(&mut r, 220, KEY_F12, 2), (vec![], None));
        assert_eq!(r.expire_tap(at(350)), vec![KeyOut::press(KEY_F12)]);
        assert_eq!(
            input(&mut r, 500, KEY_F12, 2),
            (vec![KeyOut::repeat(KEY_F12)], None)
        );
        assert_eq!(
            input(&mut r, 510, KEY_F12, 0),
            (vec![KeyOut::release(KEY_F12)], None)
        );
    }

    #[test]
    fn intervening_key_flushes_f12_before_modifier_and_preserves_vt_chord() {
        let mut r = Remapper::new();
        input(&mut r, 0, KEY_F12, 1);
        input(&mut r, 20, KEY_F12, 0);
        assert_eq!(
            input(&mut r, 50, KEY_LEFTCTRL, 1),
            (
                vec![
                    KeyOut::press(KEY_F12),
                    KeyOut::release(KEY_F12),
                    KeyOut::press(KEY_LEFTCTRL)
                ],
                None
            )
        );
        input(&mut r, 70, KEY_LEFTMETA, 1);
        assert!(input(&mut r, 90, KEY_F12, 1).1.is_none());
        assert_eq!(r.take_vt_command(), Some(VtCommand::SwitchTo(12)));
        assert_eq!(r.tap_window_left(at(100)), None);
    }

    #[test]
    fn passive_buttons_are_never_replayed_and_other_buttons_cancel_the_tap() {
        let mut r = Remapper::new();
        input(&mut r, 0, KEY_BOOKMARKS, 1);
        input(&mut r, 1, KEY_BOOKMARKS, 0);
        for value in [1, 0] {
            assert_eq!(
                r.handle_input(
                    AppKind::Gui,
                    InputSource::ThinkPadButtons,
                    115,
                    value,
                    at(20)
                ),
                (vec![], None)
            );
        }
        assert_eq!(input(&mut r, 60, KEY_BOOKMARKS, 1), (vec![], None));
        assert!(r.expire_tap(at(500)).is_empty());
        assert_eq!(
            r.handle_input(
                AppKind::Gui,
                InputSource::Keyboard,
                KEY_BOOKMARKS,
                1,
                at(550)
            ),
            (vec![KeyOut::press(KEY_BOOKMARKS)], None)
        );
    }

    fn pressed_pairs(events: &[KeyOut]) -> Vec<(u16, i32)> {
        events.iter().map(|e| (e.code, e.value)).collect()
    }

    #[test]
    fn firefox_ctrl_a_and_ctrl_e_move_to_line_edges_while_cmd_a_selects_all() {
        let mut r = Remapper::new();

        // Ctrl+A in Firefox -> Home (NOT Ctrl+A)
        let _ = r.handle_key(AppKind::Firefox, KEY_LEFTCTRL, 1);
        let down = r.handle_key(AppKind::Firefox, KEY_A, 1);
        assert_eq!(pressed_pairs(&down), vec![(KEY_LEFTCTRL, 0), (KEY_HOME, 1)]);
        let up = r.handle_key(AppKind::Firefox, KEY_A, 0);
        assert_eq!(pressed_pairs(&up), vec![(KEY_HOME, 0), (KEY_LEFTCTRL, 1)]);

        // Ctrl+E in Firefox -> End
        let down = r.handle_key(AppKind::Firefox, KEY_E, 1);
        assert_eq!(pressed_pairs(&down), vec![(KEY_LEFTCTRL, 0), (KEY_END, 1)]);
        let _ = r.handle_key(AppKind::Firefox, KEY_E, 0);
        let _ = r.handle_key(AppKind::Firefox, KEY_LEFTCTRL, 0);

        // Cmd+A (LeftAlt+A) in Firefox -> Ctrl+A (Select All)
        let cmd_down = r.handle_key(AppKind::Firefox, KEY_LEFTALT, 1);
        assert_eq!(pressed_pairs(&cmd_down), vec![(KEY_LEFTCTRL, 1)]);
        let a_down = r.handle_key(AppKind::Firefox, KEY_A, 1);
        assert_eq!(pressed_pairs(&a_down), vec![(KEY_A, 1)]);
        let a_up = r.handle_key(AppKind::Firefox, KEY_A, 0);
        assert_eq!(pressed_pairs(&a_up), vec![(KEY_A, 0)]);
        let cmd_up = r.handle_key(AppKind::Firefox, KEY_LEFTALT, 0);
        assert_eq!(pressed_pairs(&cmd_up), vec![(KEY_LEFTCTRL, 0)]);
    }

    #[test]
    fn terminal_cmd_v_pastes_with_ctrl_shift_v_while_ctrl_a_e_c_stay_native() {
        let mut r = Remapper::new();

        // Cmd+V in Terminal -> Ctrl+Shift+V
        let _ = r.handle_key(AppKind::Terminal, KEY_LEFTALT, 1);
        let v_down = r.handle_key(AppKind::Terminal, KEY_V, 1);
        assert_eq!(pressed_pairs(&v_down), vec![(KEY_LEFTSHIFT, 1), (KEY_V, 1)]);
        let v_up = r.handle_key(AppKind::Terminal, KEY_V, 0);
        assert_eq!(pressed_pairs(&v_up), vec![(KEY_V, 0), (KEY_LEFTSHIFT, 0)]);
        let _ = r.handle_key(AppKind::Terminal, KEY_LEFTALT, 0);

        // Ctrl+C in Terminal -> raw Ctrl+C (SIGINT)
        let c_mod = r.handle_key(AppKind::Terminal, KEY_LEFTCTRL, 1);
        assert_eq!(pressed_pairs(&c_mod), vec![(KEY_LEFTCTRL, 1)]);
        let c_down = r.handle_key(AppKind::Terminal, KEY_C, 1);
        assert_eq!(pressed_pairs(&c_down), vec![(KEY_C, 1)]);
        let _ = r.handle_key(AppKind::Terminal, KEY_C, 0);

        // Ctrl+A in Terminal -> raw Ctrl+A (readline beginning-of-line)
        let a_down = r.handle_key(AppKind::Terminal, KEY_A, 1);
        assert_eq!(pressed_pairs(&a_down), vec![(KEY_A, 1)]);
        let _ = r.handle_key(AppKind::Terminal, KEY_A, 0);
        let _ = r.handle_key(AppKind::Terminal, KEY_LEFTCTRL, 0);
    }

    #[test]
    fn terminal_swallows_unmapped_cmd_d_to_prevent_accidental_eof() {
        let mut r = Remapper::new();
        let _ = r.handle_key(AppKind::Terminal, KEY_LEFTALT, 1);
        let d_down = r.handle_key(AppKind::Terminal, KEY_D, 1);
        assert!(d_down.is_empty());
        let d_up = r.handle_key(AppKind::Terminal, KEY_D, 0);
        assert!(d_up.is_empty());
        let _ = r.handle_key(AppKind::Terminal, KEY_LEFTALT, 0);
    }

    #[test]
    fn fast_typing_releasing_cmd_before_v_never_sticks_keys() {
        let mut r = Remapper::new();
        let _ = r.handle_key(AppKind::Terminal, KEY_LEFTALT, 1);
        let _ = r.handle_key(AppKind::Terminal, KEY_V, 1);
        // Release Cmd BEFORE releasing V
        let cmd_up = r.handle_key(AppKind::Terminal, KEY_LEFTALT, 0);
        assert_eq!(
            pressed_pairs(&cmd_up),
            vec![(KEY_LEFTCTRL, 0), (KEY_LEFTSHIFT, 0)]
        );
        let v_up = r.handle_key(AppKind::Terminal, KEY_V, 0);
        assert_eq!(pressed_pairs(&v_up), vec![(KEY_V, 0)]);
        assert_eq!(r.virt, VirtMods::EMPTY);
    }

    #[test]
    fn cmd_tab_holds_alt_until_cmd_is_released() {
        let mut r = Remapper::new();
        let _ = r.handle_key(AppKind::Gui, KEY_LEFTALT, 1);
        let tab1 = r.handle_key(AppKind::Gui, KEY_TAB, 1);
        assert_eq!(
            pressed_pairs(&tab1),
            vec![(KEY_LEFTCTRL, 0), (KEY_LEFTALT, 1), (KEY_TAB, 1)]
        );
        let tab1_up = r.handle_key(AppKind::Gui, KEY_TAB, 0);
        assert_eq!(pressed_pairs(&tab1_up), vec![(KEY_TAB, 0)]);
        // Alt is STILL held!
        assert!(r.virt.lalt);

        // Second Tab press keeps Alt held
        let tab2 = r.handle_key(AppKind::Gui, KEY_TAB, 1);
        assert_eq!(pressed_pairs(&tab2), vec![(KEY_TAB, 1)]);
        let _ = r.handle_key(AppKind::Gui, KEY_TAB, 0);
        assert!(r.virt.lalt);

        // Releasing physical LeftAlt releases virtual Alt
        let cmd_up = r.handle_key(AppKind::Gui, KEY_LEFTALT, 0);
        assert_eq!(pressed_pairs(&cmd_up), vec![(KEY_LEFTALT, 0)]);
        assert_eq!(r.virt, VirtMods::EMPTY);
    }

    #[test]
    fn finnish_option_special_characters_work_without_stray_shift() {
        let mut r = Remapper::new();
        // Option+2 -> AltGr+2 (@)
        let opt_down = r.handle_key(AppKind::Gui, KEY_LEFTMETA, 1);
        assert!(opt_down.is_empty()); // Bare Option never triggers Overview or Alt menu
        let at_down = r.handle_key(AppKind::Gui, KEY_2, 1);
        assert_eq!(pressed_pairs(&at_down), vec![(KEY_RIGHTALT, 1), (KEY_2, 1)]);
        let at_up = r.handle_key(AppKind::Gui, KEY_2, 0);
        assert_eq!(pressed_pairs(&at_up), vec![(KEY_2, 0), (KEY_RIGHTALT, 0)]);

        // Option+Shift+7 -> AltGr+MINUS (\, WITHOUT Shift!)
        let _ = r.handle_key(AppKind::Gui, KEY_LEFTSHIFT, 1);
        let bs_down = r.handle_key(AppKind::Gui, KEY_7, 1);
        assert_eq!(
            pressed_pairs(&bs_down),
            vec![(KEY_LEFTSHIFT, 0), (KEY_RIGHTALT, 1), (KEY_MINUS, 1)]
        );
        let bs_up = r.handle_key(AppKind::Gui, KEY_7, 0);
        assert_eq!(
            pressed_pairs(&bs_up),
            vec![(KEY_MINUS, 0), (KEY_RIGHTALT, 0), (KEY_LEFTSHIFT, 1)]
        );
        let _ = r.handle_key(AppKind::Gui, KEY_LEFTSHIFT, 0);
        let _ = r.handle_key(AppKind::Gui, KEY_LEFTMETA, 0);
        assert_eq!(r.virt, VirtMods::EMPTY);
    }

    #[test]
    fn option_fallback_acts_as_real_linux_alt() {
        let mut r = Remapper::new();
        let _ = r.handle_key(AppKind::Gui, KEY_LEFTMETA, 1);
        let f4_down = r.handle_key(AppKind::Gui, KEY_F4, 1);
        assert_eq!(pressed_pairs(&f4_down), vec![(KEY_LEFTALT, 1), (KEY_F4, 1)]);
        let f4_up = r.handle_key(AppKind::Gui, KEY_F4, 0);
        assert_eq!(pressed_pairs(&f4_up), vec![(KEY_F4, 0), (KEY_LEFTALT, 0)]);
        let _ = r.handle_key(AppKind::Gui, KEY_LEFTMETA, 0);
    }

    #[test]
    fn copilot_key_becomes_real_super() {
        let mut r = Remapper::new();
        let _ = r.handle_key(AppKind::Gui, KEY_LEFTMETA, 1);
        let _ = r.handle_key(AppKind::Gui, KEY_LEFTSHIFT, 1);
        let f23_down = r.handle_key(AppKind::Gui, KEY_F23, 1);
        assert_eq!(
            pressed_pairs(&f23_down),
            vec![(KEY_LEFTSHIFT, 0), (KEY_LEFTMETA, 1)]
        );
        let _ = r.handle_key(AppKind::Gui, KEY_F23, 0);
        let _ = r.handle_key(AppKind::Gui, KEY_LEFTSHIFT, 0);
        let meta_up = r.handle_key(AppKind::Gui, KEY_LEFTMETA, 0);
        assert_eq!(pressed_pairs(&meta_up), vec![(KEY_LEFTMETA, 0)]);
        assert_eq!(r.virt, VirtMods::EMPTY);
    }

    #[test]
    fn firefox_cmd_digits_use_alt_while_chrome_uses_ctrl() {
        let mut r = Remapper::new();
        let _ = r.handle_key(AppKind::Firefox, KEY_LEFTALT, 1);
        let ff = r.handle_key(AppKind::Firefox, KEY_3, 1);
        assert_eq!(
            pressed_pairs(&ff),
            vec![(KEY_LEFTCTRL, 0), (KEY_LEFTALT, 1), (KEY_3, 1)]
        );
        let _ = r.handle_key(AppKind::Firefox, KEY_3, 0);

        let chrome = r.handle_key(AppKind::Gui, KEY_3, 1);
        assert_eq!(pressed_pairs(&chrome), vec![(KEY_3, 1)]);
        let _ = r.handle_key(AppKind::Gui, KEY_3, 0);
        let _ = r.handle_key(AppKind::Gui, KEY_LEFTALT, 0);
    }

    #[test]
    fn firefox_cmd_shift_m_opens_profiles_menu_while_gui_keeps_ctrl_shift_m() {
        let mut r = Remapper::new();
        let _ = r.handle_key(AppKind::Firefox, KEY_LEFTALT, 1);
        let _ = r.handle_key(AppKind::Firefox, KEY_LEFTSHIFT, 1);

        let ff_down = r.handle_key(AppKind::Firefox, KEY_M, 1);
        assert_eq!(
            pressed_pairs(&ff_down),
            vec![
                (KEY_LEFTCTRL, 0),
                (KEY_LEFTSHIFT, 0),
                (KEY_LEFTALT, 1),
                (KEY_P, 1),
            ]
        );
        let ff_up = r.handle_key(AppKind::Firefox, KEY_M, 0);
        assert_eq!(
            pressed_pairs(&ff_up),
            vec![
                (KEY_P, 0),
                (KEY_LEFTALT, 0),
                (KEY_LEFTCTRL, 1),
                (KEY_LEFTSHIFT, 1),
            ]
        );

        // Non-Firefox GUI apps keep Ctrl+Shift+M untouched (e.g. Chrome profile switcher).
        let chrome_down = r.handle_key(AppKind::Gui, KEY_M, 1);
        assert_eq!(pressed_pairs(&chrome_down), vec![(KEY_M, 1)]);
        let _ = r.handle_key(AppKind::Gui, KEY_M, 0);

        let _ = r.handle_key(AppKind::Gui, KEY_LEFTSHIFT, 0);
        let _ = r.handle_key(AppKind::Gui, KEY_LEFTALT, 0);
        assert_eq!(r.virt, VirtMods::EMPTY);
    }

    #[test]
    fn ctrl_k_and_cmd_backspace_emit_line_kill_sequences() {
        let mut r = Remapper::new();
        let _ = r.handle_key(AppKind::Firefox, KEY_LEFTCTRL, 1);
        let k = r.handle_key(AppKind::Firefox, KEY_K, 1);
        assert_eq!(
            pressed_pairs(&k),
            vec![
                (KEY_LEFTCTRL, 0),
                (KEY_LEFTSHIFT, 1),
                (KEY_END, 1),
                (KEY_END, 0),
                (KEY_LEFTSHIFT, 0),
                (KEY_BACKSPACE, 1),
                (KEY_BACKSPACE, 0),
                (KEY_LEFTCTRL, 1),
            ]
        );
        let _ = r.handle_key(AppKind::Firefox, KEY_K, 0);
        let _ = r.handle_key(AppKind::Firefox, KEY_LEFTCTRL, 0);
    }

    #[test]
    fn pytty_cmd_d_and_cmd_shift_d_split_right_and_down() {
        let mut r = Remapper::new();
        let _ = r.handle_key(AppKind::Pytty, KEY_LEFTALT, 1);

        // Cmd+D -> Super+D (Split Right)
        let d_down = r.handle_key(AppKind::Pytty, KEY_D, 1);
        assert_eq!(
            pressed_pairs(&d_down),
            vec![(KEY_LEFTCTRL, 0), (KEY_LEFTMETA, 1), (KEY_D, 1)]
        );
        let d_up = r.handle_key(AppKind::Pytty, KEY_D, 0);
        assert_eq!(
            pressed_pairs(&d_up),
            vec![(KEY_D, 0), (KEY_LEFTMETA, 0), (KEY_LEFTCTRL, 1)]
        );

        // Cmd+Shift+D -> Super+Shift+D (Split Down)
        let _ = r.handle_key(AppKind::Pytty, KEY_LEFTSHIFT, 1);
        let sd_down = r.handle_key(AppKind::Pytty, KEY_D, 1);
        assert_eq!(
            pressed_pairs(&sd_down),
            vec![(KEY_LEFTCTRL, 0), (KEY_LEFTMETA, 1), (KEY_D, 1)]
        );
        let sd_up = r.handle_key(AppKind::Pytty, KEY_D, 0);
        assert_eq!(
            pressed_pairs(&sd_up),
            vec![(KEY_D, 0), (KEY_LEFTMETA, 0), (KEY_LEFTCTRL, 1)]
        );
        let _ = r.handle_key(AppKind::Pytty, KEY_LEFTSHIFT, 0);
        let _ = r.handle_key(AppKind::Pytty, KEY_LEFTALT, 0);
        assert_eq!(r.virt, VirtMods::EMPTY);
    }

    #[test]
    fn pytty_iterm2_pane_tab_and_utility_shortcuts() {
        let mut r = Remapper::new();

        // Cmd+K -> Ctrl+Shift+K (ClearScrollback, not Ctrl+L)
        let _ = r.handle_key(AppKind::Pytty, KEY_LEFTALT, 1);
        let k_down = r.handle_key(AppKind::Pytty, KEY_K, 1);
        assert_eq!(pressed_pairs(&k_down), vec![(KEY_LEFTSHIFT, 1), (KEY_K, 1)]);
        let _ = r.handle_key(AppKind::Pytty, KEY_K, 0);

        // Cmd+Right -> Ctrl+PageDown (NextTab)
        let right_down = r.handle_key(AppKind::Pytty, KEY_RIGHT, 1);
        assert_eq!(pressed_pairs(&right_down), vec![(KEY_PAGEDOWN, 1)]);
        let _ = r.handle_key(AppKind::Pytty, KEY_RIGHT, 0);

        // Cmd+G -> F3 (FindNext)
        let g_down = r.handle_key(AppKind::Pytty, KEY_G, 1);
        assert_eq!(pressed_pairs(&g_down), vec![(KEY_LEFTCTRL, 0), (KEY_F3, 1)]);
        let _ = r.handle_key(AppKind::Pytty, KEY_G, 0);

        // Cmd+Shift+T -> Super+Shift+T (NewTabAtStart)
        let _ = r.handle_key(AppKind::Pytty, KEY_LEFTSHIFT, 1);
        let tab_down = r.handle_key(AppKind::Pytty, KEY_T, 1);
        assert_eq!(
            pressed_pairs(&tab_down),
            vec![(KEY_LEFTCTRL, 0), (KEY_LEFTMETA, 1), (KEY_T, 1)]
        );
        let _ = r.handle_key(AppKind::Pytty, KEY_T, 0);

        // Cmd+Shift+, -> Ctrl+Shift+, (ReloadConfig)
        let reload_down = r.handle_key(AppKind::Pytty, KEY_COMMA, 1);
        assert_eq!(pressed_pairs(&reload_down), vec![(KEY_COMMA, 1)]);
        let _ = r.handle_key(AppKind::Pytty, KEY_COMMA, 0);

        // Cmd+Shift+I -> Ctrl+Shift+I (BroadcastToggle)
        let bc_down = r.handle_key(AppKind::Pytty, KEY_I, 1);
        assert_eq!(pressed_pairs(&bc_down), vec![(KEY_I, 1)]);
        let _ = r.handle_key(AppKind::Pytty, KEY_I, 0);

        // Cmd+Shift+C -> Ctrl+Shift+L (CopyLastCommand)
        let copy_last = r.handle_key(AppKind::Pytty, KEY_C, 1);
        assert_eq!(pressed_pairs(&copy_last), vec![(KEY_L, 1)]);
        let _ = r.handle_key(AppKind::Pytty, KEY_C, 0);
        let _ = r.handle_key(AppKind::Pytty, KEY_LEFTSHIFT, 0);

        // Cmd+Opt+Left -> Ctrl+Shift+Super+Left (FocusPane Left)
        let _ = r.handle_key(AppKind::Pytty, KEY_LEFTMETA, 1);
        let focus_down = r.handle_key(AppKind::Pytty, KEY_LEFT, 1);
        assert_eq!(
            pressed_pairs(&focus_down),
            vec![(KEY_LEFTMETA, 1), (KEY_LEFTSHIFT, 1), (KEY_LEFT, 1)]
        );
        let _ = r.handle_key(AppKind::Pytty, KEY_LEFT, 0);

        // Cmd+Opt+9 (Finnish Cmd+]) -> Ctrl+Alt+9 (FocusNextPane)
        let next_pane = r.handle_key(AppKind::Pytty, KEY_9, 1);
        assert_eq!(
            pressed_pairs(&next_pane),
            vec![(KEY_LEFTALT, 1), (KEY_9, 1)]
        );
        let _ = r.handle_key(AppKind::Pytty, KEY_9, 0);
        let _ = r.handle_key(AppKind::Pytty, KEY_LEFTMETA, 0);

        // Cmd+Ctrl+Right -> Ctrl+Super+Right (ResizePane Right)
        let _ = r.handle_key(AppKind::Pytty, KEY_LEFTCTRL, 1);
        let resize = r.handle_key(AppKind::Pytty, KEY_RIGHT, 1);
        assert_eq!(
            pressed_pairs(&resize),
            vec![(KEY_LEFTMETA, 1), (KEY_RIGHT, 1)]
        );
        let _ = r.handle_key(AppKind::Pytty, KEY_RIGHT, 0);
        let _ = r.handle_key(AppKind::Pytty, KEY_LEFTCTRL, 0);

        // Unmapped Cmd+Z and Cmd+X stay safely swallowed
        assert!(r.handle_key(AppKind::Pytty, KEY_Z, 1).is_empty());
        let _ = r.handle_key(AppKind::Pytty, KEY_Z, 0);
        assert!(r.handle_key(AppKind::Pytty, KEY_X, 1).is_empty());
        let _ = r.handle_key(AppKind::Pytty, KEY_X, 0);

        let _ = r.handle_key(AppKind::Pytty, KEY_LEFTALT, 0);
        assert_eq!(r.virt, VirtMods::EMPTY);

        // Physical Ctrl+D still passes straight through to the shell
        let _ = r.handle_key(AppKind::Pytty, KEY_LEFTCTRL, 1);
        let ctrl_d = r.handle_key(AppKind::Pytty, KEY_D, 1);
        assert_eq!(pressed_pairs(&ctrl_d), vec![(KEY_D, 1)]);
        let _ = r.handle_key(AppKind::Pytty, KEY_D, 0);
        let _ = r.handle_key(AppKind::Pytty, KEY_LEFTCTRL, 0);
        assert_eq!(r.virt, VirtMods::EMPTY);
    }

    #[test]
    fn unmapped_cmd_shift_chords_emit_ctrl_shift_globally_including_terminals() {
        for app in [
            AppKind::Gui,
            AppKind::Firefox,
            AppKind::Terminal,
            AppKind::Pytty,
        ] {
            for key in [KEY_1, KEY_2, KEY_R] {
                let mut r = Remapper::new();
                let _ = r.handle_key(app, KEY_LEFTALT, 1);
                let _ = r.handle_key(app, KEY_LEFTSHIFT, 1);
                let down = r.handle_key(app, key, 1);
                assert_eq!(pressed_pairs(&down), vec![(key, 1)]);
                assert!(r.virt.lctrl && r.virt.lshift);
                let up = r.handle_key(app, key, 0);
                assert_eq!(pressed_pairs(&up), vec![(key, 0)]);
                let _ = r.handle_key(app, KEY_LEFTSHIFT, 0);
                let _ = r.handle_key(app, KEY_LEFTALT, 0);
                assert_eq!(r.virt, VirtMods::EMPTY);
            }
        }
    }

    #[test]
    fn cmd_shift_v_emits_ctrl_alt_v_globally_for_leike() {
        for app in [
            AppKind::Gui,
            AppKind::Firefox,
            AppKind::Terminal,
            AppKind::Pytty,
            AppKind::Emacs,
        ] {
            let mut r = Remapper::new();
            let _ = r.handle_key(app, KEY_LEFTALT, 1);
            let _ = r.handle_key(app, KEY_LEFTSHIFT, 1);
            let down = r.handle_key(app, KEY_V, 1);
            assert_eq!(
                pressed_pairs(&down),
                vec![(KEY_LEFTSHIFT, 0), (KEY_LEFTALT, 1), (KEY_V, 1)]
            );
            assert!(r.virt.lctrl && r.virt.lalt && !r.virt.lshift);
            let up = r.handle_key(app, KEY_V, 0);
            assert_eq!(
                pressed_pairs(&up),
                vec![(KEY_V, 0), (KEY_LEFTALT, 0), (KEY_LEFTSHIFT, 1)]
            );
            assert!(r.virt.lctrl && !r.virt.lalt && r.virt.lshift);
            let _ = r.handle_key(app, KEY_LEFTSHIFT, 0);
            let _ = r.handle_key(app, KEY_LEFTALT, 0);
            assert_eq!(r.virt, VirtMods::EMPTY);
        }
    }

    #[test]
    fn physical_capslock_is_swallowed_and_shift_cmd_triggers_rektangel_hyper() {
        let mut r = Remapper::new();
        assert!(r.handle_key(AppKind::Gui, KEY_CAPSLOCK, 1).is_empty());
        assert!(r.handle_key(AppKind::Gui, KEY_CAPSLOCK, 0).is_empty());
        assert_eq!(r.virt, VirtMods::EMPTY);

        for app in [AppKind::Gui, AppKind::Pytty, AppKind::Terminal] {
            for key in [KEY_LEFT, KEY_RIGHT, KEY_UP, KEY_DOWN, KEY_ENTER, KEY_SPACE] {
                let _ = r.handle_key(app, KEY_LEFTSHIFT, 1);
                let _ = r.handle_key(app, KEY_LEFTALT, 1);
                let down = r.handle_key(app, key, 1);
                assert_eq!(
                    pressed_pairs(&down),
                    vec![
                        (KEY_LEFTCTRL, 0),
                        (KEY_LEFTSHIFT, 0),
                        (KEY_CAPSLOCK, 1),
                        (key, 1),
                    ]
                );
                let up = r.handle_key(app, key, 0);
                assert_eq!(
                    pressed_pairs(&up),
                    vec![
                        (key, 0),
                        (KEY_CAPSLOCK, 0),
                        (KEY_LEFTCTRL, 1),
                        (KEY_LEFTSHIFT, 1),
                    ]
                );
                let _ = r.handle_key(app, KEY_LEFTALT, 0);
                let _ = r.handle_key(app, KEY_LEFTSHIFT, 0);
                assert_eq!(r.virt, VirtMods::EMPTY);
            }
        }

        // Shift + Cmd + Finnish corner block (Å / ¨ / Ä / ') -> <Hyper><Shift>Arrows.
        for app in [AppKind::Gui, AppKind::Pytty, AppKind::Terminal] {
            for (key, arrow) in [
                (KEY_LEFTBRACE, KEY_LEFT),
                (KEY_RIGHTBRACE, KEY_UP),
                (KEY_APOSTROPHE, KEY_DOWN),
                (KEY_BACKSLASH, KEY_RIGHT),
            ] {
                let _ = r.handle_key(app, KEY_LEFTSHIFT, 1);
                let _ = r.handle_key(app, KEY_LEFTALT, 1);
                let down = r.handle_key(app, key, 1);
                assert_eq!(
                    pressed_pairs(&down),
                    vec![(KEY_LEFTCTRL, 0), (KEY_CAPSLOCK, 1), (arrow, 1)]
                );
                assert!(r.virt.capslock && r.virt.lshift && !r.virt.lctrl);
                let up = r.handle_key(app, key, 0);
                assert_eq!(
                    pressed_pairs(&up),
                    vec![(arrow, 0), (KEY_CAPSLOCK, 0), (KEY_LEFTCTRL, 1)]
                );
                let _ = r.handle_key(app, KEY_LEFTALT, 0);
                let _ = r.handle_key(app, KEY_LEFTSHIFT, 0);
                assert_eq!(r.virt, VirtMods::EMPTY);
            }
        }

        // Ctrl + Shift + Cmd + Arrow emits <Hyper><Shift> for Rektangel quarter tiling.
        let _ = r.handle_key(AppKind::Gui, KEY_LEFTCTRL, 1);
        let _ = r.handle_key(AppKind::Gui, KEY_LEFTSHIFT, 1);
        let _ = r.handle_key(AppKind::Gui, KEY_LEFTALT, 1);
        let quarter_down = r.handle_key(AppKind::Gui, KEY_LEFT, 1);
        assert_eq!(
            pressed_pairs(&quarter_down),
            vec![(KEY_LEFTCTRL, 0), (KEY_CAPSLOCK, 1), (KEY_LEFT, 1)]
        );
        assert!(r.virt.capslock && r.virt.lshift && !r.virt.lctrl);
        let _ = r.handle_key(AppKind::Gui, KEY_LEFT, 0);
        let _ = r.handle_key(AppKind::Gui, KEY_LEFTALT, 0);
        let _ = r.handle_key(AppKind::Gui, KEY_LEFTSHIFT, 0);
        let _ = r.handle_key(AppKind::Gui, KEY_LEFTCTRL, 0);
        assert_eq!(r.virt, VirtMods::EMPTY);

        // Cmd+Shift+3 -> Shift+Print, Cmd+Shift+4 -> Print (no longer shadowed by Rektangel).
        let _ = r.handle_key(AppKind::Gui, KEY_LEFTALT, 1);
        let _ = r.handle_key(AppKind::Gui, KEY_LEFTSHIFT, 1);
        let ss_full = r.handle_key(AppKind::Gui, KEY_3, 1);
        assert_eq!(
            pressed_pairs(&ss_full),
            vec![(KEY_LEFTCTRL, 0), (KEY_SYSRQ, 1)]
        );
        assert!(r.virt.lshift && !r.virt.lctrl && !r.virt.capslock);
        let _ = r.handle_key(AppKind::Gui, KEY_3, 0);

        let ss_ui = r.handle_key(AppKind::Gui, KEY_4, 1);
        assert_eq!(
            pressed_pairs(&ss_ui),
            vec![(KEY_LEFTCTRL, 0), (KEY_LEFTSHIFT, 0), (KEY_SYSRQ, 1)]
        );
        assert_eq!(r.virt, VirtMods::EMPTY);
        let _ = r.handle_key(AppKind::Gui, KEY_4, 0);
        let _ = r.handle_key(AppKind::Gui, KEY_LEFTSHIFT, 0);
        let _ = r.handle_key(AppKind::Gui, KEY_LEFTALT, 0);
        assert_eq!(r.virt, VirtMods::EMPTY);

        // Ctrl+Opt+F1 still triggers VT switching.
        let _ = r.handle_key(AppKind::Gui, KEY_LEFTCTRL, 1);
        let _ = r.handle_key(AppKind::Gui, KEY_LEFTMETA, 1);
        let _ = r.handle_key(AppKind::Gui, KEY_F1, 1);
        assert_eq!(r.take_vt_command(), Some(VtCommand::SwitchTo(1)));
        let _ = r.handle_key(AppKind::Gui, KEY_F1, 0);
        let _ = r.handle_key(AppKind::Gui, KEY_LEFTMETA, 0);
        let _ = r.handle_key(AppKind::Gui, KEY_LEFTCTRL, 0);
        assert_eq!(r.virt, VirtMods::EMPTY);
    }

    #[test]
    fn cmd_space_emits_ctrl_alt_space_globally_for_petlauncher() {
        for app in [
            AppKind::Gui,
            AppKind::Firefox,
            AppKind::Terminal,
            AppKind::Pytty,
            AppKind::Emacs,
        ] {
            let mut r = Remapper::new();
            let _ = r.handle_key(app, KEY_LEFTALT, 1);
            assert!(r.virt.lctrl);

            let down = r.handle_key(app, KEY_SPACE, 1);
            assert_eq!(pressed_pairs(&down), vec![(KEY_LEFTALT, 1), (KEY_SPACE, 1)]);
            assert!(r.virt.lctrl && r.virt.lalt);

            let up = r.handle_key(app, KEY_SPACE, 0);
            assert_eq!(pressed_pairs(&up), vec![(KEY_SPACE, 0), (KEY_LEFTALT, 0)]);
            assert!(r.virt.lctrl && !r.virt.lalt);

            let _ = r.handle_key(app, KEY_LEFTALT, 0);
            assert_eq!(r.virt, VirtMods::EMPTY);

            // Releasing Cmd before Space releases Ctrl+Alt together cleanly.
            let _ = r.handle_key(app, KEY_LEFTALT, 1);
            let _ = r.handle_key(app, KEY_SPACE, 1);
            let cmd_up = r.handle_key(app, KEY_LEFTALT, 0);
            assert_eq!(
                pressed_pairs(&cmd_up),
                vec![(KEY_LEFTCTRL, 0), (KEY_LEFTALT, 0)]
            );
            let space_up = r.handle_key(app, KEY_SPACE, 0);
            assert_eq!(pressed_pairs(&space_up), vec![(KEY_SPACE, 0)]);
            assert_eq!(r.virt, VirtMods::EMPTY);
        }
    }

    #[test]
    fn ctrl_left_right_switches_vt_globally_and_releases_virtual_ctrl() {
        for app in [
            AppKind::Gui,
            AppKind::Firefox,
            AppKind::Terminal,
            AppKind::Pytty,
            AppKind::Emacs,
        ] {
            let mut r = Remapper::new();
            let _ = r.handle_key(app, KEY_LEFTCTRL, 1);

            let right_down = r.handle_key(app, KEY_RIGHT, 1);
            assert_eq!(r.take_vt_command(), Some(VtCommand::Next));
            assert_eq!(pressed_pairs(&right_down), vec![(KEY_LEFTCTRL, 0)]);
            assert_eq!(r.virt, VirtMods::EMPTY);

            let right_up = r.handle_key(app, KEY_RIGHT, 0);
            assert!(right_up.is_empty());

            // Repeating with Ctrl still held should trigger again.
            let left_down = r.handle_key(app, KEY_LEFT, 1);
            assert_eq!(r.take_vt_command(), Some(VtCommand::Previous));
            assert!(left_down.is_empty());
            let _ = r.handle_key(app, KEY_LEFT, 0);

            let ctrl_up = r.handle_key(app, KEY_LEFTCTRL, 0);
            assert!(ctrl_up.is_empty());
            assert_eq!(r.virt, VirtMods::EMPTY);
        }
    }

    #[test]
    fn ctrl_alt_f_keys_jump_directly_to_vt_even_in_pytty() {
        for app in [AppKind::Gui, AppKind::Pytty, AppKind::Terminal] {
            let mut r = Remapper::new();
            let _ = r.handle_key(app, KEY_LEFTCTRL, 1);
            let _ = r.handle_key(app, KEY_LEFTMETA, 1); // physical Alt keycap

            let f1 = r.handle_key(app, KEY_F1, 1);
            assert_eq!(r.take_vt_command(), Some(VtCommand::SwitchTo(1)));
            assert_eq!(pressed_pairs(&f1), vec![(KEY_LEFTCTRL, 0)]);
            let _ = r.handle_key(app, KEY_F1, 0);

            let f3 = r.handle_key(app, KEY_F3, 1);
            assert_eq!(r.take_vt_command(), Some(VtCommand::SwitchTo(3)));
            assert!(f3.is_empty());
            let _ = r.handle_key(app, KEY_F3, 0);

            let _ = r.handle_key(app, KEY_LEFTMETA, 0);
            let _ = r.handle_key(app, KEY_LEFTCTRL, 0);
            assert_eq!(r.virt, VirtMods::EMPTY);
        }
    }

    #[test]
    fn ctrl_up_and_down_surface_and_return_globally_without_affecting_other_chords() {
        for app in [
            AppKind::Gui,
            AppKind::Firefox,
            AppKind::Terminal,
            AppKind::Pytty,
            AppKind::Emacs,
        ] {
            for ctrl_key in [KEY_LEFTCTRL, KEY_RIGHTCTRL] {
                let mut r = Remapper::new();
                let _ = r.handle_key(app, ctrl_key, 1);

                let up_down = r.handle_key(app, KEY_UP, 1);
                assert_eq!(r.take_vt_command(), Some(VtCommand::Surface));
                assert_eq!(pressed_pairs(&up_down), vec![(ctrl_key, 0)]);
                assert_eq!(r.virt, VirtMods::EMPTY);
                // Repeat and release are swallowed.
                assert!(r.handle_key(app, KEY_UP, 2).is_empty());
                assert_eq!(r.take_vt_command(), None);
                assert!(r.handle_key(app, KEY_UP, 0).is_empty());

                // Ctrl+Down while Ctrl is still held triggers Return.
                let down_press = r.handle_key(app, KEY_DOWN, 1);
                assert_eq!(r.take_vt_command(), Some(VtCommand::Return));
                assert!(down_press.is_empty());
                assert!(r.handle_key(app, KEY_DOWN, 0).is_empty());

                let ctrl_up = r.handle_key(app, ctrl_key, 0);
                assert!(ctrl_up.is_empty());
                assert_eq!(r.virt, VirtMods::EMPTY);
            }
        }

        // Ctrl+Shift+Up/Down and Cmd+Ctrl+Up/Down must NOT trigger VT surface/return.
        let mut r = Remapper::new();
        let _ = r.handle_key(AppKind::Pytty, KEY_LEFTCTRL, 1);
        let _ = r.handle_key(AppKind::Pytty, KEY_LEFTSHIFT, 1);
        let _ = r.handle_key(AppKind::Pytty, KEY_UP, 1);
        assert_eq!(r.take_vt_command(), None);
        let _ = r.handle_key(AppKind::Pytty, KEY_UP, 0);
        let _ = r.handle_key(AppKind::Pytty, KEY_LEFTSHIFT, 0);

        let _ = r.handle_key(AppKind::Pytty, KEY_LEFTALT, 1); // Cmd+Ctrl+Up (PyTTY resize)
        let resize = r.handle_key(AppKind::Pytty, KEY_UP, 1);
        assert_eq!(r.take_vt_command(), None);
        assert_eq!(pressed_pairs(&resize), vec![(KEY_LEFTMETA, 1), (KEY_UP, 1)]);
        let _ = r.handle_key(AppKind::Pytty, KEY_UP, 0);
        let _ = r.handle_key(AppKind::Pytty, KEY_LEFTALT, 0);
        let _ = r.handle_key(AppKind::Pytty, KEY_LEFTCTRL, 0);
        assert_eq!(r.virt, VirtMods::EMPTY);
    }

    #[test]
    fn pytty_cmd_up_down_scroll_and_ctrl_shift_up_down_pass_through() {
        for (arrow, letter) in [(KEY_UP, KEY_U), (KEY_DOWN, KEY_J)] {
            let mut r = Remapper::new();
            let _ = r.handle_key(AppKind::Pytty, KEY_LEFTALT, 1);
            let down = pressed_pairs(&r.handle_key(AppKind::Pytty, arrow, 1));
            assert!(down.contains(&(KEY_LEFTMETA, 1)));
            assert!(down.contains(&(KEY_LEFTSHIFT, 1)));
            assert!(down.contains(&(letter, 1)));
            assert!(!down.contains(&(arrow, 1)));
            let _ = r.handle_key(AppKind::Pytty, arrow, 0);
            let _ = r.handle_key(AppKind::Pytty, KEY_LEFTALT, 0);
            assert_eq!(r.virt, VirtMods::EMPTY);

            // Physical Ctrl+Shift+Up/Down reaches PyTTY unchanged (move tab to first / last).
            let _ = r.handle_key(AppKind::Pytty, KEY_LEFTCTRL, 1);
            let _ = r.handle_key(AppKind::Pytty, KEY_LEFTSHIFT, 1);
            assert_eq!(r.virt, VirtMods::ctrl_shift());
            let down = r.handle_key(AppKind::Pytty, arrow, 1);
            assert_eq!(pressed_pairs(&down), vec![(arrow, 1)]);
        }
    }

    #[test]
    fn pytty_releasing_earlier_key_while_holding_cmd_2_keeps_alt_not_ctrl() {
        let mut r = Remapper::new();
        // Press an earlier key (e.g. A), then press Cmd and 2 before releasing A.
        let _ = r.handle_key(AppKind::Pytty, KEY_A, 1);
        let _ = r.handle_key(AppKind::Pytty, KEY_LEFTALT, 1);
        let d2 = r.handle_key(AppKind::Pytty, KEY_2, 1);
        assert!(pressed_pairs(&d2).contains(&(KEY_LEFTALT, 1)));
        assert!(pressed_pairs(&d2).contains(&(KEY_2, 1)));
        assert_eq!(r.virt, VirtMods::alt());

        // Releasing A while Cmd+2 is still held must keep Alt, never inject Ctrl.
        let a_up = r.handle_key(AppKind::Pytty, KEY_A, 0);
        assert_eq!(pressed_pairs(&a_up), vec![(KEY_A, 0)]);
        assert_eq!(r.virt, VirtMods::alt());

        // Repeat of 2 still uses Alt.
        let rep = r.handle_key(AppKind::Pytty, KEY_2, 2);
        assert_eq!(pressed_pairs(&rep), vec![(KEY_2, 2)]);
        assert_eq!(r.virt, VirtMods::alt());

        let _ = r.handle_key(AppKind::Pytty, KEY_2, 0);
        let _ = r.handle_key(AppKind::Pytty, KEY_LEFTALT, 0);
        assert_eq!(r.virt, VirtMods::EMPTY);
    }

    #[test]
    fn pytty_rollover_2_before_cmd_does_not_inject_ctrl_while_2_held() {
        let mut r = Remapper::new();
        let d2 = r.handle_key(AppKind::Pytty, KEY_2, 1);
        assert_eq!(pressed_pairs(&d2), vec![(KEY_2, 1)]);
        assert_eq!(r.virt, VirtMods::EMPTY);

        // Pressing Cmd while plain 2 is still held must keep 2's chord mods (EMPTY), not Ctrl.
        let cmd_down = r.handle_key(AppKind::Pytty, KEY_LEFTALT, 1);
        assert!(cmd_down.is_empty());
        assert_eq!(r.virt, VirtMods::EMPTY);

        let _ = r.handle_key(AppKind::Pytty, KEY_2, 0);
        let _ = r.handle_key(AppKind::Pytty, KEY_LEFTALT, 0);
        assert_eq!(r.virt, VirtMods::EMPTY);
    }

    #[test]
    fn pytty_modifier_transition_while_holding_cmd_2_keeps_alt_not_ctrl() {
        let mut r = Remapper::new();
        let _ = r.handle_key(AppKind::Pytty, KEY_LEFTALT, 1);
        let _ = r.handle_key(AppKind::Pytty, KEY_2, 1);
        assert_eq!(r.virt, VirtMods::alt());

        // Pressing/releasing another modifier while Cmd+2 is held keeps Alt, never injects Ctrl.
        for modifier in [KEY_LEFTSHIFT, KEY_LEFTMETA, KEY_LEFTCTRL] {
            let mod_down = r.handle_key(AppKind::Pytty, modifier, 1);
            assert!(mod_down.is_empty());
            assert_eq!(r.virt, VirtMods::alt());

            let mod_up = r.handle_key(AppKind::Pytty, modifier, 0);
            assert!(mod_up.is_empty());
            assert_eq!(r.virt, VirtMods::alt());
        }

        // Releasing Cmd immediately drops Alt even if 2 is still held.
        let cmd_up = r.handle_key(AppKind::Pytty, KEY_LEFTALT, 0);
        assert_eq!(pressed_pairs(&cmd_up), vec![(KEY_LEFTALT, 0)]);
        assert_eq!(r.virt, VirtMods::EMPTY);

        let d2_up = r.handle_key(AppKind::Pytty, KEY_2, 0);
        assert_eq!(pressed_pairs(&d2_up), vec![(KEY_2, 0)]);
        assert_eq!(r.virt, VirtMods::EMPTY);
    }
}
