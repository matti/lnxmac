//! Active GNOME Wayland window focus tracker via `lnxmac@matti.github.io` D-Bus extension.
//!
//! Uses `gdbus` (shipped with GLib/GNOME) so the binary needs no libdbus/libgio linkage.

use std::io::{BufRead, BufReader};
use std::process::{Command, Stdio};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU8, Ordering};
use std::thread;
use std::time::Duration;

use crate::app::AppKind;

pub const DBUS_DEST: &str = "org.gnome.Shell";
pub const DBUS_PATH: &str = "/io/github/matti/Lnxmac";
pub const DBUS_IFACE: &str = "io.github.matti.Lnxmac";

/// Query the currently focused window's `(wm_class, title)` from the GNOME Shell extension.
pub fn query_focused_window() -> Result<(String, String), String> {
    let out = Command::new("gdbus")
        .args([
            "call",
            "--session",
            "--dest",
            DBUS_DEST,
            "--object-path",
            DBUS_PATH,
            "--method",
            &format!("{DBUS_IFACE}.FocusedWindow"),
        ])
        .output()
        .map_err(|e| format!("gdbus is not available: {e}"))?;

    if !out.status.success() {
        let stderr = String::from_utf8_lossy(&out.stderr).trim().to_string();
        return Err(stderr);
    }

    let stdout = String::from_utf8_lossy(&out.stdout);
    parse_dbus_string_pair(&stdout)
        .ok_or_else(|| format!("unexpected D-Bus response: {}", stdout.trim()))
}

/// Spawn a background thread that keeps `current_app` updated whenever GNOME window focus changes.
pub fn spawn_focus_watcher(
    current_app: Arc<AtomicU8>,
    stop: Arc<AtomicBool>,
    verbose: bool,
) -> thread::JoinHandle<()> {
    thread::spawn(move || {
        while !stop.load(Ordering::Relaxed) {
            if let Ok((wm_class, _title)) = query_focused_window() {
                let kind = AppKind::from_wm_class(&wm_class);
                current_app.store(kind as u8, Ordering::Relaxed);
                if verbose {
                    eprintln!("lnxmac: active window '{wm_class}' -> {kind:?}");
                }
            } else if verbose {
                eprintln!(
                    "lnxmac: GNOME extension (lnxmac@matti.github.io) not responding on D-Bus, defaulting to Gui"
                );
            }

            let child = Command::new("gdbus")
                .args([
                    "monitor",
                    "--session",
                    "--dest",
                    DBUS_DEST,
                    "--object-path",
                    DBUS_PATH,
                ])
                .stdout(Stdio::piped())
                .stderr(Stdio::null())
                .spawn();

            let Ok(mut child) = child else {
                thread::sleep(Duration::from_secs(2));
                continue;
            };

            if let Some(stdout) = child.stdout.take() {
                let reader = BufReader::new(stdout);
                for line in reader.lines() {
                    if stop.load(Ordering::Relaxed) {
                        break;
                    }
                    let Ok(line) = line else { break };
                    if let Some((wm_class, _title)) = parse_monitor_line(&line) {
                        let kind = AppKind::from_wm_class(&wm_class);
                        current_app.store(kind as u8, Ordering::Relaxed);
                        if verbose {
                            eprintln!("lnxmac: focus -> '{wm_class}' ({kind:?})");
                        }
                    }
                }
            }

            let _ = child.kill();
            let _ = child.wait();

            if !stop.load(Ordering::Relaxed) {
                thread::sleep(Duration::from_secs(2));
            }
        }
    })
}

/// Parse a `gdbus monitor` line like:
/// `/io/github/matti/Lnxmac: io.github.matti.Lnxmac.FocusChanged ('org.gnome.Ptyxis', 'user@host:~')`
pub fn parse_monitor_line(line: &str) -> Option<(String, String)> {
    let idx = line.find("FocusChanged")?;
    let rest = &line[idx + "FocusChanged".len()..];
    parse_dbus_string_pair(rest)
}

/// Parse a GVariant tuple of two single-quoted strings: `('wm_class', 'title')`.
pub fn parse_dbus_string_pair(s: &str) -> Option<(String, String)> {
    let start = s.find('(')?;
    let mut chars = s[start + 1..].chars().peekable();
    let first = read_gvariant_string(&mut chars)?;
    // Skip comma and whitespace
    while let Some(&c) = chars.peek() {
        if c == ',' || c.is_whitespace() {
            chars.next();
        } else {
            break;
        }
    }
    let second = read_gvariant_string(&mut chars)?;
    Some((first, second))
}

fn read_gvariant_string<I: Iterator<Item = char>>(
    chars: &mut std::iter::Peekable<I>,
) -> Option<String> {
    while let Some(&c) = chars.peek() {
        if c.is_whitespace() {
            chars.next();
        } else {
            break;
        }
    }
    let quote = chars.next()?;
    if quote != '\'' && quote != '"' {
        return None;
    }
    let mut out = String::new();
    while let Some(c) = chars.next() {
        if c == '\\' {
            if let Some(esc) = chars.next() {
                out.push(esc);
            }
        } else if c == quote {
            return Some(out);
        } else {
            out.push(c);
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_gdbus_call_output() {
        assert_eq!(
            parse_dbus_string_pair("('org.gnome.Ptyxis', 'bash')\n"),
            Some(("org.gnome.Ptyxis".into(), "bash".into()))
        );
        assert_eq!(
            parse_dbus_string_pair("('firefox', 'Alice\\'s page')"),
            Some(("firefox".into(), "Alice's page".into()))
        );
    }

    #[test]
    fn parses_gdbus_monitor_signal() {
        let line = "/io/github/matti/Lnxmac: io.github.matti.Lnxmac.FocusChanged ('com.mitchellh.ghostty', 'zsh')";
        assert_eq!(
            parse_monitor_line(line),
            Some(("com.mitchellh.ghostty".into(), "zsh".into()))
        );
        assert_eq!(parse_monitor_line("unrelated dbus line"), None);
    }
}
