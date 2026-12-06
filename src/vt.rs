//! Direct Linux virtual terminal (VT) switching via `systemd-logind` D-Bus.
//!
//! Bypasses GNOME / Wayland compositors so VT shortcuts work reliably even when a
//! graphical session is frozen or focused in an app that grabs keys.

use std::fs;
use std::process::Command;
use std::thread;

use crate::state::VtCommand;

pub const ACTIVE_VT_PATH: &str = "/sys/class/tty/tty0/active";
pub const MIN_CYCLE_VT: u32 = 2;
pub const MAX_CYCLE_VT: u32 = 10;

/// Parse the active VT number from `/sys/class/tty/tty0/active` (e.g. `"tty2\n"` -> `Some(2)`).
pub fn parse_active_vt(content: &str) -> Option<u32> {
    let trimmed = content.trim();
    let num = trimmed.strip_prefix("tty")?;
    let vt: u32 = num.parse().ok()?;
    (vt >= 1).then_some(vt)
}

/// Compute the destination VT for `cmd` given the currently active VT.
///
/// `Previous` and `Next` wrap around within `MIN_CYCLE_VT..=MAX_CYCLE_VT` (`vt2..=vt10`)
/// so left/right navigation never enters `vt1` (GDM / blank): `Previous` from `vt2`
/// wraps to `vt10` and `Next` from `vt10` wraps to `vt2`. From outside the cycle range
/// (such as `vt1` or `vt11..=vt12`), `Next` enters at `vt2` and `Previous` enters at `vt10`.
pub fn target_vt(current: u32, cmd: VtCommand) -> Option<u32> {
    match cmd {
        VtCommand::SwitchTo(vt) => (1..=12).contains(&vt).then_some(vt),
        VtCommand::Previous => {
            if ((MIN_CYCLE_VT + 1)..=MAX_CYCLE_VT).contains(&current) {
                Some(current - 1)
            } else {
                Some(MAX_CYCLE_VT)
            }
        }
        VtCommand::Next => {
            if (MIN_CYCLE_VT..MAX_CYCLE_VT).contains(&current) {
                Some(current + 1)
            } else {
                Some(MIN_CYCLE_VT)
            }
        }
    }
}

/// Read the currently active VT number from sysfs.
pub fn active_vt() -> Result<u32, String> {
    let raw = fs::read_to_string(ACTIVE_VT_PATH)
        .map_err(|err| format!("failed to read {ACTIVE_VT_PATH}: {err}"))?;
    parse_active_vt(&raw).ok_or_else(|| format!("unexpected {ACTIVE_VT_PATH} value: {raw:?}"))
}

/// Execute a VT switch asynchronously so the evdev loop never blocks on D-Bus.
pub fn dispatch(cmd: VtCommand, verbose: bool) {
    thread::spawn(move || {
        let target = match cmd {
            VtCommand::SwitchTo(vt) => target_vt(vt, cmd),
            VtCommand::Previous | VtCommand::Next => match active_vt() {
                Ok(cur) => target_vt(cur, cmd),
                Err(err) => {
                    if verbose {
                        eprintln!("lnxmac: VT switch skipped ({err})");
                    }
                    return;
                }
            },
        };

        let Some(vt) = target else {
            return;
        };

        if verbose {
            eprintln!("lnxmac: switching to vt{vt}");
        }

        let res = Command::new("gdbus")
            .args([
                "call",
                "--system",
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
            Ok(out) if out.status.success() => {}
            Ok(out) => {
                let stderr = String::from_utf8_lossy(&out.stderr);
                eprintln!("lnxmac: logind SwitchTo({vt}) failed: {}", stderr.trim());
            }
            Err(err) => {
                eprintln!("lnxmac: failed to run gdbus for VT switch: {err}");
            }
        }
    });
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
        assert_eq!(target_vt(2, VtCommand::SwitchTo(1)), Some(1));
        assert_eq!(target_vt(2, VtCommand::SwitchTo(9)), Some(9));
        assert_eq!(target_vt(2, VtCommand::SwitchTo(12)), Some(12));
        assert_eq!(target_vt(2, VtCommand::SwitchTo(0)), None);
        assert_eq!(target_vt(2, VtCommand::SwitchTo(13)), None);
    }

    #[test]
    fn mission_control_vt_cycling_wraps_across_vt2_through_vt10() {
        assert_eq!(target_vt(2, VtCommand::Previous), Some(10));
        assert_eq!(target_vt(3, VtCommand::Previous), Some(2));
        assert_eq!(target_vt(10, VtCommand::Previous), Some(9));
        assert_eq!(target_vt(2, VtCommand::Next), Some(3));
        assert_eq!(target_vt(8, VtCommand::Next), Some(9));
        assert_eq!(target_vt(9, VtCommand::Next), Some(10));
        assert_eq!(target_vt(10, VtCommand::Next), Some(2));
        // Escape out-of-range VTs cleanly back into vt2..=vt10.
        assert_eq!(target_vt(1, VtCommand::Next), Some(2));
        assert_eq!(target_vt(1, VtCommand::Previous), Some(10));
        assert_eq!(target_vt(11, VtCommand::Next), Some(2));
        assert_eq!(target_vt(11, VtCommand::Previous), Some(10));
        assert_eq!(target_vt(12, VtCommand::Previous), Some(10));
    }
}
