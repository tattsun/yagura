# Working on yagura

yagura is a terminal for macOS, Windows and Linux, written in Rust.
[CONTRIBUTING.md](CONTRIBUTING.md) has the details of everything below.

- **Write in English**: pull requests, commit messages, documentation and comments.
  What yagura shows its users is in English and Japanese: every such text goes in
  `src/lang.rs`, in both.
- **Use made-up names only** in examples, tests and images, for hosts, users, paths
  and projects: `ubuntu`, `/home/me`, `app`. Never take one from a real computer.
- **Do not add dependencies.** Use the standard library or write a small module. If
  the maintainer has agreed to a new crate, run `make allow-crates`. After any
  change to `Cargo.lock` or the version of Rust, run `make licenses`. Commit what
  they change.
- **Merging to `main` publishes** a nightly build, and **pushing a `v*` tag
  publishes a release**. Do neither unless you were asked to.
- **Check** before you push:

  ```sh
  mise x -- cargo test --locked
  make check-windows check-macos      # compiles for the systems you are not on
  make check-deps check-licenses
  ```

- **Document in one place.** For people who use yagura: README.md, and
  docs/configuration.md for settings (a test compares it with the code). For those
  who work on it: CONTRIBUTING.md. How and why the code works: comments next to it.
