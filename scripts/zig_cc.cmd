@echo off
rem The C compiler for a cross build: zig, told the target in its own spelling.
rem
rem `cc-rs` passes `--target=<cargo triple>` where zig knows only `x86_64-linux-musl`.
rem `scripts/zig_cc.ps1` does the translation; this exists because Windows starts a
rem compiler directly and a `.ps1` is not a program there (`os error 193`).
rem
rem `ZIG` names the compiler and `ZIG_TARGET` the target, both set by
rem `scripts/cross_payload.sh`. See `docs/notes/server-remote.md`.
powershell -NoProfile -ExecutionPolicy Bypass -File "%~dp0zig_cc.ps1" %*
exit /b %ERRORLEVEL%