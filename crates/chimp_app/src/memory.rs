//! Private bytes of a process (the R2 footprint measure), for the IDE itself and its language
//! servers.

/// Private bytes committed by process `pid`; `None` if it cannot be read (exited, no access).
#[cfg(windows)]
#[must_use]
#[allow(unsafe_code)]
pub fn private_bytes(pid: u32) -> Option<u64> {
    use windows_sys::Win32::Foundation::CloseHandle;
    use windows_sys::Win32::System::ProcessStatus::{
        GetProcessMemoryInfo, PROCESS_MEMORY_COUNTERS, PROCESS_MEMORY_COUNTERS_EX,
    };
    use windows_sys::Win32::System::Threading::{OpenProcess, PROCESS_QUERY_LIMITED_INFORMATION};

    // SAFETY: OpenProcess has no preconditions; a null handle means failure and is checked.
    let handle = unsafe { OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, pid) };
    if handle.is_null() {
        return None;
    }
    let mut counters = PROCESS_MEMORY_COUNTERS_EX {
        cb: u32::try_from(size_of::<PROCESS_MEMORY_COUNTERS_EX>()).ok()?,
        ..Default::default()
    };
    // SAFETY: `handle` is a valid process handle; `counters` is a writable
    // PROCESS_MEMORY_COUNTERS_EX whose size is passed, which the API accepts in place of the
    // base struct. The handle is closed exactly once below.
    let ok = unsafe {
        let ok = GetProcessMemoryInfo(
            handle,
            std::ptr::from_mut(&mut counters).cast::<PROCESS_MEMORY_COUNTERS>(),
            counters.cb,
        );
        CloseHandle(handle);
        ok
    };
    (ok != 0).then_some(counters.PrivateUsage as u64)
}

/// Not measured on other platforms.
#[cfg(not(windows))]
#[must_use]
pub fn private_bytes(_pid: u32) -> Option<u64> {
    None
}
