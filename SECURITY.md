# Security

## Report a vulnerability

Please report it in private, not in an issue or a pull request:
[**Report a vulnerability**](https://github.com/tattsun/yagura/security/advisories/new)

It helps to know the version, the OS, what an attacker controls, and the steps or
the bytes that show the problem. This is a project of one person, so an answer can
take some days.

## Supported versions

Only the [latest release](https://github.com/tattsun/yagura/releases/latest) gets
fixes. They come as a new version; a published one is never changed.

## What counts

A terminal displays things from places you do not trust: a web server's reply, a
file from the internet, another computer over SSH, a repository you just cloned.
None of it may take over your computer or read what it should not. So it is a
vulnerability when any of these can **run code** or **send out information**, such
as the contents of your clipboard:

- the output of a program, including escape sequences
- the title a program gives its tab
- text you paste
- what a program puts on the clipboard with an escape sequence (OSC 52)
- the names of directories, files and processes, and the directory in which yagura
  is started or a tab runs

It is also one when a download, an update or the way we build them lets someone else
change what you run, or when yagura sends anything before you
[said that it may](README.md#updates). And when yagura writes down more about your tabs
than [it says](README.md#the-next-time), starts more than a shell because of it, or types
another command than [those that are listed](README.md#go-on-with-a-conversation), or one
that you did not ask for.

## What updates rest on

yagura only installs a file that is on a list with its size and its SHA-256, and the
list has to be signed with one of the two keys whose public halves are in the yagura
you have. One is only used to sign releases, which the maintainer has to approve each
time, and the other one is kept away from GitHub for when the first is lost. The
version has to be higher than yours, and no test build. On macOS, the app also has to
be signed by the same developer and notarized by Apple.
[`src/update.rs`](src/update.rs) and the files next to it have the details.

Somebody between you and GitHub cannot give you a wrong version, but can keep a new one
from you. If yagura has not been able to look for 14 days, it tells you.

None of this helps against somebody who has taken over the GitHub account that approves
the releases.

## What does not count

- What your own configuration file does. It names the programs to run.
- What a program does that you started yourself. It has the same rights as in any
  other terminal.
- An attacker who already controls your user account.
- A program that can make yagura slow or crash with its output is a bug, but not a
  vulnerability. Please open an [issue](https://github.com/tattsun/yagura/issues).
