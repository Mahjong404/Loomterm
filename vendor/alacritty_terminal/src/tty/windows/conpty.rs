// Loomterm owns temporary startup resources and the created process handle.
use log::{info, warn};
use std::collections::{HashMap, HashSet};
use std::ffi::OsStr;
use std::io::{Error, Result};
use std::os::windows::ffi::OsStrExt;
use std::os::windows::io::{AsRawHandle, BorrowedHandle, FromRawHandle, IntoRawHandle, OwnedHandle};
use std::sync::OnceLock;
use std::{mem, ptr};

use windows_sys::Win32::Foundation::{
    CloseHandle, DUPLICATE_SAME_ACCESS, DuplicateHandle, FreeLibrary, HANDLE, S_OK,
};
use windows_sys::Win32::System::Console::{
    COORD, ClosePseudoConsole, CreatePseudoConsole, HPCON, ResizePseudoConsole,
};
use windows_sys::Win32::System::LibraryLoader::{GetModuleHandleW, GetProcAddress, LoadLibraryW};
use windows_sys::core::{HRESULT, PWSTR};
use windows_sys::{s, w};

use windows_sys::Win32::System::Threading::{
    CREATE_UNICODE_ENVIRONMENT, CreateProcessW, DeleteProcThreadAttributeList, EXTENDED_STARTUPINFO_PRESENT, GetCurrentProcess,
    InitializeProcThreadAttributeList, PROC_THREAD_ATTRIBUTE_JOB_LIST,
    PROC_THREAD_ATTRIBUTE_PSEUDOCONSOLE, PROCESS_INFORMATION,
    STARTF_USESTDHANDLES, STARTUPINFOEXW, STARTUPINFOW, UpdateProcThreadAttribute,
};

use crate::event::{OnResize, WindowSize};
use crate::tty::Options;
use crate::tty::windows::blocking::{UnblockedReader, UnblockedWriter};
use crate::tty::windows::child::ChildExitWatcher;
use crate::tty::windows::startup::Startup;
use crate::tty::windows::{Pty, ReadPipe, WritePipe, cmdline, win32_string};

const PIPE_CAPACITY: usize = crate::event_loop::READ_BUFFER_SIZE;

/// Load the pseudoconsole API from conpty.dll if possible, otherwise use the
/// standard Windows API.
///
/// The conpty.dll from the Windows Terminal project
/// supports loading OpenConsole.exe, which offers many improvements and
/// bugfixes compared to the standard conpty that ships with Windows.
///
/// The conpty.dll and OpenConsole.exe files will be searched in PATH and in
/// the directory where Alacritty's executable is located.
type CreatePseudoConsoleFn =
    unsafe extern "system" fn(COORD, HANDLE, HANDLE, u32, *mut HPCON) -> HRESULT;
type ResizePseudoConsoleFn = unsafe extern "system" fn(HPCON, COORD) -> HRESULT;
type ClosePseudoConsoleFn = unsafe extern "system" fn(HPCON);

#[derive(Clone, Copy)]
struct ConptyApi {
    create: CreatePseudoConsoleFn,
    resize: ResizePseudoConsoleFn,
    close: ClosePseudoConsoleFn,
    bundled: bool,
}

impl ConptyApi {
    fn new() -> Self {
        match Self::load_conpty() {
            Some(conpty) => {
                info!("Using conpty.dll for pseudoconsole");
                conpty
            },
            None => {
                // Cannot load conpty.dll - use the standard Windows API.
                info!("Using Windows API for pseudoconsole");
                Self {
                    create: CreatePseudoConsole,
                    resize: ResizePseudoConsole,
                    close: ClosePseudoConsole,
                    bundled: false,
                }
            },
        }
    }

    /// Try loading ConptyApi from conpty.dll library.
    fn load_conpty() -> Option<Self> {
        static LOADED: OnceLock<Option<ConptyApi>> = OnceLock::new();
        *LOADED.get_or_init(|| {
            type LoadedFn = unsafe extern "system" fn() -> isize;
            // SAFETY: Keep the library loaded for the lifetime of these function pointers.
            unsafe {
                let module = LoadLibraryW(w!("conpty.dll"));
                if module.is_null() {
                    return None;
                }
                let functions = (|| {
                    Some(Self {
                        create: mem::transmute::<LoadedFn, CreatePseudoConsoleFn>(
                            GetProcAddress(module, s!("CreatePseudoConsole"))?,
                        ),
                        resize: mem::transmute::<LoadedFn, ResizePseudoConsoleFn>(
                            GetProcAddress(module, s!("ResizePseudoConsole"))?,
                        ),
                        close: mem::transmute::<LoadedFn, ClosePseudoConsoleFn>(
                            GetProcAddress(module, s!("ClosePseudoConsole"))?,
                        ),
                        bundled: true,
                    })
                })();
                if functions.is_none() {
                    FreeLibrary(module);
                }
                functions
            }
        })
    }
}

/// RAII Pseudoconsole.
pub struct Conpty {
    pub handle: HPCON,
    resizing: std::sync::Arc<std::sync::Mutex<bool>>,
    api: ConptyApi,
}

impl Conpty {
    pub(super) fn close(self, output: &mut ReadPipe, startup: Option<Startup>) {
        // Drain through backend closure. A close before startup negotiation can miss the
        // attaching client while OpenConsole waits for a DA1 response for three seconds.
        output.drain_on_close();
        {
            *self.resizing.lock().unwrap() = false;
        }
        if let Some(startup) = startup {
            startup.wait();
        }
        drop(self);
    }
}

impl Drop for Conpty {
    fn drop(&mut self) {
        // XXX: This will block until the conout pipe is drained. Will cause a deadlock if the
        // conout pipe has already been dropped by this point.
        //
        // See PR #3084 and https://docs.microsoft.com/en-us/windows/console/closepseudoconsole.
        unsafe { (self.api.close)(self.handle) }
    }
}

// The ConPTY handle can be sent between threads.
unsafe impl Send for Conpty {}

struct ProcessAttributes(Vec<usize>);

impl Drop for ProcessAttributes {
    fn drop(&mut self) {
        // SAFETY: this allocation holds the initialized Windows attribute list.
        unsafe { DeleteProcThreadAttributeList(self.0.as_mut_ptr().cast()) };
    }
}

/// Skip inherited names in `exclude`, keeping any explicit entries in `config.env`.
pub fn new(
    config: &Options,
    window_size: WindowSize,
    job: Option<BorrowedHandle<'_>>,
    exclude: &[&str],
) -> Result<Pty> {
    let api = ConptyApi::new();
    let mut pty_handle: HPCON = 0;

    // Passing 0 as the size parameter allows the "system default" buffer
    // size to be used. There may be small performance and memory advantages
    // to be gained by tuning this in the future, but it's likely a reasonable
    // start point.
    let (conout, conout_pty_handle) = miow::pipe::anonymous(0)?;
    let (conin_pty_handle, conin) = miow::pipe::anonymous(0)?;

    // Create the Pseudo Console, using the pipes.
    let result = unsafe {
        (api.create)(
            window_size.into(),
            conin_pty_handle.as_raw_handle() as HANDLE,
            conout_pty_handle.as_raw_handle() as HANDLE,
            0,
            &mut pty_handle as *mut _,
        )
    };

    if result != S_OK {
        return Err(Error::other(format!("CreatePseudoConsole failed: {result:#x}")));
    }
    let conpty = Conpty {
        handle: pty_handle,
        api,
        resizing: std::sync::Arc::new(std::sync::Mutex::new(true)),
    };

    let mut success;

    // Prepare child process startup info.

    let mut size: usize = 0;

    let mut startup_info_ex: STARTUPINFOEXW = unsafe { mem::zeroed() };

    startup_info_ex.StartupInfo.lpTitle = std::ptr::null_mut() as PWSTR;

    startup_info_ex.StartupInfo.cb = mem::size_of::<STARTUPINFOEXW>() as u32;

    // Setting this flag but leaving all the handles as default (null) ensures the
    // PTY process does not inherit any handles from this Alacritty process.
    startup_info_ex.StartupInfo.dwFlags |= STARTF_USESTDHANDLES;

    // The attribute list borrows this array through CreateProcessW and
    // DeleteProcThreadAttributeList. The caller retains ownership of the Job.
    let jobs = job.map(|handle| [handle.as_raw_handle() as HANDLE]);
    let count = if jobs.is_some() { 2 } else { 1 };

    // Create the appropriately sized thread attribute list.
    unsafe {
        let failure =
            InitializeProcThreadAttributeList(ptr::null_mut(), count, 0, &mut size as *mut usize) > 0;

        // This call was expected to return false.
        if failure {
            return Err(Error::last_os_error());
        }
    }

    let mut attr_list = vec![0usize; size.div_ceil(mem::size_of::<usize>())];

    // Set startup info's attribute list & initialize it
    //
    // Lint failure is spurious; it's because winapi's definition of PROC_THREAD_ATTRIBUTE_LIST
    // implies it is one pointer in size (32 or 64 bits) but really this is just a dummy value.
    // Casting a *mut u8 (pointer to 8 bit type) might therefore not be aligned correctly in
    // the compiler's eyes.
    #[allow(clippy::cast_ptr_alignment)]
    {
        startup_info_ex.lpAttributeList = attr_list.as_mut_ptr() as _;
    }

    unsafe {
        success = InitializeProcThreadAttributeList(
            startup_info_ex.lpAttributeList,
            count,
            0,
            &mut size as *mut usize,
        ) > 0;

        if !success {
            return Err(Error::last_os_error());
        }
    }

    let _attributes = ProcessAttributes(attr_list);
    // Set thread attribute list's Pseudo Console to the specified ConPTY.
    unsafe {
        success = UpdateProcThreadAttribute(
            startup_info_ex.lpAttributeList,
            0,
            PROC_THREAD_ATTRIBUTE_PSEUDOCONSOLE as usize,
            pty_handle as *mut std::ffi::c_void,
            mem::size_of::<HPCON>(),
            ptr::null_mut(),
            ptr::null_mut(),
        ) > 0;

        if !success {
            return Err(Error::last_os_error());
        }
    }

    if let Some(handles) = &jobs {
        // SAFETY: the one-element HANDLE array and its borrowed handle
        // remain live. Never fall back to creating an unbound process.
        let updated = unsafe {
            UpdateProcThreadAttribute(
                startup_info_ex.lpAttributeList,
                0,
                PROC_THREAD_ATTRIBUTE_JOB_LIST as usize,
                handles.as_ptr().cast(),
                mem::size_of_val(handles),
                ptr::null_mut(),
                ptr::null_mut(),
            )
        };
        if updated == 0 {
            return Err(Error::last_os_error());
        }
    }

    // Prepare child process creation arguments.
    let cmdline = win32_string(&cmdline(config));
    let cwd = config.working_directory.as_ref().map(win32_string);
    let mut creation_flags = EXTENDED_STARTUPINFO_PRESENT;
    let custom_env_block = convert_custom_env(&config.env, exclude);
    let custom_env_block_pointer = match &custom_env_block {
        Some(custom_env_block) => {
            creation_flags |= CREATE_UNICODE_ENVIRONMENT;
            custom_env_block.as_ptr() as *mut std::ffi::c_void
        },
        None => ptr::null_mut(),
    };

    let mut proc_info: PROCESS_INFORMATION = unsafe { mem::zeroed() };
    unsafe {
        success = CreateProcessW(
            ptr::null(),
            cmdline.as_ptr() as PWSTR,
            ptr::null_mut(),
            ptr::null_mut(),
            false as i32,
            creation_flags,
            custom_env_block_pointer,
            cwd.as_ref().map_or_else(ptr::null, |s| s.as_ptr()),
            &mut startup_info_ex.StartupInfo as *mut STARTUPINFOW,
            &mut proc_info as *mut PROCESS_INFORMATION,
        ) > 0;

        if !success {
            return Err(Error::last_os_error());
        }
    }

    drop(conin_pty_handle);
    drop(conout_pty_handle);
    // SAFETY: CreateProcessW transferred both handles to this process.
    let process = unsafe { OwnedHandle::from_raw_handle(proc_info.hProcess as _) };
    drop(unsafe { OwnedHandle::from_raw_handle(proc_info.hThread as _) });
    let (conpty, mut conout, conin, startup) = start_pipes(conpty, conout, conin, api.bundled)?;
    let child_watcher = match ChildExitWatcher::owning(process) {
        Ok(watcher) => watcher,
        Err(error) => {
            conpty.close(&mut conout, startup);
            return Err(error);
        },
    };

    Ok(Pty::new(conpty, conout, conin, child_watcher, true, startup))
}

fn start_pipes(
    conpty: Conpty,
    output: miow::pipe::AnonRead,
    input: miow::pipe::AnonWrite,
    answer_startup_query: bool,
) -> Result<(Conpty, ReadPipe, WritePipe, Option<Startup>)> {
    let (startup, request, reply) = if answer_startup_query {
        let (startup, request, reply) = Startup::new();
        (Some(startup), Some(request), Some(reply))
    } else {
        (None, None, None)
    };
    let mut output = UnblockedReader::new(output, PIPE_CAPACITY, request)?;
    #[cfg(feature = "writer-probe")]
    let probe = super::writer_probe::take(conpty.handle, conpty.api.resize, conpty.resizing.clone());
    let resizing = conpty.resizing.clone();
    let handle = conpty.handle;
    let resize = conpty.api.resize;
    match UnblockedWriter::new(
        input,
        PIPE_CAPACITY,
        reply,
        move |size| {
            let live = resizing.lock().unwrap();
            if !*live {
                return Err(std::io::ErrorKind::BrokenPipe.into());
            }
            // SAFETY: close disables resize under this lock before dropping HPCON.
            let result = unsafe { resize(handle, size.into()) };
            if result != S_OK {
                return Err(Error::other(format!("resizing pseudoconsole: {result:#x}")));
            }
            Ok(())
        },
        #[cfg(feature = "writer-probe")]
        probe,
    ) {
        Ok(input) => Ok((conpty, output, input, startup)),
        Err(error) => {
            conpty.close(&mut output, startup);
            Err(error)
        },
    }
}

// Windows environment variables are case-insensitive, and the caller is responsible for
// deduplicating environment variables, so do that here while converting.
//
// https://learn.microsoft.com/en-us/previous-versions/troubleshoot/windows/win32/createprocess-cannot-eliminate-duplicate-variables#environment-variables
fn convert_custom_env(custom_env: &HashMap<String, String>, exclude: &[&str]) -> Option<Vec<u16>> {
    // Windows inherits parent's env when no `lpEnvironment` parameter is specified.
    if custom_env.is_empty() && exclude.is_empty() {
        return None;
    }

    let mut converted_block = Vec::new();
    let mut all_env_keys = HashSet::new();
    for (custom_key, custom_value) in custom_env {
        let custom_key_os = OsStr::new(custom_key);
        if all_env_keys.insert(custom_key_os.to_ascii_uppercase()) {
            add_windows_env_key_value_to_block(
                &mut converted_block,
                custom_key_os,
                OsStr::new(&custom_value),
            );
        } else {
            warn!(
                "Omitting environment variable pair with duplicate key: \
                 '{custom_key}={custom_value}'"
            );
        }
    }

    // Pull the current process environment after, to avoid overwriting the user provided one.
    all_env_keys.extend(exclude.iter().map(|key| OsStr::new(key).to_ascii_uppercase()));
    for (inherited_key, inherited_value) in std::env::vars_os() {
        if all_env_keys.insert(inherited_key.to_ascii_uppercase()) {
            add_windows_env_key_value_to_block(
                &mut converted_block,
                &inherited_key,
                &inherited_value,
            );
        }
    }

    converted_block.push(0);
    Some(converted_block)
}

// According to the `lpEnvironment` parameter description:
// https://learn.microsoft.com/en-us/windows/win32/api/processthreadsapi/nf-processthreadsapi-createprocessa#parameters
//
// > An environment block consists of a null-terminated block of null-terminated strings. Each
// string is in the following form:
// >
// > name=value\0
fn add_windows_env_key_value_to_block(block: &mut Vec<u16>, key: &OsStr, value: &OsStr) {
    block.extend(key.encode_wide());
    block.push('=' as u16);
    block.extend(value.encode_wide());
    block.push(0);
}

/// A session Windows handed over: `server`, `reference` and `signal` as packed by `conpty.dll`.
/// It lasts while any process stays attached, as the server does once the reference goes;
/// gives back the input and output ends for the handing side.
pub fn handoff(server: HANDLE, reference: HANDLE, signal: HANDLE) -> Result<(Pty, HANDLE, HANDLE)> {
    let (conpty, child_watcher) = pack_handoff(server, reference, signal)?;
    let (conout, conout_pty_handle) = miow::pipe::anonymous(0)?;
    let (conin_pty_handle, conin) = miow::pipe::anonymous(0)?;
    let (conpty, conout, conin, _) = start_pipes(conpty, conout, conin, false)?;
    Ok((
        Pty::new(conpty, conout, conin, child_watcher, false, None),
        conin_pty_handle.into_raw_handle() as HANDLE,
        conout_pty_handle.into_raw_handle() as HANDLE,
    ))
}

/// Loomterm COM relay keeps the OpenConsole pipe ends until admission succeeds.
/// The provider owns only duplicates; no return handles travel in IPC replies.
pub fn handoff_with_pipes(
    server: OwnedHandle,
    reference: OwnedHandle,
    signal: OwnedHandle,
    output: OwnedHandle,
    input: OwnedHandle,
) -> Result<Pty> {
    let (conpty, watcher) = pack_handoff(
        server.into_raw_handle(),
        reference.into_raw_handle(),
        signal.into_raw_handle(),
    )?;
    // SAFETY: consume the caller's two owned synchronous pipe endpoints once.
    let (conout, conin) = unsafe {
        (
            miow::pipe::AnonRead::from_raw_handle(output.into_raw_handle()),
            miow::pipe::AnonWrite::from_raw_handle(input.into_raw_handle()),
        )
    };
    let (conpty, conout, conin, _) = start_pipes(conpty, conout, conin, false)?;
    Ok(Pty::new(conpty, conout, conin, watcher, false, None))
}

fn pack_handoff(
    server: HANDLE,
    reference: HANDLE,
    signal: HANDLE,
) -> Result<(Conpty, ChildExitWatcher)> {
    type PackFn = unsafe extern "system" fn(HANDLE, HANDLE, HANDLE, *mut HPCON) -> HRESULT;
    type ReleaseFn = unsafe extern "system" fn(HPCON) -> HRESULT;
    let close_all = |error: Error| {
        unsafe {
            for handle in [server, reference, signal] {
                CloseHandle(handle);
            }
        }
        error
    };
    let api = ConptyApi::load_conpty()
        .ok_or_else(|| close_all(Error::other("conpty.dll is not loaded; a handoff needs it")))?;
    let (pack, release) = unsafe {
        let hmodule = GetModuleHandleW(w!("conpty.dll"));
        let pack = GetProcAddress(hmodule, s!("ConptyPackPseudoConsole"))
            .ok_or_else(|| close_all(Error::other("conpty.dll has no ConptyPackPseudoConsole")))?;
        let release =
            GetProcAddress(hmodule, s!("ConptyReleasePseudoConsole")).ok_or_else(|| {
                close_all(Error::other("conpty.dll has no ConptyReleasePseudoConsole"))
            })?;
        (
            mem::transmute::<unsafe extern "system" fn() -> isize, PackFn>(pack),
            mem::transmute::<unsafe extern "system" fn() -> isize, ReleaseFn>(release),
        )
    };
    let mut pty_handle: HPCON = 0;
    let result = unsafe { pack(server, reference, signal, &mut pty_handle) };
    if result != S_OK {
        return Err(close_all(Error::other(format!(
            "ConptyPackPseudoConsole failed: {result:#x}"
        ))));
    }
    // The pseudoconsole owns the three from here.
    let conpty = Conpty {
        handle: pty_handle,
        api,
        resizing: std::sync::Arc::new(std::sync::Mutex::new(true)),
    };
    let mut watched: HANDLE = ptr::null_mut();
    let copied = unsafe {
        let process = GetCurrentProcess();
        DuplicateHandle(process, server, process, &mut watched, 0, 0, DUPLICATE_SAME_ACCESS)
    };
    if copied == 0 {
        return Err(Error::last_os_error());
    }
    let child_watcher =
        ChildExitWatcher::owning(unsafe { OwnedHandle::from_raw_handle(watched as _) })?;
    let result = unsafe { release(conpty.handle) };
    if result != S_OK {
        return Err(Error::other(format!("ConptyReleasePseudoConsole failed: {result:#x}")));
    }
    Ok((conpty, child_watcher))
}

impl OnResize for Conpty {
    fn on_resize(&mut self, window_size: WindowSize) {
        if let Err(error) = self.resize_checked(window_size) {
            log::debug!("{error}");
        }
    }

    fn resize_checked(&mut self, window_size: WindowSize) -> Result<()> {
        // SAFETY: The event loop exclusively owns this live pseudoconsole.
        let result = unsafe { (self.api.resize)(self.handle, window_size.into()) };
        if result != S_OK {
            return Err(Error::other(format!("resizing pseudoconsole: {result:#x}")));
        }
        Ok(())
    }
}

impl From<WindowSize> for COORD {
    fn from(window_size: WindowSize) -> Self {
        let lines = window_size.num_lines;
        let columns = window_size.num_cols;
        COORD { X: columns as i16, Y: lines as i16 }
    }
}
