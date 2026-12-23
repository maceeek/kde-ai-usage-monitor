#!/usr/bin/env bash
#
# Install or update the monitor, from a checkout or straight from GitHub:
#
#   curl -fsSL https://raw.githubusercontent.com/maceeek/kde-ai-usage-monitor/main/packaging/install.sh | bash
#
# From a checkout it builds that checkout and installs into the current user's
# home — no root, no package manager. Without one it clones the repository
# first, and on Arch and CachyOS installs the PKGBUILD from packaging/arch
# instead. In an unpacked release archive it installs the binary found there.
# See usage() for the options.

set -euo pipefail

APPLET_ID="com.github.maceeek.aiusagemonitor"
BIN_NAME="kde-ai-usage-monitor"
REPO_URL="https://github.com/maceeek/kde-ai-usage-monitor"
PREFIX="${PREFIX:-${HOME}/.local}"
BIN_DIR="${PREFIX}/bin"
APPLET_DIR="${XDG_DATA_HOME:-${HOME}/.local/share}/plasma/plasmoids/${APPLET_ID}"

log() { printf '\033[1;34m==>\033[0m %s\n' "$1"; }
die() { printf '\033[1;31m==> error:\033[0m %s\n' "$1" >&2; exit 1; }

usage() {
    cat <<USAGE
Usage: install.sh [--uninstall]

Installs or updates the AI Usage Monitor widget for KDE Plasma: as a pacman
package on Arch-based systems, elsewhere and from a checkout or an unpacked
release archive into ~/.local.

  --uninstall   remove the copy in ~/.local
  PREFIX=DIR    environment variable: put the backend into DIR/bin instead
USAGE
}

# A subshell, so that os-release does not overwrite any variable here.
is_arch() (
    ID="" ID_LIKE=""
    . /etc/os-release 2>/dev/null || true
    [[ " ${ID} ${ID_LIKE} " == *" arch "* ]] &&
        command -v pacman >/dev/null && command -v makepkg >/dev/null
)

require() {
    command -v "$1" >/dev/null || die "$1 is missing. Install git and cargo first:
    Debian, Ubuntu:  sudo apt install git cargo
    Fedora:          sudo dnf install git cargo
    openSUSE:        sudo zypper install git cargo
    Arch:            sudo pacman -S git rust
If the packaged Rust turns out to be too old, get it from https://rustup.rs"
}

clone() {
    local cache_dir="${XDG_CACHE_HOME:-${HOME}/.cache}"
    mkdir -p "${cache_dir}"
    REPO_DIR="$(mktemp -d "${cache_dir}/${BIN_NAME}-install.XXXXXXXX")"
    trap 'rm -rf -- "${REPO_DIR}"' EXIT
    log "Downloading ${REPO_URL}"
    git clone --quiet --depth 1 "${REPO_URL}.git" "${REPO_DIR}"
}

uninstall() {
    log "Removing ${BIN_DIR}/${BIN_NAME}"
    rm -f "${BIN_DIR}/${BIN_NAME}"
    log "Removing ${APPLET_DIR}"
    rm -rf "${APPLET_DIR}"
    if [[ -n "${PACKAGE}" ]]; then
        log "The pacman package is still installed. Remove it with: sudo pacman -R ${PACKAGE}"
    fi
    log "Done. Remove the widget from your panel if it is still there."
}

# Whether the installed package is what the PKGBUILD in the current directory
# would build.
is_current() {
    if [[ "${PACKAGE}" == *-git ]]; then
        # The version ends with the commit, e.g. 0.2.0.r5.g1a2b3c4-1.
        local commit="${VERSION##*.g}"
        [[ "$(git rev-parse HEAD)" == "${commit%-*}"* ]]
    else
        [[ "$(. ./PKGBUILD && echo "${pkgver}-${pkgrel}")" == "${VERSION}" ]]
    fi
}

install_package() {
    if [[ -e "${BIN_DIR}/${BIN_NAME}" || -e "${APPLET_DIR}" ]]; then
        die "there is already a copy in your home directory, which would hide the pacman package. Remove it first:
    curl -fsSL https://raw.githubusercontent.com/maceeek/kde-ai-usage-monitor/main/packaging/install.sh | bash -s -- --uninstall"
    fi

    # Standard input is this script, so pacman has to ask on the terminal.
    { exec 3</dev/tty; } 2>/dev/null || die "pacman needs a terminal to ask on, and there is none"

    if ! pacman -Qq base-devel git >/dev/null 2>&1; then
        sudo pacman -S --needed base-devel git <&3
    fi

    clone
    PACKAGE="${PACKAGE:-${BIN_NAME}}"
    cd "${REPO_DIR}/packaging/arch/${PACKAGE}"
    if is_current; then
        log "${PACKAGE} ${VERSION} is up to date"
        return
    fi
    log "Building and installing ${PACKAGE}"
    makepkg -si <&3
    next_steps
}

install_into_home() {
    local binary="${REPO_DIR}/${BIN_NAME}"
    if [[ -n "${PREBUILT}" ]]; then
        "${binary}" --version >/dev/null 2>&1 ||
            die "the binary in this archive does not run here. Build from source instead:
    curl -fsSL https://raw.githubusercontent.com/maceeek/kde-ai-usage-monitor/main/packaging/install.sh | bash"
    else
        require cargo
        if [[ -z "${REPO_DIR}" ]]; then
            require git
            clone
        fi
        log "Building the backend"
        cargo build --release --manifest-path "${REPO_DIR}/Cargo.toml"
        binary="${REPO_DIR}/target/release/${BIN_NAME}"
    fi

    log "Installing the backend into ${BIN_DIR}"
    install -Dm755 "${binary}" "${BIN_DIR}/${BIN_NAME}"

    log "Installing the Plasma applet into ${APPLET_DIR}"
    rm -rf "${APPLET_DIR}"
    # kpackagetool6 also tells a running Plasma session about the applet. It has
    # to be given the source: it empties the destination before copying. When it
    # is missing, a plain file copy is enough after the next restart.
    kpackagetool6 --type Plasma/Applet --install "${REPO_DIR}/plasmoid/package" >/dev/null 2>&1 || {
        mkdir -p "${APPLET_DIR}"
        cp -r "${REPO_DIR}/plasmoid/package/." "${APPLET_DIR}/"
    }

    case ":${PATH}:" in
        *":${BIN_DIR}:"*) ;;
        *) log "Note: ${BIN_DIR} is not on your PATH — set the applet's 'Backend command' to ${BIN_DIR}/${BIN_NAME}" ;;
    esac
    if [[ -n "${PACKAGE}" ]]; then
        log "Note: the pacman package ${PACKAGE} is installed too, and this copy hides it. Keep only one of them."
    fi

    next_steps
}

next_steps() {
    log "Installed. Add 'AI Usage Monitor' to your panel:"
    log "  right-click the panel → Add Widgets… → search for 'AI Usage'"
    log "If the widget does not show up yet, or an update is not visible, restart Plasma with: kquitapp6 plasmashell && kstart plasmashell"
}

# Called on the last line: when piped from curl, nothing runs until Bash has
# received the whole script.
main() {
    case "${1:-}" in
        "" | --uninstall) ;;
        -h | --help) usage; exit 0 ;;
        *) die "unknown option: $1 (see --help)" ;;
    esac

    # Empty unless this file is part of a checkout or a release archive, which
    # has it at the top, next to a binary that is already built.
    REPO_DIR="" PREBUILT=""
    local here
    here="$(dirname "${BASH_SOURCE[0]:-}")"
    if [[ "${BASH_SOURCE[0]:-}" -ef "${here}/../packaging/install.sh" ]]; then
        REPO_DIR="$(cd "${here}/.." && pwd)"
    elif [[ "${BASH_SOURCE[0]:-}" -ef "${here}/install.sh" &&
        -x "${here}/${BIN_NAME}" && -d "${here}/plasmoid/package" ]]; then
        REPO_DIR="$(cd "${here}" && pwd)"
        PREBUILT=1
    else
        ((EUID != 0)) || die "run this as your normal user, without sudo"
    fi

    # The -git package provides the plain name, so this finds either of the two.
    PACKAGE="" VERSION=""
    if is_arch; then
        read -r PACKAGE VERSION < <(pacman -Q "${BIN_NAME}" 2>/dev/null) || true
    fi

    if [[ "${1:-}" == "--uninstall" ]]; then
        uninstall
    elif [[ -z "${REPO_DIR}" ]] && is_arch; then
        install_package
    else
        install_into_home
    fi
}

main "$@"
