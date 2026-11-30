$info = Get-ScheduledTaskInfo -TaskName 'Proxy node watchdog'
'last={0:HH:mm:ss} result={1} next={2:HH:mm:ss} state={3}' -f $info.LastRunTime, $info.LastTaskResult, $info.NextRunTime,
    (Get-ScheduledTask -TaskName 'Proxy node watchdog').State