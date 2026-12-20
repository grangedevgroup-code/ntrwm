#!/bin/bash
# Installs or updates ntrwm with everything it needs, or uninstalls it with --remove.
set -euo pipefail

source_address="${NTRWM_SOURCE:-https://github.com/grangedevgroup-code/ntrwm/archive/HEAD.tar.gz}"
icons_commit=0f52ff2dce554146f8f76ab2c7a5968fd773400d
icons_address="https://github.com/yeyushengfan258/We10X-icon-theme/archive/$icons_commit.tar.gz"
icons_sha256=77a103035d9628423d3ca080e09eb73b262bdc1fe51bfe34ae8b86990109f91c
work_folder=

fail() {
    echo "$1" >&2
    exit 1
}

# Deletes the temporary folder this script made.
clean_up() {
    case "$work_folder" in
        */ntrwm-install.*) rm -rf -- "$work_folder" ;;
    esac
}

remove() {
    sudo rm -f /usr/local/bin/ntrwm /usr/local/bin/ntrwm-session \
        /usr/share/wayland-sessions/ntrwm.desktop /usr/share/xdg-desktop-portal/ntrwm-portals.conf \
        /usr/share/applications/ntrwm-mimeapps.list
    sudo rm -rf /usr/share/themes/ntrwm /usr/share/themes/ntrwm-dark
    echo "ntrwm was removed. Your settings in ~/.config/ntrwm, the icons and the installed packages were kept."
}

install_arch_packages() {
    local packages=(
        base-devel pkgconf curl
        libdisplay-info libinput libxkbcommon mesa pixman seatd systemd-libs wayland
        xorg-xwayland xdg-desktop-portal xdg-desktop-portal-gtk xdg-desktop-portal-wlr xdg-user-dirs xdg-utils
        pipewire wireplumber libpulse networkmanager bluez bluez-utils
        foot pcmanfm gvfs swaylock polkit-gnome
        adwaita-cursors adwaita-icon-theme dconf gnome-themes-extra gsettings-desktop-schemas ttf-liberation
    )
    # An installed PulseAudio conflicts with its PipeWire replacement and stays.
    if ! pacman -Q pulseaudio >/dev/null 2>&1; then
        packages+=(pipewire-pulse)
    fi
    # Another power manager keeps its job.
    if ! pacman -Q tlp >/dev/null 2>&1 && ! pacman -Q tuned-ppd >/dev/null 2>&1; then
        packages+=(power-profiles-daemon)
    fi
    if ! command -v cargo >/dev/null; then
        packages+=(rustup)
    fi
    local missing
    missing=$(pacman -T "${packages[@]}" || true)
    if [ -n "$missing" ]; then
        # shellcheck disable=SC2086
        sudo pacman -S --needed --noconfirm $missing
    fi
}

install_debian_packages() {
    sudo apt-get update
    sudo DEBIAN_FRONTEND=noninteractive apt-get install -y --no-install-recommends \
        build-essential pkg-config curl ca-certificates \
        libdisplay-info-dev libinput-dev libxkbcommon-dev libgbm-dev libegl-dev libpixman-1-dev libseat-dev libudev-dev libwayland-dev \
        xwayland xdg-desktop-portal xdg-desktop-portal-gtk xdg-desktop-portal-wlr xdg-user-dirs xdg-utils \
        pipewire pipewire-pulse wireplumber pulseaudio-utils network-manager bluez power-profiles-daemon \
        foot pcmanfm gvfs swaylock lxqt-policykit libglib2.0-bin \
        adwaita-icon-theme dconf-gsettings-backend gnome-themes-extra gsettings-desktop-schemas fonts-liberation
}

install_fedora_packages() {
    local packages=(
        gcc gcc-c++ make pkgconf-pkg-config curl
        libdisplay-info-devel libinput-devel libxkbcommon-devel mesa-libgbm-devel mesa-libEGL-devel pixman-devel
        libseat-devel systemd-devel wayland-devel
        xorg-x11-server-Xwayland xdg-desktop-portal xdg-desktop-portal-gtk xdg-desktop-portal-wlr xdg-user-dirs xdg-utils
        pipewire pipewire-pulseaudio wireplumber pulseaudio-utils NetworkManager NetworkManager-wifi bluez
        foot pcmanfm gvfs swaylock lxqt-policykit glib2
        adwaita-cursor-theme adwaita-icon-theme dconf gnome-themes-extra gsettings-desktop-schemas liberation-sans-fonts
    )
    if ! rpm -q power-profiles-daemon >/dev/null 2>&1; then
        packages+=(tuned-ppd)
    fi
    sudo dnf install -y "${packages[@]}"
}

install_rust() {
    if command -v rustup >/dev/null; then
        rustup default >/dev/null 2>&1 || rustup default stable
        return
    fi
    if command -v pacman >/dev/null && command -v cargo >/dev/null; then
        return
    fi
    # Stable distributions have a Rust that is too old.
    if [ ! -x "$HOME/.cargo/bin/cargo" ]; then
        curl --proto '=https' --tlsv1.2 -fsSL https://sh.rustup.rs | sh -s -- -y --profile minimal --no-modify-path
    fi
    export PATH="$HOME/.cargo/bin:$PATH"
}

install_icons() {
    if [ -d /usr/share/icons/We10X-dark ] && [ -d /usr/share/icons/We10X ]; then
        return
    fi
    local archive="$work_folder/icons.tar.gz"
    if ! curl -fsSL "$icons_address" -o "$archive"; then
        echo "The icons could not be downloaded. ntrwm works without them. Run this again to add them later." >&2
        return
    fi
    echo "$icons_sha256  $archive" | sha256sum --check --quiet || fail "The downloaded icons are damaged. Run this again."
    mkdir "$work_folder/icons"
    tar -xzf "$archive" -C "$work_folder/icons" --strip-components=1
    sudo bash "$work_folder/icons/install.sh" -d /usr/share/icons >/dev/null
}

start_services() {
    [ -d /run/systemd/system ] || return 0
    local service
    for service in bluetooth power-profiles-daemon tuned-ppd; do
        if systemctl cat "$service" >/dev/null 2>&1; then
            sudo systemctl enable --now "$service" || echo "$service could not be started." >&2
        fi
    done
    # Another network service keeps its job.
    for service in systemd-networkd iwd dhcpcd connman; do
        if systemctl is-enabled --quiet "$service" 2>/dev/null; then
            return 0
        fi
    done
    sudo systemctl enable --now NetworkManager
}

# Goes to the folder with the source and downloads it if needed.
enter_source() {
    local script="${BASH_SOURCE[0]:-}" folder
    if [ -f "$script" ]; then
        folder=$(dirname "$(readlink -f "$script")")
        if [ -f "$folder/Cargo.toml" ]; then
            cd "$folder"
            return
        fi
    fi
    mkdir "$work_folder/source"
    curl -fsSL "$source_address" | tar -xz -C "$work_folder/source" --strip-components=1 ||
        fail "The source could not be downloaded from $source_address."
    cd "$work_folder/source"
    # A fixed build folder makes the next update quick.
    export CARGO_TARGET_DIR="${XDG_CACHE_HOME:-$HOME/.cache}/ntrwm-build"
}

main() {
    [ "$(id -u)" -ne 0 ] || fail "Run this as your normal user. It asks for the administrator password when needed."
    if [ "${1:-}" = "--remove" ]; then
        remove
        return
    fi
    if command -v pacman >/dev/null; then
        install_arch_packages
    elif command -v apt-get >/dev/null; then
        install_debian_packages
    elif command -v dnf >/dev/null; then
        install_fedora_packages
    else
        fail "This installer supports distributions with pacman, apt or dnf. See the README for a manual installation."
    fi
    work_folder=$(mktemp -d "${TMPDIR:-/tmp}/ntrwm-install.XXXXXX")
    trap clean_up EXIT
    enter_source
    install_rust
    cargo build --release --locked
    sudo install -Dm755 "${CARGO_TARGET_DIR:-target}/release/ntrwm" /usr/local/bin/ntrwm
    sudo install -Dm755 session/ntrwm-session /usr/local/bin/ntrwm-session
    sudo install -Dm644 session/ntrwm.desktop /usr/share/wayland-sessions/ntrwm.desktop
    sudo install -Dm644 session/ntrwm-portals.conf /usr/share/xdg-desktop-portal/ntrwm-portals.conf
    sudo install -Dm644 session/ntrwm-mimeapps.list /usr/share/applications/ntrwm-mimeapps.list
    sudo mkdir -p /usr/share/themes
    sudo cp -r resources/themes/ntrwm resources/themes/ntrwm-dark /usr/share/themes/
    install_icons
    start_services
    xdg-user-dirs-update

    echo
    echo "ntrwm is installed. Log out and choose ntrwm on the login screen, or run ntrwm-session from a text console."
    echo "To try it in a window first, run ntrwm --nested."
}

main "$@"
