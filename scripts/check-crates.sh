#!/bin/sh
# Checks that the names of the crates in Cargo.lock are exactly those in
# allowed-crates.txt. A new crate (an indirect one or one for another OS too)
# makes this fail, so nothing goes on until a person has decided that it may come
# in and committed the updated list. New versions of known crates pass.
#
#   scripts/check-crates.sh            check
#   scripts/check-crates.sh --update   bring the list in line with Cargo.lock
set -eu

cd "$(dirname "$0")/.."
export LC_ALL=C
list="allowed-crates.txt"

# Entries without a source (yagura itself) do not count.
lock=$(awk -F'"' '/^name = /{ name = $2 } /^source = /{ print name }' Cargo.lock | sort -u)
if [ -z "$lock" ]; then
    echo "error: cannot read any crates from Cargo.lock" >&2
    exit 1
fi
allowed=$([ ! -f "$list" ] || cat "$list")

# only <a> <b>: the lines of a that are not in b
only() {
    printf '%s\n' "$1" | B="$2" awk '
        BEGIN { n = split(ENVIRON["B"], b, "\n"); for (i = 1; i <= n; i++) seen[b[i]] = 1 }
        $0 != "" && !($0 in seen)'
}
added=$(only "$lock" "$allowed")
removed=$(only "$allowed" "$lock")
[ -z "$added" ] || printf '%s\n' "$added" | sed 's/^/  + /'
[ -z "$removed" ] || printf '%s\n' "$removed" | sed 's/^/  - /'
count=$(printf '%s\n' "$lock" | wc -l | tr -d ' ')

if [ "${1:-}" = --update ]; then
    printf '%s\n' "$lock" > "$list"
    echo "$list: $count crates"
    exit 0
fi

if [ -n "$added$removed" ]; then
    cat >&2 <<EOS
error: Cargo.lock and $list differ (+ came in, - is gone).
  For a +, look at what brought it in (cargo tree --target all -i <name>), who
  wrote it, how much it is downloaded and whether it has a build.rs. If it may
  come in, run make allow-crates and commit the result.
  If there are only -, just run make allow-crates.
EOS
    exit 1
fi
echo "crates ok ($count)"
