#Requires -RunAsAdministrator
# Creates the two accounts the modes `all` and `read` name on this machine.
#
# The default mode (`no-del-home`) already has its account and password: `gongga-agent`
# and `~/.gongga/exec/password`. This adds the two the other modes need, their ACLs on
# the user home, and their password files:
#
#   gongga-agent-all  (OI)(CI)(F)   every right under ~, deletion included
#   gongga-agent-ro   (OI)(CI)(RX)  reads and executes under ~, writes nothing
#
# Idempotent: a user and its password file that already exist are left alone, so
# rerunning never breaks a live home. If a user exists but its password file does not,
# the password is reset and written, because the file is the only copy the server reads.
#
# Run it in an elevated PowerShell:
#     powershell -NoProfile -ExecutionPolicy Bypass -File .agents\notes\2026-12-04-mode-accounts.ps1
#
# The password files are then locked to this user, SYSTEM and Administrators with
# inheritance off: the (OI)(CI) grant on ~ would otherwise let the read account read a
# writing account's password and log on as it.

$ErrorActionPreference = 'Stop'

$home_dir  = 'C:\Users\17124'
$exec_dir  = Join-Path $home_dir '.gongga\exec'
$owner     = [Security.Principal.WindowsIdentity]::GetCurrent().Name
$system    = 'NT AUTHORITY\SYSTEM'
$admins    = 'BUILTIN\Administrators'

$modes = @(
    @{
        name        = 'gongga-agent-all'
        password    = Join-Path $exec_dir 'password-all'
        home_ace    = '(OI)(CI)(F)'
        description = 'Gongga mode all: full rights under the user home'
    },
    @{
        name        = 'gongga-agent-ro'
        password    = Join-Path $exec_dir 'password-ro'
        home_ace    = '(OI)(CI)(RX)'
        description = 'Gongga mode read: reads under ~, writes nothing'
    }
)

function New-Password {
    # 32 hex characters: no quoting hazard in cmd, PowerShell or the password file.
    ((New-Guid).Guid + (New-Guid).Guid).Replace('-', '')
}

foreach ($m in $modes) {
    $user = Get-LocalUser -Name $m.name -ErrorAction SilentlyContinue
    if ($null -eq $user) {
        $pw = New-Password
        New-LocalUser -Name $m.name `
            -Password (ConvertTo-SecureString $pw -AsPlainText -Force) `
            -PasswordNeverExpires -AccountNeverExpires -UserMayNotChangePassword `
            -Description $m.description | Out-Null
        # New-LocalUser puts the account in no group; Users is what carries the logon.
        Add-LocalGroupMember -Group 'Users' -Member $m.name
        [System.IO.File]::WriteAllText($m.password, $pw)
        Write-Host "created $($m.name) and wrote $($m.password)"
    } elseif (-not (Test-Path $m.password)) {
        $pw = New-Password
        Set-LocalUser -Name $m.name -Password (ConvertTo-SecureString $pw -AsPlainText -Force)
        [System.IO.File]::WriteAllText($m.password, $pw)
        Write-Host "reset the password of $($m.name) (it had no password file) and wrote $($m.password)"
    } else {
        Write-Host "$($m.name) and $($m.password) already exist; left alone"
    }
}

# (OI)(CI) is what makes one ACE cover the whole tree; the existing tree takes it by
# inheritance, which is why the first run is slow and later runs are nearly free.
foreach ($m in $modes) {
    Write-Host "granting $($m.home_ace) to $($m.name) on $home_dir (the tree inherits it)"
    & icacls $home_dir /grant:r "$($m.name):$($m.home_ace)" /C | Out-Null
    if ($LASTEXITCODE -ne 0) { throw "icacls failed granting $($m.name) on $home_dir" }
}

# The Gongga home's own DACL does not inherit from `~` (it names the standard
# accounts and `gongga-agent` explicitly). A grant on `~` alone therefore leaves a
# new account unable to reach `<home>/channels` or `<home>/bin`, and a channel
# start fails with ERROR_DIRECTORY from the logon's working directory. The home is
# granted the same shape as `~`: `all` full, `read` read-and-execute (its own
# channel directory takes the `(RX,W)` grant at launch).
$gongga_home = Join-Path $home_dir '.gongga'
if (Test-Path $gongga_home) {
    foreach ($m in $modes) {
        & icacls $gongga_home /grant:r "$($m.name):$($m.home_ace)" /C | Out-Null
        if ($LASTEXITCODE -ne 0) { throw "icacls failed granting $($m.name) on $gongga_home" }
    }
    Write-Host "granted the home tree $gongga_home"
}

# `.ssh` keeps its own DACL (inheritance is off there, because OpenSSH refuses a
# config with a broader owner). It is the exception, not a hole in it: every
# account that runs a program gets the same read-only ACE the default account
# already has, so the directory and `config` are readable, while a private key --
# its own DACL, `17124:(R)` alone -- stays that even for `all`.
$ssh = Join-Path $home_dir '.ssh'
if (Test-Path $ssh) {
    foreach ($m in $modes) {
        & icacls $ssh /grant:r "$($m.name):(OI)(CI)(R)" /C | Out-Null
        if ($LASTEXITCODE -ne 0) { throw "icacls failed granting $($m.name) on $ssh" }
    }
    Write-Host "granted read-only on $ssh to $(($modes | ForEach-Object name) -join ', ')"
}

# The password files carry one copy of one secret each. Inheritance off is the point:
# the home-level grant above must not reach them.
$passwords = @(
    (Join-Path $exec_dir 'password'),
    (Join-Path $exec_dir 'password-all'),
    (Join-Path $exec_dir 'password-ro')
) | Where-Object { Test-Path $_ }

foreach ($file in $passwords) {
    & icacls $file /inheritance:r /grant:r "${owner}:(F)" "${system}:(F)" "${admins}:(F)" /C | Out-Null
    if ($LASTEXITCODE -ne 0) { throw "icacls failed locking $file" }
    Write-Host "locked $file to ${owner}, SYSTEM and Administrators"
}

Write-Host ''
Write-Host 'Done. Check the result with:'
Write-Host "  icacls $home_dir | Select-String 'gongga-agent'"
foreach ($m in $modes) { Write-Host "  icacls $($m.password)" }
Write-Host ''
Write-Host 'The selftest then measures scenes 7 and 8 instead of skipping them:'
Write-Host '  bash scripts/relay_account_selftest.sh'
