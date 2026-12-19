# 95rwm

A Wayland window manager written in Rust with a complete desktop built in. It looks like a mid-nineties PC, comes in a light and a dark theme, and needs no configuration.

One process draws the windows, taskbar, Start menu, desktop icons, dialogs and notifications. When nothing on the screen changes, it does no work.

## Install

On Arch Linux and distributions based on it:

```
./install.sh
```

The installer adds the packages 95rwm needs, builds it and adds it to the login screen. Run it again to update, or with `--remove` to uninstall.

On other systems, install the libraries libdisplay-info, libinput, libxkbcommon, libseat, libudev, mesa (gbm and EGL) and wayland with their development files, and a current stable Rust. Then run `cargo build --release` and copy the files as the end of `install.sh` does.

## Try it in a window

```
95rwm --nested
```

## What is included

- Start menu with search, taskbar, system tray, clock, volume, network and battery
- Desktop icons from your Desktop folder, background pictures and a Run dialog
- Window snapping, minimize, maximize, show desktop, cascade and tile
- Notifications, screenshots, screen lock, and turning the screen off when idle
- X11 programs through Xwayland
- Several screens with their own resolution and size
- Settings dialog for themes, screens, keyboard, mouse and power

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
| Super+L | Lock the screen |
| Super+1 to Super+9 | Switch to a window on the taskbar |
| Print | Take a screenshot |
| Ctrl+Alt+Delete | Shut down, restart, sleep or log out |

## Files

Settings are in `~/.config/95rwm/config.toml`. The settings dialog writes the same file.

The log of the current session is in `~/.local/state/95rwm/session.log`. Set `RWM95_LOG=debug` for more detail.

## License

See [LICENSE](LICENSE). The bundled Liberation Sans fonts have their own license in `resources/fonts`.
