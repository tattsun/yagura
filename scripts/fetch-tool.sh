#!/bin/sh
# Downloads a .tar.gz and, only if its SHA-256 is right, takes one executable out
# of it.
#
#   scripts/fetch-tool.sh <url> <sha256> <path in the archive> <destination>
#
# The download stays in ~/.cache/yagura-tools under its SHA-256. Until it has been
# checked it is called .part and is not unpacked.
#
# Before changing a SHA-256 for a new version, check that the publisher's .sha256
# or the digest GitHub shows for the release equals what you get from your own
# download.
set -eu

url=$1 sha256=$2 member=$3 dest=$4

cache=${XDG_CACHE_HOME:-$HOME/.cache}/yagura-tools
archive=$cache/$sha256.tar.gz
mkdir -p "$cache" "$(dirname "$dest")"

if [ ! -f "$archive" ]; then
    echo "fetching $url"
    curl --proto '=https' --tlsv1.2 -sSfL -o "$archive.part" "$url"
    actual=$(sha256sum "$archive.part" | cut -d' ' -f1)
    if [ "$actual" != "$sha256" ]; then
        echo "error: wrong SHA-256, not unpacking: $url" >&2
        echo "  expected $sha256" >&2
        echo "  actual   $actual" >&2
        exit 1
    fi
    mv "$archive.part" "$archive"
fi

# Checked right before unpacking, also when it comes from the cache.
echo "$sha256  $archive" | sha256sum -c - >/dev/null
tar xzf "$archive" -O "$member" > "$dest.part"
chmod 755 "$dest.part"
mv "$dest.part" "$dest"
echo "-> $dest"
