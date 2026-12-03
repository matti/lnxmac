//! Safe Linux uinput virtual keyboard writer.

use std::fs::{File, OpenOptions};
use std::io;
use std::os::fd::{AsRawFd, RawFd};
use std::os::unix::fs::OpenOptionsExt;
use std::thread;
use std::time::Duration;

use crate::evdev::InputEvent;
use crate::keycode::{EV_KEY, EV_LED, EV_REP, EV_SYN, KEYBOARD_LEDS, SYN_REPORT};
use crate::state::KeyOut;

pub const VIRTUAL_DEVICE_NAME: &str = "lnxmac virtual keyboard";

const IOC_NONE: libc::c_ulong = 0;
const IOC_WRITE: libc::c_ulong = 1;

const fn ioc(dir: libc::c_ulong, ty: u8, nr: u8, size: usize) -> libc::c_ulong {
    (dir << 30)
        | ((size as libc::c_ulong) << 16)
        | ((ty as libc::c_ulong) << 8)
        | (nr as libc::c_ulong)
}

const UI_DEV_CREATE: libc::c_ulong = ioc(IOC_NONE, b'U', 1, 0);
const UI_DEV_DESTROY: libc::c_ulong = ioc(IOC_NONE, b'U', 2, 0);
const UI_DEV_SETUP: libc::c_ulong = ioc(IOC_WRITE, b'U', 3, std::mem::size_of::<UinputSetup>());
const UI_SET_EVBIT: libc::c_ulong = ioc(IOC_WRITE, b'U', 100, std::mem::size_of::<libc::c_int>());
const UI_SET_KEYBIT: libc::c_ulong = ioc(IOC_WRITE, b'U', 101, std::mem::size_of::<libc::c_int>());
const UI_SET_LEDBIT: libc::c_ulong = ioc(IOC_WRITE, b'U', 105, std::mem::size_of::<libc::c_int>());

const BUS_VIRTUAL: u16 = 0x06;

#[repr(C)]
#[derive(Clone, Copy)]
struct InputId {
    bustype: u16,
    vendor: u16,
    product: u16,
    version: u16,
}

#[repr(C)]
#[derive(Clone, Copy)]
struct UinputSetup {
    id: InputId,
    name: [u8; 80],
    ff_effects_max: u32,
}

pub struct VirtualKeyboard {
    file: File,
}

impl VirtualKeyboard {
    pub fn create() -> io::Result<Self> {
        let file = OpenOptions::new()
            .read(true)
            .write(true)
            .custom_flags(libc::O_NONBLOCK)
            .open("/dev/uinput")?;
        let fd = file.as_raw_fd();

        ioctl_int(fd, UI_SET_EVBIT, EV_SYN as libc::c_int)?;
        ioctl_int(fd, UI_SET_EVBIT, EV_KEY as libc::c_int)?;
        ioctl_int(fd, UI_SET_EVBIT, EV_LED as libc::c_int)?;
        ioctl_int(fd, UI_SET_EVBIT, EV_REP as libc::c_int)?;

        for code in 1..=248u16 {
            // Skip KEY_RFKILL (247) so udev does not tag the virtual keyboard as an rfkill switch,
            // and skip BTN_* (0x100..=0x1ff) so udev does not tag it as a mouse/joystick.
            if code == 247 {
                continue;
            }
            ioctl_int(fd, UI_SET_KEYBIT, code as libc::c_int)?;
        }

        for &led in KEYBOARD_LEDS {
            ioctl_int(fd, UI_SET_LEDBIT, led as libc::c_int)?;
        }

        let mut name = [0u8; 80];
        let src = VIRTUAL_DEVICE_NAME.as_bytes();
        let len = src.len().min(name.len() - 1);
        name[..len].copy_from_slice(&src[..len]);

        let setup = UinputSetup {
            id: InputId {
                bustype: BUS_VIRTUAL,
                vendor: 0x1209,
                product: 0x4c4d,
                version: 1,
            },
            name,
            ff_effects_max: 0,
        };

        let rc = unsafe { libc::ioctl(fd, UI_DEV_SETUP, &setup) };
        if rc < 0 {
            return Err(io::Error::last_os_error());
        }

        let rc = unsafe { libc::ioctl(fd, UI_DEV_CREATE) };
        if rc < 0 {
            return Err(io::Error::last_os_error());
        }

        // Give udev / libinput / Mutter a short moment to pick up the new virtual keyboard.
        thread::sleep(Duration::from_millis(120));

        Ok(Self { file })
    }

    pub fn fd(&self) -> RawFd {
        self.file.as_raw_fd()
    }

    pub fn read_events(&mut self, buf: &mut Vec<InputEvent>) -> io::Result<()> {
        let mut raw = [InputEvent::default(); 32];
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
                    "uinput device closed",
                ));
            }
            let count = (n as usize) / std::mem::size_of::<InputEvent>();
            buf.extend_from_slice(&raw[..count]);
        }
    }

    pub fn emit_all(&mut self, events: &[KeyOut]) -> io::Result<()> {
        for &ev in events {
            self.write_event(EV_KEY, ev.code, ev.value)?;
            if ev.sync {
                self.write_event(EV_SYN, SYN_REPORT, 0)?;
            }
        }
        Ok(())
    }

    fn write_event(&mut self, r#type: u16, code: u16, value: i32) -> io::Result<()> {
        let ev = InputEvent {
            tv_sec: 0,
            tv_usec: 0,
            r#type,
            code,
            value,
        };
        let ptr = (&raw const ev).cast::<libc::c_void>();
        let size = std::mem::size_of::<InputEvent>();
        let written = unsafe { libc::write(self.file.as_raw_fd(), ptr, size) };
        if written < 0 {
            return Err(io::Error::last_os_error());
        }
        if (written as usize) != size {
            return Err(io::Error::new(
                io::ErrorKind::WriteZero,
                "short write to /dev/uinput",
            ));
        }
        Ok(())
    }
}

impl Drop for VirtualKeyboard {
    fn drop(&mut self) {
        unsafe {
            let _ = libc::ioctl(self.file.as_raw_fd(), UI_DEV_DESTROY);
        }
    }
}

fn ioctl_int(fd: libc::c_int, req: libc::c_ulong, val: libc::c_int) -> io::Result<()> {
    let rc = unsafe { libc::ioctl(fd, req, val) };
    if rc < 0 {
        return Err(io::Error::last_os_error());
    }
    Ok(())
}
