$ErrorActionPreference = 'Continue'
# The Windows Terminal processes and the parent each reports now, so the next flash can be
# compared with a process that was already there.
Get-CimInstance Win32_Process -Filter "Name='WindowsTerminal.exe'" |
    Sort-Object CreationDate -Descending |
    Select-Object -First 5 ProcessId, ParentProcessId, CreationDate, CommandLine |
    Format-List
'--- SystemProxyFollow, the task that runs every two minutes ---'
$info = Get-ScheduledTaskInfo -TaskName 'SystemProxyFollow'
'last={0:HH:mm:ss} result={1} next={2:HH:mm:ss}' -f $info.LastRunTime, $info.LastTaskResult, $info.NextRunTime
'--- its script ---'
Get-Content (Join-Path $HOME '.agents\skills\system-proxy-follow\follow.ps1') -TotalCount 40