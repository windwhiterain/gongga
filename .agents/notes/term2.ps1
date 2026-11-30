$ErrorActionPreference = 'Continue'
'--- HKCU:\Console\%%Startup (the per-user default terminal) ---'
$key = 'HKCU:\Console\%%Startup'
if (Test-Path $key) { Get-ItemProperty $key | Format-List } else { 'absent' }

'--- the key Windows actually reads on this build ---'
$alt = 'HKCU:\Console\%%Startup\DelegationTerminal'
if (Test-Path $alt) { Get-ItemProperty $alt | Format-List } else { 'absent' }

'--- all values under HKCU:\Console ---'
(Get-Item 'HKCU:\Console').Property | ForEach-Object { '{0} = {1}' -f $_, (Get-ItemProperty 'HKCU:\Console').$_ }

'--- Windows Terminal settings: defaultProfile / launchMode ---'
$settings = Join-Path $env:LOCALAPPDATA 'Packages\Microsoft.WindowsTerminal_8wekyb3d8bbwe\LocalState\settings.json'
if (Test-Path $settings) {
    $json = Get-Content $settings -Raw | ConvertFrom-Json
    'defaultProfile = ' + $json.defaultProfile
    'launchMode = ' + $json.launchMode
    'initialCols x initialRows = ' + $json.initialCols + ' x ' + $json.initialRows
} else { 'no settings.json' }