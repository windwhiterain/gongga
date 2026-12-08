# The C compiler for a cross build: zig, told the target in its own spelling.
#
# `cc-rs` passes `--target=<cargo triple>` where zig knows only its own spelling of one
# (`x86_64-linux-musl`). Every other argument reaches the compiler as it arrived.
# PowerShell rather than a `.cmd` loop because cmd's `set`/`shift` mangles a quoted path,
# and a compiler is handed plenty of those.
#
# A debug profile asks clang for undefined-behaviour checks, whose runtime lives in
# clang's own library; rustc links this target with `-nostdlib`, so that library is never
# on the line and every `__ubsan_*` symbol would be undefined. The C is compiled without
# the checks instead -- it is the peer's shell, not something to instrument.
#
# See `docs/notes/server-remote.md`.
$zig = $env:ZIG
if (-not $zig) {
    [Console]::Error.WriteLine("zig_cc: ZIG is not set")
    exit 2
}
$target = $env:ZIG_TARGET
if ($target) {
    # The same translation the `--target=` argument gets below: a name that arrived
    # through the environment is still a cargo triple, not zig's spelling of one.
    $target = $target -replace '-unknown-', '-' -replace '-pc-', '-' -replace '-gnullvm$', '-gnu'
}
$translated = @()
foreach ($arg in $args) {
    if ($arg -match '^--target=(.+)$') {
        # zig names the vendor only where it differs from the default, and an LLVM-target
        # Windows build (`gnullvm`) is zig's `gnu`: cc-rs hands `aarch64-pc-windows-gnu`
        # and the compiler knows `aarch64-windows-gnu`.
        $target = $matches[1] -replace '-unknown-', '-' -replace '-pc-', '-' -replace '-gnullvm$', '-gnu'
    } else {
        $translated += $arg
    }
}
$extra = @('-fno-sanitize=undefined', '-fno-sanitize-recover=undefined')
if ($target) {
    & $zig cc -target $target @extra @translated
} else {
    & $zig cc @extra @translated
}
exit $LASTEXITCODE