//! The logon that starts a relay as the account a home names.
//!
//! See `docs/notes/server-exec.md`.
//!
//! # Invariant
//!
//! This is the only door the account comes through: a relay started here *is*
//! the account, so every program a session starts inherits it without a second
//! logon -- and a logon that fails is a channel that fails, never a relay that
//! runs as this server instead.

use std::ffi::{OsStr, OsString};
use std::os::windows::ffi::OsStrExt;
use std::os::windows::io::AsRawHandle as _;
use std::path::Path;

use windows_sys::Win32::Foundation::{
    CloseHandle, HANDLE, HANDLE_FLAG_INHERIT, SetHandleInformation, WAIT_OBJECT_0, WAIT_TIMEOUT,
};
use windows_sys::Win32::System::Threading::{
    CREATE_NO_WINDOW, CREATE_UNICODE_ENVIRONMENT, CreateProcessWithLogonW, GetExitCodeProcess,
    PROCESS_INFORMATION, STARTF_USESTDHANDLES, STARTUPINFOW, WaitForSingleObject,
};

use crate::config::ExecAccount;

/// One relay the logon started, and what this server holds of it.
pub struct Launched {
    pub pid: u32,
    /// This server's clock at the logon's answer, for a restart's adoption.
    pub started_at: i64,
    /// The process the logon handed back: the end this server waits on.
    pub process: Logon,
}

/// The handle a logon handed back, watched the way a handle is asked.
///
/// # Invariant
///
/// A plain kernel handle: no thread affinity, nothing aliased beyond closing
/// it once, on drop.
pub struct Logon {
    process: HANDLE,
}

// A handle names a kernel object, not a thread's state: holding it across
// threads is what handles are for.
unsafe impl Send for Logon {}

impl Logon {
    /// `Some(code)` once the relay has ended, `None` while it runs.
    pub fn try_wait(&self) -> std::io::Result<Option<i32>> {
        let waited = unsafe { WaitForSingleObject(self.process, 0) };
        if waited == WAIT_TIMEOUT {
            return Ok(None);
        }
        if waited != WAIT_OBJECT_0 {
            return Err(std::io::Error::last_os_error());
        }
        let mut code: u32 = 0;
        if unsafe { GetExitCodeProcess(self.process, &mut code) } == 0 {
            return Err(std::io::Error::last_os_error());
        }
        Ok(Some(code as i32))
    }
}

/// The handle the logon handed back, which is what a job is armed with.
impl std::os::windows::io::AsRawHandle for Logon {
    fn as_raw_handle(&self) -> std::os::windows::io::RawHandle {
        self.process
    }
}

impl Drop for Logon {
    fn drop(&mut self) {
        unsafe {
            CloseHandle(self.process);
        }
    }
}

/// Starts one relay as `account`, with the words the pair speaks.
///
/// # Invariant
///
/// The password is read here and travels to seclogon alone, never onto the
/// relay's own environment: an environment a program can read is no place for
/// a credential. The words are the pair's own few -- a program, a directory,
/// two numbers, ~100 characters -- so the 1023-character ceiling on a logon
/// call's command line is one this launch cannot reach; the long lines are the
/// relay's own `CreateProcessW` ones (32767). See `docs/notes/server-exec.md`.
pub fn relay(
    account: &ExecAccount,
    program: &Path,
    dir: &str,
    cwd: &Path,
    log: &Path,
) -> anyhow::Result<Launched> {
    let password = std::fs::read_to_string(&account.password_file).map_err(|e| {
        anyhow::anyhow!(
            "reading {} to log on as {}: {e}",
            account.password_file.display(),
            account.user
        )
    })?;
    let password = password.trim_end_matches(['\r', '\n']).to_string();
    if password.is_empty() {
        anyhow::bail!(
            "{} is empty: a relay could not be logged on as {}",
            account.password_file.display(),
            account.user
        );
    }

    // The log is opened here and handed over: the account writes to a handle,
    // never to a path it would have to be granted.
    let out = std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(log)?;
    let err = out.try_clone()?;
    // No stdin: the relay reads `in`, and a handle is what `STARTUPINFO` wants.
    let nul = std::fs::File::open(r"\\.\NUL")?;
    for handle in [
        out.as_raw_handle(),
        err.as_raw_handle(),
        nul.as_raw_handle(),
    ] {
        // Inheritable, or the handles the `STARTUPINFO` names do not cross.
        if unsafe { SetHandleInformation(handle, HANDLE_FLAG_INHERIT, HANDLE_FLAG_INHERIT) } == 0 {
            return Err(std::io::Error::last_os_error().into());
        }
    }

    let mut si: STARTUPINFOW = unsafe { std::mem::zeroed() };
    si.cb = std::mem::size_of::<STARTUPINFOW>() as u32;
    si.dwFlags = STARTF_USESTDHANDLES;
    si.hStdInput = nul.as_raw_handle();
    si.hStdOutput = out.as_raw_handle();
    si.hStdError = err.as_raw_handle();

    let protocol = crate::relay::PROTOCOL.to_string();
    let words = [
        OsString::from(program.as_os_str()),
        OsString::from("--relay"),
        OsString::from(dir),
        OsString::from("--protocol"),
        OsString::from(protocol),
        OsString::from("--build"),
        OsString::from(protocol::BUILD),
    ];
    let mut line: Vec<u16> = Vec::new();
    for (at, word) in words.iter().map(OsString::as_os_str).enumerate() {
        if at > 0 {
            line.push(b' ' as u16);
        }
        line.extend(quoted(word));
    }
    line.push(0);

    let user = wide(OsStr::new(&account.user));
    let password = wide(OsStr::new(&password));
    let program = wide(program.as_os_str());
    let directory = wide(cwd.as_os_str());
    let block = block();
    let mut info: PROCESS_INFORMATION = unsafe { std::mem::zeroed() };
    let started = unsafe {
        CreateProcessWithLogonW(
            user.as_ptr(),
            // A local account, and no profile: the account is a right the relay
            // runs under, not a second home.
            std::ptr::null(),
            password.as_ptr(),
            0,
            program.as_ptr(),
            line.as_mut_ptr(),
            // No console window: the relay writes to a log file, and a window
            // that flashes for every channel is not something a start may show.
            CREATE_UNICODE_ENVIRONMENT | CREATE_NO_WINDOW,
            block.as_ptr() as *const core::ffi::c_void,
            directory.as_ptr(),
            &si,
            &mut info,
        )
    };
    if started == 0 {
        return Err(anyhow::anyhow!(
            "logging on as {} to start a relay: {}",
            account.user,
            std::io::Error::last_os_error()
        ));
    }
    unsafe {
        CloseHandle(info.hThread);
    }
    Ok(Launched {
        pid: info.dwProcessId,
        started_at: now_millis(),
        process: Logon {
            process: info.hProcess,
        },
    })
}

/// This server's own environment, as the logon call reads it.
///
/// # Invariant
///
/// Stated, never `NULL`: a logon child with no block gets `C:\Users\Default`
/// for `USERPROFILE`, measured -- so the account would run against a profile
/// that is nobody's. The relay merges `Words::env` on top, which is the whole
/// environment a program sees.
fn block() -> Vec<u16> {
    let mut block = Vec::new();
    for (name, value) in std::env::vars_os() {
        block.extend(name.encode_wide());
        block.push(b'=' as u16);
        block.extend(value.encode_wide());
        block.push(0);
    }
    // A block is a list that ends twice: one NUL closes the last row, the second the list.
    block.push(0);
    block.push(0);
    block
}

/// One word of the relay's command line, quoted the way `CommandLineToArgvW`
/// reads it back.
///
/// # Invariant
///
/// The words are this server's own -- a program path, a directory it made, two
/// numbers -- so the one case the full quoting grammar exists for (a quote
/// inside an argument) cannot occur: a Windows path holds no `"`.
fn quoted(word: &OsStr) -> Vec<u16> {
    let units: Vec<u16> = word.encode_wide().collect();
    let plain = !units.is_empty()
        && !units
            .iter()
            .any(|unit| matches!(*unit, 0x20 | 0x09 | 0x0a | 0x0b | 0x22));
    match plain {
        true => units,
        false => std::iter::once(b'"' as u16)
            .chain(units)
            .chain(std::iter::once(b'"' as u16))
            .collect(),
    }
}

/// A NUL-terminated copy of `text`.
fn wide(text: &OsStr) -> Vec<u16> {
    let mut wide: Vec<u16> = text.encode_wide().collect();
    wide.push(0);
    wide
}

/// Milliseconds since the epoch, as the rest of this server spells them.
fn now_millis() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|since| since.as_millis() as i64)
        .unwrap_or(0)
}
