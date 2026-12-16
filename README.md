# lnxmac

macOS-style keyboard behavior for Linux (GNOME on Wayland), designed for PC / ThinkPad Finnish ISO keyboards.

## Physical bottom row

| Physical key | Role | Behavior |
|---|---|---|
| Left Ctrl | Control (`^`) | Emacs / Cocoa line editing in GUI apps (`Ctrl+A` Home, `Ctrl+E` End, `Ctrl+K/U/W/B/F/P/N/D/H`). Pure `Ctrl` in terminals and Emacs (`Ctrl+C`, `Ctrl+A`, `Ctrl+E`, `Ctrl+D`, `Ctrl+R`). |
| Left Win (Super) | Option (`⌥`) + Linux `Alt` | Word navigation/deletion (`Opt+Left/Right/Backspace/Delete`), Mac Finnish special chars (`Opt+2=@`, `Opt+7=\|`, `Opt+Shift+7=\`, `Opt+8=[`, `Opt+9=]`, `Opt+Shift+8={`, `Opt+Shift+9=}`, `Opt+¨=~`), and real Linux `Alt` fallback (`Opt+F4`, `Opt+Enter`, terminal `Alt+...`). Bare tap never triggers Overview or Firefox menu bar. |
| Left Alt | Command (`⌘`) | GUI: `Ctrl+...` (`Cmd+A/C/V/X/Z/W/T/Q/L/R/F/S/P/...`), `Cmd+Click` = `Ctrl+Click`, `Cmd+Left/Right` = Home/End, `Cmd+Backspace` = delete line, `Cmd+Tab` = held `Alt+Tab`, `Cmd+Space` = `Ctrl+Alt+Space` (petlauncher), `Cmd+1..9` = `Alt+1..9` in Firefox and `Ctrl+1..9` in Chrome/VS Code. Terminal: `Cmd+C/V/T/W/N/Q/F/A` = `Ctrl+Shift+...`, `Cmd+K` = `Ctrl+L`, `Cmd+1..9` = `Alt+1..9`, unmapped `Cmd+<key>` swallowed safely. |
| Copilot key | Real GNOME `Super` | Firmware `Win+Shift+F23` chord becomes pure `Super` (GNOME Overview and `Super+...` shortcuts). |
| Right Alt (AltGr) | Finnish AltGr | Untouched (`@ £ $ € { [ ] } \ \| ~`). |
| Caps Lock | `onair` push-to-talk | Swallowed by `evdev` remapper and exposed via IPC (`lnxmac.sock`) for `onair`; `Shift + Cmd` triggers Rektangel (`<Mod3>`) and `Ctrl + Shift + Cmd` triggers Rektangel `<Hyper><Shift>` shortcuts. |

Full mapping table: [docs/keymap.md](docs/keymap.md).

## Install

Build the release binary and run the installer:

```sh
cargo build --release
./install.sh
```

Then log out and back in so GNOME Wayland loads `lnxmac@matti.github.io` and the `input` group takes effect. Check with:

```sh
lnxmac check
```

## Notes on Leike

`lnxmac` intercepts `LeftAlt+C/V/X` at the kernel `evdev` layer before GNOME Shell sees `<Alt>c`/`<Alt>v`, so `Cmd+C`/`Cmd+V`/`Cmd+X` work directly everywhere (including terminals). `Cmd+Shift+V` (`LeftAlt+Shift+V`) is mapped globally to `Ctrl+Alt+V` (`<Control><Alt>v`) to open Leike's clipboard history.
