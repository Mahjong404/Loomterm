//! Exercise the one or two attributes on one CreateProcessW, before the Shell runs.
//! Keep this adapter local to the probe; never attach a Job to existing work.
use std::{
    io::{self, Read, Write},
    mem::{size_of, size_of_val, transmute},
    os::windows::{
        ffi::OsStrExt,
        io::{AsRawHandle, FromRawHandle, OwnedHandle},
    },
    path::Path,
    ptr::{null, null_mut},
    thread,
};

use windows_sys::{
    Win32::{
        Foundation::{FreeLibrary, HANDLE, HMODULE},
        System::{
            Console::{COORD, HPCON},
            LibraryLoader::{GetProcAddress, LoadLibraryW},
            Threading::{
                CreateProcessW, DeleteProcThreadAttributeList, EXTENDED_STARTUPINFO_PRESENT,
                InitializeProcThreadAttributeList, PROC_THREAD_ATTRIBUTE_JOB_LIST,
                PROC_THREAD_ATTRIBUTE_PSEUDOCONSOLE, PROCESS_INFORMATION, STARTUPINFOEXW,
                UpdateProcThreadAttribute,
            },
        },
    },
    s,
};

type Create = unsafe extern "system" fn(COORD, HANDLE, HANDLE, u32, *mut HPCON) -> i32;
type Close = unsafe extern "system" fn(HPCON);

pub struct Console {
    library: HMODULE,
    handle: HPCON,
    close: Close,
    drain: Option<thread::JoinHandle<()>>,
}

impl Console {
    pub fn new() -> Self {
        let (input, mut writer) = io::pipe().unwrap();
        let (mut reader, output) = io::pipe().unwrap();
        let path = Path::new(env!("CARGO_BIN_EXE_loomterm-daemon")).with_file_name("conpty.dll");
        let mut handle = 0;
        // SAFETY: load the pinned library beside the test daemon. These are its
        // two documented WINAPI signatures. Hold the module until after close.
        let (library, close) = unsafe {
            let library = LoadLibraryW(wide(&path).as_ptr());
            assert!(!library.is_null());
            let create = transmute::<unsafe extern "system" fn() -> isize, Create>(
                GetProcAddress(library, s!("CreatePseudoConsole")).unwrap(),
            );
            let close = transmute::<unsafe extern "system" fn() -> isize, Close>(
                GetProcAddress(library, s!("ClosePseudoConsole")).unwrap(),
            );
            assert_eq!(
                create(
                    COORD { X: 80, Y: 24 },
                    input.as_raw_handle(),
                    output.as_raw_handle(),
                    0,
                    &mut handle
                ),
                0
            );
            (library, close)
        };
        // The console may wait for DA1, and closing HPCON requires a live drain.
        let drain = thread::spawn(move || {
            let mut buf = [0; 4096];
            let mut tail = Vec::new();
            while let Ok(n @ 1..) = reader.read(&mut buf) {
                if !tail.is_empty() || buf[..n].contains(&0x1b) {
                    tail.extend_from_slice(&buf[..n]);
                    if tail.windows(3).any(|s| s == b"\x1b[c") {
                        let _ = writer.write_all(b"\x1b[?1;2c");
                    }
                    tail.drain(..tail.len().saturating_sub(2));
                }
            }
        });
        Self {
            library,
            handle,
            close,
            drain: Some(drain),
        }
    }

    pub fn launch(&self, cwd: &Path, shell: &Path, jobs: &[HANDLE]) -> io::Result<OwnedHandle> {
        let mut startup = STARTUPINFOEXW::default();
        startup.StartupInfo.cb = size_of_val(&startup) as u32;
        let count = if jobs.is_empty() { 1 } else { 2 };
        let mut bytes = 0;
        let mut info = PROCESS_INFORMATION::default();
        let mut line = wide(format!(
            r#""{}" -NoLogo -NoProfile -NonInteractive -File shell.ps1"#,
            shell.display()
        ));
        // SAFETY: two attributes with pointer-aligned storage. The console,
        // Job handles, attribute list and mutable command live through creation.
        unsafe {
            InitializeProcThreadAttributeList(null_mut(), count, 0, &mut bytes);
            assert_ne!(bytes, 0);
            let mut attrs = vec![0usize; bytes.div_ceil(size_of::<usize>())];
            let list = attrs.as_mut_ptr().cast();
            startup.lpAttributeList = list;
            assert_ne!(
                InitializeProcThreadAttributeList(list, count, 0, &mut bytes),
                0
            );
            let ok = UpdateProcThreadAttribute(
                list,
                0,
                PROC_THREAD_ATTRIBUTE_PSEUDOCONSOLE as usize,
                self.handle as _,
                size_of::<HPCON>(),
                null_mut(),
                null_mut(),
            ) != 0
                && (jobs.is_empty()
                    || UpdateProcThreadAttribute(
                        list,
                        0,
                        PROC_THREAD_ATTRIBUTE_JOB_LIST as usize,
                        jobs.as_ptr().cast(),
                        size_of_val(jobs),
                        null_mut(),
                        null_mut(),
                    ) != 0)
                && CreateProcessW(
                    wide(shell).as_ptr(),
                    line.as_mut_ptr(),
                    null(),
                    null(),
                    0,
                    EXTENDED_STARTUPINFO_PRESENT,
                    null(),
                    wide(cwd).as_ptr(),
                    &startup.StartupInfo,
                    &mut info,
                ) != 0;
            let error = io::Error::last_os_error();
            DeleteProcThreadAttributeList(list);
            if !ok {
                return Err(error);
            }
            drop(OwnedHandle::from_raw_handle(info.hThread));
            Ok(OwnedHandle::from_raw_handle(info.hProcess))
        }
    }
}

fn wide(s: impl AsRef<std::ffi::OsStr>) -> Vec<u16> {
    s.as_ref().encode_wide().chain([0]).collect()
}

impl Drop for Console {
    fn drop(&mut self) {
        // SAFETY: matching close for this HPCON, while the reader is active.
        unsafe {
            (self.close)(self.handle);
            FreeLibrary(self.library);
        }
        self.drain.take().unwrap().join().unwrap();
    }
}
