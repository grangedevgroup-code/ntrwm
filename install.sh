#!/bin/bash
# Builds ntrwm, installs it with everything it needs, and adds it to the login screen.
# Run it again to update. Run it with --remove to uninstall.
set -euo pipefail
cd "$(dirname "$(readlink -f "$0")")"

build_packages=(base-devel pkgconf rustup)
desktop_packages=(
    libdisplay-info libinput libxkbcommon mesa pixman seatd systemd-libs wayland
    xorg-xwayland xdg-desktop-portal xdg-desktop-portal-gtk xdg-desktop-portal-wlr xdg-user-dirs xdg-utils
    pipewire pipewire-pulse wireplumber libpulse networkmanager
    foot pcmanfm gvfs swaylock polkit-gnome
    adwaita-cursors adwaita-icon-theme dconf gnome-themes-extra gsettings-desktop-schemas ttf-liberation
)

fail() {
    echo "$1" >&2
    exit 1
}

remove() {
    sudo rm -f /usr/local/bin/ntrwm /usr/local/bin/ntrwm-session \
        /usr/share/wayland-sessions/ntrwm.desktop /usr/share/xdg-desktop-portal/ntrwm-portals.conf
    echo "ntrwm was removed. Your settings in ~/.config/ntrwm and the installed packages were kept."
}

install_packages() {
    # An installed PulseAudio would conflict with the PipeWire replacement, so it stays if it is there.
    if pacman -Q pulseaudio >/dev/null 2>&1; then
        desktop_packages=("${desktop_packages[@]/pipewire-pulse/}")
    fi
    # A Rust toolchain from the distribution conflicts with rustup and is new enough.
    if pacman -Q rust >/dev/null 2>&1; then
        build_packages=("${build_packages[@]/rustup/}")
    fi
    local wanted missing
    wanted=$(printf '%s\n' "${build_packages[@]}" "${desktop_packages[@]}" | sed '/^$/d')
    missing=$(pacman -T $wanted || true)
    if [ -n "$missing" ]; then
        sudo pacman -S --needed --noconfirm $missing
    fi
    if command -v rustup >/dev/null && ! rustup default >/dev/null 2>&1; then
        rustup default stable
    fi
}

start_services() {
    # Another network service keeps its job.
    local service
    for service in systemd-networkd iwd dhcpcd connman; do
        if systemctl is-enabled --quiet "$service" 2>/dev/null; then
            return
        fi
    done
    sudo systemctl enable --now NetworkManager
}

[ "$(id -u)" -ne 0 ] || fail "Run this as your normal user. It asks for the administrator password when needed."
if [ "${1:-}" = "--remove" ]; then
    remove
    exit
fi
command -v pacman >/dev/null || fail "This installer supports Arch Linux and distributions based on it. See the README for a manual installation."

install_packages
cargo build --release --locked
sudo install -Dm755 target/release/ntrwm /usr/local/bin/ntrwm
sudo install -Dm755 session/ntrwm-session /usr/local/bin/ntrwm-session
sudo install -Dm644 session/ntrwm.desktop /usr/share/wayland-sessions/ntrwm.desktop
sudo install -Dm644 session/ntrwm-portals.conf /usr/share/xdg-desktop-portal/ntrwm-portals.conf
start_services
xdg-user-dirs-update

echo
echo "ntrwm is installed. Log out and choose ntrwm on the login screen, or run ntrwm-session from a text console."
echo "To try it in a window first, run ntrwm --nested."
