//! Windows Terminal Handoff v3, with the pseudoconsole packed in its Daemon process.

use std::{
    ffi::c_void,
    marker::PhantomData,
    os::windows::io::{AsRawHandle, FromRawHandle, IntoRawHandle, OwnedHandle},
    panic::{AssertUnwindSafe, catch_unwind},
    ptr,
    rc::Rc,
    sync::{Arc, Mutex},
};

use alacritty_terminal::tty;
use anyhow::{Context, bail, ensure};
use windows_sys::{
    Win32::{
        Foundation::{
            CLASS_E_NOAGGREGATION, DUPLICATE_SAME_ACCESS, DuplicateHandle, E_FAIL, E_NOINTERFACE,
            HANDLE, S_OK, SysStringLen,
        },
        System::{
            Com::{
                CLSCTX_LOCAL_SERVER, COINIT_MULTITHREADED, CoInitializeEx, CoRegisterClassObject,
                CoRevokeClassObject, CoUninitialize, REGCLS_MULTIPLEUSE,
            },
            Threading::{
                GetCurrentProcess, GetProcessId, PROCESS_NAME_WIN32, QueryFullProcessImageNameW,
            },
        },
    },
    core::{BSTR, GUID, HRESULT, IID_IUnknown, IUnknown_Vtbl},
};

// Loomterm owns the class identifier. OpenConsole defines the interface identifier.
pub(crate) const CLASS: GUID = GUID::from_u128(0xc8601324_6eed_4078_81bd_8ec105a7cd3d);
const IID_ICLASSFACTORY: GUID = GUID::from_u128(0x00000001_0000_0000_c000_000000000046);
const IID_ITERMINALHANDOFF3: GUID = GUID::from_u128(0x6f23da90_15c5_4203_9db0_64e73f1b1b00);

pub(crate) struct Handoff {
    server: OwnedHandle,
    reference: OwnedHandle,
    signal: OwnedHandle,
    launcher: OwnedHandle,
    pid: u32,
    name: Option<String>,
    title: String,
}

pub(crate) struct Packed {
    // On rejection, close the unclaimed OpenConsole pipe ends before dropping the PTY.
    pub(crate) pipes: Pipes,
    pub(crate) pty: tty::Pty,
    pub(crate) launcher: OwnedHandle,
    pub(crate) pid: u32,
    pub(crate) name: Option<String>,
    pub(crate) title: String,
}

pub(crate) struct Pipes {
    input: OwnedHandle,
    output: OwnedHandle,
}

impl Handoff {
    #[cfg(test)]
    pub(crate) fn for_test(host: HANDLE, title: String) -> anyhow::Result<Self> {
        let launcher = duplicate(host)?;
        let server = duplicate(host)?;
        let (read, write) = std::io::pipe()?;
        // SAFETY: host is the handle to the test process held by the caller.
        let pid = unsafe { GetProcessId(host) };
        Ok(Self {
            server,
            reference: read.into(),
            signal: write.into(),
            launcher,
            pid,
            name: None,
            title,
        })
    }

    pub(crate) fn pack(self) -> anyhow::Result<Packed> {
        let (pty, input, output) = tty::handoff(
            self.server.into_raw_handle(),
            self.reference.into_raw_handle(),
            self.signal.into_raw_handle(),
        )
        .context("pack Terminal Handoff in Daemon")?;
        // SAFETY: tty::handoff transfers both newly created pipe ends to the caller.
        let pipes = unsafe {
            Pipes {
                input: OwnedHandle::from_raw_handle(input),
                output: OwnedHandle::from_raw_handle(output),
            }
        };
        Ok(Packed {
            pipes,
            pty,
            launcher: self.launcher,
            pid: self.pid,
            name: self.name,
            title: self.title,
        })
    }
}

#[cfg(test)]
impl Pipes {
    pub(crate) fn test_output(&self) -> std::io::Result<std::fs::File> {
        self.output.try_clone().map(std::fs::File::from)
    }
}

type Admit = dyn Fn(Handoff) -> anyhow::Result<Pipes> + Send + Sync;
static ADMIT: Mutex<Option<Arc<Admit>>> = Mutex::new(None);

/// Owns the class registration on the Daemon thread's MTA. The Daemon starts
/// the admission path before registering and keeps it available to in-flight
/// calls during teardown.
pub(crate) struct Registration {
    cookie: u32,
    _apartment: Apartment,
}

struct Apartment(PhantomData<Rc<()>>);

impl Apartment {
    fn initialize() -> anyhow::Result<Self> {
        // SAFETY: registration and uninitialization stay on this thread.
        let hr = unsafe { CoInitializeEx(ptr::null(), COINIT_MULTITHREADED as u32) };
        ensure!(hr >= 0, "initialize COM for Terminal Handoff: {hr:#x}");
        Ok(Self(PhantomData))
    }
}

impl Drop for Apartment {
    fn drop(&mut self) {
        // SAFETY: every successful CoInitializeEx, including S_FALSE, is balanced here.
        unsafe { CoUninitialize() };
    }
}

impl Registration {
    pub(crate) fn register(
        admit: impl Fn(Handoff) -> anyhow::Result<Pipes> + Send + Sync + 'static,
    ) -> anyhow::Result<Self> {
        let apartment = Apartment::initialize()?;
        replace_admission(Some(Arc::new(admit)))?;
        let mut cookie = 0;
        // SAFETY: FACTORY lives for the process and cookie is writable.
        let hr = unsafe {
            CoRegisterClassObject(
                &CLASS,
                (&raw const FACTORY).cast_mut().cast(),
                CLSCTX_LOCAL_SERVER,
                REGCLS_MULTIPLEUSE as u32,
                &mut cookie,
            )
        };
        if hr < 0 {
            replace_admission(None)?;
            bail!("register Terminal Handoff COM class: {hr:#x}");
        }
        Ok(Self {
            cookie,
            _apartment: apartment,
        })
    }
}

impl Drop for Registration {
    fn drop(&mut self) {
        // SAFETY: cookie belongs to this live apartment. Existing calls retain their admission Arc.
        let hr = unsafe { CoRevokeClassObject(self.cookie) };
        if hr < 0 {
            eprintln!("loomterm-daemon: revoke Terminal Handoff COM class: {hr:#x}");
        }
        if let Err(error) = replace_admission(None) {
            eprintln!("loomterm-daemon: release Terminal Handoff admission: {error:#}");
        }
    }
}

fn replace_admission(admit: Option<Arc<Admit>>) -> anyhow::Result<()> {
    let old = {
        let mut current = ADMIT
            .lock()
            .map_err(|_| anyhow::anyhow!("Terminal Handoff admission lock poisoned"))?;
        ensure!(
            admit.is_none() || current.is_none(),
            "Terminal Handoff already registered"
        );
        std::mem::replace(&mut *current, admit)
    };
    drop(old);
    Ok(())
}

// The following ABI mirrors the inherited ELYTerminal ITerminalHandoff3 receiver.
#[repr(C)]
struct StartupInfo {
    title: BSTR,
    icon_path: BSTR,
    icon_index: i32,
    place: [u32; 8],
    show_window: u16,
}

#[repr(C)]
struct FactoryVtbl {
    unknown: IUnknown_Vtbl,
    create: unsafe extern "system" fn(
        *mut c_void,
        *mut c_void,
        *const GUID,
        *mut *mut c_void,
    ) -> HRESULT,
    lock: unsafe extern "system" fn(*mut c_void, i32) -> HRESULT,
}

type Establish = unsafe extern "system" fn(
    *mut c_void,
    *mut HANDLE,
    *mut HANDLE,
    HANDLE,
    HANDLE,
    HANDLE,
    HANDLE,
    *const StartupInfo,
) -> HRESULT;

#[repr(C)]
struct HandoffVtbl {
    unknown: IUnknown_Vtbl,
    establish: Establish,
}

// Each COM object lives for the process. Its reference count cannot destroy it.
#[repr(C)]
struct Object<V: 'static> {
    vtable: &'static V,
}

static FACTORY: Object<FactoryVtbl> = Object {
    vtable: &FactoryVtbl {
        unknown: IUnknown_Vtbl {
            QueryInterface: factory_query,
            AddRef: kept,
            Release: kept,
        },
        create,
        lock,
    },
};

static HANDOFF: Object<HandoffVtbl> = Object {
    vtable: &HandoffVtbl {
        unknown: IUnknown_Vtbl {
            QueryInterface: handoff_query,
            AddRef: kept,
            Release: kept,
        },
        establish,
    },
};

fn same(a: &GUID, b: &GUID) -> bool {
    (a.data1, a.data2, a.data3, a.data4) == (b.data1, b.data2, b.data3, b.data4)
}

unsafe fn answer<V>(
    object: &'static Object<V>,
    interface: GUID,
    iid: *const GUID,
    out: *mut *mut c_void,
) -> HRESULT {
    if out.is_null() || iid.is_null() {
        return E_FAIL;
    }
    // SAFETY: COM's input and output pointers are live for the call.
    unsafe {
        *out = ptr::null_mut();
        if same(&IID_IUnknown, &*iid) || same(&interface, &*iid) {
            *out = (object as *const Object<V>).cast_mut().cast();
            S_OK
        } else {
            E_NOINTERFACE
        }
    }
}

unsafe extern "system" fn kept(_: *mut c_void) -> u32 {
    1
}

unsafe extern "system" fn factory_query(
    _: *mut c_void,
    iid: *const GUID,
    out: *mut *mut c_void,
) -> HRESULT {
    // SAFETY: COM supplies the pointers for QueryInterface.
    unsafe { answer(&FACTORY, IID_ICLASSFACTORY, iid, out) }
}

unsafe extern "system" fn handoff_query(
    _: *mut c_void,
    iid: *const GUID,
    out: *mut *mut c_void,
) -> HRESULT {
    // SAFETY: COM supplies the pointers for QueryInterface.
    unsafe { answer(&HANDOFF, IID_ITERMINALHANDOFF3, iid, out) }
}

unsafe extern "system" fn create(
    _: *mut c_void,
    outer: *mut c_void,
    iid: *const GUID,
    out: *mut *mut c_void,
) -> HRESULT {
    if !outer.is_null() {
        if !out.is_null() {
            // SAFETY: COM supplies a writable output pointer after the null check.
            unsafe { *out = ptr::null_mut() };
        }
        return CLASS_E_NOAGGREGATION;
    }
    // SAFETY: COM supplies the pointers for CreateInstance.
    unsafe { handoff_query(ptr::null_mut(), iid, out) }
}

unsafe extern "system" fn lock(_: *mut c_void, _: i32) -> HRESULT {
    S_OK
}

#[allow(clippy::too_many_arguments)]
unsafe extern "system" fn establish(
    _: *mut c_void,
    input: *mut HANDLE,
    output: *mut HANDLE,
    signal: HANDLE,
    reference: HANDLE,
    server: HANDLE,
    launcher: HANDLE,
    startup: *const StartupInfo,
) -> HRESULT {
    if input.is_null() || output.is_null() || startup.is_null() {
        return E_FAIL;
    }
    // SAFETY: these are writable out parameters. COM receives null handles on failure.
    unsafe {
        *input = ptr::null_mut();
        *output = ptr::null_mut();
    }
    let accepted = catch_unwind(AssertUnwindSafe(|| {
        let admit = ADMIT
            .lock()
            .map_err(|_| anyhow::anyhow!("Terminal Handoff admission lock poisoned"))?
            .clone()
            .context("Daemon is not accepting Terminal Handoffs")?;
        // SAFETY: the handles and the startup BSTR are live for this COM call.
        let handoff = unsafe { receive(signal, reference, server, launcher, &*startup) }?;
        admit(handoff)
    }));
    match accepted {
        Ok(Ok(pipes)) => {
            // SAFETY: COM takes ownership of the two returned handles on success.
            unsafe {
                *input = pipes.input.into_raw_handle();
                *output = pipes.output.into_raw_handle();
            }
            S_OK
        }
        Ok(Err(error)) => {
            eprintln!("loomterm-daemon: Terminal Handoff rejected: {error:#}");
            E_FAIL
        }
        Err(_) => E_FAIL,
    }
}

unsafe fn receive(
    signal: HANDLE,
    reference: HANDLE,
    server: HANDLE,
    launcher: HANDLE,
    startup: &StartupInfo,
) -> anyhow::Result<Handoff> {
    let launcher = duplicate(launcher).context("duplicate Terminal Handoff launcher")?;
    // SAFETY: launcher is an owned copy of the COM process handle.
    let pid = unsafe { GetProcessId(launcher.as_raw_handle()) };
    ensure!(
        pid != 0,
        "query Terminal Handoff launcher PID: {}",
        std::io::Error::last_os_error()
    );
    let name = image(&launcher);
    let title = if startup.title.is_null() {
        String::new()
    } else {
        // SAFETY: COM's BSTR length and content remain valid until the call returns.
        let title = unsafe {
            std::slice::from_raw_parts(startup.title, SysStringLen(startup.title) as usize)
        };
        String::from_utf16_lossy(&title[..title.len().min(4096)])
    };
    let server = duplicate(server).context("duplicate Terminal Handoff server")?;
    let reference = duplicate(reference).context("duplicate Terminal Handoff reference")?;
    let signal = duplicate(signal).context("duplicate Terminal Handoff signal")?;
    Ok(Handoff {
        server,
        reference,
        signal,
        launcher,
        pid,
        name,
        title,
    })
}

fn duplicate(handle: HANDLE) -> anyhow::Result<OwnedHandle> {
    let mut copy = ptr::null_mut();
    // SAFETY: COM lends handle for the callback and DuplicateHandle returns a new handle.
    let duplicated = unsafe {
        let process = GetCurrentProcess();
        DuplicateHandle(
            process,
            handle,
            process,
            &mut copy,
            0,
            0,
            DUPLICATE_SAME_ACCESS,
        )
    };
    if duplicated == 0 {
        return Err(std::io::Error::last_os_error().into());
    }
    // SAFETY: copy is the noninheritable duplicate on success.
    Ok(unsafe { OwnedHandle::from_raw_handle(copy) })
}

fn image(process: &OwnedHandle) -> Option<String> {
    let mut path = [0u16; 1024];
    let mut length = path.len() as u32;
    // SAFETY: the handle and path buffer are live for the call.
    let named = unsafe {
        QueryFullProcessImageNameW(
            process.as_raw_handle(),
            PROCESS_NAME_WIN32,
            path.as_mut_ptr(),
            &mut length,
        )
    };
    (named != 0).then(|| String::from_utf16_lossy(&path[..length as usize]))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn registers_revokes_and_rejects_without_returning_handles() {
        let register = || Registration::register(|_| bail!("no registry in this test"));
        let first = register().expect("register the local class factory");
        assert!(
            register().is_err(),
            "a second active registration succeeded"
        );

        let startup = StartupInfo {
            title: ptr::null(),
            icon_path: ptr::null(),
            icon_index: 0,
            place: [0; 8],
            show_window: 0,
        };
        let mut input = std::ptr::dangling_mut::<c_void>();
        let mut output = input;
        // SAFETY: all pointer arguments refer to live storage. The null handle tests rejection.
        let result = unsafe {
            establish(
                ptr::null_mut(),
                &mut input,
                &mut output,
                ptr::null_mut(),
                ptr::null_mut(),
                ptr::null_mut(),
                ptr::null_mut(),
                &startup,
            )
        };
        assert_eq!(result, E_FAIL);
        assert!(input.is_null() && output.is_null());

        drop(first);
        assert!(ADMIT.lock().unwrap().is_none());
        let _next = register().expect("reregister after revocation");
    }
}
