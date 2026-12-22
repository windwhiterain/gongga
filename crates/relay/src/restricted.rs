//! The Windows read-only process token.
//!
//! # Invariant
//!
//! A read-mode program is started with a write-restricted, Low-integrity token or it is
//! not started. The relay stays trusted so it can own the channel files; the restriction
//! belongs to the user's program and everything it starts. See `docs/notes/server-exec.md`.

use std::collections::BTreeMap;
use std::ffi::{OsStr, OsString};
use std::os::windows::ffi::OsStrExt;
use std::os::windows::io::FromRawHandle;
use std::path::Path;
use std::ptr::{addr_of, addr_of_mut, null, null_mut};

use anyhow::bail;
use windows_sys::Win32::Foundation::{
    CloseHandle, ERROR_INSUFFICIENT_BUFFER, HANDLE, HANDLE_FLAG_INHERIT, LocalFree,
    SetHandleInformation, WAIT_OBJECT_0, WAIT_TIMEOUT,
};
use windows_sys::Win32::Security::Authorization::{
    EXPLICIT_ACCESS_W, GRANT_ACCESS, SetEntriesInAclW, TRUSTEE_IS_SID, TRUSTEE_IS_UNKNOWN,
    TRUSTEE_W,
};
use windows_sys::Win32::Security::{
    CopySid, CreateRestrictedToken, CreateWellKnownSid, DISABLE_MAX_PRIVILEGE, GetLengthSid,
    GetTokenInformation, SECURITY_ATTRIBUTES, SID_AND_ATTRIBUTES,
    SUB_CONTAINERS_AND_OBJECTS_INHERIT, SetTokenInformation, TOKEN_ADJUST_DEFAULT,
    TOKEN_ASSIGN_PRIMARY, TOKEN_DEFAULT_DACL, TOKEN_DUPLICATE, TOKEN_GROUPS, TOKEN_MANDATORY_LABEL,
    TOKEN_QUERY, TokenDefaultDacl, TokenGroups, TokenIntegrityLevel, WRITE_RESTRICTED,
    WinLowLabelSid, WinWorldSid,
};
use windows_sys::Win32::Storage::FileSystem::FILE_ALL_ACCESS;
use windows_sys::Win32::System::Pipes::CreatePipe;
use windows_sys::Win32::System::SystemServices::{SE_GROUP_INTEGRITY, SE_GROUP_LOGON_ID};
use windows_sys::Win32::System::Threading::{
    CREATE_NO_WINDOW, CREATE_UNICODE_ENVIRONMENT, CreateProcessAsUserW, GetCurrentProcess,
    GetExitCodeProcess, OpenProcessToken, PROCESS_INFORMATION, STARTF_USESTDHANDLES, STARTUPINFOW,
    TerminateProcess, WaitForSingleObject,
};

/// One owned Windows handle. Moving it into a `File` uses [`Owned::into_raw`].
pub(crate) struct Owned(HANDLE);

impl Drop for Owned {
    fn drop(&mut self) {
        if !self.0.is_null() {
            unsafe {
                CloseHandle(self.0);
            }
        }
    }
}

impl Owned {
    fn into_raw(self) -> HANDLE {
        let handle = self.0;
        std::mem::forget(self);
        handle
    }
}

/// One `LocalAlloc` block, released after Windows has copied it.
struct Local(*mut core::ffi::c_void);

impl Drop for Local {
    fn drop(&mut self) {
        if !self.0.is_null() {
            unsafe {
                LocalFree(self.0);
            }
        }
    }
}

/// The process and its three parent-side streams.
pub struct Spawned {
    pub stdin: std::fs::File,
    pub stdout: std::fs::File,
    pub stderr: std::fs::File,
    pub(crate) process: Owned,
    pub pid: u32,
}

impl Owned {
    pub(crate) fn try_wait(&self) -> std::io::Result<Option<i32>> {
        let waited = unsafe { WaitForSingleObject(self.0, 0) };
        if waited == WAIT_TIMEOUT {
            return Ok(None);
        }
        if waited != WAIT_OBJECT_0 {
            return Err(std::io::Error::last_os_error());
        }
        let mut code = 0;
        if unsafe { GetExitCodeProcess(self.0, &mut code) } == 0 {
            return Err(std::io::Error::last_os_error());
        }
        Ok(Some(code as i32))
    }

    pub(crate) fn kill(&self) -> std::io::Result<()> {
        if unsafe { TerminateProcess(self.0, 1) } == 0 {
            return Err(std::io::Error::last_os_error());
        }
        Ok(())
    }

    pub(crate) fn handle(&self) -> HANDLE {
        self.0
    }
}

fn last_error(api: &str) -> anyhow::Error {
    let error = std::io::Error::last_os_error();
    anyhow::anyhow!("{api}: {error}")
}

fn token_information(token: HANDLE, class: i32) -> anyhow::Result<Vec<u8>> {
    let mut needed = 0;
    unsafe { GetTokenInformation(token, class, null_mut(), 0, &mut needed) };
    let error = unsafe { windows_sys::Win32::Foundation::GetLastError() };
    if needed == 0 || error != ERROR_INSUFFICIENT_BUFFER {
        return Err(last_error("GetTokenInformation size"));
    }
    let mut buffer = vec![0; needed as usize];
    if unsafe {
        GetTokenInformation(
            token,
            class,
            buffer.as_mut_ptr().cast(),
            needed,
            &mut needed,
        )
    } == 0
    {
        return Err(last_error("GetTokenInformation"));
    }
    buffer.truncate(needed as usize);
    Ok(buffer)
}

fn well_known(kind: i32) -> anyhow::Result<Vec<u8>> {
    let mut buffer = vec![0; 68];
    let mut size = buffer.len() as u32;
    if unsafe { CreateWellKnownSid(kind, null_mut(), buffer.as_mut_ptr().cast(), &mut size) } == 0 {
        return Err(last_error("CreateWellKnownSid"));
    }
    buffer.truncate(size as usize);
    Ok(buffer)
}

fn logon_sid(token: HANDLE) -> anyhow::Result<Vec<u8>> {
    let buffer = token_information(token, TokenGroups)?;
    if buffer.len() < std::mem::size_of::<TOKEN_GROUPS>() {
        bail!("GetTokenInformation returned a short TOKEN_GROUPS");
    }
    let groups = buffer.as_ptr().cast_mut().cast::<TOKEN_GROUPS>();
    let count = unsafe { (*groups).GroupCount };
    let first = unsafe { addr_of_mut!((*groups).Groups[0]) };
    for index in 0..count as usize {
        let group = unsafe { &*first.cast::<SID_AND_ATTRIBUTES>().add(index) };
        if group.Attributes & (SE_GROUP_LOGON_ID as u32) == 0 {
            continue;
        }
        let length = unsafe { GetLengthSid(group.Sid) };
        if length == 0 {
            return Err(last_error("GetLengthSid"));
        }
        let mut copy = vec![0; length as usize];
        if unsafe { CopySid(length, copy.as_mut_ptr().cast(), group.Sid) } == 0 {
            return Err(last_error("CopySid"));
        }
        return Ok(copy);
    }
    bail!("the relay token has no logon SID")
}

/// The read-only token.
///
/// # Invariant
///
/// Write accesses must name the logon SID or Everyone, and Low integrity denies writes
/// to ordinary Medium objects. Everyone is merged into the default DACL so pipes and
/// early process initialization keep working.
fn read_only_token() -> anyhow::Result<Owned> {
    let mut token = std::ptr::null_mut();
    if unsafe {
        OpenProcessToken(
            GetCurrentProcess(),
            TOKEN_QUERY | TOKEN_DUPLICATE | TOKEN_ADJUST_DEFAULT | TOKEN_ASSIGN_PRIMARY,
            &mut token,
        )
    } == 0
    {
        return Err(last_error("OpenProcessToken"));
    }
    let current = Owned(token);
    let logon = logon_sid(current.0)?;
    let world = well_known(WinWorldSid)?;
    let low = well_known(WinLowLabelSid)?;
    let restricting = [
        SID_AND_ATTRIBUTES {
            Sid: logon.as_ptr().cast_mut().cast(),
            Attributes: 0,
        },
        SID_AND_ATTRIBUTES {
            Sid: world.as_ptr().cast_mut().cast(),
            Attributes: 0,
        },
    ];
    let mut restricted = std::ptr::null_mut();
    if unsafe {
        CreateRestrictedToken(
            current.0,
            WRITE_RESTRICTED | DISABLE_MAX_PRIVILEGE,
            0,
            null(),
            0,
            null(),
            restricting.len() as u32,
            restricting.as_ptr(),
            &mut restricted,
        )
    } == 0
    {
        return Err(last_error("CreateRestrictedToken"));
    }
    let restricted = Owned(restricted);
    let label = TOKEN_MANDATORY_LABEL {
        Label: SID_AND_ATTRIBUTES {
            Sid: low.as_ptr().cast_mut().cast(),
            Attributes: SE_GROUP_INTEGRITY as u32,
        },
    };
    if unsafe {
        SetTokenInformation(
            restricted.0,
            TokenIntegrityLevel,
            addr_of!(label).cast(),
            std::mem::size_of::<TOKEN_MANDATORY_LABEL>() as u32,
        )
    } == 0
    {
        return Err(last_error("SetTokenInformation TokenIntegrityLevel"));
    }

    let dacl = token_information(current.0, TokenDefaultDacl)?;
    if dacl.len() < std::mem::size_of::<TOKEN_DEFAULT_DACL>() {
        bail!("GetTokenInformation returned a short TOKEN_DEFAULT_DACL");
    }
    let old = unsafe { std::ptr::read_unaligned(dacl.as_ptr().cast::<TOKEN_DEFAULT_DACL>()) };
    let entry = EXPLICIT_ACCESS_W {
        grfAccessPermissions: FILE_ALL_ACCESS,
        grfAccessMode: GRANT_ACCESS,
        grfInheritance: SUB_CONTAINERS_AND_OBJECTS_INHERIT,
        Trustee: TRUSTEE_W {
            pMultipleTrustee: null_mut(),
            MultipleTrusteeOperation: 0,
            TrusteeForm: TRUSTEE_IS_SID,
            TrusteeType: TRUSTEE_IS_UNKNOWN,
            ptstrName: world.as_ptr().cast_mut().cast(),
        },
    };
    let mut merged = std::ptr::null_mut();
    let result = unsafe { SetEntriesInAclW(1, &entry, old.DefaultDacl, &mut merged) };
    if result != 0 {
        return Err(anyhow::anyhow!(
            "SetEntriesInAclW: {}",
            std::io::Error::from_raw_os_error(result as i32)
        ));
    }
    let merged = Local(merged.cast());
    let token_dacl = TOKEN_DEFAULT_DACL {
        DefaultDacl: merged.0.cast::<windows_sys::Win32::Security::ACL>(),
    };
    if unsafe {
        SetTokenInformation(
            restricted.0,
            TokenDefaultDacl,
            addr_of!(token_dacl).cast(),
            std::mem::size_of::<TOKEN_DEFAULT_DACL>() as u32,
        )
    } == 0
    {
        return Err(last_error("SetTokenInformation TokenDefaultDacl"));
    }
    Ok(restricted)
}

fn quote(word: &std::ffi::OsStr) -> Vec<u16> {
    let units: Vec<u16> = word.encode_wide().collect();
    if !units.is_empty() && !units.iter().any(|unit| matches!(*unit, 0x20 | 0x09 | 0x22)) {
        return units;
    }
    let mut quoted = vec!['"' as u16];
    let mut backslashes = 0usize;
    for unit in units {
        match unit {
            0x5c => backslashes += 1,
            0x22 => {
                quoted.extend(std::iter::repeat_n('\\' as u16, backslashes * 2 + 1));
                quoted.push(b'"' as u16);
                backslashes = 0;
            }
            other => {
                quoted.extend(std::iter::repeat_n('\\' as u16, backslashes));
                quoted.push(other);
                backslashes = 0;
            }
        }
    }
    quoted.extend(std::iter::repeat_n('\\' as u16, backslashes * 2));
    quoted.push(b'"' as u16);
    quoted
}

fn command_line(program: &Path, args: &[String]) -> Vec<u16> {
    let mut line = Vec::new();
    for (index, word) in std::iter::once(program.as_os_str())
        .chain(args.iter().map(|arg| OsStr::new(arg.as_str())))
        .enumerate()
    {
        if index > 0 {
            line.push(b' ' as u16);
        }
        line.extend(quote(word));
    }
    line.push(0);
    line
}

fn environment(overrides: &[(String, String)]) -> Vec<u16> {
    let mut values: BTreeMap<String, (OsString, OsString)> = BTreeMap::new();
    for (name, value) in std::env::vars_os() {
        values.insert(name.to_string_lossy().to_uppercase(), (name, value));
    }
    for (name, value) in overrides {
        values.insert(name.to_uppercase(), (name.into(), value.into()));
    }
    let mut block = Vec::new();
    for (name, value) in values.into_values() {
        block.extend(name.encode_wide());
        block.push(b'=' as u16);
        block.extend(value.encode_wide());
        block.push(0);
    }
    block.push(0);
    block.push(0);
    block
}

fn pipe() -> anyhow::Result<(Owned, Owned)> {
    let attributes = SECURITY_ATTRIBUTES {
        nLength: std::mem::size_of::<SECURITY_ATTRIBUTES>() as u32,
        lpSecurityDescriptor: std::ptr::null_mut(),
        bInheritHandle: 1,
    };
    let mut read = std::ptr::null_mut();
    let mut write = std::ptr::null_mut();
    if unsafe { CreatePipe(&mut read, &mut write, &attributes, 0) } == 0 {
        return Err(last_error("CreatePipe"));
    }
    Ok((Owned(read), Owned(write)))
}

fn inheritable(handle: HANDLE, inherit: bool) -> anyhow::Result<()> {
    if unsafe {
        SetHandleInformation(
            handle,
            HANDLE_FLAG_INHERIT,
            if inherit { HANDLE_FLAG_INHERIT } else { 0 },
        )
    } == 0
    {
        return Err(last_error("SetHandleInformation"));
    }
    Ok(())
}

/// Starts `program` under the read-only token with piped standard streams.
pub fn spawn(
    program: &Path,
    args: &[String],
    cwd: &Path,
    env: &[(String, String)],
) -> anyhow::Result<Spawned> {
    let token = read_only_token()?;
    let (stdin_read, stdin_write) = pipe()?;
    let (stdout_read, stdout_write) = pipe()?;
    let (stderr_read, stderr_write) = pipe()?;
    for handle in [stdin_read.0, stdout_read.0, stderr_read.0] {
        inheritable(handle, false)?;
    }
    for handle in [stdin_write.0, stdout_write.0, stderr_write.0] {
        inheritable(handle, true)?;
    }

    let mut startup: STARTUPINFOW = unsafe { std::mem::zeroed() };
    startup.cb = std::mem::size_of::<STARTUPINFOW>() as u32;
    startup.dwFlags = STARTF_USESTDHANDLES;
    startup.hStdInput = stdin_read.0;
    startup.hStdOutput = stdout_write.0;
    startup.hStdError = stderr_write.0;
    let mut line = command_line(program, args);
    let directory: Vec<u16> = cwd.as_os_str().encode_wide().chain(Some(0)).collect();
    let block = environment(env);
    let mut info: PROCESS_INFORMATION = unsafe { std::mem::zeroed() };
    let started = unsafe {
        CreateProcessAsUserW(
            token.0,
            null(),
            line.as_mut_ptr(),
            null_mut(),
            null_mut(),
            1,
            CREATE_UNICODE_ENVIRONMENT | CREATE_NO_WINDOW,
            block.as_ptr().cast(),
            directory.as_ptr(),
            &startup,
            &mut info,
        )
    };
    if started == 0 {
        return Err(last_error("CreateProcessAsUserW"));
    }
    unsafe {
        CloseHandle(info.hThread);
    }
    let process = Owned(info.hProcess);
    // Only the parent's ends cross back into Rust; the child's ends were inherited.
    let stdin = unsafe { std::fs::File::from_raw_handle(stdin_write.into_raw()) };
    let stdout = unsafe { std::fs::File::from_raw_handle(stdout_read.into_raw()) };
    let stderr = unsafe { std::fs::File::from_raw_handle(stderr_read.into_raw()) };
    Ok(Spawned {
        stdin,
        stdout,
        stderr,
        process,
        pid: info.dwProcessId,
    })
}
