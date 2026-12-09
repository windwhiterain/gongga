# Shared PowerShell channel configuration

- Replace the duplicate `[channel.pwsh]` row with `alias = ["pwsh"]` on `[channel.powershell]`.
- Both executables keep identical `-NoLogo -NoProfile`, newline input, and `PS ` prompt framing.
- No protocol bump: protocol 26 already defines channel aliases.
