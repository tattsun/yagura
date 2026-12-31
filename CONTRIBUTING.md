# Contributing

Bug reports and pull requests are welcome. For anything larger than a fix, please
open an issue first, so that we can agree on it before you spend time on it. A
security problem goes [in private](SECURITY.md).

Pull requests, commit messages, documentation and comments are in English. What
yagura shows its users is in English and Japanese, and all of it is in
[`src/lang.rs`](src/lang.rs). If you cannot write one of the two, say so in the pull
request.

## Build

The version of Rust is in [`mise.toml`](mise.toml). With
[mise](https://mise.jdx.dev), everything uses it by itself:

```sh
make run        # release build, then start it
make build      # debug build
make help       # all targets
```

Without mise, install that version with [rustup](https://rustup.rs) and tell make
to use it: `make run CARGO=cargo`, or just `cargo run --release`.

- **Linux** needs a C compiler, which Rust uses for linking. The result is
  `target/release/yagura`; copy it to wherever you like. The packages are made by
  [`linux/package.sh`](linux/package.sh), on Debian or Ubuntu with `dpkg-dev`.
- **macOS**: `make app` makes `target/release/yagura.app`, signed for your own
  computer only.

### Windows

**From Linux or WSL**, without installing anything on Windows and without root:

```sh
make setup-windows   # once: cargo-xwin and lld-link, in ~/.local/bin
make windows         # target/x86_64-pc-windows-msvc/release/yagura.exe
make run-windows     # the same, then start it (from WSL)
```

The first `make windows` downloads the Windows SDK and C runtime from Microsoft
(several GB) to `~/.cache/cargo-xwin`, which counts as accepting their license.

**On Windows**, install Rust with [rustup](https://rustup.rs) (the MSVC toolchain)
and the C++ workload of the Visual Studio Build Tools, then run
`cargo build --release --target x86_64-pc-windows-msvc`. Use a checkout on a Windows
drive: building on `\\wsl.localhost` is slow.

Either way, the C runtime is linked into the exe
([`.cargo/config.toml`](.cargo/config.toml)), so that yagura starts on a computer
without the Visual C++ Redistributable.

The installer is made by [`windows/yagura.iss`](windows/yagura.iss) with Inno
Setup 6. The icons come from [`assets/make_icon.py`](assets/make_icon.py).

## Test

CI runs all of these for a pull request, and the first one on macOS and Windows
too:

```sh
cargo test --locked    # or: mise x -- cargo test --locked
make check-windows     # compiles for Windows, tests included, without linking
make check-macos       # the same for macOS
make check-deps        # needs `make setup-deny` once (Linux x86-64)
make check-licenses    # needs `rustup component add rust-src` once
```

`check-windows` and `check-macos` work on any OS and need the target once:
`rustup target add x86_64-pc-windows-msvc aarch64-apple-darwin`.

The tests cover little of what is special about macOS and Windows, apart from
[what replacing yagura by a new version needs](tests/system.rs). If you change
something for one of them, please say in the pull request what you tried there, and
what you could not.

On Windows, CI also installs yagura and updates it, with
[`windows/test-installer.ps1`](windows/test-installer.ps1). That includes whether yagura
finds that it can be replaced, for a user without administrator rights.

The tests of updates need `curl` in its usual place, and talk to a server of their own
on this computer. Only `Test with a published release` in CI goes to GitHub.

On Linux, CI installs the packages in containers, starts yagura and removes it again,
with [`linux/test-packages.sh`](linux/test-packages.sh).

The signatures in `tests/update` are made by `make.sh` there, with keys that it
throws away. No private key is ever committed, not even one for tests.

### By hand

What tests do not cover. Go through the parts your change touches. Keys are for
macOS; [the README](README.md#keys) has the others.

- **Input**: letters, Japanese through an IME, Option+B / Option+F at a prompt,
  Ctrl keys.
  - Japanese in Claude Code, which hides the cursor: what you compose is in its line for
    the input, with the candidates next to it. Neither moves while it works. Not on
    Windows, where ConPTY does not say where a hidden cursor is: there you only see the
    candidates.
  - Near the right edge of a pane, with another one next to it: all of it can be read, and
    it stays inside the pane. Commit a word and go on with the next at once: that comes
    after the first one.
- **Width**: `echo "日本語 漢字 カナ 🦀 ┌─┐ ABC"` lines up with the text below it.
- **Programs**: vim and htop, scrolling with the wheel, selecting, ⌘C and ⌘V.
- **Links**: with an address in the text, in the middle of a Japanese sentence, and one
  that goes on in the next line. Hold ⌘ (Ctrl on Windows and Linux) without moving the
  mouse: the line under it and the hand come, and go when you let go. A click opens it. So
  it does after scrolling back, in copy mode and in another pane.
  - `printf '\e]8;;https://example.com/a\e\\text\e]8;;\e\\\n'`: the address is shown next to
    the text. With `file:///etc/hosts` there is no link.
  - In vim with `:set mouse=a`, and in Claude Code: with the key, a click on a link opens
    it, and one next to it gets to the program. Without the key, all of them do.
- **Throughput**: `make bigfile`, then `time cat /tmp/big.txt` in yagura.
- **Tabs**: ⌘T starts in the same directory; ⌘W, ⌘1–9, ⌘{ and ⌘}, clicking,
  dragging. `exit` closes the tab, and in the last tab, yagura.
- **Tabs on top**: the button below the tabs puts them at the top, and the one at the
  right end brings them back, as ⌘B does. Each of them says so in a window of the usual
  size, and is still there in a small one and with 30 tabs.
- **Size of the window**: make it slowly larger and smaller, from less than a laptop
  has to a full large screen. The sidebar, the rows in it and the space around the
  panes change little by little and never back and forth, and `stty size` says the
  same whenever the window is as wide as before.
- **Panes**: ⌘D, ⌘⇧D, ⌘[ and ⌘], ⌘⌥ with an arrow, dragging the line between.
- **Dragging**, with the tabs in the sidebar and at the top. What runs goes on, and
  can still be scrolled back.
  - A tab onto each side of a pane, and into a tab with a zoomed pane.
  - A pane by its name onto each side of another one, to the place it has already, and
    onto the tabs. A click on the name only selects the pane, and the line between two
    panes can be dragged right above a name.
  - Esc, letting go well outside of the window and going to another app leave everything
    as it was, the order of the tabs too. So does a place where a pane would be too
    small.
  - While you hold something, let it end (`sleep 5; exit`), or save the settings. With
    the button down, but before you move, press a key: nothing is dragged any more.
- **Dropping files** from the Finder or the Explorer (on Linux with X11), with a split tab.
  - One file, several at once, and one that is called `My shot (1).png`. The pane under the
    mouse is marked, gets the paths and has the focus after that. Over the sidebar, the
    selected pane is marked. Nothing is once you have left the window.
  - At the prompt of each shell, `cat` or `type` with a dropped file shows it. On Windows,
    also with one called `%PATH% & $(calc).txt`, and in WSL with one from a drive and one
    from `\\wsl.localhost`.
  - With Claude Code in the pane, images become `[Image #1]`. On macOS, so does the small
    picture of a screenshot (⌘⇧3), dragged right from the corner of the screen.
- **Keys of tmux**: Ctrl+B and each key of [the table](README.md#keys-of-tmux).
  - In `cat -v`, Ctrl+B twice shows `^B` once, and Ctrl+B with a key that means
    nothing shows nothing.
  - With Japanese input on: Ctrl+B and `c` opens a tab, and input is still on in it.
    Ctrl+B and `,` takes a name in Japanese.
  - With a Japanese keyboard, `%`, `"`, `{` and `&` are the keys that say so.
  - While a pane is zoomed: split it, go to another pane, close it and change tabs.
- **Copy mode**: Ctrl+B and `[` while `yes` runs. The picture stands still, `v`, some
  moving and `y` copy the text, and `yes` is still running after that. With Japanese
  input on, `j` moves down and `/` takes Japanese.
- **Names of tabs** follow `cd`. While `sleep 10` or `top` runs, the tab has the
  name of that program, even where the prompt sets a title (as bash on Ubuntu
  does).
- **Groups** in the sidebar: tabs in different repositories get different ones, and
  a repository has the same color after a restart. Open tabs in two repositories in
  turns: the numbers go from the top to the bottom, and Ctrl+B and `n` does too. `cd`
  to the other one takes the tab there, and `cd` there and back at once does not.
- **Colors of projects**: `cd` through a few folders that are in no repository. The name
  of the group follows, and the frame, the cursor, the selected tab and the line at the
  bottom stay gray all the time.
  - In a repository they get its color, and outside they are gray again. `git init` gives
    the folder a color without going anywhere, about a second later.
  - Split a tab in a repository, and leave it with one of the panes: whichever has the
    focus, the frame and the line at the bottom are as where that one is, and the tab
    has the color of the repository.
  - After a restart, all of them have the color they had.
- **The next time**: open tabs in two repositories, split one, make a pane larger, give a
  tab a name, and run `vim` in one of them.
  - Quit, and start yagura again: all is where it was, the same pane has the focus, and
    `vim` is a shell. No tab has a mark, and there is no notification.
  - The same after killing yagura (`kill -9`, or the Task Manager) 10 seconds later.
  - The window is where it was, and maximized or full screen if it was. Leave that: it is
    as large as before. With a lower resolution, or without the screen it was on, all of
    it can be seen. The sidebar is as wide as you have dragged it.
  - Delete one of the folders in between: its pane is at home, and there is a line at the
    bottom.
  - `exit` in the last tab: there is one new tab the next time.
  - On Windows with a tab of each shell, also with the folder in WSL deleted.
  - With Claude Code in one pane, and Codex in two of another folder: the frames offer to
    go on. <kbd>Ctrl+B</kbd> `r` brings back the conversation of the first, and in each of
    the others its own, because Codex says which one it is in. On Windows it does not, and
    the key shows the list. In a pane where you have typed something, the key does nothing.
- **Many tabs**: with 30 of them, the wheel scrolls the sidebar, the selected tab
  comes into view when you change to it, and dragging still works.
- **Colors**: with `background = "#fdf6e3"` and `foreground = "#586e75"` under
  `[colors]`, everything around the terminal can be read too. In a repository and
  outside, the frame of the selected pane can be told from the others at once, here and
  on the dark background.
- **Search**: ⌘F jumps to the latest match while you type; Enter, Shift+Enter,
  Esc. Try it with Japanese too.
- **Language**: with `language = "en"` and with `"ja"` under `[ui]`, nothing is cut
  off in what Ctrl+B shows after a moment, in the list of keys after `?`, or when
  yagura asks before it closes a tab in a small window.
- **Settings**: save `size = 18.0` under `[font]`; it applies after about a second.
  Save `size = "18"`, then `siez = 18`: each is shown at the bottom, goes away when
  it is fixed or with a click on `×`, and the prompt stays visible.
- **List of shells** (Windows): open a tab of each, then reorder
  `[[shell.profiles]]` and remove one. Open tabs keep running, splitting them gives
  the same shell, and new tabs and the list follow the file.
- **Agents**: run `claude`. The tab has a small dot, and while it works, a turning
  ring, the time and what it is doing.
  - Let it ask for something, and look at another tab: an amber ●, a notification, and
    a card in the sidebar with its question. All but the notification stay until there
    is an answer, also after you have looked. A click on the card goes there. With the
    tabs at the top, so does one on the name in the line at the bottom.
  - Let it finish while you look at another tab: a green ✓ and one notification, but
    no card. The ✓ goes away when you look at the tab.
  - No ✓ if you watch it finish, if you only start it, or if you type half a request
    and go to another tab. Nor if you make the window larger and smaller for a while.
  - Under `[notifications]`, with `done = false`, there is the ✓ but no notification, and
    one that waits right after that still comes at once. With `sound = true`, they can be
    heard, except while the system is not to disturb you.
  - A tab called `<b>x</b> &lt; 50% %s` (Ctrl+B and `,`) has that name in the notification.
  - With two yaguras, a click on a notification brings the right one to the front, with the
    right tab: from behind another window, minimized, and from the notification center. If
    it asks whether to close something, or you are renaming a tab, that goes away. If you
    look at the tab without a click, the notification does.
  - They are from "yagura". On Windows, that takes the installer: one from `cargo run` says
    "Windows PowerShell". On macOS, it takes the `.app`: with `cargo run`, `osascript` shows
    them, and a click does nothing.
  - On macOS, the first one makes the system ask whether yagura may show them. After a no
    there are none, and after a change in System Settings, there are.
  - ⌘J goes to the next tab that waits, has failed or is done.
  - All that with an agent that reports what it does (Claude Code or Codex), and with
    one that does not. If the first fails, there is a red ✗ instead of the ✓.
- **Reports** ([OSC 7501](README.md#programs-that-say-what-they-are-doing)): the script
  in the README, with a wrong path as well. Kill a program that has said
  `state=working`: the ring goes away. `cat` a file full of reports: a card at most, and
  one notification.
- **Updates**: with a pre-release, as described [below](#releases), since only a
  release that is signed can be replaced. Install the last release that has a higher
  one, look at the line at the bottom, and answer with the mouse and with Ctrl+B `u`.
  Type in the terminal while the frame is open: nothing you type may be missing there.
  Then restart from there, and once more by quitting. The tabs come back both times. On
  macOS, also try it from the folder it was downloaded to, and as a user who is not an
  administrator.
- **Losing the graphics card** (driver update, reset): start yagura with
  `YAGURA_DEBUG_LOSE_GPU=6`. It loses the GPU every 6 seconds, and has to draw
  again within a second or so. From WSL:

  ```sh
  YAGURA_DEBUG_LOSE_GPU=6 WSLENV=YAGURA_DEBUG_LOSE_GPU/w \
    ./target/x86_64-pc-windows-msvc/release/yagura.exe
  ```

## Code

The comment at the top of each file in `src/` says what it is for and how it works.
Reasons belong there, next to the code, not in a separate document.

Examples, tests, comments and images only have made-up names. Hosts, users, paths
and projects are called something like `ubuntu`, `/home/me`, `C:\Users\me` and `app`,
never what they are called on a real computer, yours included. Look for such names
in logs and screenshots too before you put them in an issue or a pull request.

A setting is a field in `src/config.rs` and a row in
[`docs/configuration.md`](docs/configuration.md). A test checks that both have the
same settings and defaults.

## Dependencies

**We do not add dependencies.** Each one is code from someone we do not know that
runs on the computers of everyone who uses yagura. If the standard library or a
small module of our own will do, use that. If you think there is no way around a
new crate, open an issue first.

- [`allowed-crates.txt`](allowed-crates.txt) lists every crate that may be in
  `Cargo.lock`, indirect ones and those for other systems included. CI fails when
  there is one more. `make allow-crates` updates the list, and the change to it is
  what gets reviewed. Turning on a feature of a crate can bring in new ones too.
- [`deny.toml`](deny.toml) stops known vulnerabilities, licenses we cannot ship,
  and anything that does not come from crates.io.
- [`THIRD-PARTY-LICENSES.txt`](THIRD-PARTY-LICENSES.txt) goes into the downloads.
  Run `make licenses` after every change to a crate or to the version of Rust,
  updates by Dependabot included, and commit the result.
- GitHub Actions are pinned to a commit. Tools that a script downloads have a fixed
  version and checksum (`scripts/fetch-tool.sh`).

## Releases

[`release.yml`](.github/workflows/release.yml) makes them, and explains the details
at its top.

**A tag `v…` publishes a release**, once the maintainer has approved the signing.
Raise `version` in `Cargo.toml`, build once so that `Cargo.lock` follows, and merge
that. Then tag that commit on `main`; the tag has to match the version:

```sh
git tag v0.2.0 && git push origin v0.2.0
```

**To try a release first**, make a pre-release in the same way: raise `version` to
`0.3.0-rc1`, merge that, and tag it `v0.3.0-rc1`. It is built, signed and published
like any other, but the link to the latest release does not lead to it. If it is
good, raise `version` to `0.3.0` and release that.

A published version is never replaced, and neither is a pre-release. If something is
wrong with it, fix it in the next one.

**If a version is bad**, only one with a higher number helps those who have it, even if
that is just the old code again: yagura never goes back by itself. Until it is out,
make the last good version the latest one again, so that the bad one is no longer
offered:

```sh
gh release edit v0.2.0 --latest
```

**The list for updates**, `yagura-update.txt`, comes with every release that is not a
pre-release. It is signed with the secret `UPDATE_KEY` in the environment `signing`. If
that is missing or does not belong to one of the public keys in
[`src/update-keys.pem`](src/update-keys.pem), nothing is published. Fix the secret and
run the failed job again.

**A push to `main` publishes nothing.** It only shows that yagura builds for macOS,
Windows and Linux. To try that on a branch, start the workflow by hand:
`gh workflow run release.yml --ref <branch>`. The result is not signed and is only
kept as an artifact of that run.

### What installed versions count on

The versions that people have installed decide by the rules that they came with whether
they can take a new one. If they cannot, everybody has to install it by hand. So these
stay as they are:

- **The list of the files of a release**, `yagura-update.txt`: its name and place,
  its format, and the names of the files in it.
  [`src/update.rs`](src/update.rs) describes it. A line that is not known is skipped,
  so there may be new ones.
- **The keys that sign it.** The app has the public halves of two, and either will
  do. Replace one at a time, in a release that the other one signs.
- **What the app for macOS has to be**: `yagura.app` with the same identifier, signed
  by the same team and notarized, with the version in it that the list says. If a
  version needs a newer macOS, `LSMinimumSystemVersion` in
  [`macos/Info.plist`](macos/Info.plist) has to say so. Then it is not installed on an
  older one, where it would not start.
- **How the installer for Windows is called**: with `/VERYSILENT /SUPPRESSMSGBOXES
  /SP- /NORESTART /NOCANCEL /NOCLOSEAPPLICATIONS /CURRENTUSER`, the folder in `/DIR`,
  and `/UPDATE=1`, perhaps with `/RELAUNCH=1`. The last two are our own, and
  [`windows/yagura.iss`](windows/yagura.iss) says what they mean.
