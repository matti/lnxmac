//! lnxmac CLI & evdev/uinput daemon.

use std::env;
use std::fs::OpenOptions;
use std::os::fd::RawFd;
use std::process::{Command, ExitCode, Stdio};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU8, Ordering};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use lnxmac::app::AppKind;
use lnxmac::evdev::{self, DeviceScanner, InputEvent, KeyboardDevice};
use lnxmac::focus;
use lnxmac::ipc::{IpcServer, paste_chord};
use lnxmac::keycode::EV_KEY;
use lnxmac::led::{LedOut, LedState};
use lnxmac::state::{InputSource, Remapper, TapAction};
use lnxmac::uinput::VirtualKeyboard;
use lnxmac::vt;

static STOP_FLAG: AtomicBool = AtomicBool::new(false);

extern "C" fn handle_signal(_sig: libc::c_int) {
    STOP_FLAG.store(true, Ordering::SeqCst);
}

fn install_signal_handlers() {
    unsafe {
        libc::signal(libc::SIGPIPE, libc::SIG_IGN);
        libc::signal(
            libc::SIGINT,
            handle_signal as *const () as libc::sighandler_t,
        );
        libc::signal(
            libc::SIGTERM,
            handle_signal as *const () as libc::sighandler_t,
        );
    }
}

fn print_help() {
    println!(
        "\
lnxmac - macOS-style keyboard remapper for Linux (GNOME Wayland)

Usage:
  lnxmac [run] [-v|--verbose]   Run the remapper daemon
  lnxmac check                  Verify permissions, keyboards, and GNOME extension
  lnxmac status                 Show the active window and detected app category
  lnxmac --help                 Show this help message"
    );
}

fn cmd_check() -> ExitCode {
    let mut ok = true;

    match OpenOptions::new()
        .read(true)
        .write(true)
        .open("/dev/uinput")
    {
        Ok(_) => println!("OK     /dev/uinput is readable and writable"),
        Err(err) => {
            println!("ERROR  cannot open /dev/uinput ({err}) - run ./install.sh and re-login");
            ok = false;
        }
    }

    match evdev::discover_keyboards() {
        Ok(kbs) if !kbs.is_empty() => {
            for kb in kbs {
                println!("OK     keyboard: {} ({})", kb.name, kb.path.display());
            }
        }
        Ok(_) => {
            println!(
                "ERROR  no readable keyboards found under /dev/input/event* (input group membership?)"
            );
            ok = false;
        }
        Err(err) => {
            println!("ERROR  failed to read /dev/input: {err}");
            ok = false;
        }
    }

    match focus::query_focused_window() {
        Ok((wm_class, title)) => {
            let kind = AppKind::from_wm_class(&wm_class);
            println!(
                "OK     GNOME extension responds: wm_class='{wm_class}' ({kind:?}), title='{title}'"
            );
        }
        Err(err) => {
            println!("WARN   GNOME extension lnxmac@matti.github.io not responding ({err})");
            println!("       Run ./install.sh, then log out and back in.");
            ok = false;
        }
    }

    if ok {
        ExitCode::SUCCESS
    } else {
        ExitCode::FAILURE
    }
}

fn cmd_status() -> ExitCode {
    match focus::query_focused_window() {
        Ok((wm_class, title)) => {
            let kind = AppKind::from_wm_class(&wm_class);
            println!("wm_class: {wm_class}");
            println!("title:    {title}");
            println!("mode:     {kind:?}");
            ExitCode::SUCCESS
        }
        Err(err) => {
            eprintln!("ERROR: GNOME extension not responding: {err}");
            ExitCode::FAILURE
        }
    }
}

fn forward_leds(keyboards: &mut [KeyboardDevice], leds: &[LedOut], verbose: bool) {
    for kb in keyboards {
        if let Err(err) = kb.write_leds(leds)
            && verbose
        {
            eprintln!("lnxmac: failed to write LEDs to {}: {err}", kb.name);
        }
    }
}

fn sync_leds(keyboards: &mut [KeyboardDevice], led_state: &LedState, verbose: bool) {
    for kb in keyboards {
        let sync = led_state.sync_events(kb.led_mask());
        if !sync.is_empty()
            && let Err(err) = kb.write_leds(&sync)
            && verbose
        {
            eprintln!("lnxmac: failed to sync LEDs to {}: {err}", kb.name);
        }
    }
}

fn gdbus_call(
    dest: &str,
    object_path: &str,
    method: &str,
) -> std::io::Result<std::process::ExitStatus> {
    Command::new("gdbus")
        .args([
            "call",
            "--session",
            "--timeout",
            "3",
            "--dest",
            dest,
            "--object-path",
            object_path,
            "--method",
            method,
        ])
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .status()
}

fn run_shortcut(action: TapAction, at: SystemTime) {
    // Neither a slow GNOME response nor a watch mark may block the keyboard.
    if let Err(err) = std::thread::Builder::new().spawn(move || {
        let result = match action {
            TapAction::Lock => gdbus_call(
                "org.gnome.ScreenSaver",
                "/org/gnome/ScreenSaver",
                "org.gnome.ScreenSaver.Lock",
            ),
            TapAction::FreezeWatch => {
                let at_ms = at
                    .duration_since(UNIX_EPOCH)
                    .map_or(0, |d| d.as_millis() as u64)
                    .to_string();
                Command::new("freezewatch")
                    .args(["mark", "--source", "prtsc-double-tap", "--at-ms", &at_ms])
                    .stdin(Stdio::null())
                    .stdout(Stdio::null())
                    .status()
            }
            TapAction::SummonWindow => gdbus_call(
                "org.gnome.Shell",
                "/io/github/matti/Lnxmaster",
                "io.github.matti.Lnxmaster.SummonWindow",
            ),
            TapAction::ScreenWtf => {
                let at_ms = at
                    .duration_since(UNIX_EPOCH)
                    .map_or(0, |d| d.as_millis() as u64)
                    .to_string();
                Command::new("screenwtf")
                    .args(["mark", "--source", "f7-double-tap", "--at-ms", &at_ms])
                    .stdin(Stdio::null())
                    .stdout(Stdio::null())
                    .status()
            }
        };
        match result {
            Ok(status) if status.success() => {}
            Ok(status) => eprintln!("lnxmac: {action:?} failed: {status}"),
            Err(err) => eprintln!("lnxmac: cannot run {action:?}: {err}"),
        }
    }) {
        eprintln!("lnxmac: cannot start {action:?} worker: {err}");
    }
}

fn cmd_run(verbose: bool) -> ExitCode {
    install_signal_handlers();

    let mut vkbd = match VirtualKeyboard::create() {
        Ok(v) => v,
        Err(err) => {
            eprintln!("ERROR: failed to open /dev/uinput: {err}");
            eprintln!("Run ./install.sh (udev rule + input group), then log out and back in.");
            return ExitCode::FAILURE;
        }
    };

    let mut scanner = DeviceScanner::new();
    let mut devices: Vec<KeyboardDevice> = Vec::new();
    scanner.attach_new_keyboards(&mut devices, verbose);
    if !devices.iter().any(|d| d.source == InputSource::Keyboard) {
        eprintln!("NOTE: no keyboards found yet, waiting for devices...");
    } else if verbose {
        eprintln!("lnxmac: running ({} input device(s))", devices.len());
    }

    let current_app = Arc::new(AtomicU8::new(AppKind::Gui as u8));
    let stop = Arc::new(AtomicBool::new(false));
    let _watcher = focus::spawn_focus_watcher(Arc::clone(&current_app), Arc::clone(&stop), verbose);

    let mut remapper = Remapper::new();
    let mut led_state = LedState::new();
    let mut ipc_server = IpcServer::bind(verbose);
    let vt_switcher = vt::VtSwitcher::spawn(verbose);
    let mut events: Vec<InputEvent> = Vec::with_capacity(64);
    let mut led_updates: Vec<LedOut> = Vec::with_capacity(8);
    let mut last_scan = Instant::now();

    while !STOP_FLAG.load(Ordering::Relaxed) {
        if last_scan.elapsed() >= Duration::from_secs(2) {
            let prev_len = devices.len();
            scanner.attach_new_keyboards(&mut devices, verbose);
            if devices.len() > prev_len {
                sync_leds(&mut devices[prev_len..], &led_state, verbose);
            }
            last_scan = Instant::now();
        }

        let listener_fd = ipc_server.listener_fd();
        let client_fds = ipc_server.client_fds();
        let mut fds: Vec<libc::pollfd> = Vec::with_capacity(
            1 + devices.len() + usize::from(listener_fd.is_some()) + client_fds.len(),
        );
        fds.push(libc::pollfd {
            fd: vkbd.fd(),
            events: libc::POLLIN,
            revents: 0,
        });
        for kb in &devices {
            fds.push(libc::pollfd {
                fd: kb.fd(),
                events: libc::POLLIN,
                revents: 0,
            });
        }
        let listener_poll_idx = listener_fd.map(|fd| {
            let idx = fds.len();
            fds.push(libc::pollfd {
                fd,
                events: libc::POLLIN,
                revents: 0,
            });
            idx
        });
        let clients_start_idx = fds.len();
        for fd in &client_fds {
            fds.push(libc::pollfd {
                fd: *fd,
                events: libc::POLLIN,
                revents: 0,
            });
        }

        let timeout = remapper
            .tap_window_left(SystemTime::now())
            .map_or(250, |left| {
                left.as_nanos().div_ceil(1_000_000).min(250) as i32
            });
        let rc = unsafe { libc::poll(fds.as_mut_ptr(), fds.len() as libc::nfds_t, timeout) };
        if rc < 0 {
            let err = std::io::Error::last_os_error();
            if err.kind() == std::io::ErrorKind::Interrupted {
                continue;
            }
            eprintln!("ERROR: poll failed: {err}");
            break;
        }

        let uinput_revents = fds[0].revents;
        if (uinput_revents & (libc::POLLERR | libc::POLLHUP | libc::POLLNVAL)) != 0 {
            eprintln!("ERROR: /dev/uinput closed unexpectedly");
            break;
        }
        if (uinput_revents & libc::POLLIN) != 0 {
            events.clear();
            match vkbd.read_events(&mut events) {
                Ok(()) => {
                    led_updates.clear();
                    for ev in &events {
                        if let Some(led) = led_state.apply_event(ev.r#type, ev.code, ev.value) {
                            led_updates.push(led);
                        }
                    }
                    if !led_updates.is_empty() {
                        forward_leds(&mut devices, &led_updates, verbose);
                    }
                }
                Err(err) => {
                    eprintln!("ERROR: uinput read failed: {err}");
                    break;
                }
            }
        }

        let dev_end = 1 + devices.len();
        let mut disconnected = Vec::new();
        for (idx, pfd) in fds[1..dev_end].iter().enumerate() {
            if (pfd.revents & (libc::POLLERR | libc::POLLHUP | libc::POLLNVAL)) != 0 {
                disconnected.push(idx);
                continue;
            }
            if (pfd.revents & libc::POLLIN) == 0 {
                continue;
            }
            events.clear();
            if let Err(err) = devices[idx].read_events(&mut events) {
                if verbose {
                    eprintln!(
                        "lnxmac: keyboard disconnected ({}): {err}",
                        devices[idx].name
                    );
                }
                disconnected.push(idx);
                continue;
            }

            let app = AppKind::from_u8(current_app.load(Ordering::Relaxed));
            let source = devices[idx].source;
            for ev in &events {
                if ev.r#type != EV_KEY {
                    continue;
                }
                if source == InputSource::Keyboard {
                    let released = ipc_server.on_physical_key(ev.code, ev.value, &mut led_state);
                    if !released.is_empty() {
                        forward_leds(&mut devices, &released, verbose);
                    }
                }
                let (out, action) =
                    remapper.handle_input(app, source, ev.code, ev.value, ev.timestamp());
                if let Some(action) = action {
                    run_shortcut(action, ev.timestamp());
                }
                if let Err(err) = vkbd.emit_all(&out) {
                    eprintln!("ERROR: uinput write failed: {err}");
                }
                if let Some(vt_cmd) = remapper.take_vt_command() {
                    vt_switcher.dispatch(vt_cmd);
                }
            }
        }

        if let Some(idx) = listener_poll_idx
            && (fds[idx].revents & libc::POLLIN) != 0
        {
            ipc_server.accept_pending(verbose);
        }

        if !client_fds.is_empty() {
            let mut ready_fds: Vec<RawFd> = Vec::new();
            let mut closed_fds: Vec<RawFd> = Vec::new();
            for (i, pfd) in fds[clients_start_idx..].iter().enumerate() {
                let fd = client_fds[i];
                if (pfd.revents & (libc::POLLERR | libc::POLLHUP | libc::POLLNVAL)) != 0 {
                    closed_fds.push(fd);
                }
                if (pfd.revents & libc::POLLIN) != 0 {
                    ready_fds.push(fd);
                }
            }
            if !ready_fds.is_empty() || !closed_fds.is_empty() {
                let outcome = ipc_server.process_clients(&ready_fds, &closed_fds, &mut led_state);
                if !outcome.leds.is_empty() {
                    forward_leds(&mut devices, &outcome.leds, verbose);
                }
                if outcome.paste_requested {
                    let app = AppKind::from_u8(current_app.load(Ordering::Relaxed));
                    let chord = paste_chord(app.is_terminal());
                    if let Err(err) = vkbd.emit_all(&chord) {
                        eprintln!("ERROR: uinput paste write failed: {err}");
                    }
                }
            }
        }

        if let Err(err) = vkbd.emit_all(&remapper.expire_tap(SystemTime::now())) {
            eprintln!("ERROR: uinput write failed: {err}");
        }

        for idx in disconnected.into_iter().rev() {
            let removed = devices.remove(idx);
            scanner.forget_path(&removed.path);
        }
    }

    stop.store(true, Ordering::Relaxed);
    let restored_leds = led_state.release_all_overrides();
    if !restored_leds.is_empty() {
        forward_leds(&mut devices, &restored_leds, verbose);
    }
    let cleanup = remapper.release_all();
    let _ = vkbd.emit_all(&cleanup);
    drop(devices);
    ExitCode::SUCCESS
}

fn main() -> ExitCode {
    let args: Vec<String> = env::args().skip(1).collect();
    let mut verbose = false;
    let mut subcmd: Option<&str> = None;

    for arg in &args {
        match arg.as_str() {
            "-h" | "--help" => {
                print_help();
                return ExitCode::SUCCESS;
            }
            "-v" | "--verbose" => verbose = true,
            "run" | "check" | "status" => subcmd = Some(arg.as_str()),
            other => {
                eprintln!("Unknown argument: {other}");
                print_help();
                return ExitCode::FAILURE;
            }
        }
    }

    match subcmd.unwrap_or("run") {
        "run" => cmd_run(verbose),
        "check" => cmd_check(),
        "status" => cmd_status(),
        _ => ExitCode::FAILURE,
    }
}
