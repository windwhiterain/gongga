# PowerShell channel default

- Add `[channel.powershell]` with `-NoLogo -NoProfile`, newline-framed input, and `until = "PS "`.
- Document the default beside the bash channel framing.
- No protocol bump: this uses the existing generic channel configuration shape.
