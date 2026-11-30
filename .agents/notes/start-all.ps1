$ErrorActionPreference = 'Continue'
$here = 'C:\resource\gongga\.agents\notes'
$log = Join-Path $here 'all-tasks.txt'
Remove-Item -LiteralPath $log -ErrorAction SilentlyContinue
Start-Process -FilePath 'C:\Windows\System32\WindowsPowerShell\v1.0\powershell.exe' `
    -ArgumentList @('-NoProfile', '-ExecutionPolicy', 'Bypass', '-WindowStyle', 'Hidden', '-File', (Join-Path $here 'all-tasks.ps1'), '-Seconds', '600') `
    -WindowStyle Hidden | Out-Null
Start-Sleep -Seconds 5
"started $(Get-Date -Format HH:mm:ss)"
Get-Content -LiteralPath $log -ErrorAction SilentlyContinue