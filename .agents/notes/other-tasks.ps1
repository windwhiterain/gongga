$ErrorActionPreference = 'Continue'
foreach ($name in 'CreditDaddy Daemon', 'dsh-notify-b', 'DoubaoUpdateTaskMachineUA', 'SystemProxyFollow') {
    $task = Get-ScheduledTask -TaskName $name -ErrorAction SilentlyContinue
    if (-not $task) { "$name : absent"; continue }
    "===== $name ====="
    'state=' + $task.State
    foreach ($action in $task.Actions) {
        'execute: ' + $action.Execute
        'args   : ' + $action.Arguments
        'dir    : ' + $action.WorkingDirectory
    }
    $triggers = $task.Triggers | ForEach-Object {
        $kind = $_.CimClass.CimClassName
        $rep = $_.Repetition
        if ($rep -and $rep.Interval) { "$kind every $($rep.Interval)" } else { $kind }
    }
    'trigger: ' + ($triggers -join '; ')
    $info = Get-ScheduledTaskInfo -TaskName $name
    'last={0:MM-dd HH:mm:ss} next={1:MM-dd HH:mm:ss} result={2}' -f $info.LastRunTime, $info.NextRunTime, $info.LastTaskResult
}