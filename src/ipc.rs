//! Privacy-safe Unix socket IPC for Caps Lock push-to-talk and LED overrides.
//!
//! Only exposes `KEY_CAPSLOCK` transitions and chord notifications while
//! Caps Lock is held (never general keystrokes), plus compositor-safe LED
//! override commands.

use std::env;
use std::fs;
use std::io::{self, Read, Write};
use std::os::fd::{AsRawFd, RawFd};
use std::os::unix::fs::PermissionsExt;
use std::os::unix::net::{UnixListener, UnixStream};
use std::path::PathBuf;

use crate::keycode::{KEY_CAPSLOCK, KEY_LEFTCTRL, KEY_LEFTSHIFT, KEY_V, LED_CAPSL};
use crate::led::{LedOut, LedState};
use crate::state::KeyOut;

const MAX_CLIENTS: usize = 8;
const MAX_LINE_BYTES: usize = 256;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum IpcCommand {
    Subscribe,
    LedOverride { code: u16, on: bool },
    LedRelease { code: u16 },
    Paste,
}

#[derive(Debug, Default, PartialEq, Eq)]
pub struct IpcOutcome {
    pub leds: Vec<LedOut>,
    pub paste_requested: bool,
}

pub fn paste_chord(is_terminal: bool) -> Vec<KeyOut> {
    if is_terminal {
        vec![
            KeyOut::press(KEY_LEFTCTRL),
            KeyOut::press(KEY_LEFTSHIFT),
            KeyOut::press(KEY_V),
            KeyOut::release(KEY_V),
            KeyOut::release(KEY_LEFTSHIFT),
            KeyOut::release(KEY_LEFTCTRL),
        ]
    } else {
        vec![
            KeyOut::press(KEY_LEFTCTRL),
            KeyOut::press(KEY_V),
            KeyOut::release(KEY_V),
            KeyOut::release(KEY_LEFTCTRL),
        ]
    }
}

pub fn parse_command(line: &str) -> Option<IpcCommand> {
    let trimmed = line.trim();
    if trimmed.is_empty() {
        return None;
    }
    match trimmed {
        "SUB" => Some(IpcCommand::Subscribe),
        "LED capslock on" => Some(IpcCommand::LedOverride {
            code: LED_CAPSL,
            on: true,
        }),
        "LED capslock off" => Some(IpcCommand::LedOverride {
            code: LED_CAPSL,
            on: false,
        }),
        "LED capslock release" => Some(IpcCommand::LedRelease { code: LED_CAPSL }),
        "PASTE" => Some(IpcCommand::Paste),
        _ => None,
    }
}

/// Pure, privacy-safe Caps Lock tracker.
///
/// Only emits events for `KEY_CAPSLOCK` press/release and for a non-Caps key
/// pressed while `KEY_CAPSLOCK` is physically held. General typing is ignored.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub struct CapsTracker {
    caps_down: bool,
}

impl CapsTracker {
    pub const fn new() -> Self {
        Self { caps_down: false }
    }

    pub fn on_physical_key(&mut self, code: u16, value: i32) -> Option<String> {
        if code == KEY_CAPSLOCK {
            match value {
                1 => {
                    if !self.caps_down {
                        self.caps_down = true;
                        return Some("CAPS_DOWN\n".to_string());
                    }
                    return None;
                }
                0 => {
                    if self.caps_down {
                        self.caps_down = false;
                        return Some("CAPS_UP\n".to_string());
                    }
                    return None;
                }
                _ => return None,
            }
        }

        if self.caps_down && value == 1 {
            return Some(format!("CAPS_CHORD {code}\n"));
        }

        None
    }
}

struct Client {
    stream: UnixStream,
    buf: Vec<u8>,
    subscribed: bool,
    holds_led_override: bool,
}

impl Client {
    fn new(stream: UnixStream) -> io::Result<Self> {
        stream.set_nonblocking(true)?;
        Ok(Self {
            stream,
            buf: Vec::with_capacity(64),
            subscribed: false,
            holds_led_override: false,
        })
    }

    fn fd(&self) -> RawFd {
        self.stream.as_raw_fd()
    }
}

pub fn default_socket_path() -> Option<PathBuf> {
    env::var_os("XDG_RUNTIME_DIR").map(|dir| PathBuf::from(dir).join("lnxmac.sock"))
}

pub struct IpcServer {
    socket_path: Option<PathBuf>,
    listener: Option<UnixListener>,
    clients: Vec<Client>,
    tracker: CapsTracker,
}

impl IpcServer {
    pub fn bind(verbose: bool) -> Self {
        let Some(path) = default_socket_path() else {
            if verbose {
                eprintln!("lnxmac: XDG_RUNTIME_DIR not set, IPC disabled");
            }
            return Self::disabled();
        };

        let _ = fs::remove_file(&path);
        match UnixListener::bind(&path) {
            Ok(listener) => {
                if let Err(err) = fs::set_permissions(&path, fs::Permissions::from_mode(0o600)) {
                    eprintln!("lnxmac: failed to chmod {}: {err}", path.display());
                }
                if let Err(err) = listener.set_nonblocking(true) {
                    eprintln!("lnxmac: failed to set IPC listener nonblocking: {err}");
                }
                if verbose {
                    eprintln!("lnxmac: IPC listening at {}", path.display());
                }
                Self {
                    socket_path: Some(path),
                    listener: Some(listener),
                    clients: Vec::new(),
                    tracker: CapsTracker::new(),
                }
            }
            Err(err) => {
                eprintln!(
                    "lnxmac: failed to bind IPC socket {}: {err}",
                    path.display()
                );
                Self::disabled()
            }
        }
    }

    fn disabled() -> Self {
        Self {
            socket_path: None,
            listener: None,
            clients: Vec::new(),
            tracker: CapsTracker::new(),
        }
    }

    pub fn listener_fd(&self) -> Option<RawFd> {
        self.listener.as_ref().map(AsRawFd::as_raw_fd)
    }

    pub fn client_fds(&self) -> Vec<RawFd> {
        self.clients.iter().map(Client::fd).collect()
    }

    pub fn accept_pending(&mut self, verbose: bool) {
        let Some(listener) = self.listener.as_ref() else {
            return;
        };
        loop {
            match listener.accept() {
                Ok((stream, _)) => {
                    if self.clients.len() >= MAX_CLIENTS {
                        if verbose {
                            eprintln!("lnxmac: IPC max clients reached, dropping connection");
                        }
                        drop(stream);
                        continue;
                    }
                    match Client::new(stream) {
                        Ok(client) => self.clients.push(client),
                        Err(err) => {
                            if verbose {
                                eprintln!("lnxmac: failed to configure IPC client: {err}");
                            }
                        }
                    }
                }
                Err(err) if err.kind() == io::ErrorKind::WouldBlock => break,
                Err(err) => {
                    if verbose {
                        eprintln!("lnxmac: IPC accept error: {err}");
                    }
                    break;
                }
            }
        }
    }

    pub fn on_physical_key(
        &mut self,
        code: u16,
        value: i32,
        led_state: &mut LedState,
    ) -> Vec<LedOut> {
        let Some(msg) = self.tracker.on_physical_key(code, value) else {
            return Vec::new();
        };
        self.broadcast(&msg, led_state)
    }

    fn broadcast(&mut self, msg: &str, led_state: &mut LedState) -> Vec<LedOut> {
        let bytes = msg.as_bytes();
        let mut dead = Vec::new();
        for (idx, client) in self.clients.iter_mut().enumerate() {
            if !client.subscribed {
                continue;
            }
            if let Err(err) = client.stream.write_all(bytes)
                && err.kind() != io::ErrorKind::WouldBlock
            {
                dead.push(idx);
            }
        }
        let mut released_override_client = false;
        for idx in dead.into_iter().rev() {
            let removed = self.clients.remove(idx);
            if removed.holds_led_override {
                released_override_client = true;
            }
        }
        if released_override_client && !self.clients.iter().any(|c| c.holds_led_override) {
            return led_state.release_all_overrides();
        }
        Vec::new()
    }

    /// Read commands from clients matching `ready_fds` or drop clients in `closed_fds`.
    /// Returns any `LedOut` events produced and whether a paste chord was requested.
    pub fn process_clients(
        &mut self,
        ready_fds: &[RawFd],
        closed_fds: &[RawFd],
        led_state: &mut LedState,
    ) -> IpcOutcome {
        let mut outcome = IpcOutcome::default();
        let mut to_remove: Vec<usize> = Vec::new();

        for (idx, client) in self.clients.iter_mut().enumerate() {
            let fd = client.fd();
            if closed_fds.contains(&fd) {
                to_remove.push(idx);
                continue;
            }
            if !ready_fds.contains(&fd) {
                continue;
            }

            let mut tmp = [0u8; 256];
            loop {
                match client.stream.read(&mut tmp) {
                    Ok(0) => {
                        to_remove.push(idx);
                        break;
                    }
                    Ok(n) => {
                        if client.buf.len() + n > MAX_LINE_BYTES * 4 {
                            to_remove.push(idx);
                            break;
                        }
                        client.buf.extend_from_slice(&tmp[..n]);
                        while let Some(pos) = client.buf.iter().position(|&b| b == b'\n') {
                            let line_bytes: Vec<u8> = client.buf.drain(..=pos).collect();
                            let line = String::from_utf8_lossy(&line_bytes);
                            if let Some(cmd) = parse_command(&line) {
                                apply_command(cmd, client, led_state, &mut outcome);
                            }
                        }
                    }
                    Err(err) if err.kind() == io::ErrorKind::WouldBlock => break,
                    Err(err) if err.kind() == io::ErrorKind::Interrupted => continue,
                    Err(_) => {
                        to_remove.push(idx);
                        break;
                    }
                }
            }
        }

        let mut released_override_client = false;
        to_remove.sort_unstable();
        to_remove.dedup();
        for idx in to_remove.into_iter().rev() {
            let removed = self.clients.remove(idx);
            if removed.holds_led_override {
                released_override_client = true;
            }
        }

        if released_override_client && !self.clients.iter().any(|c| c.holds_led_override) {
            outcome.leds.extend(led_state.release_all_overrides());
        }

        outcome
    }
}

impl Drop for IpcServer {
    fn drop(&mut self) {
        if let Some(path) = self.socket_path.take() {
            let _ = fs::remove_file(path);
        }
    }
}

fn apply_command(
    cmd: IpcCommand,
    client: &mut Client,
    led_state: &mut LedState,
    outcome: &mut IpcOutcome,
) {
    match cmd {
        IpcCommand::Subscribe => {
            client.subscribed = true;
        }
        IpcCommand::LedOverride { code, on } => {
            client.holds_led_override = true;
            if let Some(led) = led_state.set_override(code, on) {
                outcome.leds.push(led);
            }
        }
        IpcCommand::LedRelease { code } => {
            client.holds_led_override = false;
            if let Some(led) = led_state.release_override(code) {
                outcome.leds.push(led);
            }
        }
        IpcCommand::Paste => {
            outcome.paste_requested = true;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::keycode::{KEY_A, KEY_LEFT};

    #[test]
    fn parses_ipc_commands() {
        assert_eq!(parse_command("SUB\n"), Some(IpcCommand::Subscribe));
        assert_eq!(
            parse_command("  LED capslock on \r\n"),
            Some(IpcCommand::LedOverride {
                code: LED_CAPSL,
                on: true,
            })
        );
        assert_eq!(
            parse_command("LED capslock off"),
            Some(IpcCommand::LedOverride {
                code: LED_CAPSL,
                on: false,
            })
        );
        assert_eq!(
            parse_command("LED capslock release\n"),
            Some(IpcCommand::LedRelease { code: LED_CAPSL })
        );
        assert_eq!(parse_command("PASTE\n"), Some(IpcCommand::Paste));
        assert_eq!(parse_command(""), None);
        assert_eq!(parse_command("KEY_A"), None);
    }

    #[test]
    fn builds_paste_chord_for_gui_and_terminal() {
        assert_eq!(
            paste_chord(false),
            vec![
                KeyOut::press(KEY_LEFTCTRL),
                KeyOut::press(KEY_V),
                KeyOut::release(KEY_V),
                KeyOut::release(KEY_LEFTCTRL),
            ]
        );
        assert_eq!(
            paste_chord(true),
            vec![
                KeyOut::press(KEY_LEFTCTRL),
                KeyOut::press(KEY_LEFTSHIFT),
                KeyOut::press(KEY_V),
                KeyOut::release(KEY_V),
                KeyOut::release(KEY_LEFTSHIFT),
                KeyOut::release(KEY_LEFTCTRL),
            ]
        );
    }

    #[test]
    fn caps_tracker_ignores_regular_typing_and_reports_chords() {
        let mut tracker = CapsTracker::new();

        // Normal keystrokes must never emit anything.
        assert_eq!(tracker.on_physical_key(KEY_A, 1), None);
        assert_eq!(tracker.on_physical_key(KEY_A, 0), None);

        // Caps press emits CAPS_DOWN; repeat (value=2) is ignored.
        assert_eq!(
            tracker.on_physical_key(KEY_CAPSLOCK, 1),
            Some("CAPS_DOWN\n".to_string())
        );
        assert_eq!(tracker.on_physical_key(KEY_CAPSLOCK, 2), None);

        // Key pressed while Caps is held emits CAPS_CHORD <code>; release does not.
        assert_eq!(
            tracker.on_physical_key(KEY_LEFT, 1),
            Some(format!("CAPS_CHORD {KEY_LEFT}\n"))
        );
        assert_eq!(tracker.on_physical_key(KEY_LEFT, 0), None);

        // Caps release emits CAPS_UP.
        assert_eq!(
            tracker.on_physical_key(KEY_CAPSLOCK, 0),
            Some("CAPS_UP\n".to_string())
        );

        // After release, typing is silent again.
        assert_eq!(tracker.on_physical_key(KEY_A, 1), None);
    }
}
