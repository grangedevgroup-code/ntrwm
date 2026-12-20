# ntrwm

A Wayland window manager written in Rust with a complete desktop built in. It can look like five generations of Windows, from 95 to 11, each in light and dark, and needs no configuration.

One process draws the windows, taskbar, Start menu, desktop icons, dialogs and notifications. When nothing on the screen changes, it does no work.

## Install

```
curl -fsSL https://raw.githubusercontent.com/grangedevgroup-code/ntrwm/HEAD/install.sh | bash
```

Or run `./install.sh` in a copy of this repository.

The installer supports distributions with pacman, apt or dnf. It adds the packages ntrwm needs, builds it, installs the We10X icon theme, turns on the network, Bluetooth and power mode services, and adds ntrwm to the login screen. Run it again to update, or with `--remove` to uninstall.

On other systems, install the libraries libdisplay-info, libinput, libxkbcommon, libseat, libudev, mesa (gbm and EGL) and wayland with their development files, and a current stable Rust. Then run `cargo build --release` and copy the files as the end of `install.sh` does.

## Try it in a window

```
ntrwm --nested
```

## What is included

- Five styles, each with its own Start menu, taskbar, window frames and dialogs. Change them at any time
- Taskbar on any side of the screen, with pinned programs
- Tray panel with Wi-Fi, Bluetooth, sound devices, volume, microphone, brightness, power mode, clipboard history, notifications and a calendar
- A switch that blocks sleep and screen locking
- Night light with a strength and a schedule
- A calendar with events and reminders, saved in `~/.local/share/ntrwm/calendar.ics`
- Desktop files with open with, cut, copy, paste, rename, delete and properties
- A New menu with about 60 file types, from Word documents and pictures to archives and scripts
- A level on the screen while volume, microphone or brightness change
- Window previews on the taskbar, with Alt+Tab, and in a task view
- Built-in and own background pictures, and a Run dialog
- Window snapping, minimize, maximize, show desktop, cascade and tile
- Notifications, screenshots, screen lock, and turning the screen off when idle
- X11 programs through Xwayland, sharp at any screen scale
- Several screens with their own resolution and size
- Mouse, trackpad, touchscreen and keyboard. Hold a finger on the desktop for the right-click menu
- Settings dialog for styles, themes, screens, keyboard, mouse and power

## Keys

| Key | Action |
| --- | --- |
| Super | Open the Start menu, then type to search |
| Alt+Tab | Switch windows |
| Alt+F4 or Super+Q | Close the window |
| Super+arrow keys | Snap, maximize, restore or minimize |
| Super+D | Show the desktop |
| Super+E | Open your files |
| Super+R | Run a program |
| Super+T | Open a terminal |
| Super+B | Open the web browser |
| Super+I | Settings |
| Super+A | Quick settings, or sound in the styles without them |
| Super+N | Notifications and calendar |
| Super+V | Clipboard history |
| Super+P | Display |
| Shift+volume keys | Change the microphone |
| F2, Delete, Ctrl+C, Ctrl+X, Ctrl+V | Work on desktop files |
| Super+L | Lock the screen |
| Super+1 to Super+9 | Switch to a window on the taskbar |
| Print | Take a screenshot |
| Ctrl+Alt+Delete | Shut down, restart, sleep or log out |

## Files

Settings are in `~/.config/ntrwm/config.toml`. The settings dialog writes the same file.

The log of the current session is in `~/.local/state/ntrwm/session.log`. Set `NTRWM_LOG=debug` for more detail.

## License

ntrwm is free software under the [MIT License](LICENSE). The bundled Liberation Sans and Selawik fonts have their own licenses in `resources/fonts`.
