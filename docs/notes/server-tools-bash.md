# The `bash` tool -- the bench's arm, not a shipped one

`bash` is a **config row over `exec`**, not a Rust tool. There is no `tools/bash.rs`: the
row supplies the arguments a shell call always has, so the model states only the line.

## It is the bench's row

Shipped content offers `exec`, not this row. The reason it exists at all is a measurement
on one small model (below), and an agent that can spell `bin` + `args` gains nothing from
it while losing what `exec` alone gives: an `id` to name another channel with, to read one
that is already running, and to speak to it while a call's wait has run out. A tool with no
`id` can only ever reach `/bash/default`, so one blocked channel blocks every shell call.

`bench_target.sh` therefore appends the row from `.dev/probe/bash-row.toml` to the bench
home, pointing `bin` at the container's `bash` wrapper and stating `machine = "remote"`.

```toml
[tool.bash]
cmd = "exec"
preset = { bin = "bash", args = ["-lc", "{{command}}"] }
```

One parameter, `command`, required. `bash(command="grep -n _eval_evalf sympy/core/function.py")`
runs exactly what `exec(bin="bash", args=["-lc", "grep -n ..."])` runs, on the same channel
(`bash/default`), with the same waits and the same capping.

## Why it exists

Measured on the 2B bench (`.dev/verify/6df15b5c-cut-refusal.json`): the model repeated one
malformed `exec` call **33 times** — `id: "grep"` with no `bin` — and every attempt answered
`no channel "grep" in this session, and no 'bin' to start one`. The refusal was correct and
actionable; the model never repaired it. Assembling `bin` + `args` + `-lc` is the part a
small model gets wrong, so the row assembles it once.

## The preset mechanism

`ToolSpec.preset` is general: any row may pin arguments and so be a filled-in face of a
command it forwards to.

- A pinned name is **the row's, never the call's**. It is not offered in the model-facing
  schema, and a call that states it is refused by the ordinary argument check:
  `` `bash` did not run: `bin` is not an argument it takes. ``
- A string standing as a **whole value** — `"{{command}}"` — takes that argument's value,
  and the name comes off before the command reads the arguments. No string is spliced, so
  no quoting is invented and a command's own quotes survive.
- A referenced name the call did not state is a refusal naming it, never a silent null.
- Applied at the one door (`Tools::run`) **after** the argument check: the call is judged on
  what the row declares, and the command reads what the row built.

## Verified

`bash .dev/probe/bash_tool_probe.sh` — one real server, six scenarios, one verdict:
a plain line, a pipe, quotes and a path, a missing `command`, a pinned `bin` refused, and
`exec` unchanged. All six pass.
