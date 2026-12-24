#!/usr/bin/env bash
# For GitHub Actions. Installs the version of Rust in mise.toml with the rustup
# that comes with the runner, and makes it the default. That is all, so there is no
# need to trust somebody else's action with it.
#
#   scripts/ci-install-rust.sh [additional targets...]
set -euo pipefail

version=$(sed -n 's/^rust = "\([0-9.]*\)"$/\1/p' "$(dirname "$0")/../mise.toml")
if [ -z "$version" ]; then
    echo "error: no version of rust in mise.toml" >&2
    exit 1
fi
rustup toolchain install "$version" --profile minimal --no-self-update
rustup default "$version"
if [ $# -gt 0 ]; then
    rustup target add --toolchain "$version" "$@"
fi
rustc -vV
