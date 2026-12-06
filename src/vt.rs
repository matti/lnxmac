//! Direct Linux virtual terminal (VT) switching via `systemd-logind` D-Bus.
//!
//! Bypasses GNOME / Wayland compositors so VT shortcuts work reliably even when a
//! graphical session is frozen or focused in an app that grabs keys.

use std::fs;
use std::process::Command;
use std::sync::mpsc;
use std::thread;
use std::time::{Duration, Instant};

use crate::state::VtCommand;

pub const ACTIVE_VT_PATH: &str = "/sys/class/tty/tty0/active";
pub const SURFACE_VT: u32 = 2;
pub const MIN_CYCLE_VT: u32 = 2;
pub const MAX_CYCLE_VT: u32 = 10;

const VT_SWITCH_WAIT_TIMEOUT: Duration = Duration::from_millis(500);
const VT_SWITCH_POLL_INTERVAL: Duration = Duration::from_millis(10);

/// Parse the active VT number from `/sys/class/tty/tty0/active` (e.g. `"tty2\n"` -> `Some(2)`).
pub fn parse_active_vt(content: &str) -> Option<u32> {
    let trimmed = content.trim();
    let num = trimmed.strip_prefix("tty")?;
    let vt: u32 = num.parse().ok()?;
    (vt >= 1).then_some(vt)
}

/// Pure, hardware-free VT navigation state machine.
///
/// Tracks the non-surface VT most recently left for Wayland (`SURFACE_VT` = `vt2`)
/// so `VtCommand::Return` (`Ctrl+Down`) can dive straight back to it.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub struct VtTracker {
    return_vt: Option<u32>,
}

impl VtTracker {
    pub const fn new() -> Self {
        Self { return_vt: None }
    }

    pub const fn return_vt(&self) -> Option<u32> {
        self.return_vt
    }

    /// Resolve `cmd` given the currently active VT (if known from sysfs),
    /// updating tracked surface-return state and returning the destination VT
    /// to switch to (if any).
    ///
    /// - `Previous` and `Next` wrap around within `MIN_CYCLE_VT..=MAX_CYCLE_VT`
    ///   (`vt2..=vt10`) so left/right navigation never enters `vt1` (GDM / blank):
    ///   `Previous` from `vt2` wraps to `vt10` and `Next` from `vt10` wraps to `vt2`.
    ///   From outside the cycle range (`vt1` or `vt11..=vt12`), `Next` enters at
    ///   `vt2` and `Previous` enters at `vt10`.
    /// - `Surface` jumps to `SURFACE_VT` (`vt2`) from any VT and remembers where we
    ///   surfaced from. Pressing `Surface` while already on `vt2` is a no-op and
    ///   preserves the remembered VT.
    /// - `Return` jumps back from `SURFACE_VT` (`vt2`) to the remembered VT. It is
    ///   a no-op when not on `vt2` or before any non-surface VT has been recorded.
    pub fn resolve(&mut self, current: Option<u32>, cmd: VtCommand) -> Option<u32> {
        match cmd {
            VtCommand::SwitchTo(vt) => {
                if !(1..=12).contains(&vt) {
                    return None;
                }
                if vt == SURFACE_VT
                    && let Some(cur) = current
                    && cur >= 1
                    && cur != SURFACE_VT
                {
                    self.return_vt = Some(cur);
                }
                Some(vt)
            }
            VtCommand::Previous => {
                let cur = current?;
                let next = if ((MIN_CYCLE_VT + 1)..=MAX_CYCLE_VT).contains(&cur) {
                    cur - 1
                } else {
                    MAX_CYCLE_VT
                };
                if next == SURFACE_VT && cur >= 1 && cur != SURFACE_VT {
                    self.return_vt = Some(cur);
                }
                Some(next)
            }
            VtCommand::Next => {
                let cur = current?;
                let next = if (MIN_CYCLE_VT..MAX_CYCLE_VT).contains(&cur) {
                    cur + 1
                } else {
                    MIN_CYCLE_VT
                };
                if next == SURFACE_VT && cur >= 1 && cur != SURFACE_VT {
                    self.return_vt = Some(cur);
                }
                Some(next)
            }
            VtCommand::Surface => match current {
                Some(SURFACE_VT) => None,
                Some(cur) if cur >= 1 => {
                    self.return_vt = Some(cur);
                    Some(SURFACE_VT)
                }
                // Even if active VT is unknown, still surface to Wayland without
                // clobbering any previously recorded return VT.
                _ => Some(SURFACE_VT),
            },
            VtCommand::Return => match current {
                Some(SURFACE_VT) => self.return_vt,
                _ => None,
            },
        }
    }
}

/// Read the currently active VT number from sysfs.
pub fn active_vt() -> Result<u32, String> {
    let raw = fs::read_to_string(ACTIVE_VT_PATH)
        .map_err(|err| format!("failed to read {ACTIVE_VT_PATH}: {err}"))?;
    parse_active_vt(&raw).ok_or_else(|| format!("unexpected {ACTIVE_VT_PATH} value: {raw:?}"))
}

fn switch_to_vt(vt: u32) -> bool {
    let res = Command::new("gdbus")
        .args([
            "call",
            "--system",
            "--timeout",
            "3",
            "--dest",
            "org.freedesktop.login1",
            "--object-path",
            "/org/freedesktop/login1/seat/seat0",
            "--method",
            "org.freedesktop.login1.Seat.SwitchTo",
            &vt.to_string(),
        ])
        .output();

    match res {
        Ok(out) if out.status.success() => true,
        Ok(out) => {
            let stderr = String::from_utf8_lossy(&out.stderr);
            eprintln!("lnxmac: logind SwitchTo({vt}) failed: {}", stderr.trim());
            false
        }
        Err(err) => {
            eprintln!("lnxmac: failed to run gdbus for VT switch: {err}");
            false
        }
    }
}

fn wait_for_active_vt_with<F>(
    target: u32,
    timeout: Duration,
    poll_interval: Duration,
    mut read_active: F,
) -> bool
where
    F: FnMut() -> Option<u32>,
{
    let deadline = Instant::now() + timeout;
    loop {
        if read_active() == Some(target) {
            return true;
        }
        if Instant::now() >= deadline {
            return false;
        }
        thread::sleep(poll_interval);
    }
}

/// Single-threaded asynchronous VT switcher.
///
/// Processes VT commands in strict FIFO order on a background worker thread so
/// the evdev loop never blocks on D-Bus, and waits briefly for sysfs to reflect
/// each completed switch so rapid sequences (such as `Ctrl+Down` followed by
/// `Ctrl+Up`, or double `Ctrl+Right`) see the new active VT.
pub struct VtSwitcher {
    tx: mpsc::Sender<VtCommand>,
}

impl VtSwitcher {
    pub fn spawn(verbose: bool) -> Self {
        let (tx, rx) = mpsc::channel::<VtCommand>();
        thread::spawn(move || {
            let mut tracker = VtTracker::new();
            while let Ok(cmd) = rx.recv() {
                let current = match cmd {
                    VtCommand::SwitchTo(vt) if vt != SURFACE_VT => None,
                    _ => match active_vt() {
                        Ok(cur) => Some(cur),
                        Err(err) => {
                            if verbose {
                                eprintln!("lnxmac: failed to read active VT ({err})");
                            }
                            None
                        }
                    },
                };

                let prev_tracker = tracker;
                let Some(vt) = tracker.resolve(current, cmd) else {
                    if verbose {
                        eprintln!("lnxmac: VT command {cmd:?} skipped (active={current:?})");
                    }
                    continue;
                };

                if verbose {
                    eprintln!("lnxmac: switching to vt{vt}");
                }
                if switch_to_vt(vt) {
                    let _ = wait_for_active_vt_with(
                        vt,
                        VT_SWITCH_WAIT_TIMEOUT,
                        VT_SWITCH_POLL_INTERVAL,
                        || active_vt().ok(),
                    );
                } else {
                    tracker = prev_tracker;
                }
            }
        });
        Self { tx }
    }

    pub fn dispatch(&self, cmd: VtCommand) {
        let _ = self.tx.send(cmd);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_sysfs_active_vt() {
        assert_eq!(parse_active_vt("tty2\n"), Some(2));
        assert_eq!(parse_active_vt("tty12"), Some(12));
        assert_eq!(parse_active_vt("tty0\n"), None);
        assert_eq!(parse_active_vt("pts/0\n"), None);
        assert_eq!(parse_active_vt(""), None);
    }

    #[test]
    fn direct_vt_switch_allows_f1_to_f12() {
        let mut tracker = VtTracker::new();
        assert_eq!(tracker.resolve(Some(2), VtCommand::SwitchTo(1)), Some(1));
        assert_eq!(tracker.resolve(Some(2), VtCommand::SwitchTo(9)), Some(9));
        assert_eq!(tracker.resolve(Some(2), VtCommand::SwitchTo(12)), Some(12));
        assert_eq!(tracker.resolve(Some(2), VtCommand::SwitchTo(0)), None);
        assert_eq!(tracker.resolve(Some(2), VtCommand::SwitchTo(13)), None);
        // Works even without knowing active VT.
        assert_eq!(tracker.resolve(None, VtCommand::SwitchTo(5)), Some(5));
    }

    #[test]
    fn mission_control_vt_cycling_wraps_across_vt2_through_vt10() {
        let mut tracker = VtTracker::new();
        assert_eq!(tracker.resolve(Some(2), VtCommand::Previous), Some(10));
        assert_eq!(tracker.resolve(Some(3), VtCommand::Previous), Some(2));
        assert_eq!(tracker.resolve(Some(10), VtCommand::Previous), Some(9));
        assert_eq!(tracker.resolve(Some(2), VtCommand::Next), Some(3));
        assert_eq!(tracker.resolve(Some(8), VtCommand::Next), Some(9));
        assert_eq!(tracker.resolve(Some(9), VtCommand::Next), Some(10));
        assert_eq!(tracker.resolve(Some(10), VtCommand::Next), Some(2));
        // Escape out-of-range VTs cleanly back into vt2..=vt10.
        assert_eq!(tracker.resolve(Some(1), VtCommand::Next), Some(2));
        assert_eq!(tracker.resolve(Some(1), VtCommand::Previous), Some(10));
        assert_eq!(tracker.resolve(Some(11), VtCommand::Next), Some(2));
        assert_eq!(tracker.resolve(Some(11), VtCommand::Previous), Some(10));
        assert_eq!(tracker.resolve(Some(12), VtCommand::Previous), Some(10));
        // Unknown active VT skips cycling.
        assert_eq!(tracker.resolve(None, VtCommand::Next), None);
        assert_eq!(tracker.resolve(None, VtCommand::Previous), None);
    }

    #[test]
    fn surface_and_return_round_trip_from_any_vt() {
        let mut tracker = VtTracker::new();

        // Before surfacing from anywhere, Return on vt2 is a no-op.
        assert_eq!(tracker.return_vt(), None);
        assert_eq!(tracker.resolve(Some(2), VtCommand::Return), None);

        // Surface from vt5 -> switches to vt2 and remembers vt5.
        assert_eq!(tracker.resolve(Some(5), VtCommand::Surface), Some(2));
        assert_eq!(tracker.return_vt(), Some(5));

        // Pressing Surface again while already on vt2 is a no-op and keeps vt5.
        assert_eq!(tracker.resolve(Some(2), VtCommand::Surface), None);
        assert_eq!(tracker.return_vt(), Some(5));

        // Return from vt2 -> dives back to vt5.
        assert_eq!(tracker.resolve(Some(2), VtCommand::Return), Some(5));

        // Pressing Return while already off vt2 is a no-op.
        assert_eq!(tracker.resolve(Some(5), VtCommand::Return), None);
        assert_eq!(tracker.resolve(Some(3), VtCommand::Return), None);

        // Works from any VT, including vt1 and vt12 outside the cycle range.
        assert_eq!(tracker.resolve(Some(1), VtCommand::Surface), Some(2));
        assert_eq!(tracker.resolve(Some(2), VtCommand::Return), Some(1));
        assert_eq!(tracker.resolve(Some(12), VtCommand::Surface), Some(2));
        assert_eq!(tracker.resolve(Some(2), VtCommand::Return), Some(12));
    }

    #[test]
    fn surface_still_works_when_active_vt_is_unknown_without_clobbering_return_vt() {
        let mut tracker = VtTracker::new();
        assert_eq!(tracker.resolve(Some(7), VtCommand::Surface), Some(2));
        assert_eq!(tracker.return_vt(), Some(7));

        // Sysfs read failure still surfaces to vt2 and keeps return_vt intact.
        assert_eq!(tracker.resolve(None, VtCommand::Surface), Some(2));
        assert_eq!(tracker.return_vt(), Some(7));

        // Unknown active VT does not blindly fire Return.
        assert_eq!(tracker.resolve(None, VtCommand::Return), None);
    }

    #[test]
    fn entering_vt2_via_cycle_or_direct_switch_updates_return_vt() {
        let mut tracker = VtTracker::new();

        // Ctrl+Left from vt3 lands on vt2 -> Return dives back to vt3.
        assert_eq!(tracker.resolve(Some(3), VtCommand::Previous), Some(2));
        assert_eq!(tracker.resolve(Some(2), VtCommand::Return), Some(3));

        // Ctrl+Right wrap from vt10 lands on vt2 -> Return dives back to vt10.
        assert_eq!(tracker.resolve(Some(10), VtCommand::Next), Some(2));
        assert_eq!(tracker.resolve(Some(2), VtCommand::Return), Some(10));

        // Direct Ctrl+Alt+F2 from vt8 -> Return dives back to vt8.
        assert_eq!(tracker.resolve(Some(8), VtCommand::SwitchTo(2)), Some(2));
        assert_eq!(tracker.resolve(Some(2), VtCommand::Return), Some(8));

        // Direct Ctrl+Alt+F2 while already on vt2 keeps previous return_vt.
        assert_eq!(tracker.resolve(Some(2), VtCommand::SwitchTo(2)), Some(2));
        assert_eq!(tracker.return_vt(), Some(8));
    }

    #[test]
    fn wait_for_active_vt_polls_until_sysfs_settles_or_times_out() {
        let mut polls = 0u32;
        let settled = wait_for_active_vt_with(
            5,
            Duration::from_millis(100),
            Duration::from_millis(1),
            || {
                polls += 1;
                if polls < 3 { Some(2) } else { Some(5) }
            },
        );
        assert!(settled);
        assert_eq!(polls, 3);

        let timed_out = wait_for_active_vt_with(
            5,
            Duration::from_millis(5),
            Duration::from_millis(1),
            || Some(2),
        );
        assert!(!timed_out);
    }
}
