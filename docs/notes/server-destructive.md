# `crates/server/src/tools/destructive.rs`

## Why a match, and not a wall

Until 2026-12-08 the home was protected by an account: `no-del-home` logged a session's
relay on as `gongga-agent`, whose ACLs over `~` were `(OI)(CI)(RX,W)` — read and write,
never delete. The wall held, and that was the problem: an account that cannot delete
cannot commit a cache either. `uv` answered `failed to remove file …: 拒绝访问。(os error
5)`, cargo, pnpm, pdm and every tool that replaces a file by writing beside it and
renaming failed the same way. The attempt to fix it by carving holes in the grant
(`.cargo`, `Temp`, `mbx`, then `%LOCALAPPDATA%`) never converged: any cache the machine
had not thought of yet is a new hole, and every hole is a directory the channel can no
longer clean or a `PATH` entry it can no longer find. The operator's verdict
(2026-12-08) was to delete the mode and put a *guess* in its place: the harness reads
the words a call gives a program and refuses the shape that deletes the home.

The guess may be wrong in both directions, and that is written into the refusal the
caller reads and into the content's prose: a program that hides its delete inside a
script file gets through, and a sentence that merely mentions `rm -rf ~` is refused.
The operator is the one who can do the deletion.

On 2026-12-28 (00:49 local) the same question arrived for processes: a test probe in
session `history_outline/evolve-defects` copied `sleep` to `gongga-tui.exe`, then ran
`taskkill //IM gongga-tui.exe //F` to clean it up. `/IM` targets an image name, not a
path, so it force-killed the real window (`pid 52908`) beside the probe and the fake
TUI from another selftest. The server followed that window (`--parent 52908`) and
stopped cleanly three seconds later, taking nine hours of work with it until a human
restarted it. The operator's verdict (2026-12-28) was to put that image-name kill in
the same match: a session kills the process it owns by verified pid, and an image-wide
kill of a harness image is the operator's to run.

## What is guarded

Two directories, both compared lexically:

| directory | where it comes from |
| --- | --- |
| the profile | `USERPROFILE`, else `HOME` — what `~` means to the program being judged |
| the home | `<home>`, which may sit anywhere |

A token that names either, **or a directory above either**, is a match: `rm -rf ~` and
`rm -rf /c/Users` are the same answer, because losing the profile's parent is worse.
A delete that is not recursive is not matched — a file is a file, and `rm notes.txt` is
how work gets done.

And one image-name list, `GUARDED_IMAGES`: `gongga-tui`, `gongga-client`,
`gongga-server`, `gongga-relay`. Each is one stem shared by every running copy of that
program on the machine, and for a window its death stops the server that follows it.

## The shapes it reads

One table, `RECURSIVE`:

| program | recursive when | paths are |
| --- | --- | --- |
| `rm` | a short cluster carrying `r`, or `--recursive` | after it |
| `rmdir`, `rd` | the same, or cmd's `/s` | after it |
| `del`, `erase` | `/s` | after it |
| `Remove-Item`, `ri` | `-Recurse` or an unambiguous prefix of it (`-rec`) | after it |
| `find` | `-delete` | before its first switch |

A program's *last path component* is its name, with `.exe` dropped, so
`C:/Program Files/Git/usr/bin/rm.exe` is `rm`. Every token after it is read both as a
flag and as a path, so `rm -rf ~` and `rm ~ -rf` are one command.

For image kills, the program is `taskkill` (same name rule) and the switch is `/IM`:
leading `/` and `-` are stripped and case is ignored, so `/IM`, `//IM` and `-im` are
one flag. The token immediately after the switch is the image operand: its last path
component, lowercased, with `.exe` dropped, is matched against `GUARDED_IMAGES` with
`*` as the only wildcard. `/F` or its absence changes nothing, because `taskkill /IM`
without `/F` still closes a window. The match stops at a segment boundary, so
`taskkill /PID 1234; echo /IM gongga-tui` does not lend its operand to another segment.

## Names that empty a directory instead of deleting it

`rm -rf ~/*` names no directory the match guards — every word it names is *inside* one,
and on Windows that takes `Desktop`, `Documents` and `AppData` all the same. So a word
that is nothing but glob (`*`, `.*`, `*.*`) is read as any one name, which makes three
shapes the same answer:

- `<home>/*` — everything inside the home;
- `<home>/.*` — the dot entries, which on Windows is `.ssh`, `.agents` and `.gongga`;
- `C:/*` — where a name above the home stands, which is what `rm -rf $var/*` becomes
  when `$var` was empty. That is the shape a shell script's unset variable leaves
  behind, and it is refused for the same reason `rm -rf /c/Users` is.

The glob rule stops at one level: `rm -rf ~/.cache/*` and `rm -rf <workspace>/target/*`
are how a session cleans up, and neither is refused.

## How the text is read

A command line is split into words by whitespace, with `;`, `|`, `&`, `(`, `)` ending a
segment. A quoted run is read again on its own, so `cmd /c "rd /s /q %USERPROFILE%"` is
words inside a word, while a path with a space in it stays one word only when that is
what the caller meant. A program name is looked for *anywhere* in the text, not only at
the start of a segment, so `bash -lc "rm -rf ~"`, `sudo rm -rf ~` and `cmd /c rd /s /q
%USERPROFILE%` are all read.

A token is expanded the way the shell would: `~` at the front is the profile, `$NAME`
runs to the end of the name, `$env:NAME` is PowerShell's spelling of the same name, and
`${NAME}` and `%NAME%` between their own delimiters are the environment's values. A name
the environment does not state is left as written, which reaches nothing.

Nothing is canonicalized on disk, and nothing is asked of the filesystem: the directory
may be one the command has already deleted, and `icacls` is not the answer to "what does
this command say". Components are compared case-insensitively, `.` and empty parts are
dropped and `..` is folded, so `C:\Users\Alice\..\Alice` is the profile again.

A leading `/` is a root, never a switch: Git Bash hands out `/c/Users`, which is
`C:/Users` here, `/cygdrive/c/Users` is the same, and any other root takes the drive of
a guarded directory. A path with no drive of its own therefore still lands on the volume
the comparison is about.

## Where it is read

Three doors, each before anything is spawned or written, and all three ask `refuses`:

| door | words |
| --- | --- |
| `tools/exec.rs`, starting a program | `bin` and the `args` it is given |
| `tools/exec.rs`, writing into a running channel | `input` |
| `commands.rs`, `input_channel` | `input` |

The first door places a relative path against the channel's `cwd`. The other two do not:
a running channel's own directory is not what the call knows, and a guess that cannot
place a path has nothing to say. So `rm -rf .` inside a channel that happens to be
standing in `~` is not caught — an honest hole in a mechanism that is a guess.

## What an agent reaches for

| shape | answer |
| --- | --- |
| `rm -rf ~`, `$HOME`, `%USERPROFILE%`, `$env:USERPROFILE`, `/c/Users/…` | refused |
| `rm -rf ~/x/nope/..` — a child that does not exist, then `..` | refused: `..` is folded in the words, which is what Windows does with it too |
| `rm -rf ..` or `rm -rf *` standing in the home | refused, when the call states a `cwd` the home contains |
| `rm -rf ~/*`, `~/.{*}`-style globs, `C:/*` (an empty variable) | refused |
| `rd /s /q`, `del /s`, `Remove-Item -Recurse`, `find … -delete` | refused on a guarded path |
| `taskkill /IM gongga-tui.exe /F`, `//IM`, `-im`, no `/F`, `gongga*` | refused |
| `taskkill /PID <pid> /F`, `taskkill /IM notepad.exe` | runs |
| a subdirectory, a file, an unrelated tree | runs |
| `~/link` where `link` is a junction, `C:/Users/1712~1` (8.3), `~/x/back/sub` through a link | **not caught**: the match never asks the filesystem |
| `git clean -xdf`, `mv ~ …`, a delete inside a script file | **not caught**: no such shape in the table, or no delete word at all |
| `Stop-Process -Name gongga-tui`, `pkill gongga`, `taskkill /FI …`, a variable holding the image (`taskkill /IM $IMG`) | **not caught**: no such shape or expansion in the image table |

The words themselves come from the content (`home_delete_refusal` and
`image_kill_refusal`, in `[prompts]`), and both templates are in `prompts::REQUIRED`:
a home that cannot say why it refused would leave the caller with a bare no. The
acceptance scenes are `scripts/destructive_selftest.sh`.
