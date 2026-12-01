@echo off
rem The archiver for a cross build: zig bundles one, and `ar` is not on a Windows PATH.
rem
rem `cc-rs` asks `AR_<triple>` for it. `ZIG` names the compiler, set by
rem `scripts/cross_payload.sh`. See `docs/notes/server-remote.md`.
powershell -NoProfile -ExecutionPolicy Bypass -File "%~dp0zig_ar.ps1" %*
exit /b %ERRORLEVEL%