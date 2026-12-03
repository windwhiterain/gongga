//! The account a channel's program runs as, when the home names one.
//!
//! See `docs/notes/server-exec.md`.
//!
//! # Invariant
//!
//! This is the only door a channel's program comes through: the relay is the only
//! process that starts one, so an account named here is every program a session can
//! start -- and a logon that fails is a channel that fails, never a program that runs
//! as this process instead.

use std::ffi::{OsStr, OsString};
use std::os::windows::ffi::OsStrExt;
use std::os::windows::io::FromRawHandle;
use std::path::{Path, PathBuf};

use anyhow::Context;

use windows_sys::Win32::Foundation::{
    CloseHandle, ERROR_ACCESS_DENIED, HANDLE, HANDLE_FLAG_INHERIT, SetHandleInformation,
    WAIT_OBJECT_0, WAIT_TIMEOUT,
};
use windows_sys::Win32::Security::SECURITY_ATTRIBUTES;
use windows_sys::Win32::System::Pipes::CreatePipe;
use windows_sys::Win32::System::Threading::{
    CREATE_NEW_CONSOLE, CREATE_UNICODE_ENVIRONMENT, CreateProcessWithLogonW, GetExitCodeProcess,
    PROCESS_INFORMATION, STARTF_USESHOWWINDOW, STARTF_USESTDHANDLES, STARTUPINFOW,
    TerminateProcess, WaitForSingleObject,
};

/// The variable that names the account, put on the relay by the server that starts it.
pub const USER_ENV: &str = "GONGGA_EXEC_USER";

/// The variable that names the file holding that account's password.
pub const PASSWORD_FILE_ENV: &str = "GONGGA_EXEC_PASSWORD_FILE";

/// The account a channel's program runs as.
///
/// # Invariant
///
/// The password is read here and never travels in `Words`: the `cmd` file beside a
/// channel describes the program, and a file a reader of the channel's directory can
/// find is no place for a credential.
#[derive(Debug, Clone)]
pub struct Account {
    pub user: String,
    password: String,
}

impl Account {
    /// The account this relay was started to use, when the server named one.
    ///
    /// # Invariant
    ///
    /// A name without a readable password is an error, not "no account": the server
    /// says this home has one, and running programs as this process instead would state
    /// rights the home did not give.
    pub fn from_env() -> anyhow::Result<Option<Account>> {
        let Some(user) = std::env::var(USER_ENV)
            .ok()
            .map(|name| name.trim().to_string())
            .filter(|name| !name.is_empty())
        else {
            return Ok(None);
        };
        let file = match std::env::var_os(PASSWORD_FILE_ENV) {
            Some(file) if !file.is_empty() => PathBuf::from(file),
            _ => anyhow::bail!(
                "{USER_ENV} names {user:?} and {PASSWORD_FILE_ENV} names no file: a channel \
                 could not be started as that account"
            ),
        };
        let password = std::fs::read_to_string(&file)
            .with_context(|| format!("reading {} for {USER_ENV}", file.display()))?;
        let password = password.trim_end_matches(['\r', '\n']).to_string();
        if password.is_empty() {
            anyhow::bail!(
                "{} is empty: a channel could not be started as {user:?}",
                file.display()
            );
        }
        Ok(Some(Account { user, password }))
    }
}

/// One program's process, and the streams this process holds of it.
pub struct Child {
    process: HANDLE,
    pid: u32,
    pub stdin: Option<std::fs::File>,
    pub stdout: Option<std::fs::File>,
    pub stderr: Option<std::fs::File>,
}

impl Child {
    pub fn id(&self) -> u32 {
        self.pid
    }

    /// `Some(code)` once the program has ended, `None` while it runs.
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

    /// Ends the program; one that has already ended is not an error.
    ///
    /// # Invariant
    ///
    /// `TerminateProcess` answers access denied for a process that has already
    /// ended, and a `kill` closes the program's stdin first, so it races the
    /// program's own exit: the look before and the look after the refusal both
    /// answer it. std's `Child::kill` guards this the same way. Measured:
    /// `docs/notes/server-exec.md`.
    pub fn kill(&self) -> std::io::Result<()> {
        if matches!(self.try_wait(), Ok(Some(_))) {
            return Ok(());
        }
        if unsafe { TerminateProcess(self.process, 1) } == 0 {
            let error = std::io::Error::last_os_error();
            if error.raw_os_error() == Some(ERROR_ACCESS_DENIED as i32)
                && matches!(self.try_wait(), Ok(Some(_)))
            {
                return Ok(());
            }
            return Err(error);
        }
        Ok(())
    }
}

/// The handle the logon handed back, which is what a job is armed with.
impl std::os::windows::io::AsRawHandle for Child {
    fn as_raw_handle(&self) -> std::os::windows::io::RawHandle {
        self.process
    }
}

impl Drop for Child {
    fn drop(&mut self) {
        unsafe {
            CloseHandle(self.process);
        }
    }
}

/// Starts `program` as `account`, with the streams a channel is read through.
pub fn spawn(
    account: &Account,
    program: &Path,
    args: &[String],
    cwd: &Path,
    extra: &[(String, String)],
) -> anyhow::Result<Child> {
    let env = environment(extra);
    let (program, args) = command(program, args, cwd, &env);
    let mut line: Vec<u16> = Vec::new();
    for word in std::iter::once(program.as_os_str()).chain(args.iter().map(OsString::as_os_str)) {
        if !line.is_empty() {
            line.push(b' ' as u16);
        }
        line.extend(quoted(word));
    }
    line.push(0);

    let (child_in, our_in) = pipe()?;
    let (our_out, child_out) = pipe()?;
    let (our_err, child_err) = pipe()?;
    // Our ends are not the child's: a program holding the writing end of its stdin never
    // sees the pipe close.
    for handle in [our_in, our_out, our_err] {
        if let Err(error) = keep(handle) {
            unsafe {
                CloseHandle(handle);
            }
            return Err(error.into());
        }
    }

    let mut si: STARTUPINFOW = unsafe { std::mem::zeroed() };
    si.cb = std::mem::size_of::<STARTUPINFOW>() as u32;
    si.dwFlags = STARTF_USESTDHANDLES | STARTF_USESHOWWINDOW;
    // Hidden from creation: a channel has a console (so a program like Git's bash does
    // not allocate one of its own) and never shows a window.
    si.wShowWindow = 0;
    si.hStdInput = child_in;
    si.hStdOutput = child_out;
    si.hStdError = child_err;

    let block = block(&env);
    let user = wide(OsStr::new(&account.user));
    let password = wide(OsStr::new(&account.password));
    let directory = wide(cwd.as_os_str());
    let mut info: PROCESS_INFORMATION = unsafe { std::mem::zeroed() };
    let started = unsafe {
        CreateProcessWithLogonW(
            user.as_ptr(),
            std::ptr::null(),
            password.as_ptr(),
            // No profile: the account is a right the program runs under, not a second home.
            0,
            std::ptr::null(),
            line.as_mut_ptr(),
            CREATE_UNICODE_ENVIRONMENT | CREATE_NEW_CONSOLE,
            block.as_ptr() as *const core::ffi::c_void,
            directory.as_ptr(),
            &si,
            &mut info,
        )
    };
    // The child holds its own copies from here, whether or not it started.
    unsafe {
        CloseHandle(child_in);
        CloseHandle(child_out);
        CloseHandle(child_err);
    }
    if started == 0 {
        let error = std::io::Error::last_os_error();
        unsafe {
            CloseHandle(our_in);
            CloseHandle(our_out);
            CloseHandle(our_err);
        }
        return Err(anyhow::anyhow!(
            "logging on as {} to start {:?}: {error}",
            account.user,
            program.display()
        ));
    }
    unsafe {
        CloseHandle(info.hThread);
    }
    Ok(Child {
        process: info.hProcess,
        pid: info.dwProcessId,
        stdin: Some(unsafe { std::fs::File::from_raw_handle(our_in) }),
        stdout: Some(unsafe { std::fs::File::from_raw_handle(our_out) }),
        stderr: Some(unsafe { std::fs::File::from_raw_handle(our_err) }),
    })
}

/// The program and words the child is started with.
///
/// # Invariant
///
/// `CreateProcessWithLogonW` resolves a name the way `CreateProcess` does and runs no
/// batch file at all, so both answers are made here: a name is found against the
/// environment the program gets, and a `.cmd` or `.bat` is handed to `cmd.exe`.
fn command(
    program: &Path,
    args: &[String],
    cwd: &Path,
    env: &[(OsString, OsString)],
) -> (PathBuf, Vec<OsString>) {
    let mut program = resolve(program, cwd, env);
    let mut args: Vec<OsString> = args.iter().map(OsString::from).collect();
    if is_batch(&program) {
        let shell = lookup(env, "ComSpec")
            .filter(|comspec| !comspec.is_empty())
            .map(PathBuf::from)
            .unwrap_or_else(|| PathBuf::from(r"C:\Windows\System32\cmd.exe"));
        let mut words = vec![OsString::from("/c"), program.into_os_string()];
        words.append(&mut args);
        program = shell;
        args = words;
    }
    (program, args)
}

/// The file a name means: a path joined to the directory, or a name found on `PATH`.
fn resolve(program: &Path, cwd: &Path, env: &[(OsString, OsString)]) -> PathBuf {
    let named = program.is_absolute() || program.components().count() > 1;
    if named {
        let full = if program.is_absolute() {
            program.to_path_buf()
        } else {
            cwd.join(program)
        };
        return extended(&full).unwrap_or(full);
    }
    if let Some(found) = extended(&cwd.join(program)) {
        return found;
    }
    if let Some(path) = lookup(env, "Path") {
        for directory in std::env::split_paths(&path) {
            if let Some(found) = extended(&directory.join(program)) {
                return found;
            }
        }
    }
    program.to_path_buf()
}

/// `path`, or the same name with one of `PATHEXT`'s extensions.
fn extended(path: &Path) -> Option<PathBuf> {
    if path.is_file() {
        return Some(path.to_path_buf());
    }
    let extensions = std::env::var("PATHEXT").unwrap_or_else(|_| ".COM;.EXE;.BAT;.CMD".to_string());
    for extension in extensions.split(';') {
        let extension = extension.trim();
        if extension.is_empty() {
            continue;
        }
        let mut candidate = path.as_os_str().to_os_string();
        candidate.push(extension);
        let candidate = PathBuf::from(candidate);
        if candidate.is_file() {
            return Some(candidate);
        }
    }
    None
}

fn is_batch(path: &Path) -> bool {
    path.extension()
        .and_then(|extension| extension.to_str())
        .is_some_and(|extension| {
            extension.eq_ignore_ascii_case("bat") || extension.eq_ignore_ascii_case("cmd")
        })
}

/// The child's environment: this relay's own, with the words' own on top.
///
/// # Invariant
///
/// The account's two variables are the relay's, not the program's: a program told the
/// name of the account it does not run as has been told how to ask an operator for it.
fn environment(extra: &[(String, String)]) -> Vec<(OsString, OsString)> {
    let mut merged: Vec<(OsString, OsString)> = std::env::vars_os()
        .filter(|(name, _)| !relay_only(name))
        .collect();
    for (name, value) in extra {
        let name = OsString::from(name);
        if relay_only(&name) {
            continue;
        }
        match merged
            .iter_mut()
            .find(|(seen, _)| seen.eq_ignore_ascii_case(&name))
        {
            Some(row) => row.1 = OsString::from(value),
            None => merged.push((name, OsString::from(value))),
        }
    }
    merged
}

fn relay_only(name: &OsStr) -> bool {
    name.eq_ignore_ascii_case(USER_ENV) || name.eq_ignore_ascii_case(PASSWORD_FILE_ENV)
}

/// What a variable says in this environment, read the way Windows reads a name.
fn lookup(env: &[(OsString, OsString)], name: &str) -> Option<OsString> {
    env.iter()
        .find(|(seen, _)| seen.eq_ignore_ascii_case(OsStr::new(name)))
        .map(|(_, value)| value.clone())
}

/// The environment as `CreateProcessWithLogonW` reads it: `NAME=VALUE` and a last NUL.
fn block(env: &[(OsString, OsString)]) -> Vec<u16> {
    let mut block = Vec::new();
    for (name, value) in env {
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

/// One word of a command line, quoted as `CommandLineToArgvW` reads it back.
fn quoted(word: &OsStr) -> Vec<u16> {
    let units: Vec<u16> = word.encode_wide().collect();
    let plain = !units.is_empty()
        && !units
            .iter()
            .any(|unit| matches!(*unit, 0x20 | 0x09 | 0x0a | 0x0b | 0x22));
    if plain {
        return units;
    }
    let mut out: Vec<u16> = Vec::with_capacity(units.len() + 2);
    out.push(b'"' as u16);
    let mut slashes = 0usize;
    for unit in units {
        if unit == b'\\' as u16 {
            slashes += 1;
            continue;
        }
        if unit == b'"' as u16 {
            // A quote is escaped by the backslashes before it, doubled, and one more.
            out.extend(std::iter::repeat(b'\\' as u16).take(slashes * 2 + 1));
        } else {
            out.extend(std::iter::repeat(b'\\' as u16).take(slashes));
        }
        slashes = 0;
        out.push(unit);
    }
    out.extend(std::iter::repeat(b'\\' as u16).take(slashes * 2));
    out.push(b'"' as u16);
    out
}

/// A NUL-terminated copy of `text`.
fn wide(text: &OsStr) -> Vec<u16> {
    let mut wide: Vec<u16> = text.encode_wide().collect();
    wide.push(0);
    wide
}

/// One anonymous pipe: what the child reads, and what this process writes.
fn pipe() -> std::io::Result<(HANDLE, HANDLE)> {
    let attributes = SECURITY_ATTRIBUTES {
        nLength: std::mem::size_of::<SECURITY_ATTRIBUTES>() as u32,
        lpSecurityDescriptor: std::ptr::null_mut(),
        bInheritHandle: 1,
    };
    let mut read: HANDLE = std::ptr::null_mut();
    let mut write: HANDLE = std::ptr::null_mut();
    if unsafe { CreatePipe(&mut read, &mut write, &attributes, 0) } == 0 {
        return Err(std::io::Error::last_os_error());
    }
    Ok((read, write))
}

/// Takes an end out of the child's inheritance.
fn keep(handle: HANDLE) -> std::io::Result<()> {
    if unsafe { SetHandleInformation(handle, HANDLE_FLAG_INHERIT, 0) } == 0 {
        return Err(std::io::Error::last_os_error());
    }
    Ok(())
}
