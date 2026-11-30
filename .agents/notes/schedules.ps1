$ErrorActionPreference = 'Continue'
$here = Split-Path -Parent $MyInvocation.MyCommand.Path
$out = Join-Path $here 'task-moment.txt'
Remove-Item -LiteralPath $out -ErrorAction SilentlyContinue

# Every scheduled task and when it is due next: the flash is on a schedule, so the
# schedule is what names it.
Get-ScheduledTask | ForEach-Object {
    $info = Get-ScheduledTaskInfo -TaskName $_.TaskName -ErrorAction SilentlyContinue
    '{0,-40} state={1,-10} next={2:HH:mm:ss} last={3:HH:mm:ss} result={4}' -f `
        $_.TaskName, $_.State, $info.NextRunTime, $info.LastRunTime, $info.LastTaskResult
} | Sort-Object | Set-Content -LiteralPath $out

'--- tasks due in the next ten minutes ---' | Add-Content -LiteralPath $out
Get-ScheduledTask | ForEach-Object {
    $info = Get-ScheduledTaskInfo -TaskName $_.TaskName -ErrorAction SilentlyContinue
    if ($info.NextRunTime -and $info.NextRunTime -lt (Get-Date).AddMinutes(10) -and $info.NextRunTime -gt (Get-Date).AddSeconds(-30)) {
        '{0:HH:mm:ss}  {1}  -> {2}' -f $info.NextRunTime, $_.TaskName, ($_.Actions | ForEach-Object { $_.Execute + ' ' + $_.Arguments }) -join ' | '
    }
} | Sort-Object | Add-Content -LiteralPath $out

Get-Content -LiteralPath $out