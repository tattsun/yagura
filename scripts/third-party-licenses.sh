#!/bin/sh
# Collects the name, version, license, copyright notices and license text of
# every crate that ends up in what we distribute (the .app for macOS, the installer
# for Windows and the packages for Linux), and of the Rust standard library, in
# THIRD-PARTY-LICENSES.txt. All of them ship it next to LICENSE.
#
#   scripts/third-party-licenses.sh            write it anew (make licenses)
#   scripts/third-party-licenses.sh --check    does it match Cargo.lock? (make check-licenses)
#
# All it takes is cargo, rustc and the source of the standard library (rustup
# component add rust-src). The dependencies are downloaded and read, never
# built or run.
#
# The texts are the files in the crates themselves. For the few crates that
# come without one, licenses/ has a copy from the upstream repository.
set -eu

cd "$(dirname "$0")/.."
export LC_ALL=C
out="THIRD-PARTY-LICENSES.txt"
cargo=${CARGO:-cargo}
rustc="${cargo%cargo}rustc"

tmp=$(mktemp -d)
trap 'rm -rf "$tmp"' EXIT

sysroot=$($rustc --print sysroot)
rust=$($rustc --version | cut -d' ' -f2)
library=$sysroot/lib/rustlib/src/rust/library
if [ ! -d "$library/vendor" ]; then
    echo "error: the source of the standard library is missing: ${cargo%cargo}rustup component add rust-src" >&2
    exit 1
fi

# tree <OS> <target> [arguments for cargo tree...]
# Adds the crates that get linked in to `crates`, as "name version|license|OS".
# What only runs during the build (dependencies of build scripts, proc macros)
# does not count, nor do packages at a path: yagura itself, and the parts of
# the standard library that live in the Rust repository.
tree() {
    os=$1 target=$2
    shift 2
    $cargo tree "$@" --locked --target "$target" --edges normal,no-proc-macro \
        --prefix none --format '{p}|{l}' > "$tmp/tree"
    sed -n "s/ (\*)\$//; / (.*|/d; s/^\([^ ]*\) v\(.*\)\$/\1 \2|$os/p" "$tmp/tree" >> "$tmp/crates"
}

# The standard library is linked in as Rust distributes it. rust-src has the
# Cargo.lock it was built with, and the source of its dependencies in vendor/,
# so this needs no network.
std_tree() {
    RUSTC_BOOTSTRAP=1 tree "$@" --offline --manifest-path "$library/std/Cargo.toml" \
        --features backtrace,panic-unwind \
        --config 'source.crates-io.replace-with="rust-src"' \
        --config "source.rust-src.directory='$library/vendor'"
}

for t in "macOS aarch64-apple-darwin" "macOS x86_64-apple-darwin" "Windows x86_64-pc-windows-msvc" \
    "Linux x86_64-unknown-linux-gnu" "Linux aarch64-unknown-linux-gnu"; do
    # shellcheck disable=SC2086
    tree $t
    # shellcheck disable=SC2086
    std_tree $t
done

# One line per crate: name version|license|OS, OS
sort -u "$tmp/crates" | awk -F'|' '
    { key = $1 "|" $2 }
    key == last { os = os ", " $3; next }
    last != "" { print last "|" os }
    { last = key; os = $3 }
    END { print last "|" os }' > "$tmp/list"

# source_of <name-version>: the directory its source was unpacked to
source_of() {
    for dir in "${CARGO_HOME:-$HOME/.cargo}"/registry/src/*/"$1" "$library/vendor/$1"; do
        if [ -d "$dir" ]; then
            printf '%s\n' "$dir"
            return
        fi
    done
    echo "error: no source found for $1" >&2
    return 1
}

# show <directory> <file...>: their contents, with the names if there are several.
show() {
    dir=$1
    shift
    for file in "$@"; do
        [ $# -eq 1 ] || printf -- '--- %s ---\n\n' "$file"
        tr -d '\r' < "$dir/$file" | sed 's/[[:space:]]*$//'
        [ $# -eq 1 ] || echo
    done
}

# text <name> <version> <license>: the notices and texts of one crate
text() {
    dir=$(source_of "$1-$2")
    # shellcheck disable=SC2010 # only plain file names
    files=$(ls "$dir" | grep -iE '^(un)?licen[sc]e|^(copying|copyright|notice|authors)' || true)
    if ! printf '%s\n' "$files" | grep -qiE 'licen[sc]e|copying'; then
        case $1 in
            objc2 | objc2-* | objc-sys | block2) extra=objc2 ;;
            *) extra=$1 ;;
        esac
        if [ ! -f "licenses/$extra.txt" ]; then
            cat >&2 <<EOS
error: $1 $2 ($3) comes without the text of its license.
  Copy it from the upstream repository, as of that version, to
  licenses/$extra.txt, and say on the first line where it is from.
EOS
            return 1
        fi
        show licenses "$extra.txt"
        return
    fi
    # Given a choice, take MIT if it is there, and leave out the others.
    case $3 in
        *" AND "*) ;;
        *)
            if printf '%s\n' "$files" | grep -qi 'mit'; then
                files=$(printf '%s\n' "$files" | grep -viE 'apache|zlib|bsd|gpl|unlicense')
            else
                files=$(printf '%s\n' "$files" | grep -vi 'gpl')
            fi
            ;;
    esac
    # shellcheck disable=SC2086
    show "$dir" $files
}

# The standard library itself: the list of copyrights Rust comes with, and the
# texts from its directories.
std_text() {
    doc=$sysroot/share/doc/rust
    sed -n '/id="in-tree-files"/,/id="out-of-tree-dependencies"/p' "$doc/COPYRIGHT-library.html" |
        sed 's/<[^>]*>//g; s/&quot;/"/g; s/&lt;/</g; s/&gt;/>/g; s/&amp;/\&/g; s/^ */    /; /^ *$/d; $d'
    echo
    show "$library" stdarch/LICENSE-MIT portable-simd/LICENSE-MIT backtrace/LICENSE-MIT \
        compiler-builtins/LICENSE.txt compiler-builtins/libm/LICENSE.txt
    show "$doc/licenses" Unicode-3.0.txt
}

# Print a text shared by several crates once, under all of their names.
mkdir "$tmp/texts" "$tmp/users"
while IFS='|' read -r crate license _; do
    text "${crate%% *}" "${crate#* }" "$license" > "$tmp/text"
    id=$(git hash-object --stdin < "$tmp/text")
    mv "$tmp/text" "$tmp/texts/$id"
    echo "$crate" >> "$tmp/users/$id"
    grep -qx "$id" "$tmp/order" 2>/dev/null || echo "$id" >> "$tmp/order"
done < "$tmp/list"
std_text > "$tmp/std"

rule="================================================================================"
{
    cat <<EOS
yagura is distributed under the MIT license; see the file LICENSE next to this
one. The yagura.app for macOS, the yagura.exe for Windows and the yagura for Linux
also contain the Rust packages listed here and the Rust standard library, each
under its own license. Where a package offers a choice of licenses, the one used
is MIT if it is among them. The notices and texts follow the list.

Made by scripts/third-party-licenses.sh from Cargo.lock. Do not edit.

EOS
    printf '%-46s %-22s %s\n' "PACKAGE" "PART OF" "LICENSE"
    printf '%-46s %-22s %s\n' "Rust standard library $rust" "Linux, Windows, macOS" "MIT OR Apache-2.0, and others"
    awk -F'|' '{ printf "%-46s %-22s %s\n", $1, $3, $2 }' "$tmp/list"
    printf '\n%s\n%s\n%s\n\n' "$rule" "Rust standard library $rust" "$rule"
    cat "$tmp/std"
    while read -r id; do
        printf '\n%s\n' "$rule"
        cat "$tmp/users/$id"
        printf '%s\n\n' "$rule"
        cat "$tmp/texts/$id"
    done < "$tmp/order"
} | cat -s > "$tmp/$out"

count=$(wc -l < "$tmp/list" | tr -d ' ')
if [ "${1:-}" != --check ]; then
    cp "$tmp/$out" "$out"
    echo "$out: $count crates"
    exit 0
fi

if ! diff "$out" "$tmp/$out" > "$tmp/diff" 2>&1; then
    head -n 40 "$tmp/diff" >&2
    cat >&2 <<EOS
error: $out does not match Cargo.lock or the version of Rust.
  Run make licenses and commit the result.
EOS
    exit 1
fi
echo "licenses ok ($count)"
