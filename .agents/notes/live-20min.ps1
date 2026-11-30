$ErrorActionPreference = 'Continue'
$here = Split-Path -Parent $MyInvocation.MyCommand.Path
$out = Join-Path $here 'live-20min.txt'
Remove-Item -LiteralPath $out -ErrorAction SilentlyContinue

Add-Type @"
using System;
using System.Text;
using System.Collections.Generic;
using System.Runtime.InteropServices;
public class L20 {
  public delegate bool EnumProc(IntPtr hWnd, IntPtr lParam);
  [DllImport("user32.dll")] public static extern bool EnumWindows(EnumProc cb, IntPtr lParam);
  [DllImport("user32.dll", CharSet=CharSet.Unicode)] public static extern int GetClassNameW(IntPtr h, StringBuilder s, int n);
  [DllImport("user32.dll", CharSet=CharSet.Unicode)] public static extern int GetWindowTextW(IntPtr h, StringBuilder s, int n);
  [DllImport("user32.dll")] public static extern bool IsWindowVisible(IntPtr h);
  [DllImport("user32.dll")] public static extern uint GetWindowThreadProcessId(IntPtr h, out uint pid);
  public static List<string> List() {
    List<string> found = new List<string>();
    EnumWindows((h, l) => {
      StringBuilder c = new StringBuilder(256); GetClassNameW(h, c, 256);
      StringBuilder t = new StringBuilder(512); GetWindowTextW(h, t, 512);
      uint pid; GetWindowThreadProcessId(h, out pid);
      found.Add(h.ToInt64() + "|" + pid + "|" + (IsWindowVisible(h) ? "1" : "0") + "|" + c.ToString() + "|" + t.ToString());
      return true;
    }, IntPtr.Zero);
    return found;
  }
}
"@

$seen = @{}
foreach ($w in [L20]::List()) { $seen[$w.Split('|')[0]] = 1 }
$procs = @{}
Get-CimInstance Win32_Process | ForEach-Object { $procs[[int]$_.ProcessId] = $_.Name }
"watching from $(Get-Date -Format HH:mm:ss) for 1200s, $($seen.Count) windows present" | Set-Content -LiteralPath $out

$end = (Get-Date).AddSeconds(1200)
while ((Get-Date) -lt $end) {
    foreach ($w in [L20]::List()) {
        $key = $w.Split('|')[0]
        if ($seen.ContainsKey($key)) { continue }
        $seen[$key] = 1
        $parts = $w.Split('|', 5)
        if ($parts[2] -ne '1') { continue }
        $id = [int]$parts[1]
        $row = Get-CimInstance Win32_Process -Filter ("ProcessId=$id")
        $who = if ($row) {
            $up = Get-CimInstance Win32_Process -Filter ("ProcessId=" + $row.ParentProcessId)
            '{0}({1}) cmd={2} parent={3}' -f $row.Name, $row.ProcessId, $row.CommandLine, $(if ($up) { $up.Name + '(' + $up.ProcessId + ')' } else { 'gone' })
        } else { "gone($id)" }
        ('{0:HH:mm:ss.fff} VISIBLE class={1} title={2} :: {3}' -f (Get-Date), $parts[3], $parts[4], $who) |
            Add-Content -LiteralPath $out
    }
    Start-Sleep -Milliseconds 30
}
'done'