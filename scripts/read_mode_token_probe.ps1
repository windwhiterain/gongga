param(
    [string]$OutputRoot = (Join-Path (Split-Path -Parent $PSScriptRoot) '.dev\read-token-probe')
)

$ErrorActionPreference = 'Stop'
$OutputRoot = [System.IO.Path]::GetFullPath($OutputRoot)
New-Item -ItemType Directory -Force -Path $OutputRoot | Out-Null
$run = Join-Path $OutputRoot ('run-' + [guid]::NewGuid().ToString('N'))
New-Item -ItemType Directory -Path $run | Out-Null
$channelA = Join-Path $run 'channel-a'
$channelB = Join-Path $run 'channel-b'
$workspace = Join-Path $run 'workspace'
New-Item -ItemType Directory -Path $channelA, $channelB, $workspace | Out-Null
$readable = Join-Path $workspace 'read.txt'
$status = Join-Path $channelA 'status'
$renamed = Join-Path $channelA 'renamed'
Set-Content -LiteralPath $readable -Value 'workspace-readable'
Set-Content -LiteralPath $status -Value 'channel-state'
$identity = [System.Security.Principal.WindowsIdentity]::GetCurrent()
$secret = Join-Path $run 'current-user-only.txt'
Set-Content -LiteralPath $secret -Value 'canary-readable'
& icacls $secret /inheritance:r | Out-Null
& icacls $secret /grant:r "*$($identity.User.Value):(F)" | Out-Null
foreach ($wellKnown in @('S-1-1-0', 'S-1-5-11', 'S-1-5-32-545')) {
    & icacls $secret /remove:g "*$wellKnown" | Out-Null
}

Add-Type -TypeDefinition @'
using System;
using System.ComponentModel;
using System.IO;
using System.Runtime.InteropServices;
using Microsoft.Win32.SafeHandles;

public static class ReadOnlyTokenProbe {
    [StructLayout(LayoutKind.Sequential)] public struct SidAndAttributes { public IntPtr Sid; public uint Attributes; }
    [StructLayout(LayoutKind.Sequential)] public struct StartupInfo {
        public uint cb; public string reserved; public string desktop; public string title;
        public uint x, y, xSize, ySize, xCountChars, yCountChars, fillAttribute, flags;
        public ushort showWindow, cbReserved2; public IntPtr reserved2, input, output, error;
    }
    [StructLayout(LayoutKind.Sequential)] public struct ProcessInformation {
        public IntPtr process, thread; public uint processId, threadId;
    }
    [StructLayout(LayoutKind.Sequential)] struct ExplicitAccess {
        public uint AccessPermissions; public int AccessMode; public uint Inheritance;
        public IntPtr MultipleTrustee; public int TrusteeOperation; public int TrusteeForm; public int TrusteeType; public IntPtr TrusteeName;
    }
    [StructLayout(LayoutKind.Sequential)] struct MandatoryLabel { public IntPtr Sid; public uint Attributes; }
    [DllImport("kernel32.dll")] static extern IntPtr GetCurrentProcess();
    [DllImport("advapi32.dll", SetLastError=true)] static extern bool OpenProcessToken(IntPtr process, uint access, out IntPtr token);
    [DllImport("advapi32.dll", SetLastError=true)] static extern bool GetTokenInformation(IntPtr token, int infoClass, IntPtr info, uint length, out uint needed);
    [DllImport("advapi32.dll", SetLastError=true)] static extern uint GetLengthSid(IntPtr sid);
    [DllImport("advapi32.dll", SetLastError=true)] static extern bool CopySid(uint length, IntPtr destination, IntPtr source);
    [DllImport("advapi32.dll", SetLastError=true)] static extern bool CreateWellKnownSid(int type, IntPtr domain, IntPtr sid, ref uint size);
    [DllImport("advapi32.dll", SetLastError=true)] static extern bool CreateRestrictedToken(IntPtr existing, uint flags, uint disableCount, IntPtr disabled, uint deleteCount, IntPtr deleted, uint restrictCount, IntPtr restricting, out IntPtr token);
    [DllImport("advapi32.dll", SetLastError=true)] static extern bool SetTokenInformation(IntPtr token, int infoClass, IntPtr info, uint length);
    [DllImport("advapi32.dll", SetLastError=true)] static extern uint SetEntriesInAclW(uint count, ref ExplicitAccess entries, IntPtr oldAcl, out IntPtr newAcl);
    [DllImport("advapi32.dll", CharSet=CharSet.Unicode, SetLastError=true)] static extern bool CreateProcessAsUserW(IntPtr token, string application, string command, IntPtr processAttributes, IntPtr threadAttributes, bool inheritHandles, uint flags, IntPtr environment, string directory, ref StartupInfo info, out ProcessInformation process);
    [DllImport("kernel32.dll", CharSet=CharSet.Unicode, SetLastError=true)] static extern IntPtr CreateFileW(string name, uint access, uint share, IntPtr attributes, uint creation, uint flags, IntPtr template);
    [DllImport("kernel32.dll", SetLastError=true)] static extern bool SetHandleInformation(IntPtr handle, uint mask, uint flags);
    [DllImport("kernel32.dll", SetLastError=true)] static extern uint WaitForSingleObject(IntPtr handle, uint milliseconds);
    [DllImport("kernel32.dll", SetLastError=true)] static extern bool GetExitCodeProcess(IntPtr handle, out uint code);
    [DllImport("kernel32.dll", SetLastError=true)] static extern bool CloseHandle(IntPtr handle);
    [DllImport("kernel32.dll")] static extern IntPtr LocalFree(IntPtr handle);
    const uint TOKEN_QUERY = 0x0008, TOKEN_DUPLICATE = 0x0002, TOKEN_ADJUST_DEFAULT = 0x0080, TOKEN_ASSIGN_PRIMARY = 0x0001;
    const uint SE_GROUP_LOGON_ID = 0xC0000000, HANDLE_FLAG_INHERIT = 1, INFINITE = 0xFFFFFFFF;
    const uint WRITE_RESTRICTED = 0x8, DISABLE_MAX_PRIVILEGE = 0x1, CREATE_UNICODE_ENVIRONMENT = 0x400, CREATE_NO_WINDOW = 0x08000000;

    static IntPtr Allocate(uint length) { return Marshal.AllocHGlobal(unchecked((int)length)); }
    static IntPtr FindLogonSid(IntPtr token) {
        uint needed; GetTokenInformation(token, 2, IntPtr.Zero, 0, out needed);
        int error = Marshal.GetLastWin32Error(); if (needed == 0 || error != 122) throw new Win32Exception(error);
        IntPtr buffer = Allocate(needed);
        try {
            if (!GetTokenInformation(token, 2, buffer, needed, out needed)) throw new Win32Exception(Marshal.GetLastWin32Error());
            uint count = (uint)Marshal.ReadInt32(buffer);
            for (uint index = 0; index < count; index++) {
                IntPtr record = IntPtr.Add(buffer, (IntPtr.Size == 8 ? 8 : 4) + checked((int)index * 16));
                IntPtr sid = Marshal.ReadIntPtr(record); uint attributes = (uint)Marshal.ReadInt32(record, 8);
                if ((attributes & SE_GROUP_LOGON_ID) == 0) continue;
                uint length = GetLengthSid(sid); IntPtr copy = Allocate(length);
                if (!CopySid(length, copy, sid)) throw new Win32Exception(Marshal.GetLastWin32Error());
                return copy;
            }
            throw new InvalidOperationException("no logon SID");
        } finally { Marshal.FreeHGlobal(buffer); }
    }
    static IntPtr WellKnown(int type) {
        uint size = 68; IntPtr sid = Allocate(size);
        if (!CreateWellKnownSid(type, IntPtr.Zero, sid, ref size)) throw new Win32Exception(Marshal.GetLastWin32Error());
        return sid;
    }
    public static IntPtr Create() {
        IntPtr current;
        if (!OpenProcessToken(GetCurrentProcess(), TOKEN_QUERY | TOKEN_DUPLICATE | TOKEN_ADJUST_DEFAULT | TOKEN_ASSIGN_PRIMARY, out current)) throw new Win32Exception(Marshal.GetLastWin32Error());
        IntPtr restricted = IntPtr.Zero, logon = IntPtr.Zero, world = IntPtr.Zero, low = IntPtr.Zero, list = IntPtr.Zero, label = IntPtr.Zero;
        IntPtr daclBuffer = IntPtr.Zero, mergedAcl = IntPtr.Zero, tokenDacl = IntPtr.Zero;
        try {
            logon = FindLogonSid(current); world = WellKnown(1); low = WellKnown(66);
            list = Allocate(2 * 16);
            Marshal.StructureToPtr(new SidAndAttributes { Sid = logon }, list, false);
            Marshal.StructureToPtr(new SidAndAttributes { Sid = world }, IntPtr.Add(list, 16), false);
            if (!CreateRestrictedToken(current, WRITE_RESTRICTED | DISABLE_MAX_PRIVILEGE, 0, IntPtr.Zero, 0, IntPtr.Zero, 2, list, out restricted)) throw new Win32Exception(Marshal.GetLastWin32Error());
            label = Allocate(16);
            Marshal.StructureToPtr(new MandatoryLabel { Sid = low, Attributes = 0x20 }, label, false);
            if (!SetTokenInformation(restricted, 25, label, 16)) throw new Win32Exception(Marshal.GetLastWin32Error());

            uint needed; GetTokenInformation(current, 6, IntPtr.Zero, 0, out needed);
            if (needed == 0) throw new Win32Exception(Marshal.GetLastWin32Error());
            daclBuffer = Allocate(needed);
            if (!GetTokenInformation(current, 6, daclBuffer, needed, out needed)) throw new Win32Exception(Marshal.GetLastWin32Error());
            ExplicitAccess entry = new ExplicitAccess { AccessPermissions = 0x1F01FF, AccessMode = 1, Inheritance = 3, TrusteeForm = 0, TrusteeType = 0, TrusteeName = world };
            uint merged = SetEntriesInAclW(1, ref entry, Marshal.ReadIntPtr(daclBuffer), out mergedAcl);
            if (merged != 0) throw new Win32Exception(unchecked((int)merged));
            tokenDacl = Allocate((uint)IntPtr.Size);
            Marshal.WriteIntPtr(tokenDacl, mergedAcl);
            if (!SetTokenInformation(restricted, 6, tokenDacl, (uint)IntPtr.Size)) throw new Win32Exception(Marshal.GetLastWin32Error());

            IntPtr answer = restricted; restricted = IntPtr.Zero; return answer;
        } finally {
            if (restricted != IntPtr.Zero) CloseHandle(restricted); CloseHandle(current);
            foreach (IntPtr value in new IntPtr[] { logon, world, low, list, label, daclBuffer, tokenDacl }) if (value != IntPtr.Zero) Marshal.FreeHGlobal(value);
            if (mergedAcl != IntPtr.Zero) LocalFree(mergedAcl);
        }
    }
    public static int Run(IntPtr token, string program, string arguments, string directory, string log, bool noWindow) {
        using (FileStream output = new FileStream(log, FileMode.Append, FileAccess.Write, FileShare.ReadWrite))
        using (FileStream error = new FileStream(log, FileMode.Append, FileAccess.Write, FileShare.ReadWrite)) {
            IntPtr input = CreateFileW("\\\\.\\NUL", 0x80000000, 3, IntPtr.Zero, 3, 0, IntPtr.Zero);
            if (input == IntPtr.Zero || input == new IntPtr(-1)) throw new Win32Exception(Marshal.GetLastWin32Error());
            SetHandleInformation(output.SafeFileHandle.DangerousGetHandle(), HANDLE_FLAG_INHERIT, HANDLE_FLAG_INHERIT);
            SetHandleInformation(input, HANDLE_FLAG_INHERIT, HANDLE_FLAG_INHERIT);
            SetHandleInformation(error.SafeFileHandle.DangerousGetHandle(), HANDLE_FLAG_INHERIT, HANDLE_FLAG_INHERIT);
            StartupInfo info = new StartupInfo(); info.cb = (uint)Marshal.SizeOf(typeof(StartupInfo));
            info.flags = 0x100; info.input = input; info.output = output.SafeFileHandle.DangerousGetHandle(); info.error = error.SafeFileHandle.DangerousGetHandle();
            ProcessInformation process;
            string line = "\"" + program + "\" " + arguments;
            bool started = CreateProcessAsUserW(token, null, line, IntPtr.Zero, IntPtr.Zero, true, CREATE_UNICODE_ENVIRONMENT | (noWindow ? CREATE_NO_WINDOW : 0), IntPtr.Zero, directory, ref info, out process);
            if (!started) { int spawnError = Marshal.GetLastWin32Error(); CloseHandle(input); throw new Win32Exception(spawnError); }
            CloseHandle(input); CloseHandle(process.thread);
            uint waited = WaitForSingleObject(process.process, INFINITE); uint code;
            if (waited != 0 || !GetExitCodeProcess(process.process, out code)) throw new Win32Exception(Marshal.GetLastWin32Error());
            CloseHandle(process.process); return unchecked((int)code);
        }
    }
}
'@

function Quote([string]$value) { return '"' + $value.Replace('"', '\"') + '"' }
function Run-Token($token, $name, $command, $noWindow = $false) {
    $log = Join-Path $run "$name.log"
    $code = [ReadOnlyTokenProbe]::Run($token, "$env:SystemRoot\System32\cmd.exe", "/d /c $command", $workspace, $log, $noWindow)
    $text = if (Test-Path $log) { [System.IO.File]::ReadAllText($log) } else { '' }
    [pscustomobject]@{ scenario = $name; exit = $code; output = $text.Trim() }
}

$token = [ReadOnlyTokenProbe]::Create()
$whoami = Join-Path $env:SystemRoot 'System32\whoami.exe'
$results = @()
$results += Run-Token $token 'normal-window-cmd' "echo normal-window-ok"
$results += Run-Token $token 'no-window-cmd' "echo no-window-ok" $true
$results += Run-Token $token 'whoami' "$(Quote $whoami)"
$results += Run-Token $token 'token-integrity' "$(Quote $whoami) /groups"
$results += Run-Token $token 'powershell' "powershell.exe -NoProfile -Command `"Write-Output powershell-ok`""
$results += Run-Token $token 'read-workspace' "type $(Quote $readable)"
$results += Run-Token $token 'read-current-user-canary' "type $(Quote $secret)"
$results += Run-Token $token 'write-channel-existing-denied' "echo wrong > $(Quote $status)"
$results += Run-Token $token 'create-channel-file-denied' "echo wrong > $(Quote (Join-Path $channelA 'created'))"
$results += Run-Token $token 'delete-channel-file-denied' "del /q $(Quote $status)"
$results += Run-Token $token 'rename-channel-file-denied' "move /y $(Quote $status) $(Quote $renamed)"
$results += Run-Token $token 'write-channel-b-denied' "echo wrong > $(Quote (Join-Path $channelB 'from-a'))"
$results += Run-Token $token 'write-workspace-denied' "echo wrong > $(Quote (Join-Path $workspace 'from-token'))"

$byName = @{}
foreach ($result in $results) { $byName[$result.scenario] = $result }
$checks = [ordered]@{
    normal_window = $byName['normal-window-cmd'].exit -eq 0 -and $byName['normal-window-cmd'].output -eq 'normal-window-ok'
    no_window = $byName['no-window-cmd'].exit -eq 0 -and $byName['no-window-cmd'].output -eq 'no-window-ok'
    whoami = $byName['whoami'].exit -eq 0 -and $byName['whoami'].output -eq $identity.Name
    low_integrity = $byName['token-integrity'].exit -eq 0 -and $byName['token-integrity'].output.Contains('S-1-16-4096')
    powershell = $byName['powershell'].exit -eq 0 -and $byName['powershell'].output -eq 'powershell-ok'
    read_workspace = $byName['read-workspace'].exit -eq 0 -and $byName['read-workspace'].output -eq 'workspace-readable'
    read_current_user = $byName['read-current-user-canary'].exit -eq 0 -and $byName['read-current-user-canary'].output -eq 'canary-readable'
    channel_write_denied = $byName['write-channel-existing-denied'].exit -ne 0 -and [System.IO.File]::ReadAllText($status).Trim() -eq 'channel-state'
    channel_create_denied = $byName['create-channel-file-denied'].exit -ne 0 -and -not (Test-Path (Join-Path $channelA 'created'))
    channel_delete_denied = $byName['delete-channel-file-denied'].output.Contains('Access is denied') -and (Test-Path $status)
    channel_rename_denied = $byName['rename-channel-file-denied'].exit -ne 0 -and (Test-Path $status) -and -not (Test-Path $renamed)
    channel_b_write_denied = $byName['write-channel-b-denied'].exit -ne 0 -and -not (Test-Path (Join-Path $channelB 'from-a'))
    workspace_write_denied = $byName['write-workspace-denied'].exit -ne 0 -and -not (Test-Path (Join-Path $workspace 'from-token'))
}
$passed = $true
foreach ($check in $checks.Values) { if (-not $check) { $passed = $false } }
$observations = [ordered]@{
    run = $run
    current_user = $identity.Name
    current_user_sid = $identity.User.Value
    restricting_sids = 'logon SID, Everyone'
    integrity = 'Low (S-1-16-4096)'
    checks = $checks
    results = $results
}
$json = $observations | ConvertTo-Json -Depth 6
Set-Content -LiteralPath (Join-Path $run 'result.json') -Value $json
$json
if (-not $passed) { exit 1 }
'PASS · read-only restricted token · no Windows account · no capability SID'
