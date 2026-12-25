#!/usr/bin/env bash
# Installs, starts and removes the packages that linux/package.sh has made, each time
# on a fresh system in a container:
#
#   linux/test-packages.sh <folder with them> <image, such as debian:12>...
#
# Needs docker, Xvfb, xwininfo and desktop-file-validate. The display is outside of the
# containers, so that they have nothing but yagura and what its package asks for.
set -euo pipefail

check() { # what, command...
    if "${@:2}"; then echo "ok: $1"; else echo "NOT SO: $1"; exit 1; fi
}

if [ "$1" != --inside ]; then
    folder=$(cd "$1" && pwd)
    work=$(mktemp -d)
    trap 'rm -rf "$work"' EXIT
    entry="$(dirname "$0")/yagura.desktop"
    check "the .desktop file is valid" desktop-file-validate "$entry"

    # Each image has a display of its own.
    try() { # display, image
        Xvfb "$1" -screen 0 1280x800x24 -ac -nolisten tcp 2>/dev/null &
        # shellcheck disable=SC2064 # this process, now
        trap "kill $!" EXIT
        docker run --rm --ipc=host -e DISPLAY="$1" -v /tmp/.X11-unix:/tmp/.X11-unix \
            -v "$folder:/packages:ro" -v "$(realpath "$0"):/test.sh:ro" \
            "$2" bash /test.sh --inside &
        local container=$! class seen=
        class=$(sed -n 's/^StartupWMClass=//p' "$entry")
        while kill -0 $container 2>/dev/null; do
            sleep 0.5
            [ -n "$seen" ] || ! xwininfo -display "$1" -root -tree 2>/dev/null |
                grep -F "\"$class\")" || seen=yes
        done
        wait $container
        check "there was a window that belongs to the .desktop file" test -n "$seen"
    }
    number=90
    for image in "${@:2}"; do
        number=$((number + 1))
        (try ":$number" "$image" > "$work/$number" 2>&1; echo passed > "$work/$number.passed") &
    done
    wait
    number=90
    failed=
    for image in "${@:2}"; do
        number=$((number + 1))
        [ -e "$work/$number.passed" ] || failed="$failed $image"
        printf '\n=== %s\n' "$image"
        cat "$work/$number"
    done
    check "all of them work${failed:+, but not:$failed}" test -z "$failed"
    exit
fi

# From here on, it is root in a container.
export DEBIAN_FRONTEND=noninteractive
home=/home/me
state=$home/.local/state/yagura
cd /packages
package=$(echo yagura-linux-*.deb)

# In place of a shell, to see that yagura has started one in a terminal.
printf '#!/bin/sh\nstty size > ~/shell\nexec sleep 1000\n' > /usr/bin/a-shell
chmod +x /usr/bin/a-shell
useradd --create-home me

as_me() {
    setpriv --reuid=me --regid=me --init-groups env HOME=$home SHELL=/usr/bin/a-shell "$@"
}

starts() { # program, what it draws with
    rm -rf $home/shell $state
    as_me "$1" &
    local yagura=$!
    for _ in {1..60}; do
        [ ! -s $home/shell ] || break
        sleep 0.5
    done
    # If something is wrong with drawing, that ends it soon.
    sleep 3
    kill $yagura || return 1
    wait $yagura || true
    local log=$state/yagura.log
    cat $log
    # Without any settings, the font is the monospaced one of the package.
    [ -s $home/shell ] && grep -q " GPU: .*($2)" $log && ! grep -q panic $log &&
        grep -q ' font: DejaVu Sans Mono$' $log
}

# What yagura itself writes down for a user stays, as on other systems.
nothing_is_left() {
    local left
    left=$(find / -xdev -name '*yagura*' -not -path '/packages/*' -not -path "$state*")
    echo "$left"
    [ -z "$left" ]
}

apt() { apt-get -qqy "$@" > /tmp/apt 2>&1 || { cat /tmp/apt; exit 1; }; }

# Only with what it cannot do without.
apt update
apt install --no-install-recommends "./$package"
check "yagura of the .deb starts" starts yagura Gl
apt remove yagura
check "nothing of the .deb is left" nothing_is_left

# As the README says. The libraries are still there, and now those for Vulkan too.
apt install libvulkan1 mesa-vulkan-drivers
as_me mkdir -p $home/.local
as_me tar -xzf "${package%.deb}.tar.gz" -C $home/.local --strip-components=1
check "yagura of the .tar.gz starts" starts $home/.local/bin/yagura Vulkan
as_me sh -euc 'cd ~/.local
    rm -r bin/yagura share/applications/yagura.desktop share/doc/yagura
    rm share/icons/hicolor/*/apps/yagura.png'
check "nothing of the .tar.gz is left" nothing_is_left
