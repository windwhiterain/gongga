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
use std::os::windows::ffi::{OsStrExt, OsStringExt};
use std::os::windows::io::AsRawHandle as _;
use std::path::Path;

use anyhow::Context as _;

use windows_sys::Win32::Foundation::{
    CloseHandle, ERROR_FILE_NOT_FOUND, ERROR_INSUFFICIENT_BUFFER, ERROR_MORE_DATA, ERROR_SUCCESS,
    HANDLE, HANDLE_FLAG_INHERIT, LocalFree, SetHandleInformation, WAIT_OBJECT_0, WAIT_TIMEOUT,
};
use windows_sys::Win32::Security::Authorization::ConvertSidToStringSidW;
use windows_sys::Win32::Security::{LookupAccountNameW, SID_NAME_USE};
use windows_sys::Win32::System::Environment::ExpandEnvironmentStringsW;
use windows_sys::Win32::System::Registry::{
    HKEY_LOCAL_MACHINE, KEY_READ, REG_SZ, RegCloseKey, RegOpenKeyExW, RegQueryValueExW,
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
/// relay's own environment: a program can read its environment, and no
/// credential lives where one can. The relay's words are the pair's own few,
/// ~100 characters, so the logon call's 1023-character command line ceiling is
/// one this launch cannot reach. See `docs/notes/server-exec.md`.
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
    let block = block(account)?;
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
            // No console window: a background start may not flash one for
            // every channel.
            CREATE_UNICODE_ENVIRONMENT | CREATE_NO_WINDOW,
            block.as_ptr() as *const core::ffi::c_void,
            directory.as_ptr(),
            &si,
            &mut info,
        )
    };
    if started == 0 {
        // Keep the io error as the source: a repair reads its code, not a sentence.
        return Err(anyhow::Error::new(std::io::Error::last_os_error())
            .context(format!("logging on as {} to start a relay", account.user)));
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

/// This server's environment with the account's own profile identity.
///
/// # Invariant
///
/// Stated, never `NULL`: without a block a logon child gets `C:\Users\Default`.
/// The server's `HOME` also points at the server's profile, so Git Bash would
/// read the server's SSH config and key. The profile variables therefore name
/// the account before the relay starts.
fn block(account: &ExecAccount) -> anyhow::Result<Vec<u16>> {
    let identity = account_identity(&account.user)?;
    let home = profile_home(&identity.sid, &account.user)?;
    let mut environment: Vec<(OsString, OsString)> = std::env::vars_os().collect();
    set_environment(
        &mut environment,
        "USERPROFILE",
        home.clone().into_os_string(),
    );
    set_environment(
        &mut environment,
        "HOME",
        OsString::from(home.to_string_lossy().replace('\\', "/")),
    );
    if let Some((drive, path)) = home.to_string_lossy().split_once(':') {
        set_environment(
            &mut environment,
            "HOMEDRIVE",
            OsString::from(format!("{drive}:")),
        );
        set_environment(&mut environment, "HOMEPATH", OsString::from(path));
    }
    set_environment(&mut environment, "USERNAME", OsString::from(&account.user));
    set_environment(
        &mut environment,
        "USERDOMAIN",
        OsString::from(identity.domain),
    );
    environment.sort_by(|left, right| {
        left.0
            .to_string_lossy()
            .to_lowercase()
            .cmp(&right.0.to_string_lossy().to_lowercase())
    });

    let mut block = Vec::new();
    for (name, value) in environment {
        block.extend(name.encode_wide());
        block.push(b'=' as u16);
        block.extend(value.encode_wide());
        block.push(0);
    }
    // A block is a list that ends twice: one NUL closes the last row, the second the list.
    block.push(0);
    block.push(0);
    Ok(block)
}

fn set_environment(environment: &mut Vec<(OsString, OsString)>, name: &str, value: OsString) {
    environment.retain(|(key, _)| !key.as_os_str().eq_ignore_ascii_case(name));
    environment.push((OsString::from(name), value));
}

struct AccountIdentity {
    sid: String,
    domain: String,
}

fn account_identity(user: &str) -> anyhow::Result<AccountIdentity> {
    let user_name = user;
    let user = wide(OsStr::new(user));
    let mut sid_bytes = 0;
    let mut domain_units = 0;
    let looked = unsafe {
        LookupAccountNameW(
            std::ptr::null(),
            user.as_ptr(),
            std::ptr::null_mut(),
            &mut sid_bytes,
            std::ptr::null_mut(),
            &mut domain_units,
            std::ptr::null_mut(),
        )
    };
    let error = std::io::Error::last_os_error();
    if looked == 0 && error.raw_os_error() != Some(ERROR_INSUFFICIENT_BUFFER as i32) {
        return Err(error).context(format!("looking up the SID of {user_name}"));
    }
    let mut sid = vec![0u32; (sid_bytes as usize).div_ceil(std::mem::size_of::<u32>())];
    let mut domain = vec![0u16; domain_units as usize];
    let mut name_use: SID_NAME_USE = 0;
    let looked = unsafe {
        LookupAccountNameW(
            std::ptr::null(),
            user.as_ptr(),
            sid.as_mut_ptr().cast(),
            &mut sid_bytes,
            domain.as_mut_ptr(),
            &mut domain_units,
            &mut name_use,
        )
    };
    if looked == 0 {
        return Err(std::io::Error::last_os_error())
            .context(format!("looking up the SID of {user_name}"));
    }
    let mut raw_sid = std::ptr::null_mut();
    let converted = unsafe { ConvertSidToStringSidW(sid.as_mut_ptr().cast(), &mut raw_sid) };
    if converted == 0 {
        return Err(std::io::Error::last_os_error())
            .context(format!("converting the SID of {user_name}"));
    }
    let sid_text = unsafe {
        let mut length = 0;
        while *raw_sid.add(length) != 0 {
            length += 1;
        }
        let text = String::from_utf16_lossy(std::slice::from_raw_parts(raw_sid, length));
        LocalFree(raw_sid.cast());
        text
    };
    while domain.last() == Some(&0) {
        domain.pop();
    }
    Ok(AccountIdentity {
        sid: sid_text,
        domain: String::from_utf16_lossy(&domain),
    })
}

fn profile_home(sid: &str, user: &str) -> anyhow::Result<std::path::PathBuf> {
    let subkey = format!("SOFTWARE\\Microsoft\\Windows NT\\CurrentVersion\\ProfileList\\{sid}");
    let subkey = wide(OsStr::new(&subkey));
    let mut key = std::ptr::null_mut();
    let opened =
        unsafe { RegOpenKeyExW(HKEY_LOCAL_MACHINE, subkey.as_ptr(), 0, KEY_READ, &mut key) };
    if opened == ERROR_FILE_NOT_FOUND {
        return fallback_profile_home(user);
    }
    if opened != ERROR_SUCCESS {
        return Err(std::io::Error::from_raw_os_error(opened as i32))
            .context(format!("opening the profile key of {user}"));
    }
    let value_name = wide(OsStr::new("ProfileImagePath"));
    let queried = (|| -> anyhow::Result<Option<OsString>> {
        let mut kind = 0;
        let mut bytes = 0;
        let code = unsafe {
            RegQueryValueExW(
                key,
                value_name.as_ptr(),
                std::ptr::null(),
                &mut kind,
                std::ptr::null_mut(),
                &mut bytes,
            )
        };
        if code == ERROR_FILE_NOT_FOUND {
            return Ok(None);
        }
        if code != ERROR_SUCCESS && code != ERROR_MORE_DATA {
            return Err(std::io::Error::from_raw_os_error(code as i32))
                .context(format!("reading the profile path of {user}"));
        }
        if kind != REG_SZ || bytes < 2 || bytes % 2 != 0 {
            return Ok(None);
        }
        let mut data = vec![0u16; bytes as usize / std::mem::size_of::<u16>()];
        let mut written = bytes;
        let code = unsafe {
            RegQueryValueExW(
                key,
                value_name.as_ptr(),
                std::ptr::null(),
                &mut kind,
                data.as_mut_ptr().cast(),
                &mut written,
            )
        };
        if code != ERROR_SUCCESS {
            return Err(std::io::Error::from_raw_os_error(code as i32))
                .context(format!("reading the profile path of {user}"));
        }
        while data.last() == Some(&0) {
            data.pop();
        }
        if data.is_empty() {
            return Ok(None);
        }
        Ok(Some(expand_environment(&String::from_utf16_lossy(&data))?))
    })();
    unsafe {
        RegCloseKey(key);
    }
    match queried? {
        Some(home) => Ok(std::path::PathBuf::from(home)),
        None => fallback_profile_home(user),
    }
}

fn fallback_profile_home(user: &str) -> anyhow::Result<std::path::PathBuf> {
    let server_home = std::env::var_os("USERPROFILE")
        .map(std::path::PathBuf::from)
        .context("this server has no USERPROFILE for an account's fallback home")?;
    let parent = server_home
        .parent()
        .context("this server's USERPROFILE has no parent for an account's fallback home")?;
    Ok(parent.join(user))
}

fn expand_environment(text: &str) -> anyhow::Result<OsString> {
    let source = wide(OsStr::new(text));
    let needed = unsafe { ExpandEnvironmentStringsW(source.as_ptr(), std::ptr::null_mut(), 0) };
    if needed == 0 {
        return Err(std::io::Error::last_os_error()).context("expanding an account's profile path");
    }
    let mut data = vec![0u16; needed as usize];
    let written = unsafe { ExpandEnvironmentStringsW(source.as_ptr(), data.as_mut_ptr(), needed) };
    if written == 0 {
        return Err(std::io::Error::last_os_error()).context("expanding an account's profile path");
    }
    if written as usize > data.len() {
        anyhow::bail!("the account's profile path grew while it was being expanded");
    }
    data.truncate(written.saturating_sub(1) as usize);
    Ok(OsString::from_wide(&data))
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
