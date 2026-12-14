//! Safe Linux evdev keyboard discovery, grabbing, and event reading.

use std::collections::HashSet;
use std::fs::{self, File, OpenOptions};
use std::io;
use std::os::fd::{AsRawFd, RawFd};
use std::os::unix::fs::{MetadataExt, OpenOptionsExt};
use std::path::{Path, PathBuf};
use std::thread;
use std::time::{Duration, Instant, SystemTime};

use crate::keycode::{
    EV_KEY, EV_LED, EV_SYN, KEY_A, KEY_LEFTALT, KEY_MAX, KEY_SPACE, KEY_Z, LED_MAX, SYN_REPORT,
};
use crate::led::{self, LedOut, LedState};
use crate::state::InputSource;
use crate::uinput::VIRTUAL_DEVICE_NAME;

const IOC_WRITE: libc::c_ulong = 1;
const IOC_READ: libc::c_ulong = 2;

const fn ioc(dir: libc::c_ulong, ty: u8, nr: u8, size: usize) -> libc::c_ulong {
    (dir << 30)
        | ((size as libc::c_ulong) << 16)
        | ((ty as libc::c_ulong) << 8)
        | (nr as libc::c_ulong)
}

const EVIOCGRAB: libc::c_ulong = ioc(IOC_WRITE, b'E', 0x90, std::mem::size_of::<libc::c_int>());

const fn eviocgname(len: usize) -> libc::c_ulong {
    ioc(IOC_READ, b'E', 0x06, len)
}

const fn eviocgbit(ev: u8, len: usize) -> libc::c_ulong {
    ioc(IOC_READ, b'E', 0x20 + ev, len)
}

const fn eviocgkey(len: usize) -> libc::c_ulong {
    ioc(IOC_READ, b'E', 0x18, len)
}

#[repr(C)]
#[derive(Debug, Clone, Copy, Default)]
pub struct InputEvent {
    pub tv_sec: libc::time_t,
    pub tv_usec: libc::suseconds_t,
    pub r#type: u16,
    pub code: u16,
    pub value: i32,
}

impl InputEvent {
    /// evdev defaults to CLOCK_REALTIME. Preserve the spacing of queued events.
    pub fn timestamp(&self) -> SystemTime {
        SystemTime::UNIX_EPOCH + Duration::new(self.tv_sec as u64, self.tv_usec as u32 * 1000)
    }
}

#[derive(Debug)]
pub struct KeyboardInfo {
    pub path: PathBuf,
    pub name: String,
}

pub struct KeyboardDevice {
    pub source: InputSource,
    pub path: PathBuf,
    pub name: String,
    file: File,
    led_mask: u16,
}

impl KeyboardDevice {
    pub fn fd(&self) -> RawFd {
        self.file.as_raw_fd()
    }

    pub fn led_mask(&self) -> u16 {
        self.led_mask
    }

    pub fn read_events(&mut self, buf: &mut Vec<InputEvent>) -> io::Result<()> {
        let mut raw = [InputEvent::default(); 64];
        let byte_len = std::mem::size_of_val(&raw);
        loop {
            let n = unsafe {
                libc::read(
                    self.file.as_raw_fd(),
                    raw.as_mut_ptr().cast::<libc::c_void>(),
                    byte_len,
                )
            };
            if n < 0 {
                let err = io::Error::last_os_error();
                if err.kind() == io::ErrorKind::WouldBlock {
                    return Ok(());
                }
                if err.kind() == io::ErrorKind::Interrupted {
                    continue;
                }
                return Err(err);
            }
            if n == 0 {
                return Err(io::Error::new(
                    io::ErrorKind::UnexpectedEof,
                    "keyboard disconnected",
                ));
            }
            let count = (n as usize) / std::mem::size_of::<InputEvent>();
            buf.extend_from_slice(&raw[..count]);
        }
    }

    pub fn write_leds(&mut self, leds: &[LedOut]) -> io::Result<()> {
        if self.led_mask == 0 || leds.is_empty() {
            return Ok(());
        }
        let filtered = LedState::filter_for_device(leds, self.led_mask);
        if filtered.is_empty() {
            return Ok(());
        }

        let mut raw = Vec::with_capacity(filtered.len() + 1);
        for led in filtered {
            raw.push(InputEvent {
                tv_sec: 0,
                tv_usec: 0,
                r#type: EV_LED,
                code: led.code,
                value: led.value,
            });
        }
        raw.push(InputEvent {
            tv_sec: 0,
            tv_usec: 0,
            r#type: EV_SYN,
            code: SYN_REPORT,
            value: 0,
        });

        let total_bytes = std::mem::size_of_val(raw.as_slice());
        let base_ptr = raw.as_ptr().cast::<u8>();
        let mut offset = 0;
        while offset < total_bytes {
            let written = unsafe {
                libc::write(
                    self.file.as_raw_fd(),
                    base_ptr.add(offset).cast::<libc::c_void>(),
                    total_bytes - offset,
                )
            };
            if written < 0 {
                let err = io::Error::last_os_error();
                if err.kind() == io::ErrorKind::Interrupted {
                    continue;
                }
                return Err(err);
            }
            if written == 0 {
                return Err(io::Error::new(
                    io::ErrorKind::WriteZero,
                    "short write to evdev keyboard",
                ));
            }
            offset += written as usize;
        }
        Ok(())
    }
}

impl Drop for KeyboardDevice {
    fn drop(&mut self) {
        if self.source == InputSource::ThinkPadButtons {
            return;
        }
        unsafe {
            let _ = libc::ioctl(self.file.as_raw_fd(), EVIOCGRAB, 0 as libc::c_int);
        }
    }
}

fn bit_is_set(bytes: &[u8], bit: usize) -> bool {
    let idx = bit / 8;
    let mask = 1u8 << (bit % 8);
    bytes.get(idx).is_some_and(|b| (b & mask) != 0)
}

fn read_device_name(fd: RawFd) -> Option<String> {
    let mut name_buf = [0u8; 256];
    let rc = unsafe { libc::ioctl(fd, eviocgname(name_buf.len()), name_buf.as_mut_ptr()) };
    if rc < 0 {
        return None;
    }
    let nul = name_buf
        .iter()
        .position(|&b| b == 0)
        .unwrap_or(name_buf.len());
    Some(String::from_utf8_lossy(&name_buf[..nul]).into_owned())
}

fn is_real_keyboard(fd: RawFd, name: &str) -> bool {
    if name == VIRTUAL_DEVICE_NAME || name.starts_with("lnxmac") {
        return false;
    }
    let mut ev_bits = [0u8; 8];
    if unsafe { libc::ioctl(fd, eviocgbit(0, ev_bits.len()), ev_bits.as_mut_ptr()) } < 0 {
        return false;
    }
    if !bit_is_set(&ev_bits, EV_KEY as usize) {
        return false;
    }

    let mut key_bits = [0u8; (KEY_MAX as usize / 8) + 1];
    if unsafe {
        libc::ioctl(
            fd,
            eviocgbit(EV_KEY as u8, key_bits.len()),
            key_bits.as_mut_ptr(),
        )
    } < 0
    {
        return false;
    }

    // Require standard keyboard keys so power buttons, lid switches, mice, and touchpads are skipped.
    bit_is_set(&key_bits, KEY_A as usize)
        && bit_is_set(&key_bits, KEY_Z as usize)
        && bit_is_set(&key_bits, KEY_SPACE as usize)
        && bit_is_set(&key_bits, KEY_LEFTALT as usize)
}

fn any_key_held(fd: RawFd) -> bool {
    let mut state = [0u8; (KEY_MAX as usize / 8) + 1];
    let rc = unsafe { libc::ioctl(fd, eviocgkey(state.len()), state.as_mut_ptr()) };
    if rc < 0 {
        return false;
    }
    state.iter().any(|&b| b != 0)
}

/// Wait briefly for currently held keys (like Enter when started from a terminal) to be released.
fn wait_for_keys_released(fd: RawFd) {
    let deadline = Instant::now() + Duration::from_millis(800);
    while any_key_held(fd) && Instant::now() < deadline {
        thread::sleep(Duration::from_millis(15));
    }
}

/// Discover all accessible physical keyboard devices in `/dev/input/event*`.
pub fn discover_keyboards() -> io::Result<Vec<KeyboardInfo>> {
    let mut out = Vec::new();
    let entries = fs::read_dir("/dev/input")?;
    for entry in entries.flatten() {
        let path = entry.path();
        let Some(fname) = path.file_name().and_then(|s| s.to_str()) else {
            continue;
        };
        if !fname.starts_with("event") {
            continue;
        }
        let Ok(file) = OpenOptions::new()
            .read(true)
            .custom_flags(libc::O_NONBLOCK)
            .open(&path)
        else {
            continue;
        };
        let fd = file.as_raw_fd();
        let Some(name) = read_device_name(fd) else {
            continue;
        };
        if is_real_keyboard(fd, &name) {
            out.push(KeyboardInfo { path, name });
        }
    }
    out.sort_by(|a, b| a.path.cmp(&b.path));
    Ok(out)
}

fn read_led_mask(fd: RawFd) -> u16 {
    let mut ev_bits = [0u8; 8];
    if unsafe { libc::ioctl(fd, eviocgbit(0, ev_bits.len()), ev_bits.as_mut_ptr()) } < 0 {
        return 0;
    }
    if !bit_is_set(&ev_bits, EV_LED as usize) {
        return 0;
    }
    let mut led_bits = [0u8; (LED_MAX as usize / 8) + 1];
    if unsafe {
        libc::ioctl(
            fd,
            eviocgbit(EV_LED as u8, led_bits.len()),
            led_bits.as_mut_ptr(),
        )
    } < 0
    {
        return 0;
    }
    led::led_mask_from_bytes(&led_bits)
}

fn open_event_rw_or_ro(path: &Path) -> io::Result<(File, bool)> {
    match OpenOptions::new()
        .read(true)
        .write(true)
        .custom_flags(libc::O_NONBLOCK)
        .open(path)
    {
        Ok(file) => Ok((file, true)),
        Err(err) if err.kind() == io::ErrorKind::PermissionDenied => {
            let file = OpenOptions::new()
                .read(true)
                .custom_flags(libc::O_NONBLOCK)
                .open(path)?;
            Ok((file, false))
        }
        Err(err) => Err(err),
    }
}

/// Open and exclusively grab a keyboard device.
pub fn grab_keyboard(path: &Path) -> io::Result<KeyboardDevice> {
    let (file, writable) = open_event_rw_or_ro(path)?;
    let fd = file.as_raw_fd();
    let name = read_device_name(fd).unwrap_or_else(|| path.display().to_string());
    if !is_real_keyboard(fd, &name) {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            format!("not a keyboard device: {name}"),
        ));
    }
    let led_mask = if writable { read_led_mask(fd) } else { 0 };
    wait_for_keys_released(fd);
    let rc = unsafe { libc::ioctl(fd, EVIOCGRAB, 1 as libc::c_int) };
    if rc < 0 {
        return Err(io::Error::last_os_error());
    }
    Ok(KeyboardDevice {
        source: InputSource::Keyboard,
        path: path.to_path_buf(),
        name,
        file,
        led_mask,
    })
}

#[derive(Debug, Clone, PartialEq, Eq, Hash, PartialOrd, Ord)]
struct DeviceNode {
    path: PathBuf,
    dev: u64,
    ino: u64,
}

/// Tracks already-inspected `/dev/input/event*` nodes by `(path, dev, ino)` so
/// periodic hotplug rescans only `stat()` directory entries and never reopen or
/// close unchanged evdev devices (each `close()` triggers kernel `synchronize_rcu()`).
#[derive(Debug, Default)]
pub struct DeviceScanner {
    seen: HashSet<DeviceNode>,
}

impl DeviceScanner {
    pub fn new() -> Self {
        Self::default()
    }

    /// Forget a device path (e.g. after a keyboard disconnects) so it will
    /// be probed again if it reappears.
    pub fn forget_path(&mut self, path: &Path) {
        self.seen.retain(|node| node.path != path);
    }

    /// Grab new keyboards and passively monitor ThinkPad hotkeys.
    pub fn attach_new_keyboards(&mut self, devices: &mut Vec<KeyboardDevice>, verbose: bool) {
        let Ok(present) = list_event_nodes() else {
            return;
        };

        let existing: HashSet<PathBuf> = devices.iter().map(|k| k.path.clone()).collect();
        let candidates = self.diff_and_prune(&present, &existing);

        for node in candidates {
            let (file, writable) = match open_event_rw_or_ro(&node.path) {
                Ok(opened) => opened,
                Err(err) if err.kind() == io::ErrorKind::PermissionDenied => {
                    // udev may still be applying input-group permissions on a hotplugged device.
                    continue;
                }
                Err(_) => continue,
            };

            let fd = file.as_raw_fd();
            let Some(name) = read_device_name(fd) else {
                self.seen.insert(node);
                continue;
            };

            // This device also carries power and radio switches. Leave it available
            // to the desktop and never forward its events through uinput.
            if name == "ThinkPad Extra Buttons" {
                devices.push(KeyboardDevice {
                    source: InputSource::ThinkPadButtons,
                    path: node.path.clone(),
                    name,
                    file,
                    led_mask: 0,
                });
                self.seen.insert(node);
                continue;
            }
            if !is_real_keyboard(fd, &name) {
                self.seen.insert(node);
                continue;
            }

            let led_mask = if writable { read_led_mask(fd) } else { 0 };
            wait_for_keys_released(fd);
            let rc = unsafe { libc::ioctl(fd, EVIOCGRAB, 1 as libc::c_int) };
            if rc < 0 {
                let err = io::Error::last_os_error();
                if verbose {
                    eprintln!(
                        "lnxmac: failed to grab {} ({}): {err}",
                        name,
                        node.path.display()
                    );
                }
                continue;
            }

            if verbose {
                eprintln!(
                    "lnxmac: grabbed keyboard {} ({}, leds=0x{:04x})",
                    name,
                    node.path.display(),
                    led_mask
                );
            }
            let path = node.path.clone();
            self.seen.insert(node);
            devices.push(KeyboardDevice {
                source: InputSource::Keyboard,
                path,
                name,
                file,
                led_mask,
            });
        }
    }

    fn diff_and_prune(
        &mut self,
        present: &[DeviceNode],
        existing: &HashSet<PathBuf>,
    ) -> Vec<DeviceNode> {
        let present_set: HashSet<&DeviceNode> = present.iter().collect();
        self.seen.retain(|node| present_set.contains(node));

        present
            .iter()
            .filter(|node| !existing.contains(&node.path) && !self.seen.contains(*node))
            .cloned()
            .collect()
    }
}

fn list_event_nodes() -> io::Result<Vec<DeviceNode>> {
    let mut out = Vec::new();
    for entry in fs::read_dir("/dev/input")?.flatten() {
        let path = entry.path();
        let Some(fname) = path.file_name().and_then(|s| s.to_str()) else {
            continue;
        };
        if !fname.starts_with("event") {
            continue;
        }
        let Ok(meta) = fs::metadata(&path) else {
            continue;
        };
        out.push(DeviceNode {
            path,
            dev: meta.dev(),
            ino: meta.ino(),
        });
    }
    out.sort();
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn node(name: &str, ino: u64) -> DeviceNode {
        DeviceNode {
            path: PathBuf::from(format!("/dev/input/{name}")),
            dev: 1,
            ino,
        }
    }

    #[test]
    fn scanner_skips_seen_and_existing_nodes() {
        let mut scanner = DeviceScanner::new();
        let n0 = node("event0", 10);
        let n1 = node("event1", 11);
        let present = vec![n0.clone(), n1.clone()];

        let first = scanner.diff_and_prune(&present, &HashSet::new());
        assert_eq!(first, vec![n0.clone(), n1.clone()]);

        scanner.seen.insert(n0.clone());
        let existing = HashSet::from([n1.path.clone()]);
        let second = scanner.diff_and_prune(&present, &existing);
        assert!(second.is_empty());
    }

    #[test]
    fn scanner_reprobes_when_inode_changes_or_path_forgotten() {
        let mut scanner = DeviceScanner::new();
        let n0_old = node("event0", 10);
        let n0_new = node("event0", 20);
        scanner.seen.insert(n0_old.clone());

        let cands = scanner.diff_and_prune(std::slice::from_ref(&n0_new), &HashSet::new());
        assert_eq!(cands, vec![n0_new.clone()]);
        assert!(!scanner.seen.contains(&n0_old));

        scanner.seen.insert(n0_new.clone());
        scanner.forget_path(&n0_new.path);
        let after_forget = scanner.diff_and_prune(std::slice::from_ref(&n0_new), &HashSet::new());
        assert_eq!(after_forget, vec![n0_new]);
    }
}
