$ErrorActionPreference = 'Continue'
$here = 'C:\resource\gongga\.agents\notes'
$python = 'C:\SoftWare\Python\python3.12\pythonw.exe'
$watch = Start-Process -FilePath $python -ArgumentList 'flash_watch.py', '900', 'live-watch.txt' `
    -WorkingDirectory $here -WindowStyle Hidden -PassThru
"watcher pid=$($watch.Id) started $(Get-Date -Format HH:mm:ss)"
$info = Get-ScheduledTaskInfo -TaskName 'Proxy node watchdog'
'watchdog last={0:HH:mm:ss} next={1:HH:mm:ss} result={2}' -f $info.LastRunTime, $info.NextRunTime, $info.LastTaskResult