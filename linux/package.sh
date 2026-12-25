#!/bin/sh
# Builds yagura for Linux and packs it, as release.yml does:
#
#   linux/package.sh <folder>  ->  yagura-linux-<x86_64 or arm64>.deb and .tar.gz there
#
# For the kind of processor that this runs on, on Debian or Ubuntu with dpkg-dev. The
# result does not run on systems with an older glibc than the one here, which is why
# release.yml uses the oldest Ubuntu that GitHub has.
#
# Both have the same files. Those of the .tar.gz are laid out for ~/.local or /usr/local.
set -eu

out=$1
mkdir -p "$out"
out=$(cd "$out" && pwd)
cd "$(dirname "$0")/.."
export LC_ALL=C
cargo=${CARGO:-cargo}
version=$(sed -n 's/^version = "\(.*\)"$/\1/p' Cargo.toml | head -n 1)
arch=$(dpkg --print-architecture)
case $arch in
    amd64) name=yagura-linux-x86_64 ;;
    arm64) name=yagura-linux-arm64 ;;
    *) echo "error: no packages for $arch" >&2; exit 1 ;;
esac

# The libraries that yagura loads while it runs, and the packages that they are in. No
# tool finds them: dpkg-shlibdeps only sees what is linked. So the names that are in the
# program have to be exactly these.
#
# Whether it needs those for X11 or those for Wayland is only clear when it starts. It
# draws with Vulkan, or else with EGL. So Vulkan is only recommended.
depends="
    libX11.so.6             libx11-6
    libX11-xcb.so.1         libx11-xcb1
    libxcb.so.1             libxcb1
    libXcursor.so.1         libxcursor1
    libXi.so.6              libxi6
    libxkbcommon.so.0       libxkbcommon0
    libxkbcommon-x11.so.0   libxkbcommon-x11-0
    libwayland-client.so.0  libwayland-client0
    libwayland-egl.so.1     libwayland-egl1
    libEGL.so.1             libegl1"
recommends="
    libvulkan.so.1          libvulkan1"
# What they need in turn does not follow from that: drivers, which also draw where there
# is no graphics card. And yagura does not start if the system has no font at all. In
# this package, there is a monospaced one.
depends_too="libgl1-mesa-dri, fonts-dejavu-core"
# The last two have xdg-open, which opens links, and notify-send, which shows
# notifications.
recommends_too="mesa-vulkan-drivers | vulkan-icd, xdg-utils, libnotify-bin"

tmp=$(mktemp -d)
trap 'rm -rf "$tmp"' EXIT
umask 022

# Without the folders of whoever builds it, which would be in the messages of panics.
rustc="${cargo%cargo}rustc"
sysroot=$($rustc --print sysroot)
cargo_home=${CARGO_HOME:-$HOME/.cargo}
RUSTFLAGS="--remap-path-prefix=$PWD=/yagura --remap-path-prefix=$cargo_home=/cargo \
    --remap-path-prefix=$sysroot=/rust" $cargo build --release --locked

prefix=$tmp/$name
program=$prefix/bin/yagura
install -D target/release/yagura "$program"
strip "$program"
install -Dm644 linux/yagura.desktop "$prefix/share/applications/yagura.desktop"
for size in 16 32 48 64 128 256 512; do
    install -Dm644 "assets/icon-$size.png" \
        "$prefix/share/icons/hicolor/${size}x$size/apps/yagura.png"
done
install -Dm644 -t "$prefix/share/doc/yagura" LICENSE THIRD-PARTY-LICENSES.txt

if grep -aoE "($HOME|$PWD|$cargo_home|$sysroot)/[[:alnum:]_./-]*" "$program" >&2; then
    echo "error: yagura contains the paths above" >&2
    exit 1
fi

# On arm64, the name of Xinerama's library is left over from x11-dl. Nothing opens it.
grep -aoE 'lib[A-Za-z0-9_+-]+\.so\.[0-9]+' "$program" | grep -vx 'libXinerama.so.1' |
    sort -u > "$tmp/found"
readelf -d "$program" | sed -n 's/.*(NEEDED).*\[\(.*\)\]/\1/p' | sort > "$tmp/linked"
echo "$depends$recommends" | awk 'NF { print $1 }' | sort > "$tmp/listed"
if ! comm -23 "$tmp/found" "$tmp/linked" | diff "$tmp/listed" - >&2; then
    echo "error: yagura loads other libraries (>) than linux/package.sh says (<)" >&2
    exit 1
fi

# The times of the files are that of the commit, so that the same source gives the same
# packages.
SOURCE_DATE_EPOCH=$(git log -1 --format=%ct)
export SOURCE_DATE_EPOCH
tar -C "$tmp" --sort=name --owner=0 --group=0 --numeric-owner --mtime="@$SOURCE_DATE_EPOCH" \
    -cf - "$name" | gzip -9n > "$out/$name.tar.gz"

# From here on, for the .deb only.
packages() { echo "$1" | awk 'NF { printf "%s%s", sep, $2; sep = ", " }'; }
mkdir -p "$tmp/root/DEBIAN" "$tmp/debian"
mv "$prefix" "$tmp/root/usr"
# Where Debian expects the license. Systems without documentation keep only this file.
cp LICENSE "$tmp/root/usr/share/doc/yagura/copyright"
printf 'Source: yagura\n\nPackage: yagura\nArchitecture: any\n' > "$tmp/debian/control"
linked=$(cd "$tmp" && dpkg-shlibdeps -O root/usr/bin/yagura | sed -n 's/^shlibs:Depends=//p')
# ~ because 0.3.0-rc1 comes before 0.3.0.
cat > "$tmp/root/DEBIAN/control" <<EOS
Package: yagura
Version: $(echo "$version" | tr - '~')
Architecture: $arch
Maintainer: BettaLab <https://github.com/tattsun/yagura/issues>
Installed-Size: $(du -k --apparent-size -s "$tmp/root/usr" | cut -f1)
Depends: ${linked:?}, $(packages "$depends"), $depends_too
Recommends: $(packages "$recommends"), $recommends_too
Section: x11
Priority: optional
Homepage: https://github.com/tattsun/yagura
Description: terminal for running several AI coding agents side by side
 A terminal drawn by the GPU, with tabs grouped by project, split panes and the
 keys of tmux. The sidebar shows which agent is working, which one is waiting for
 you, and which one is done.
EOS
# xz, because Debian 11 and older cannot read what Ubuntu's dpkg-deb makes by default.
dpkg-deb --root-owner-group -Zxz --build "$tmp/root" "$out/$name.deb"
dpkg-deb --info "$out/$name.deb"
dpkg-deb --contents "$out/$name.deb"
