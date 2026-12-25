# Configuration

yagura reads one optional [TOML](https://toml.io) file:

- **Windows**: `%USERPROFILE%\.config\yagura\yagura.toml`
- **macOS, Linux**: `~/.config/yagura/yagura.toml`

If `XDG_CONFIG_HOME` is set, the file is `yagura/yagura.toml` in that directory.
If `HOME` is set on Windows, it is used instead of `USERPROFILE`. Both only count
if they are absolute paths, and only if yagura itself gets to see them: started
from the Dock or the Start menu, it does not know what your shell sets.

On Windows this is one file for all shells. The `~/.config` inside a WSL
distribution is not looked at.

If your changes do nothing, look into [the log](../README.md#when-something-goes-wrong):
it has the path of the file each time yagura reads it.

## How the file is read

- **Changes apply about a second after you save**, to open tabs too. The tables
  below say where that is different. While the window cannot be seen, because it
  is minimized for example, the file is not looked at; yagura catches up when you
  come back to it. The file and its directory may be created later, replaced, or
  symbolic links.
- Without a file, and for every setting you leave out, the default applies.
- **Mistakes** are shown at the bottom of the window, with the line number. The
  terminal gets a little shorter for that, so nothing is covered. The message goes
  away when you save the file without the mistake, or when you click `×`.
  - Broken syntax, a value of the wrong type or a number out of range means that
    *none* of the file is used: yagura keeps the settings it has, or starts with
    the defaults. As long as it is like that, yagura does not look for
    updates.
  - A setting that does not exist, because of a typing error for example, is
    ignored, and the others apply. So is a color that cannot be read, or a value of
    `tab_list`, `language` or `prefix` that is not as in the tables below: the
    default applies instead. Only `mode` under `[updates]` counts as `"off"` then.
- The file has to be UTF-8 text.
- Dates and times are the only part of TOML that is not supported. No setting
  uses them.

For example:

```toml
[font]
family = "JetBrains Mono"
size = 13.5

[ui]
tab_list = "top"
```

<!--
The tables below are checked by a test in src/config.rs: every setting has to be
listed, and a default in backquotes has to be the real one. A default in words
is for a setting that has none.
-->

## `[font]`

| Setting | Type | Default | Meaning |
|---|---|---|---|
| `family` | string | macOS `"Menlo"`, Windows `"Consolas"`, Linux `"monospace"` | The font, by its family name. Use a monospaced one. Characters it lacks come from other installed fonts. On Linux, `monospace` stands for the first of these that is installed: DejaVu Sans Mono, Noto Sans Mono, Liberation Mono, a few others that are common, and then any that is monospaced. |
| `size` | number | `15.0` | The size in logical pixels, which follow the scaling of the display. From 4 to 200. |

## `[terminal]`

| Setting | Type | Default | Meaning |
|---|---|---|---|
| `scrollback` | integer | `10000` | How many lines each pane keeps to scroll back to. **A smaller number throws away the oldest lines of open panes at once**, and a larger one does not bring them back. |
| `option_as_alt` | boolean | `true` | macOS only. Option works as the Meta key: Option+B sends `ESC b`. With `false`, Option types the special characters of your keyboard layout. |

## `[clipboard]`

Programs in the terminal can ask to set your clipboard with an escape sequence
(OSC 52), including programs on another computer that you reach over SSH. This
only works for the selected pane, and only while the window has the focus. They
can never *read* your clipboard. Copying and pasting yourself is not affected by
these settings.

| Setting | Type | Default | Meaning |
|---|---|---|---|
| `osc52_write` | boolean | `true` | Whether programs may set the clipboard. |
| `osc52_max_bytes` | integer | `100000` | A longer text is ignored, not cut. |

## `[colors]`

Colors are strings like `"#1e1a26"`. One that cannot be read keeps its default.
These are the colors of the terminal. Those of the sidebar, the frames and
everything else around it are made from its background and text, so that they
fit a light background as well as a dark one. Every Git repository has a color that
it keeps, everywhere else it is the same gray, and amber is for agents that wait for
you.

| Setting | Type | Default | Meaning |
|---|---|---|---|
| `background` | string | `"#1e1a26"` | Background of the terminal. |
| `foreground` | string | `"#ddd6e8"` | Text of the terminal. |
| `cursor` | string | the color of the repository, or gray | The cursor. |
| `selection_background` | string | `"#453d55"` | Background of selected text. |
| `palette` | array of strings | the colors below | The 16 ANSI colors: black, red, green, yellow, blue, magenta, cyan and white, then their bright versions. A shorter list changes only the first ones. |

```toml
[colors]
palette = [
  "#2b2536", "#ef8794", "#9fd29a", "#e6d08a", "#8fb2ee", "#c3a2ee", "#79c6d8", "#ddd6e8",
  "#9a91ac", "#f7a3ae", "#b6e0b1", "#f2e2aa", "#adc7f5", "#d6bff6", "#9ddae8", "#ffffff",
]
```

## `[ui]`

| Setting | Type | Default | Meaning |
|---|---|---|---|
| `tab_list` | string | `"sidebar"` | Where the tabs are: `"sidebar"` (on the left, grouped by project) or `"top"`. A button next to the tabs and [a key](../README.md#keys) switch between the two until the file changes next. |
| `sidebar_width` | number | automatic | Width of the sidebar in logical pixels, kept between 10 and 60 characters. Without this setting, it depends on the window: 27 characters on the screen of a small laptop, up to 36 in a large window, and fewer in a narrow one. With it, the width is the same in every window. Without it, you can also drag the edge of the sidebar, and it is as wide [the next time](../README.md#the-next-time); with it, that lasts until you quit. |
| `language` | string | `"auto"` | The language of yagura's own text: `"en"` for English, `"ja"` for Japanese, or `"auto"`: Japanese if your system is in Japanese, otherwise English. |

## `[startup]`

| Setting | Type | Default | Meaning |
|---|---|---|---|
| `restore` | boolean | `true` | Open [the tabs from the last time](../README.md#the-next-time) when yagura starts, in a window of the same size and in the same place. With `false`, it starts with one new tab in a window of the usual size, writes nothing down and deletes what it has written down for this. |

## `[keys]`

| Setting | Type | Default | Meaning |
|---|---|---|---|
| `prefix` | string | `"C-b"` | The key before [the keys of tmux](../README.md#keys-of-tmux), written as in tmux: `C-` is Ctrl, `M-` is Alt (Option on macOS), and then a character or `Space`. For example `"C-a"` or `"C-Space"`. `"none"` turns these keys off, so that every key goes to the program as if they were not there. |

## `[agents]`

yagura shows on each tab whether an AI agent in it is working, waits for your answer or
has finished ([more about it](../README.md#what-it-does)).

| Setting | Type | Default | Meaning |
|---|---|---|---|
| `names` | array of strings | `["claude", "codex", "gemini", "aider", "goose", "amp", "cursor-agent"]` | The programs that count as an agent. Your list replaces this one. |
| `quiet_ms` | integer | `1500` | After this many milliseconds without output, an agent has stopped working: it waits for you if there is a question on its screen, and has finished if not. Agents that [say what they are doing](../README.md#programs-that-say-what-they-are-doing) are taken at their word instead. |
| `resume` | `"ask"`, `"off"` | `"ask"` | Whether yagura offers to [go on with a conversation](../README.md#go-on-with-a-conversation) that was open the last time. With `"off"`, it does not, and does not write down which agent ran either. New panes then have no `OSC7577_TOKEN` in their environment, with which a program can say how to go on with it. |

## `[notifications]`

When an agent you are not looking at asks something, finishes or fails, yagura shows a
notification of your system. These settings change nothing else: the marks on the tabs, the
card in the sidebar and the number on the Dock stay. A click on the notification brings
yagura to the front, with the tab that it is about.

macOS asks you for the first one whether yagura may show them. If you say no, or yagura
ends before you have answered, there are none, whatever you set here. You can change that
in System Settings under Notifications, and it applies to the next one.

| Setting | Type | Default | Meaning |
|---|---|---|---|
| `waiting` | boolean | `true` | A notification when an agent asks something, and cannot go on without your answer. |
| `done` | boolean | `true` | One when it has finished or exited. |
| `failed` | boolean | `true` | One when it says that it has failed. |
| `sound` | boolean | `false` | Whether they come with a sound. Your system plays it and not yagura, so there is none while you have told the system not to disturb you, or to keep yagura silent. On Linux, it depends on the desktop whether there is one at all. |

For example, to hear it when an agent needs you, and not to be told when one is done:

```toml
[notifications]
done = false
sound = true
```

## `[updates]` (macOS and Windows only)

What yagura does about [new versions](../README.md#updates) of itself.

| Setting | Type | Default | Meaning |
|---|---|---|---|
| `mode` | string | what you answered | `"auto"`: yagura looks for new versions, downloads them, and installs them when you restart or quit it. `"notify"`: it looks for them and only tells you. `"off"`: it never looks, and does not ask. Without this setting, yagura asks you, and does nothing until you have answered. With it, your answer does not count. |

## `[[shell.profiles]]` (Windows only)

The shells a tab can run, one `[[shell.profiles]]` for each. The first one is
the default.

Without any, yagura offers what it finds: the installed WSL distributions (the
default one first), PowerShell 7 if it is installed, Windows PowerShell and cmd.
It looks again whenever you save the file, so do that after you install one.

A change to the list applies to the tabs and panes you open after it. The ones
that are open keep running what they run. If you split such a pane, the new one
runs the same shell:

- with the arguments the list has for it now, even if it has another place or
  another `name` there (change its `name` and its `args` at once, and yagura takes
  it for a different shell);
- as it was when the pane was opened, if it is no longer in the list. It is never
  replaced by another shell.

| Setting | Type | Default | Meaning |
|---|---|---|---|
| `program` | string | required | `"wsl"`, `"powershell"`, `"pwsh"`, `"cmd"`, or another program: its path, or its name if it is in `PATH`. The current directory is not searched. |
| `name` | string | automatic | The name in the list of shells. Without it, the distribution or the usual name of the program, such as `PowerShell`. |
| `args` | array of strings | automatic | The arguments. Without them, `-NoLogo` for PowerShell and none for other programs. Ignored for `"wsl"`, which always runs the login shell of the distribution. |
| `distro` | string | automatic | `"wsl"` only: the distribution. Without it, the default one of WSL. |
| `sync_cwd` | boolean | automatic | PowerShell only: lets yagura follow `cd`, for the names of tabs and the directory of new ones. On unless you set `false`. It adds `-EncodedCommand` to the arguments, so turn it off if you pass `-Command` or `-File` yourself. |

```toml
[[shell.profiles]]
program = "wsl"
distro = "Ubuntu"

[[shell.profiles]]
name = "PS7"
program = "pwsh"
args = ["-NoLogo", "-NoProfile"]
```

## `[wsl]` (Windows only)

| Setting | Type | Default | Meaning |
|---|---|---|---|
| `distro` | string | automatic | The distribution to put first in the list that yagura makes itself, so that new tabs open it. Ignored if you list `[[shell.profiles]]`. |
