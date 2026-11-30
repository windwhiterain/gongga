$ErrorActionPreference = 'Continue'
$here = 'C:\resource\gongga\.agents\notes'
$watch = Start-Process -FilePath 'C:\SoftWare\Python\python3.12\pythonw.exe' `
    -ArgumentList 'flash_watch.py', '400', 'v2-watch.txt' -WorkingDirectory $here -WindowStyle Hidden -PassThru
"watcher pid=$($watch.Id)"
Start-Sleep -Seconds 4
Get-Content (Join-Path $here 'v2-watch.txt')