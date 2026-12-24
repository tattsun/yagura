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

It is also one when a download or the way we build it lets someone else change what
you run.

## What does not count

- What your own configuration file does. It names the programs to run.
- What a program does that you started yourself. It has the same rights as in any
  other terminal.
- An attacker who already controls your user account.
- A program that can make yagura slow or crash with its output is a bug, but not a
  vulnerability. Please open an [issue](https://github.com/tattsun/yagura/issues).
