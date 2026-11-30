$ErrorActionPreference = 'Continue'
$here = Split-Path -Parent $MyInvocation.MyCommand.Path
$before = Get-Date
$task = 'Proxy node watchdog'

# Fire the task by hand, then report every terminal process created since.
Start-ScheduledTask -TaskName $task
Start-Sleep -Seconds 8

'fired at {0:HH:mm:ss}' -f $before
'--- WindowsTerminal / wt / OpenConsole started since then ---'
Get-CimInstance Win32_Process -Filter "Name='WindowsTerminal.exe' OR Name='wt.exe' OR Name='OpenConsole.exe'" |
    Where-Object { $_.CreationDate -ge $before.AddSeconds(-2) } |
    ForEach-Object {
        '{0}({1}) parent={2} started={3:HH:mm:ss}' -f $_.Name, $_.ProcessId, $_.ParentProcessId, $_.CreationDate
        '    ' + $_.CommandLine
    }
'(nothing above means no terminal process started)'

'--- parents of any WindowsTerminal alive now ---'
Get-CimInstance Win32_Process -Filter "Name='WindowsTerminal.exe'" |
    ForEach-Object { '{0} parent={1} started={2:HH:mm:ss}' -f $_.ProcessId, $_.ParentProcessId, $_.CreationDate }

$info = Get-ScheduledTaskInfo -TaskName $task
'result={0} last={1:HH:mm:ss}' -f $info.LastTaskResult, $info.LastRunTime