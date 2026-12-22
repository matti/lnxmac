# Keymap reference

## Double taps

Press F9/PrtSc twice less than 350 ms apart to send a panic mark with the evdev
press timestamp to `freezewatch mark --source prtsc-double-tap --at-ms <ms>` in the
background (falling back to a 10-second capture if `freezewatch.service` is stopped).
The service needs `freezewatch` on its PATH. A single F9 or Print Screen waits up to
350 ms. Modified shortcuts such as Shift+Print Screen go through immediately.

Press the ThinkPad F12/star key twice less than 350 ms apart to lock GNOME on the second press.
Either Fn mode works. Release the key between presses and leave other keys up.
An ordinary F12 tap waits up to 350 ms so a double tap does not open developer tools.
Modified F12 shortcuts still go through immediately.

Press F11 twice less than 350 ms apart to summon the window pinned from its titlebar
right-click menu (`Summon with Double F11`, handled by `lnxmaster@matti.github.io`) to the
current workspace and focus. Either Fn mode works (`KEY_F11` on the keyboard or ThinkPad
Extra Buttons F11 hotkeys `KEY_KEYBOARD`, `KEY_HANGUP_PHONE`, `KEY_LINK_PHONE`,
`KEY_FN_F11`). A single F11 tap waits up to 350 ms; modified shortcuts such as `Shift+F11`
and `Ctrl+Alt+F11` go through immediately.

Press F7 or Fn+F7 twice less than 350 ms apart to send a display-glitch mark with the
evdev press timestamp to `screenwtf mark --source f7-double-tap --at-ms <ms>` in the
background (`screenwtf.service` then analyzes the incident and sends a local Maildir report).
Either Fn mode works (`KEY_F7` on the keyboard or ThinkPad Extra Buttons display-switch
hotkeys `KEY_SWITCHVIDEOMODE`, `KEY_DISPLAYTOGGLE`, `KEY_FN_F7`). A single F7 tap waits up
to 350 ms; modified shortcuts such as `Shift+F7` and `Ctrl+Alt+F7` go through immediately.

The star sends `KEY_BOOKMARKS` on `ThinkPad Extra Buttons`. The F9/screenshot hotkeys can
also report `KEY_NOTIFICATION_CENTER` or `KEY_SELECTIVE_SCREENSHOT` there. The F7/display
hotkey can report `KEY_SWITCHVIDEOMODE`. lnxmac observes this device without grabbing it,
so the desktop still receives these events and handles other hotkeys and switches.

## GUI applications (Firefox, Chromium, VS Code, GTK, Qt, Electron)

### Command (physical Left Alt)

| Physical | Output | Effect |
|---|---|---|
| `Cmd + C / V / X / A / Z / S / F / G / T / W / Q / N / O / P / L / R / K / B / I / U` | `Ctrl + <key>` | Standard shortcuts (preserves `Shift`, e.g. `Cmd+Shift+Z` Redo, `Cmd+Shift+T` Reopen tab) |
| `Cmd + Click` / `Cmd + Scroll` | `Ctrl + Click` / `Ctrl + Scroll` | Open link in new tab, jump to definition, zoom |
| `Cmd + Left / Right` | `Home / End` | Start / end of line (with `Shift`: select) |
| `Cmd + Up / Down` | `Ctrl + Home / End` | Start / end of document (with `Shift`: select) |
| `Cmd + Backspace` | `Shift+Home, Backspace` | Delete to start of line |
| `Cmd + Delete` | `Shift+End, Delete` | Delete to end of line |
| `Cmd + Tab` / `Cmd + §` | `Alt + Tab` / `Alt + §` (held) | Switch applications / switch windows of same app |
| `Cmd + Space` | `Ctrl + Alt + Space` | Launcher (`petlauncher`) |
| `Cmd + Shift + V` | `Ctrl + Alt + V` | Clipboard history (`leike`) |
| `Cmd + H` / `Cmd + M` | `Super + H` | Minimize / hide window |
| `Cmd + Shift + M` | `Alt + P` (Firefox) / `Ctrl + Shift + M` (other) | Switch Firefox profiles (Profiles menu) / other apps untouched |
| `Cmd + Shift + 2` | `Ctrl + Shift + 2` | Global custom shortcut (Shotteri) |
| `Cmd + Shift + 4` / `3` | `Print` / `Shift + Print` | GNOME screenshot UI / full screenshot |
| `Shift + Cmd + <Rektangel key>` | `Mod3 + <key>` | Rektangel window tiling (`Arrows`, `Enter`, `Space`, `.`, `-`, `+`, `BackSpace`) |
| `Shift + Cmd + Å / ¨ / Ä / '` or `Ctrl + Shift + Cmd + Arrows` | `Mod3 + Shift + Arrows` | Rektangel quarter tiling (top-left, top-right, bottom-left, bottom-right) |
| `Cmd + 1..9` | `Alt + 1..9` (Firefox) / `Ctrl + 1..9` (other) | Switch browser/editor tabs |

### Control (physical Left Ctrl) - macOS Cocoa / Emacs editing

| Physical | Output | Effect |
|---|---|---|
| `Ctrl + A / E` | `Home / End` | Start / end of line (with `Shift`: select) |
| `Ctrl + B / F / P / N` | `Left / Right / Up / Down` | Cursor movement (with `Shift`: select) |
| `Ctrl + D / H` | `Delete / Backspace` | Delete char forward / backward |
| `Ctrl + K` | `Shift+End, Backspace` | Kill to end of line |
| `Ctrl + U` | `Shift+Home, Backspace` | Kill to start of line |
| `Ctrl + W` | `Ctrl + Backspace` | Kill previous word |
| Other `Ctrl + <key>` | `Ctrl + <key>` | Passed through (`Ctrl+Tab`, `Ctrl+PageUp/Down`, etc.) |

### Option (physical Left Win)

| Physical | Output | Effect |
|---|---|---|
| `Opt + Left / Right` | `Ctrl + Left / Right` | Move by word (with `Shift`: select word) |
| `Opt + Backspace / Delete` | `Ctrl + Backspace / Delete` | Delete word left / right |
| `Opt + Cmd + I / J / C` | `Ctrl + Shift + I / J / C` | Browser DevTools / Console / Inspector |
| `Opt + Cmd + F` | `Ctrl + H` | Find and Replace |
| `Opt + Cmd + Left / Right` | `Ctrl + PageUp / PageDown` | Previous / next tab |
| `Opt + <other>` | `Alt + <other>` | Real Linux Alt (`Opt+F4`, `Opt+Enter`, etc.) |

## Terminals (`Ptyxis`, `Alacritty`, `Ghostty`, `kitty`, `WezTerm`, `gnome-terminal`, `foot`, `konsole`)

- Physical `Ctrl + <key>` passes straight through untouched (`Ctrl+C`, `Ctrl+A`, `Ctrl+E`, `Ctrl+D`, `Ctrl+R`, `Ctrl+Z`, `Ctrl+W`, `Ctrl+U`, `Ctrl+K`, etc.).
- `Cmd + C / V / X / T / W / N / Q / F / A` -> `Ctrl + Shift + <key>`
- `Cmd + K` -> `Ctrl + L` (clear screen)
- `Cmd + 1..9` -> `Alt + 1..9` (Ptyxis tabs)
- `Cmd + + / - / 0 / ,` -> `Ctrl + + / - / 0 / ,` (zoom / preferences)
- `Cmd + Tab / § / Space / H / M` -> same global GNOME shortcuts as in GUI
- `Cmd + Click` -> `Ctrl + Click` (open URLs)
- Unmapped `Cmd + <key>` is swallowed (so `Cmd+D` never sends `Ctrl+D` EOF)
- `Opt + Left / Right` -> `Alt + b / f` (word movement in bash/zsh/fish/readline)
- `Opt + Backspace` -> `Alt + Backspace` (delete word)

## PyTTY (`com.perkelelabs.PyTTY`, legacy `dev.kukka.Kukka`) - full iTerm2 shortcuts

Physical `Ctrl` and `Opt` behave identically to Terminals above. `Cmd` maps directly to PyTTY's Linux shortcuts (and matching `[keybindings]` in `~/.config/pytty/config.toml` where GNOME steals defaults or Linux has no default):

| Physical | Output | PyTTY action |
|---|---|---|
| `Cmd + D` / `Cmd + Shift + D` | `Super + D` / `Super + Shift + D` | Split right / Split down |
| `Cmd + N` / `Cmd + T` / `Cmd + Shift + T` | `Ctrl + Shift + N` / `T` / `Super + Shift + T` | New window / New tab / New tab at start |
| `Cmd + W` / `Cmd + Shift + W` / `Cmd + Opt + W` / `Cmd + Q` | `Ctrl + Shift + W` / `Super + Shift + W` / `Ctrl + Shift + Q` / `Super + Q` | Close pane / Close tab / Close window / Quit |
| `Cmd + Opt + Arrows` | `Ctrl + Shift + Super + Arrows` | Focus pane left/right/up/down |
| `Cmd + Opt + 8 / 9` (FI `Cmd + [ / ]`) or `Cmd + [ / ]` | `Ctrl + Alt + 8 / 9` | Previous / Next pane |
| `Cmd + Ctrl + Arrows` / `Cmd + Ctrl + =` | `Ctrl + Super + Arrows` / `Ctrl + Super + 0` | Resize pane / Equalize panes |
| `Cmd + Shift + Enter` / `Cmd + Opt + P` | `Ctrl + Shift + Enter` / `Ctrl + Shift + Alt + P` | Zoom pane / Pin pane |
| `Cmd + Left / Right` or `Cmd + Opt + Shift + 8 / 9` | `Ctrl + PageUp / PageDown` | Previous / Next tab |
| `Cmd + Shift + Left / Right` | `Ctrl + Shift + PageUp / PageDown` | Move tab left / right |
| `Cmd + 1..9` | `Alt + 1..9` | Select tab 1..8 / last tab |
| `Cmd + C / V / A` / `Cmd + Shift + C` (or `L`) / `Cmd + Shift + A` | `Ctrl + Shift + C / V / A / L` / `Super + Shift + A` | Copy / Paste / Select all / Copy last command and output / Select last output |
| `Cmd + F` / `Cmd + Shift + F` / `Cmd + G` / `Cmd + Shift + G` | `Ctrl + Shift + F` / `Ctrl + Shift + Alt + F` / `F3` / `Shift + F3` | Find / Find globally / Find next / Find previous |
| `Cmd + K` | `Ctrl + Shift + K` | Clear scrollback |
| `Cmd + Up / Down` / `Cmd + Shift + Up / Down` | `Super + Shift + U / J` / `Ctrl + Shift + Z / X` | Scroll line / Jump to previous/next prompt |
| `Ctrl + Shift + Up / Down` | unchanged | Move tab to first / last (pytty config) |
| `Cmd + PageUp / PageDown` / `Cmd + Home / End` | `Shift + PageUp / PageDown` / `Ctrl + Shift + Home / End` | Scroll page / top / bottom |
| `Cmd + Shift + I` / `Cmd + Shift + E` / `Cmd + Shift + P` | `Ctrl + Shift + I` / `Super + Shift + E` / `Ctrl + Shift + P` | Broadcast / Timestamps / Command palette |
| `Cmd + + / - / 0` | `Ctrl + + / - / 0` | Zoom in / out / reset |
| `Cmd + Enter` / `Cmd + Ctrl + F` | `F11` | Toggle fullscreen |
| `Cmd + ,` / `Cmd + Opt + ,` / `Cmd + Shift + ,` / `Cmd + Shift + 7` (FI `Cmd + /`) | `Ctrl + ,` / `Ctrl + Alt + ,` / `Ctrl + Shift + ,` / `Ctrl + Shift + 7` | Settings / Open config / Reload config / Keyboard shortcuts |

## Mac Finnish Option characters (both GUI and Terminal, alongside untouched AltGr)

| Physical | Output (Finnish XKB `fi`) | Character |
|---|---|---|
| `Opt + 2` | `AltGr + 2` | `@` |
| `Opt + 3` | `AltGr + 3` | `£` |
| `Opt + 4` | `AltGr + 4` | `$` |
| `Opt + E` | `AltGr + E` | `€` |
| `Opt + 7` | `AltGr + <` | `\|` |
| `Opt + Shift + 7` | `AltGr + +` | `\` |
| `Opt + 8` | `AltGr + 8` | `[` |
| `Opt + 9` | `AltGr + 9` | `]` |
| `Opt + Shift + 8` | `AltGr + 7` | `{` |
| `Opt + Shift + 9` | `AltGr + 0` | `}` |
| `Opt + ¨` | `AltGr + ¨` | `~` (dead tilde) |
| `Opt + -` | `AltGr + -` | en dash |
| `Opt + Shift + -` | `AltGr + Shift + M` | em dash |

## Global VT switching (direct via `systemd-logind`, works on every VT)

| Physical | Effect |
|---|---|
| `Ctrl + Left / Right` | Previous / next VT (wraps across `vt2..=vt10`) |
| `Ctrl + Up` | Surface to Wayland (`vt2`) from any VT (remembers origin VT) |
| `Ctrl + Down` | Return from Wayland (`vt2`) to the VT you surfaced from |
| `Ctrl + Alt + F1..F12` | Direct jump to `vt1..vt12` |
