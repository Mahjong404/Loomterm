//! Supply a single four-byte shared image to the test worker. The Unix path
//! consumes the name on read. On Windows the writer owns the final handle.

#[cfg(unix)]
pub(super) fn with_mapping(read: impl FnOnce(&[u8])) {
    let name = std::ffi::CString::new(format!("/loom-r0-{}", std::process::id())).unwrap();
    let flags = libc::O_RDWR | libc::O_CREAT | libc::O_EXCL;
    // SAFETY: the name is NUL-terminated, and the object belongs to this test.
    #[cfg(target_os = "macos")]
    let fd = unsafe { libc::shm_open(name.as_ptr(), flags, 0o600 as libc::c_uint) };
    #[cfg(not(target_os = "macos"))]
    let fd = unsafe { libc::shm_open(name.as_ptr(), flags, 0o600) };
    assert!(fd >= 0, "{}", std::io::Error::last_os_error());
    // SAFETY: a fresh mapping of four bytes, written before the worker starts.
    unsafe {
        assert_eq!(libc::ftruncate(fd, 4), 0);
        let addr = libc::mmap(
            std::ptr::null_mut(),
            4,
            libc::PROT_WRITE,
            libc::MAP_SHARED,
            fd,
            0,
        );
        assert_ne!(addr, libc::MAP_FAILED);
        addr.cast::<u8>().write_bytes(9, 4);
        libc::munmap(addr, 4);
        libc::close(fd);
    }
    read(name.as_bytes());
}

#[cfg(windows)]
pub(super) fn with_mapping(read: impl FnOnce(&[u8])) {
    use std::os::windows::io::{FromRawHandle, OwnedHandle};
    use windows_sys::Win32::{
        Foundation::{ERROR_ALREADY_EXISTS, GetLastError, INVALID_HANDLE_VALUE},
        System::Memory::{
            CreateFileMappingW, FILE_MAP_WRITE, MapViewOfFile, PAGE_READWRITE, UnmapViewOfFile,
        },
    };
    let name = format!("Local\\loom-r0-{}", std::process::id());
    let wide: Vec<_> = name.encode_utf16().chain([0]).collect();
    // SAFETY: NUL-terminated name, fresh page-backed mapping retained through read.
    let _handle = unsafe {
        let raw = CreateFileMappingW(
            INVALID_HANDLE_VALUE,
            std::ptr::null(),
            PAGE_READWRITE,
            0,
            4096,
            wide.as_ptr(),
        );
        assert!(!raw.is_null(), "{}", std::io::Error::last_os_error());
        let existed = GetLastError() == ERROR_ALREADY_EXISTS;
        let handle = OwnedHandle::from_raw_handle(raw);
        assert!(!existed);
        let mapped = MapViewOfFile(raw, FILE_MAP_WRITE, 0, 0, 4);
        assert!(!mapped.Value.is_null());
        mapped.Value.cast::<u8>().write_bytes(9, 4);
        UnmapViewOfFile(mapped);
        handle
    };
    read(name.as_bytes());
}
