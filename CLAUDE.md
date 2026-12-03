# lnxmac

- Rust CLI & `evdev`/`uinput` daemon (edition 2024) + GNOME Shell 46-51 extension (`lnxmac@matti.github.io`).
- Only dependency is `libc` so it builds fast and has zero libgio/libdbus ABI coupling (`gdbus` is used for the GNOME focus watcher).
- All remapping logic lives in the pure state machine `src/state.rs` (`Remapper::handle_key`) so every shortcut, modifier release order, repeat, and app context is unit-tested without hardware.
- User-facing CLI output is in English. No em/en dashes in code or docs.
- Gate: `cargo fmt --check && cargo clippy --all-targets -- -D warnings && cargo test`.
- Never run `lnxmac run` inside automated tests or unprompted on a dev machine without explicit confirmation: it grabs physical keyboard devices via `EVIOCGRAB`.
