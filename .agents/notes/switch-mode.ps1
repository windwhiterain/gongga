param(
    [Parameter(Mandatory = $true)][string]$TaskName,
    [Parameter(Mandatory = $true)][ValidateSet('cmd', 'ps')][string]$Mode
)
$ErrorActionPreference = 'Stop'

# Put a task back the way it was (a `.cmd` action, which the scheduler runs through
# `cmd.exe`) or the way it is now (a console-free script). Nothing else changes.
if ($Mode -eq 'cmd') {
    $which = @{
        'Proxy node watchdog'       = @('C:\Users\17124\.proxy\core\retired\watchdog.cmd', '')
        'Proxy subscription refresh' = @('C:\Users\17124\.proxy\core\retired\refresh.cmd', '')
    }[$TaskName]
    $action = New-ScheduledTaskAction -Execute $which[0]
} else {
    $verb = @{
        'Proxy node watchdog'       = @('watchdog', '')
        'Proxy subscription refresh' = @('refresh-nodes', '-Arguments "--apply"')
    }[$TaskName]
    $arguments = '-NoProfile -ExecutionPolicy Bypass -WindowStyle Hidden -File "C:\Users\17124\.proxy\core\proxy-pass.ps1" -Verb ' + $verb[0]
    if ($verb[1]) { $arguments += ' ' + $verb[1] }
    $action = New-ScheduledTaskAction -Execute "$env:SystemRoot\System32\WindowsPowerShell\v1.0\powershell.exe" -Argument $arguments
}
Set-ScheduledTask -TaskName $TaskName -Action $action | Out-Null
$after = Get-ScheduledTask -TaskName $TaskName
'now: {0} {1}' -f $after.Actions[0].Execute, $after.Actions[0].Arguments