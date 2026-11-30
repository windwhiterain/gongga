param([int]$Seconds = 300)
$ErrorActionPreference = 'Continue'
$here = Split-Path -Parent $MyInvocation.MyCommand.Path
$out = Join-Path $here 'all-tasks.txt'
Remove-Item -LiteralPath $out -ErrorAction SilentlyContinue

Add-Type @"
using System;
using System.Text;
using System.Collections.Generic;
using System.Runtime.InteropServices;
public class AT {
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

$seen = @{}
foreach ($w in [AT]::List()) { $seen[$w.Split('|')[0]] = 1 }
"watching from $(Get-Date -Format HH:mm:ss) for ${Seconds}s" | Set-Content -LiteralPath $out

$end = (Get-Date).AddSeconds($Seconds)
while ((Get-Date) -lt $end) {
    foreach ($w in [AT]::List()) {
        $key = $w.Split('|')[0]
        if ($seen.ContainsKey($key)) { continue }
        $seen[$key] = 1
        $parts = $w.Split('|', 6)
        $id = [int]$parts[1]
        # Only a window Windows would actually draw is worth a row; a hidden one would
        # bury the answer.
        if ($parts[2] -ne '1') { continue }
        $row = Get-CimInstance Win32_Process -Filter ("ProcessId=$id")
        $where = if ($row) {
            $up = Get-CimInstance Win32_Process -Filter ("ProcessId=" + $row.ParentProcessId)
            '{0}({1}) parent={2}' -f $row.Name, $row.ProcessId, $(if ($up) { $up.Name + '(' + $up.ProcessId + ')' } else { 'gone' })
        } else { "gone($id)" }
        ('{0:HH:mm:ss.fff} VISIBLE class={1} title={2} :: {3}' -f (Get-Date), $parts[3], $parts[4], $where) |
            Add-Content -LiteralPath $out
        # The title and the process are what name it; a slow query is paid only here.
        $row | Format-List Name,ProcessId,ParentProcessId,ExecutablePath,CommandLine |
            Out-File -LiteralPath $out -Append
    }
    Start-Sleep -Milliseconds 25
}
'---'
Get-Content -LiteralPath $out