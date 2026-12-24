//! What the operating system answers about a process or a port, without a
//! shell in the loop.
//!
//! # Invariant
//!
//! The waiter polls these every tick, so none of them spawns a program: a
//! `tasklist`/`netstat` pair per tick is what exhausted MSYS's fork on this
//! machine when three abandoned bash waiters polled at 5Hz. Liveness is a
//! handle query, the image is read from the same handle, and a port is free
//! exactly when the successor could bind it -- proved by binding and dropping.

use std::net::SocketAddr;
use std::path::Path;

/// Whether a pid is in use now.
#[cfg(windows)]
pub(crate) fn alive(pid: u32) -> bool {
    use windows_sys::Win32::Foundation::{CloseHandle, STILL_ACTIVE};
    use windows_sys::Win32::System::Threading::{
        GetExitCodeProcess, OpenProcess, PROCESS_QUERY_LIMITED_INFORMATION,
    };
    if pid == 0 {
        return false;
    }
    // SAFETY: the handle is closed on every path below; the pid is a plain integer.
    unsafe {
        let handle = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, pid);
        if handle.is_null() {
            return false;
        }
        let mut code = 0u32;
        let ok = GetExitCodeProcess(handle, &mut code);
        CloseHandle(handle);
        ok != 0 && code == STILL_ACTIVE as u32
    }
}

/// Whether a pid is in use now.
#[cfg(unix)]
pub(crate) fn alive(pid: u32) -> bool {
    if pid == 0 {
        return false;
    }
    // SAFETY: signal 0 only probes; `EPERM` means the process exists under
    // another owner -- still alive.
    let rc = unsafe { libc::kill(pid as libc::pid_t, 0) };
    rc == 0 || std::io::Error::last_os_error().raw_os_error() == Some(libc::EPERM)
}

#[cfg(not(any(windows, unix)))]
pub(crate) fn alive(_pid: u32) -> bool {
    false
}

/// The image file name a pid runs, lower-cased; `None` when it is gone or the
/// query is blocked.
///
/// # Invariant
///
/// The name is the pid-reuse guard: a pid read from a file at stage time may
/// have been handed to another process, and a recycled pid must not be killed
/// as if it were still the server.
#[cfg(windows)]
pub(crate) fn image(pid: u32) -> Option<String> {
    use windows_sys::Win32::Foundation::CloseHandle;
    use windows_sys::Win32::System::Threading::{
        OpenProcess, PROCESS_QUERY_LIMITED_INFORMATION, QueryFullProcessImageNameW,
    };
    if pid == 0 {
        return None;
    }
    // SAFETY: the buffer is sized by `len` on input and re-read by the returned
    // length; the handle is closed on every path.
    unsafe {
        let handle = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, pid);
        if handle.is_null() {
            return None;
        }
        let mut buffer = [0u16; 1024];
        let mut len = buffer.len() as u32;
        let ok = QueryFullProcessImageNameW(handle, 0, buffer.as_mut_ptr(), &mut len);
        CloseHandle(handle);
        if ok == 0 {
            return None;
        }
        let full = String::from_utf16_lossy(&buffer[..len as usize]);
        let name = full.rsplit(['\\', '/']).next().unwrap_or(&full);
        Some(name.to_lowercase())
    }
}

/// The image file name a pid runs, lower-cased.
#[cfg(unix)]
pub(crate) fn image(pid: u32) -> Option<String> {
    if pid == 0 {
        return None;
    }
    // Linux answers from procfs; elsewhere `ps` is the one portable reader, and
    // this runs once per escalation, not per tick.
    #[cfg(target_os = "linux")]
    {
        let path = std::fs::read_link(format!("/proc/{pid}/exe")).ok()?;
        return path
            .file_name()
            .map(|name| name.to_string_lossy().to_lowercase());
    }
    #[cfg(not(target_os = "linux"))]
    {
        let out = std::process::Command::new("ps")
            .args(["-o", "comm=", "-p", &pid.to_string()])
            .output()
            .ok()?;
        let text = String::from_utf8_lossy(&out.stdout).trim().to_string();
        if text.is_empty() {
            return None;
        }
        let name = text.rsplit('/').next().unwrap_or(&text);
        Some(name.to_lowercase())
    }
}

#[cfg(not(any(windows, unix)))]
pub(crate) fn image(_pid: u32) -> Option<String> {
    None
}

/// Ends one process by pid alone.
///
/// # Invariant
///
/// Never a tree: the detached relays a `cancel` with `keep_alive` left alive
/// are children of the server this handover inherits, and a tree kill would
/// take them with it.
#[cfg(windows)]
pub(crate) fn terminate(pid: u32) -> bool {
    use windows_sys::Win32::Foundation::CloseHandle;
    use windows_sys::Win32::System::Threading::{OpenProcess, PROCESS_TERMINATE, TerminateProcess};
    if pid == 0 {
        return false;
    }
    // SAFETY: the handle is closed on every path; the exit code is a plain integer.
    unsafe {
        let handle = OpenProcess(PROCESS_TERMINATE, 0, pid);
        if handle.is_null() {
            return false;
        }
        let ok = TerminateProcess(handle, 1);
        CloseHandle(handle);
        ok != 0
    }
}

/// Ends one process by pid alone.
#[cfg(unix)]
pub(crate) fn terminate(pid: u32) -> bool {
    if pid == 0 {
        return false;
    }
    // SAFETY: SIGKILL to one pid has no preconditions beyond a valid integer.
    unsafe { libc::kill(pid as libc::pid_t, libc::SIGKILL) == 0 }
}

#[cfg(not(any(windows, unix)))]
pub(crate) fn terminate(_pid: u32) -> bool {
    false
}

/// Whether the address is still taken: either protocol's socket would refuse
/// the bind the successor is about to attempt.
///
/// # Invariant
///
/// A *bound* socket is the home still taken, not a client reaching for the
/// port: the probe binds the local address itself and drops at once. The
/// server binds without `SO_REUSEADDR`, so a successful probe is exactly the
/// successor's own future bind. Any refusal counts as taken -- a home is never
/// taken on a port whose freedom could not be proved.
pub(crate) fn port_bound(addr: SocketAddr) -> bool {
    let udp_taken = std::net::UdpSocket::bind(addr).is_err();
    let tcp_taken = std::net::TcpListener::bind(addr).is_err();
    udp_taken || tcp_taken
}

/// Free and total bytes on the volume holding a directory.
#[cfg(windows)]
pub(crate) fn disk_free(dir: &Path) -> Option<(u64, u64)> {
    use std::os::windows::ffi::OsStrExt;
    use windows_sys::Win32::Storage::FileSystem::GetDiskFreeSpaceExW;
    let wide: Vec<u16> = dir
        .as_os_str()
        .encode_wide()
        .chain(std::iter::once(0))
        .collect();
    let mut free_available = 0u64;
    let mut total = 0u64;
    let mut _free = 0u64;
    // SAFETY: the path is NUL-terminated and the out-parameters are valid for writes.
    let ok =
        unsafe { GetDiskFreeSpaceExW(wide.as_ptr(), &mut free_available, &mut total, &mut _free) };
    (ok != 0).then_some((free_available, total))
}

/// Free and total bytes on the volume holding a directory.
#[cfg(unix)]
pub(crate) fn disk_free(dir: &Path) -> Option<(u64, u64)> {
    // One `df` per report, never per tick; a platform without it reports nothing
    // rather than failing a handover.
    let out = std::process::Command::new("df")
        .args(["-k"])
        .arg(dir)
        .output()
        .ok()?;
    let text = String::from_utf8_lossy(&out.stdout);
    let line = text.lines().last()?;
    let cols: Vec<&str> = line.split_whitespace().collect();
    let total = cols.get(1)?.parse::<u64>().ok()? * 1024;
    let used = cols.get(2)?.parse::<u64>().ok()? * 1024;
    Some((total.saturating_sub(used), total))
}

#[cfg(not(any(windows, unix)))]
pub(crate) fn disk_free(_dir: &Path) -> Option<(u64, u64)> {
    None
}
