#!/bin/sh
# Installs z3d, the Z3D game engine's command, on a Mac or a Linux PC:
#
#   curl -fsSL https://github.com/ig-shadow-walker/Z3D-Engine/releases/latest/download/install.sh | sh
#
# It downloads z3d for this computer into ~/.z3d/bin, checks it against the release's
# checksums, adds ~/.z3d/bin to your PATH, and runs `z3d setup`, which installs the engine,
# z3d's own Rust and what building games on this computer needs. Nothing outside ~/.z3d is
# changed, except one line in your shell's startup file.
#
# Settings (environment variables):
#   Z3D_VERSION       install this version (such as 0.2.0) instead of the newest
#   Z3D_HOME          install into this folder instead of ~/.z3d
#   Z3D_NO_SETUP=1    don't run `z3d setup`
#   Z3D_PACKS         packs to download during setup, such as "pulse,sparks" (otherwise
#                     `z3d setup` lists the packs and asks; games can add packs any time)
#   Z3D_NO_PATH=1     don't change your PATH
#   Z3D_RELEASES_URL  download from here instead of GitHub (for testing a release)

set -eu

releases="${Z3D_RELEASES_URL:-https://github.com/ig-shadow-walker/Z3D-Engine/releases}"
if [ -n "${Z3D_VERSION:-}" ]; then
    base="$releases/download/v${Z3D_VERSION#v}"
else
    base="$releases/latest/download"
fi
z3d_home="${Z3D_HOME:-$HOME/.z3d}"
bin="$z3d_home/bin"

fail() {
    echo "z3d install: $*" >&2
    exit 1
}

case "$(uname -s)" in
    Darwin) os=macos ;;
    Linux) os=linux ;;
    *) fail "z3d runs on macOS, Linux and Windows; this is $(uname -s). On Windows, use install.ps1." ;;
esac
case "$(uname -m)" in
    x86_64 | amd64) arch=x86_64 ;;
    arm64 | aarch64) arch=aarch64 ;;
    *) fail "z3d doesn't run on $(uname -m) processors yet." ;;
esac
# A Mac with Apple Silicon running this terminal through Rosetta still gets the native z3d.
if [ "$os" = macos ] && [ "$arch" = x86_64 ] && [ "$(sysctl -n sysctl.proc_translated 2>/dev/null || echo 0)" = 1 ]; then
    arch=aarch64
fi
archive="z3d-$os-$arch.tar.gz"

download() {
    if command -v curl >/dev/null 2>&1; then
        curl -fsSL --retry 3 -o "$2" "$1"
    elif command -v wget >/dev/null 2>&1; then
        wget -q -O "$2" "$1"
    else
        fail "this computer has neither curl nor wget to download z3d with."
    fi
}

sha256() {
    if command -v shasum >/dev/null 2>&1; then
        shasum -a 256 "$1" | cut -d ' ' -f 1
    else
        sha256sum "$1" | cut -d ' ' -f 1
    fi
}

tmp="$(mktemp -d)"
trap 'rm -rf "$tmp"' EXIT

echo "Downloading z3d for $os ($arch)..."
download "$base/SHA256SUMS" "$tmp/SHA256SUMS" || fail "couldn't download $base/SHA256SUMS"
download "$base/$archive" "$tmp/$archive" || fail "couldn't download $base/$archive"
expected="$(awk -v name="$archive" '$2 == name { print $1 }' "$tmp/SHA256SUMS")"
[ -n "$expected" ] || fail "the release has no checksum for $archive."
[ "$(sha256 "$tmp/$archive")" = "$expected" ] || fail "the download doesn't match its checksum; try again."

mkdir -p "$tmp/unpacked" "$bin"
tar -xzf "$tmp/$archive" -C "$tmp/unpacked"
# Replacing the file (instead of writing into it) is safe while an old z3d is running.
mv -f "$tmp/unpacked/z3d" "$bin/z3d"
chmod 755 "$bin/z3d"
echo "Installed $("$bin/z3d" --version) into $bin"

# Make `z3d` available in new terminals.
path_line="export PATH=\"$bin:\$PATH\""
if [ -z "${Z3D_NO_PATH:-}" ]; then
    case ":$PATH:" in
        *":$bin:"*) ;;
        *)
            for profile in "$HOME/.zshrc" "$HOME/.bashrc" "$HOME/.bash_profile" "$HOME/.profile"; do
                case "$profile" in
                    # The shells this computer uses: zsh is the Mac's, bash most Linux PCs'.
                    *zshrc) [ "$os" = macos ] || [ -f "$profile" ] || continue ;;
                    *bash_profile) [ -f "$profile" ] || continue ;;
                    *) [ -f "$profile" ] || continue ;;
                esac
                if ! grep -qs "$bin" "$profile"; then
                    printf '\n# z3d, the Z3D game engine\n%s\n' "$path_line" >>"$profile"
                    echo "Added $bin to PATH in $profile"
                fi
            done
            if [ -d "$HOME/.config/fish" ] || command -v fish >/dev/null 2>&1; then
                mkdir -p "$HOME/.config/fish/conf.d"
                echo "fish_add_path -g \"$bin\"" >"$HOME/.config/fish/conf.d/z3d.fish"
            fi
            ;;
    esac
fi

if [ -z "${Z3D_NO_SETUP:-}" ]; then
    echo
    # Setup may ask a person something (Apple's installer, a license), so it gets the
    # terminal even though this script came through a pipe.
    if [ -r /dev/tty ] && (: </dev/tty) 2>/dev/null; then
        "$bin/z3d" setup </dev/tty || echo "Setup didn't finish; run \`z3d setup\` again to continue."
    else
        "$bin/z3d" setup || echo "Setup didn't finish; run \`z3d setup\` in a terminal to continue."
    fi
fi

echo
echo "z3d is ready. Open a new terminal (or run: $path_line), then:"
echo "  z3d new my-game"
echo "  cd my-game"
echo "  z3d run"
