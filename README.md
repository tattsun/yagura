# yagura

A GPU-drawn terminal for macOS, Windows and Linux, made for running several AI
coding agents side by side. A *yagura* (櫓) is a Japanese lookout tower: the
sidebar lets you see at a glance which agent is working, which one is waiting for
you, and which one is done.

![Three projects in the sidebar, below the question of an agent that waits, and a tab split into three panes](docs/screenshot.png)

*yagura on Linux. What the panes show is made up.*

> [!NOTE]
> yagura is young (0.x). See the [known limits](#known-limits).

## What it does

- **Tabs grouped by project.** A tab belongs to the Git repository its shell is
  in, or else to its folder. Every repository has a color and keeps it: its name, the
  selected tab, the frame around the selected pane, the cursor and the line at the
  bottom are all in it. Everywhere else they are gray, so no color changes while you
  only look around with `cd`. The list is a sidebar, or a bar at the top if you prefer:
  `Tabs on top`, below the tabs, puts it there, and the button at the right end of the
  bar brings it back.
- **Agent status.** A tab where a known agent runs (Claude Code, Codex, Gemini
  CLI, Aider and others; [the list is yours to change](docs/configuration.md#agents))
  has a mark:
  - a turning ring — it is working. The sidebar also has the time it has been
    working for, and the last thing it said it is doing
  - amber ● — it asks something, and cannot go on without your answer
  - green ✓ — it has finished or exited, and you have not looked yet
  - red ✗ — it says that it has failed, and you have not looked yet
  - a small grey dot — it is at its prompt, and there is nothing new to see
  - a small grey circle — it ran here the last time, and you can [go on with the
    conversation](#go-on-with-a-conversation)

  A card above the tabs shows who is waiting, for how long and what for, until there
  is an answer. Click on it to go there. If the tabs are at the top, the line at the
  bottom has the name.

  When an agent you are not looking at asks something, finishes or fails, you get a
  notification. Click on it to get to that tab. [Which ones, and whether with a
  sound](docs/configuration.md#notifications), is up to you. macOS asks you for the first
  one whether yagura may show them.

  Claude Code (from 2.1.295, but [not on Windows](#known-limits)) and Codex (from 0.164)
  tell yagura what they are doing, and so can [any other
  program](#programs-that-say-what-they-are-doing). With all the others, yagura goes by
  what they write. An agent that has stopped writing asks something if yagura can read a
  question with its answers from the screen, and has finished if not. So a question in a
  form that yagura does not know shows up as a ✓, and so does a failure.
- **Panes.** Split a tab side by side or stacked, and split the panes again.
- **[The keys of tmux](#keys-of-tmux)** for tabs and panes, next to keys of its own.
- **On Windows, WSL and native shells together.** One tab can run Ubuntu, the
  next one PowerShell.
- **[Everything in its place the next time.](#the-next-time)** Your tabs, their panes and
  folders come back when you start yagura again, after an update or a power cut too.
- **[Drop a file on a pane](#drop-files)** to insert its path. An agent takes an image that
  way, on macOS a screenshot that you have only just taken too.
- **Search** in the scrollback with regular expressions, and in the open tabs.
- **Japanese, Chinese and Korean text**, with an input method (IME).
- **Careful with what it displays.** Escape sequences cannot read your clipboard,
  pasted text and tab titles lose the control characters that could do harm, and a link
  behind other text shows where it goes before you open it.

## Install

Downloads are on the [releases page](https://github.com/tattsun/yagura/releases/latest).

### macOS

Download `yagura-macos.zip`, unzip it and move `yagura.app` to your Applications
folder. It runs on Apple silicon and Intel, and is signed and notarized.

### Windows

Download and run `yagura-windows-setup.exe`. It needs a 64-bit (x64) Windows 10,
version 1809 or later.

- It installs for you alone, without administrator rights. The first page also
  offers to install for all users.
- The installer is not signed. If SmartScreen stops it, choose **More info**, then
  **Run anyway**. [Check the download](#check-a-download) first if you like.
- Uninstalling keeps your settings.

### Linux

| | |
|---|---|
| Debian 12, Ubuntu 22.04 or later | `yagura-linux-x86_64.deb`, or `yagura-linux-arm64.deb` for ARM |
| Others with glibc 2.35 or later | `yagura-linux-x86_64.tar.gz`, or `yagura-linux-arm64.tar.gz` for ARM |

yagura is then in the list of applications, and `yagura` starts it from a shell.

**The `.deb`** brings the libraries it needs:

```sh
sudo apt install ./yagura-linux-x86_64.deb
sudo apt remove yagura                       # to uninstall it
```

**The `.tar.gz`** has the same files, for your `~/.local` or for `/usr/local`:

```sh
mkdir -p ~/.local
tar -xzf yagura-linux-x86_64.tar.gz -C ~/.local --strip-components=1
```

- If `~/.local/bin` is new, log out and in again, so that your desktop looks there.
- It needs what a desktop usually has: the libraries of X11 (with Xcursor and Xi) or
  Wayland, xkbcommon, and Vulkan or EGL with a driver, and a monospaced font.
- To uninstall it:

  ```sh
  cd ~/.local
  rm -r bin/yagura share/applications/yagura.desktop share/doc/yagura
  rm share/icons/hicolor/*/apps/yagura.png
  ```

Uninstalling keeps your settings.

yagura takes a monospaced font that is installed. The `.deb` brings DejaVu Sans Mono.
[The log](#when-something-goes-wrong) says which one it is, and the
[`family`](docs/configuration.md#font) setting changes it.

### Updates

On macOS and Windows, yagura can update itself. It asks you first, with a few words at
the right end of the line at the bottom, and does nothing before you answer. On Linux,
it neither updates itself nor looks for new versions: install a new one like the first
one.

- **Use**: it looks for a new version when it starts and once a day, and downloads it.
  Then the same place says so. The new version is installed when you restart yagura
  from there, or else the next time you quit it, and never while you work. Your tabs and
  folders [are there again](#the-next-time) after that.
- **Don't use**: it never looks.

A click on the words, or <kbd>Ctrl+B</kbd> `u`, opens what there is to say about it.
Nothing else you type goes there: <kbd>Enter</kbd> and all other keys are for the
terminal, as always. You can change your answer there at any time. The
[`mode`](docs/configuration.md#updates-macos-and-windows-only) setting decides in its
place if you set it, and with `"notify"`, yagura only tells you about new versions.

What you should know:

- **What is sent**: a request to github.com for a small file that every release has,
  and one for the download. They do not say who you are, which version you have or
  what you do. GitHub sees your internet address, as with any download, and from the
  name of the file whether it is for macOS or Windows.
- **What is checked**: whether the new version is signed with a key of this project,
  and on macOS also whether it is signed and notarized like the one you have. If
  anything is not right, the version you have stays, and yagura tells you.
- yagura only tells you about a new version where it cannot install one: on macOS, if
  you cannot write to the folder it is in, or have not moved it out of the one you
  downloaded it to; on Windows, if it is installed for all users, or if you run it as
  administrator. [The log](#when-something-goes-wrong) says why.
- With several yaguras open, the last one you quit installs it.
- A [test build](#test-builds) is never offered, but one that you installed yourself
  gets the next release.
- A yagura that you build yourself does not update itself.

Version 0.2.0 and older ones cannot do this. To update by hand, install the new version
like the first one.

### Test builds

Before a release, there may be one to try, such as `v0.3.0-rc1`. It is marked as a
pre-release on the [list of all releases](https://github.com/tattsun/yagura/releases).

### Check a download

`SHA256SUMS.txt` has the checksums. Download it to the same folder, then:

```sh
shasum -a 256 --ignore-missing -c SHA256SUMS.txt   # macOS
sha256sum --ignore-missing -c SHA256SUMS.txt       # Linux
```

```powershell
Get-FileHash yagura-windows-setup.exe              # Windows: compare with the file
```

This shows that the file arrived intact. To check that GitHub Actions built it
from this repository, use the [GitHub CLI](https://cli.github.com):

```sh
gh attestation verify yagura-macos.zip -R tattsun/yagura
```

## First steps

yagura opens with one tab that runs your login shell (on Windows, the first shell
in [its list](#choose-a-shell-on-windows)). Open more tabs with <kbd>⌘T</kbd> on
macOS or <kbd>Ctrl+Shift+T</kbd> elsewhere; they start in the directory of the
current one. [The keys](#keys) are below.

Closing the last tab quits yagura.

yagura's own text is in Japanese if your system is, and in English otherwise. The
[`language`](docs/configuration.md#ui) setting changes that.

To change fonts, colors and so on, write a file as described in
[Configuration](docs/configuration.md). Changes apply as soon as you save, and
mistakes are shown at the bottom of the window.

### The next time

yagura opens what was open when it ended: the tabs in their order, with the names you
gave them, how they were split, and in every pane a new shell in the folder where the
last one was. **Nothing else is started.** What was on the screen and the programs that
ran do not come back, but you can [go on with a
conversation](#go-on-with-a-conversation) with one key.

The window is also as large as it was and in the same place, or fills the screen again,
and the sidebar is as wide as you dragged it. If the screen is gone or has become
smaller, the window moves to where you can see all of it, and gets smaller if it has to.
With Wayland, only the size comes back: the system decides on the place.

- It is written down shortly after you change something, at the latest after about 10
  seconds. So it is also there after a crash or a power cut, and when yagura restarts to
  update itself.
- To start with one new tab for once, close the last tab yourself, or start yagura with
  `yagura --new` (on macOS `open -n -a yagura --args --new`). To always do that, set
  [`restore`](docs/configuration.md#startup) to `false`. After you closed the last tab,
  the window still opens where it was; with the other two, it does not.
- If a folder is gone, its pane starts in your home folder, and a line at the bottom says
  so.
- If yagura crashes or is killed in the first 10 seconds, it does not open the same again,
  in case that was the reason. What was open is then in a file that ends in `.bad`.
- While yagura is open, another one starts with one new tab. When both have crashed or
  lost their power, start yagura twice to have both back. If you quit them, the one you
  quit last comes back.

What is written down is only this: the names you gave to tabs, their folders and
projects, how they are split, on Windows which shell they run, the word `claude` or
`codex` for a pane where one of them runs and the number of its conversation, the size
and the place of the window, and the width of the sidebar. Not what is on the screen,
no titles set by programs, no commands or their arguments, no environment variables and
not where an `ssh` went. It stays on your computer, in a folder that only you can read,
next to the [colors of the projects](#what-it-does):

| | |
|---|---|
| macOS | `~/Library/Application Support/yagura/restore` |
| Windows | `%LOCALAPPDATA%\yagura\restore` (it goes away when you uninstall yagura) |
| Linux | `~/.local/state/yagura/restore` (or in `$XDG_STATE_HOME`) |

### Go on with a conversation

If Claude Code or Codex ran in a pane when yagura ended, the frame of the pane says
`Continue Claude Code` the next time. Press <kbd>Ctrl+B</kbd> `r`, or click on it, and
yagura types the command that goes on with the conversation:

| | |
|---|---|
| The agent has said which conversation it was | `claude --resume` or `codex resume` with its number: that conversation |
| It has not, and there was one pane with it in that folder | `claude --continue` or `codex resume --last`: the latest conversation of the folder |
| It has not, and there were several of them in the same folder, or you have started one there since | `claude --resume` or `codex resume`: you choose from its list |

Nothing runs before you ask for it. As soon as you type anything yourself into the pane,
the offer is gone.

- Codex says which conversation it is in, with the [Program Resume
  Protocol](https://www.superlogical.com/rex/docs/build/program-resume) (OSC 7577,
  revision 0.6), once there is something in it. It does not on Windows, with a
  `CODEX_HOME` of your own, or if it may write everywhere. Claude Code does not, unless
  you give it a [hook](https://code.claude.com/docs/en/hooks) for that.
- Without that, yagura only knows which agent ran in which folder. If you have used the
  agent there in another terminal since, that is the latest conversation.
- yagura never runs a command that a program sends with this protocol. All it takes from
  it is the number of the conversation. It only listens to programs that were started in
  the pane, and not to what comes over `ssh` or is in a file, and it does not listen at
  all if it runs as root or administrator.
- What you started the agent with, such as `--model`, is not written down, and so not in
  the command either.
- Panes with cmd have no such offer: cmd would rather run a `claude.bat` that lies in the
  folder. Neither do panes in which something has changed the folder since.
- To turn it off, set [`resume`](docs/configuration.md#agents) to `"off"`.

### Choose a shell on Windows

<kbd>Ctrl+Shift+Alt+T</kbd>, or a click on `New tab ▾` below the tabs (`+` if they
are at the top), lists your WSL distributions, PowerShell and cmd. Type a few
letters to narrow it down, and press <kbd>Enter</kbd>.

A plain new tab opens the first one on the list, which is your default WSL
distribution if you have any. To change the order, or to add other shells, see
[`[[shell.profiles]]`](docs/configuration.md#shellprofiles-windows-only).

A new pane uses the same shell as the pane it is split from. A new tab starts in
the directory of the current one only if both use the same shell.

## Keys

| | macOS | Windows, Linux |
|---|---|---|
| New tab | ⌘T | Ctrl+Shift+T |
| New tab, choosing the shell (Windows) | | Ctrl+Shift+Alt+T |
| Close the pane, or the tab with its last pane | ⌘W | Ctrl+Shift+W |
| Next / previous tab | ⌘} / ⌘{ | Ctrl+Tab / Ctrl+Shift+Tab |
| Go to tab 1–9 | ⌘1 – ⌘9 | Ctrl+Shift+1 – 9 |
| Go to the next tab that is waiting or done | ⌘J | Ctrl+Shift+J |
| Find a tab | ⌘P | Ctrl+Shift+P |
| Tabs in the sidebar / at the top | ⌘B | Ctrl+Shift+B |
| Split side by side | ⌘D | Ctrl+Shift+D |
| Split stacked | ⌘⇧D | Ctrl+Shift+Alt+D |
| Next / previous pane | ⌘] / ⌘[ | Ctrl+Shift+] / Ctrl+Shift+[ |
| Go to the pane in a direction | ⌘⌥ and an arrow | Ctrl+Shift and an arrow |
| Search | ⌘F | Ctrl+Shift+F |
| Copy | ⌘C | Ctrl+Shift+C, or Ctrl+C with text selected |
| Paste | ⌘V | Ctrl+Shift+V, or Ctrl+V |

Good to know:

- **Search**: <kbd>Enter</kbd> goes to the match before, <kbd>Shift+Enter</kbd> to
  the one after, <kbd>Esc</kbd> ends it. Capital letters only count if you type
  one.
- **Ctrl+C and Ctrl+V** (Windows, Linux) go to the program as usual when there is
  nothing selected, or no text to paste.
- **Numbers of tabs**: tabs are counted from the top of the sidebar, or from the left
  if they are at the top, and all keys go by that order. The tabs of a project are
  next to each other, with new ones at the end. If you `cd` to another project, the
  tab moves there after a moment. Nothing else changes the order but you.
- **Mouse**: drag a tab to another place in its project. Drag it further, or drag the
  name of the project, and the whole project moves. Click a tab with the middle
  button to close it, and drag the edge of the sidebar or the line between two panes.
  In a program that uses the mouse itself, hold <kbd>Shift</kbd> to select text.
- **Links**: hold <kbd>⌘</kbd> on macOS or <kbd>Ctrl</kbd> elsewhere, and click an
  address to open it in your browser. While you hold the key, the link under the mouse is
  underlined, and if a program has put it behind other text, you see where it goes. This
  also works in what you scroll back to, in copy mode and in programs that use the mouse.
  - Only `http`, `https` and `mailto` are opened.
  - An address ends at the first character that is not ASCII, because Japanese goes on
    right after it, without a space. One that a program breaks into lines itself is only
    whole if the program says that it is one link (OSC 8 with an `id`).
  - On Linux, `xdg-open` opens it, which comes with most desktops and with the `.deb`
    (`xdg-utils`).
- **Panes with the mouse**: drag a tab onto a pane to put it next to that pane, on the
  side that the mouse is nearest to. Drag a pane by its name, which is in its frame,
  to put it next to another one, or onto the tabs to make it a tab of its own. You see
  where it goes before you let go. <kbd>Esc</kbd>, or letting go anywhere else, leaves
  everything as it was.
- <kbd>Ctrl+B</kbd> `?` lists all of them, together with the keys of tmux below.
- These keys cannot be changed.

### Keys of tmux

If your fingers know tmux, press <kbd>Ctrl+B</kbd>, let it go, and then press one of
these. If you wait a moment, the most important ones are shown below the panes, and
`?` lists them all.

| After Ctrl+B | |
|---|---|
| `c` | New tab |
| `n` / `p` / `l` | Next tab / previous tab / the tab you were in before |
| `1` – `9`, `0` | Go to the tab with that number, as you see it in the list; `0` is the tenth |
| `w` or `f` | Find a tab |
| `,` | Rename the tab. An empty name brings back the automatic one |
| `&` | Close the tab |
| `%` / `"` | Split side by side / stacked |
| An arrow | Go to the pane in that direction, around the edge if there is none |
| `o` / `;` | Next pane / the pane you were in before |
| `q` | Show the numbers of the panes for a second; type one to go there |
| `x` | Close the pane |
| `z` | Give the pane the whole tab, and back |
| `{` / `}` | Swap the pane with the previous / next one |
| `!` | Move the pane to a tab of its own |
| Ctrl / Alt and an arrow | Move an edge of the pane by 1 / 5 characters |
| `Space`, or Alt+1 – Alt+5 | The next layout, or one of the five: side by side, stacked, a large pane at the top, a large pane on the left, tiled |
| `E` | Make the panes next to each other the same size |
| Ctrl+O | Rotate the panes |
| `[` | [Copy mode](#copy-mode): select and copy text with the keyboard |
| `]` | Paste |
| `r` | [Go on with the conversation](#go-on-with-a-conversation) that was in the pane the last time |
| `u` | [Updates](#updates) (macOS and Windows): what there is, and whether yagura may install them |
| `?` | List all keys: these, those above and those of copy mode |
| Ctrl+B | Send Ctrl+B to the program |

- Programs that use <kbd>Ctrl+B</kbd> themselves now need it twice. Another key, or
  none at all, can take its place: see
  [`prefix`](docs/configuration.md#keys).
- After an arrow, with Ctrl or Alt or without, you can press the next one without
  <kbd>Ctrl+B</kbd> for half a second.
- <kbd>Esc</kbd> and keys that are not in the table end the wait, and the program
  does not get them.
- On macOS, <kbd>Ctrl</kbd> with an arrow belongs to Mission Control. Use
  <kbd>Option</kbd>, or turn the shortcut off in the system settings under
  Keyboard.

What is not like in tmux:

- The windows of tmux are tabs here, and have the numbers you see, from 1. Panes
  are counted from 1 as well, and the tenth is `0`.
- There are no sessions. `d` and the other keys for them do nothing, and neither do
  the rest of tmux's keys that are not in the table, such as `:` and `t`.
- `r` does not draw the window again, which yagura never needs.
- `x` and `&` only ask when a program is running.
- After you close a tab, you are in the one next to it.
- `!` does nothing if the tab has only one pane.
- A pane that you make smaller keeps at least 8 columns and 3 rows.
- `Space` goes through five layouts; the two mirrored ones of newer versions do not
  exist.
- Copy mode always has the keys of vi, and not all of them. `v` starts a selection
  like `Space`, `y` copies like <kbd>Enter</kbd>, and <kbd>Esc</kbd> leaves.

### Copy mode

<kbd>Ctrl+B</kbd> `[` stops the picture in a pane, so that you can go through it and
copy from it. The program goes on meanwhile. The numbers in the corner say how many
lines you have scrolled up, and how many there are.

| In copy mode | |
|---|---|
| Arrows, or `h` `j` `k` `l` | Move |
| `w` / `b` | Next word / start of this or the previous word |
| `0` / `$` | Start / end of the line |
| Page Up, Page Down / Ctrl+U, Ctrl+D | A page / half a page up, down |
| `g` / `G` | Start of the history / end |
| `Space` or `v` | Start selecting |
| Enter or `y` | Copy to the clipboard, and leave |
| `/` / `?` | Search down / up, with regular expressions |
| `n` / `N` | Next match / the one in the other direction |
| `q`, Esc or Ctrl+C | Leave |

You can select with the mouse as well, and use the prefix, for example to go to
another pane and come back.

## Drop files

Drag a file onto a pane, and its path is inserted there, with a space after it. If it is an
image, Claude Code attaches it. Nothing runs before you press <kbd>Enter</kbd> yourself, and
what a shell would take for more than a name is quoted for the shell in that pane.

- You see which pane it is before you let go. Next to the panes, for example on the
  sidebar, it is the selected one.
- You can drop several files at once.
- **On macOS, a screenshot that you have just taken** can be dragged right from the corner
  of the screen. That file is only there for a moment and is not saved anywhere else. So
  yagura makes a copy in `~/Library/Caches/yagura/dropped`, inserts the path of the copy,
  and deletes it after 7 days. Only you can read that folder. All other files stay where
  they are, and none is copied.
- **In WSL**, a file gets the path that it has there: `C:\Users\me\a.png` is
  `/mnt/c/Users/me/a.png`. Files on a server or in another distribution have none.
- If there is a line break or another control character in a name, none of the files is
  inserted, and yagura tells you.
- It does not work [with Wayland](#known-limits).

## Programs that say what they are doing

yagura understands the [Program Status
Protocol](https://www.superlogical.com/rex/docs/build/program-status) (OSC 7501, revision
0.4). Whatever runs in a tab can use it, on another computer over SSH too, and gets the
same marks, card and notifications as an agent. For example a script:

```sh
status() { printf '\033]7501;state=%s:msg=%s\007' "$1" "$(printf %s "$2" | base64 | tr -d '\n')"; }

status working "Copying the photos"
rsync -a ~/Photos backup:/photos && status done "Copied" || status error "rsync failed"
```

- The states are `working`, `blocked` (it waits for you), `done`, `error`, `idle`, and
  `clear`, which takes back what was said before.
- As long as a program reports, yagura does not guess what it is doing.
- A program can have several parts, each with an `id`. If one is `blocked`, that is what
  the tab shows. Otherwise it is at work until every part has stopped.
- When the program ends, it is no longer working or waiting, whether it has said so or
  not. That it has finished or failed stays until you look.
- The message is shown on the card if the program waits, and below the tab while it
  works. yagura shows no progress in percent.

## Known limits

- One window. [What comes back the next time](#the-next-time) is that window with its
  tabs, panes and folders, not the programs that ran.
- Underlined and struck-through text is drawn without the line.
- Accents and marks that are separate characters (combining characters) are not
  drawn, and emoji made of several characters appear as separate ones.
- The cursor is always a block that does not blink, whatever a program asks for.
- A double click does not select a word.
- Linux: copy and paste go through X11, so a Wayland session needs XWayland for
  them. With X11, the prefix of [the keys of tmux](#keys-of-tmux) and copy mode can turn
  off Japanese input. With Wayland, the desktop decides whether a click on a notification
  brings yagura to the front. Sway, for example, only marks the window until you set
  `focus_on_window_activation focus`. Files cannot be [dropped](#drop-files) with Wayland,
  only with X11.
- Windows:
  - The taskbar does not show how many agents wait for you or are done; the Dock on
    macOS does.
  - Keys like <kbd>Shift+Enter</kbd> reach a program only if Windows' console
    layer (ConPTY) lets them through. We have not tested this well.
  - In PowerShell and cmd, yagura has to guess which program is in the
    foreground: it takes the one the shell started last. One that keeps running
    in the background can be mistaken for it.
  - Claude Code does not [say what it is doing](#programs-that-say-what-they-are-doing)
    there, so yagura goes by what it writes. It first asks the terminal whether anybody
    would understand, and ConPTY keeps the answer from it. Programs that do not ask,
    like Codex and the script above, get through.

## When something goes wrong

The log has the graphics card in use, on Linux the font too, the settings file that was
read and mistakes in it, drawing errors, shells that did not start, that notifications
cannot be shown, updates that failed or that yagura cannot install, and crashes:

| | |
|---|---|
| macOS | `~/Library/Logs/yagura.log` |
| Windows | `%TEMP%\yagura.log` |
| Linux | `~/.local/state/yagura/yagura.log` (or in `$XDG_STATE_HOME`) |

It starts over when it grows past 1 MiB. Please
[open an issue](https://github.com/tattsun/yagura/issues), and look through the
part you attach: the log can contain file paths and pieces of your settings.
Report a security problem [in private](SECURITY.md) instead.

## Contributing

See [CONTRIBUTING.md](CONTRIBUTING.md) for how to build and test yagura, and for
its policy on dependencies (in short: no new ones).

## License

[MIT](LICENSE). The licenses of the libraries inside the downloads are in
[THIRD-PARTY-LICENSES.txt](THIRD-PARTY-LICENSES.txt), which comes with them.
