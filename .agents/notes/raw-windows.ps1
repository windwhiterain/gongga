param([int]$Seconds = 60)
$ErrorActionPreference = 'Continue'
$here = Split-Path -Parent $MyInvocation.MyCommand.Path
$out = Join-Path $here 'raw-windows.txt'
Remove-Item -LiteralPath $out -ErrorAction SilentlyContinue

# Every top-level window that exists, with the style that says whether Windows would
# draw it. No filter on class: the report is "a window appeared", so assuming a class
# is exactly how the one that matters gets missed.
Add-Type @"
using System;
using System.Text;
using System.Collections.Generic;
using System.Runtime.InteropServices;
public class Raw {
  public delegate bool EnumProc(IntPtr hWnd, IntPtr lParam);
  [DllImport("user32.dll")] public static extern bool EnumWindows(EnumProc cb, IntPtr lParam);
  [DllImport("user32.dll", CharSet=CharSet.Unicode)] public static extern int GetClassNameW(IntPtr h, StringBuilder s, int n);
  [DllImport("user32.dll", CharSet=CharSet.Unicode)] public static extern int GetWindowTextW(IntPtr h, StringBuilder s, int n);
  [DllImport("user32.dll")] public static extern bool IsWindowVisible(IntPtr h);
  [DllImport("user32.dll")] public static extern uint GetWindowThreadProcessId(IntPtr h, out uint pid);
  [DllImport("user32.dll")] public static extern IntPtr GetWindow(IntPtr h, uint cmd);
  public static List<string> List() {
    List<string> found = new List<string>();
    EnumWindows((h, l) => {
      StringBuilder c = new StringBuilder(256); GetClassNameW(h, c, 256);
      StringBuilder t = new StringBuilder(512); GetWindowTextW(h, t, 512);
      uint pid; GetWindowThreadProcessId(h, out pid);
      found.Add(h.ToInt64() + "|" + pid + "|" + (IsWindowVisible(h) ? "1" : "0") + "|" + c.ToString() + "|" + t.ToString() + "|" + GetWindow(h, 4).ToInt64());
      return true;
    }, IntPtr.Zero);
    return found;
  }
}
"@

$names = @{}
Get-CimInstance Win32_Process | ForEach-Object { $names[[int]$_.ProcessId] = $_.Name }

$seen = @{}
foreach ($w in [Raw]::List()) { $seen[$w.Split('|')[0]] = 1 }
"watching from $(Get-Date -Format HH:mm:ss) for ${Seconds}s; $($seen.Count) windows already there" | Set-Content -LiteralPath $out

Start-ScheduledTask -TaskName 'Proxy node watchdog'
"task fired at $((Get-Date).ToString('HH:mm:ss.fff'))" | Add-Content -LiteralPath $out

$end = (Get-Date).AddSeconds($Seconds)
while ((Get-Date) -lt $end) {
    foreach ($w in [Raw]::List()) {
        $key = $w.Split('|')[0]
        if ($seen.ContainsKey($key)) { continue }
        $seen[$key] = 1
        $parts = $w.Split('|', 6)
        $id = [int]$parts[1]
        $name = if ($names.ContainsKey($id)) { $names[$id] } else { 'gone' }
        ('{0:HH:mm:ss.fff} NEW pid={1}({2}) shown={3} class={4} title={5}' -f (Get-Date), $parts[1], $name, $parts[2], $parts[3], $parts[4]) |
            Add-Content -LiteralPath $out
    }
    Start-Sleep -Milliseconds 25
}
'---'
Get-Content -LiteralPath $out