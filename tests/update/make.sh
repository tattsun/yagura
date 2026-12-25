#!/usr/bin/env bash
# Makes the lists that the tests in src/update.rs read, signed with openssl as in a
# release. The keys are made for that and thrown away: only their public halves
# stay here, and nothing but the tests knows them.
#
#   tests/update/make.sh
set -euo pipefail

cd "$(dirname "$0")"
keys=$(mktemp -d)
trap 'rm -r "$keys"' EXIT

# The same steps as for the real keys.
for name in test-key-1 test-key-2 stranger; do
    openssl genrsa -out "$keys/$name.pem" 3072 2>/dev/null
    openssl rsa -in "$keys/$name.pem" -pubout -out "$keys/$name.pub.pem" 2>/dev/null
done
cp "$keys"/test-key-{1,2}.pub.pem .

sign() { # key, text on stdin
    cat >"$keys/text"
    openssl dgst -sha256 -sign "$keys/$1.pem" -out "$keys/signature" "$keys/text"
    openssl dgst -sha256 -verify "$keys/$1.pub.pem" -signature "$keys/signature" "$keys/text" >&2
    cat "$keys/text"
    echo "signature $(openssl base64 -A -in "$keys/signature")"
}

row() { # name, contents
    echo "$1 $(printf '%s' "$2" | wc -c | tr -d ' ') $(printf '%s' "$2" | openssl dgst -sha256 -r | cut -d' ' -f1)"
}

list() {
    echo "yagura update 1"
    echo "version 0.4.0"
    row yagura-macos.zip "for macOS"
    row yagura-windows-setup.exe "for Windows"
}

list | sign test-key-1 >signed-by-1.txt
list | sign test-key-2 >signed-by-2.txt
list | sign stranger >signed-by-stranger.txt
echo "Something else that was signed with the same key." | sign test-key-1 >not-a-list.txt
