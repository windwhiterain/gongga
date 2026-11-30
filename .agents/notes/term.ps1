# What terminal Windows hands a new console to, and whether a console is delegated at all.
$key = 'HKCU:\Console\%%Startup'
if (Test-Path $key) {
    Get-ItemProperty $key | Format-List
} else {
    'no %%Startup key: the default terminal is conhost, not an installed terminal'
}
'---'
$console = Get-ItemProperty 'HKCU:\Console' -ErrorAction SilentlyContinue
'ForceV2=' + $console.ForceV2
'---'
# The Windows Terminal package's own default-terminal ids, for reading the value above.
'DelegationConsole = {2EACA947-7F5F-4CFA-BA87-8F7FBEEFBE69} means Windows Terminal'
'DelegationConsole = {B23D10C0-E52E-411E-9D5B-C09FDF709C7D} means conhost (the legacy console)'