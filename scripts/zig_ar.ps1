# The archiver for a cross build: zig bundles one, and `ar` is not on a Windows PATH.
#
# `cc-rs` asks `AR_<triple>` for it, and hands it the ordinary `ar` arguments.
# See `docs/notes/server-remote.md`.
$zig = $env:ZIG
if (-not $zig) {
    [Console]::Error.WriteLine("zig_ar: ZIG is not set")
    exit 2
}
& $zig ar @args
exit $LASTEXITCODE