$ErrorActionPreference = 'Continue'
# WindowsTerminal(25764) claims parent 25816, which has exited. Ask Windows itself which
# process owns each of its windows now, and what that window is: a real window on the
# desktop, or one Windows hid.
Add-Type @"
using System;
using System.Text;
using System.Collections.Generic;
using System.Runtime.InteropServices;
public class WT {
  public delegate bool EnumProc(IntPtr hWnd, IntPtr lParam);
  [DllImport("user32.dll")] public static extern bool EnumWindows(EnumProc cb, IntPtr lParam);
  [DllImport("user32.dll", CharSet=CharSet.Unicode)] public static extern int GetClassNameW(IntPtr h, StringBuilder s, int n);
  [DllImport("user32.dll", CharSet=CharSet.Unicode)] public static extern int GetWindowTextW(IntPtr h, StringBuilder s, int n);
  [DllImport("user32.dll")] public static extern bool IsWindowVisible(IntPtr h);
  [DllImport("user32.dll")] public static extern uint GetWindowThreadProcessId(IntPtr h, out uint pid);
  [DllImport("user32.dll")] public static extern IntPtr GetWindow(IntPtr h, uint cmd);
  [DllImport("user32.dll")] public static extern int GetWindowLong(IntPtr h, int index);
  public static List<string> List(uint want) {
    List<string> found = new List<string>();
    EnumWindows((h, l) => {
      uint pid; GetWindowThreadProcessId(h, out pid);
      if (pid != want) return true;
      StringBuilder c = new StringBuilder(256); GetClassNameW(h, c, 256);
      StringBuilder t = new StringBuilder(512); GetWindowTextW(h, t, 512);
      found.Add(string.Format("hwnd={0} class={1} shown={2} owner={3} style=0x{4:X} title={5}",
        h.ToInt64(), c, IsWindowVisible(h), GetWindow(h, 4).ToInt64(), GetWindowLong(h, -16), t));
      return true;
    }, IntPtr.Zero);
    return found;
  }
}
"@
'--- windows owned by WindowsTerminal 25764 ---'
[WT]::List(25764)
'--- process 25816, the claimed parent ---'
$p = Get-CimInstance Win32_Process -Filter 'ProcessId=25816'
if ($p) { $p | Format-List Name,ProcessId,ParentProcessId,ExecutablePath,CommandLine } else { 'gone' }
'--- every WindowsTerminal now, with the earliest ancestor still alive ---'
Get-CimInstance Win32_Process -Filter "Name='WindowsTerminal.exe'" | ForEach-Object {
    $at = $_
    $chain = @()
    for ($i = 0; $i -lt 6 -and $at; $i++) {
        $chain += ('{0}({1})' -f $at.Name, $at.ProcessId)
        $at = Get-CimInstance Win32_Process -Filter ('ProcessId=' + $at.ParentProcessId)
    }
    $chain -join ' <- '
}