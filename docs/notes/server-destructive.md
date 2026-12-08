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

## The shapes it reads

One table, `RECURSIVE`:

| program | recursive when |
| --- | --- |
| `rm` | a short cluster carrying `r`, or `--recursive` |
| `rmdir`, `rd` | the same, or cmd's `/s` |
| `del`, `erase` | `/s` |
| `Remove-Item`, `ri` | `-Recurse` or an unambiguous prefix of it (`-rec`) |

A program's *last path component* is its name, with `.exe` dropped, so
`C:/Program Files/Git/usr/bin/rm.exe` is `rm`. Every token after it is read both as a
flag and as a path, so `rm -rf ~` and `rm ~ -rf` are one command.

## How the text is read

A command line is split into words by whitespace, with `;`, `|`, `&`, `(`, `)` ending a
segment. A quoted run is read again on its own, so `cmd /c "rd /s /q %USERPROFILE%"` is
words inside a word, while a path with a space in it stays one word only when that is
what the caller meant. A program name is looked for *anywhere* in the text, not only at
the start of a segment, so `bash -lc "rm -rf ~"`, `sudo rm -rf ~` and `cmd /c rd /s /q
%USERPROFILE%` are all read.

A token is expanded the way the shell would: `~` at the front is the profile, `$NAME`
runs to the end of the name, and `${NAME}` and `%NAME%` between their own delimiters are
the environment's values. A name the environment does not state is left as written,
which reaches nothing.

Nothing is canonicalized on disk, and nothing is asked of the filesystem: the directory
may be one the command has already deleted, and `icacls` is not the answer to "what does
this command say". Components are compared case-insensitively, `.` and empty parts are
dropped and `..` is folded, so `C:\Users\Alice\..\Alice` is the profile again.

A leading `/` is a root, never a switch: Git Bash hands out `/c/Users`, which is
`C:/Users` here, `/cygdrive/c/Users` is the same, and any other root takes the drive of
a guarded directory. A path with no drive of its own therefore still lands on the volume
the comparison is about.

## Where it is read

Two doors, both before anything is spawned or written:

| door | words |
| --- | --- |
| `tools/exec.rs`, starting a program | `bin` and the `args` it is given |
| `tools/exec.rs`, writing into a running channel | `input` |
| `commands.rs`, `input_channel` | `input` |

The first door places a relative path against the channel's `cwd`. The other two do not:
a running channel's own directory is not what the call knows, and a guess that cannot
place a path has nothing to say. So `rm -rf .` inside a channel that happens to be
standing in `~` is not caught — an honest hole in a mechanism that is a guess.

Two more, so nobody mistakes the match for a boundary: a path a script file names, and a
shape the table does not carry (`git clean -xdf`, `find … -delete`, a program of the
caller's own) both get through. What is refused is the shape a session most often
reaches for when it destroys the tree it runs in.

The words themselves come from the content (`home_delete_refusal`, in `[prompt]`), and
the template is in `prompts::REQUIRED`: a home that cannot say why it refused would
leave the caller with a bare no.
