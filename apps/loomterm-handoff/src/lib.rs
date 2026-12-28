//! Single-activation Windows COM relay. The interface ABI and static factory
//! follow crates/daemon/src/handoff.rs. No PTY or application outlives this call
//! here: the authenticated provider duplicates and owns the working ends.
#![cfg(windows)]
use anyhow::{Context, ensure};
use loom_protocol::Action;
use std::{
    ffi::c_void,
    os::windows::io::{AsRawHandle, FromRawHandle, IntoRawHandle, OwnedHandle},
    panic::{AssertUnwindSafe, catch_unwind},
    ptr,
    sync::{
        OnceLock,
        atomic::{AtomicBool, AtomicU32, Ordering},
    },
    thread,
    time::{Duration, Instant},
};
use windows_sys::{
    Win32::{
        Foundation::{
            CLASS_E_NOAGGREGATION, DUPLICATE_SAME_ACCESS, DuplicateHandle, E_FAIL, E_NOINTERFACE,
            HANDLE, S_OK, SysStringLen,
        },
        System::{
            Com::{
                CLSCTX_LOCAL_SERVER, COINIT_MULTITHREADED, CoInitializeEx, CoRegisterClassObject,
                CoRevokeClassObject, CoUninitialize, REGCLS_SINGLEUSE,
            },
            Threading::{GetCurrentProcess, GetProcessId},
        },
    },
    core::{BSTR, GUID, HRESULT, IID_IUnknown, IUnknown_Vtbl},
};

mod proxy;

// Distinct from the legacy daemon. Registration in the user's registry is
// solely the installer's responsibility, never the relay's.
const CLASS: GUID = GUID::from_u128(0x96ed36ed_ccaf_4317_965c_ad34641676e4);
// Windows Console delegates default-terminal activation through this stable
// system CLSID. Keep CLASS as Loomterm's private single-activation contract.
const DEFAULT_TERMINAL_CLASS: GUID = GUID::from_u128(0xc8601324_6eed_4078_81bd_8ec105a7cd3d);
const IID_ICLASSFACTORY: GUID = GUID::from_u128(0x00000001_0000_0000_c000_000000000046);
const IID_ITERMINALHANDOFF3: GUID = GUID::from_u128(0x6f23da90_15c5_4203_9db0_64e73f1b1b00);

static OBJECT_REFS: AtomicU32 = AtomicU32::new(0);
static ACTIVATED: AtomicBool = AtomicBool::new(false);
// One relay per activation. Pin the six source numbers to process exit, even
// if an IPC timeout races an in-progress admission. The numbers cannot be
// recycled into other resources while the host is still copying.
static OFFER: OnceLock<[OwnedHandle; 6]> = OnceLock::new();

pub fn run() -> anyhow::Result<()> {
    loom_platform::install::admit()?;
    let classes = if std::env::var_os("LOOMTERM_ROOT").is_none() {
        [Some(CLASS), Some(DEFAULT_TERMINAL_CLASS)]
    } else {
        [Some(activation_class()?), None]
    };
    registered(&classes.into_iter().flatten().collect::<Vec<_>>(), || {
        let start = Instant::now();
        while !ACTIVATED.load(Ordering::Acquire) {
            ensure!(
                start.elapsed() < Duration::from_secs(30),
                "COM activation expired"
            );
            thread::sleep(Duration::from_millis(25));
        }
        while OBJECT_REFS.load(Ordering::Acquire) > 0 {
            thread::sleep(Duration::from_millis(25));
        }
        Ok(())
    })
}

fn activation_class() -> anyhow::Result<GUID> {
    if std::env::var_os("LOOMTERM_ROOT").is_none() {
        return Ok(CLASS);
    }
    let root = loom_platform::resolve_root(None)?;
    let class = loom_platform::handoff::private_class_id(&root.to_string_lossy());
    Ok(GUID::from_u128(u128::from_str_radix(
        &class.replace('-', ""),
        16,
    )?))
}

fn registered<T>(classes: &[GUID], f: impl FnOnce() -> anyhow::Result<T>) -> anyhow::Result<T> {
    struct Registration(Vec<u32>);
    impl Drop for Registration {
        fn drop(&mut self) {
            // SAFETY: revoke on the registration thread. SINGLEUSE may
            // already have removed the registration at first activation.
            unsafe {
                for cookie in self.0.drain(..) {
                    if cookie != 0 {
                        CoRevokeClassObject(cookie);
                    }
                }
                CoUninitialize();
            }
        }
    }
    // SAFETY: the registration and apartment are confined to this thread.
    let hr = unsafe { CoInitializeEx(ptr::null(), COINIT_MULTITHREADED as u32) };
    ensure!(hr >= 0, "initialize Handoff COM apartment: {hr:#x}");
    let mut registration = Registration(Vec::with_capacity(classes.len()));
    let _proxy = if std::env::var_os("LOOMTERM_ROOT").is_some() {
        Some(proxy::Proxy::install(
            &std::env::current_exe()?.with_file_name("OpenConsoleProxy.dll"),
        )?)
    } else {
        None
    };
    for class in classes {
        let mut cookie = 0;
        // SAFETY: the factory is static and the cookie is writable.
        let hr = unsafe {
            CoRegisterClassObject(
                class,
                (&raw const FACTORY).cast_mut().cast(),
                CLSCTX_LOCAL_SERVER,
                REGCLS_SINGLEUSE as u32,
                &mut cookie,
            )
        };
        ensure!(hr >= 0, "register Handoff class failed: {hr:#x}");
        registration.0.push(cookie);
    }
    f()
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
            AddRef: retain,
            Release: release,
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

unsafe extern "system" fn retain(_: *mut c_void) -> u32 {
    OBJECT_REFS.fetch_add(1, Ordering::AcqRel) + 1
}
unsafe extern "system" fn release(_: *mut c_void) -> u32 {
    OBJECT_REFS.fetch_sub(1, Ordering::AcqRel) - 1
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
    unsafe {
        let result = answer(&HANDOFF, IID_ITERMINALHANDOFF3, iid, out);
        if result == S_OK {
            retain(*out);
            ACTIVATED.store(true, Ordering::Release);
        }
        result
    }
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
    // A registered single-use factory may outlive initial launch admission.
    if loom_platform::install::admit().is_err() {
        if !out.is_null() {
            // SAFETY: COM supplies a writable output slot.
            unsafe { *out = ptr::null_mut() };
        }
        return E_FAIL;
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
        // SAFETY: COM lends input handles and BSTR until this call returns.
        unsafe { relay(signal, reference, server, launcher, &*startup) }
    }));
    match accepted {
        Ok(Ok((reader, writer))) => {
            // SAFETY: COM takes ownership of these OpenConsole ends.
            unsafe {
                *input = reader.into_raw_handle();
                *output = writer.into_raw_handle();
            }
            S_OK
        }
        Ok(Err(error)) => {
            eprintln!("loomterm-handoff: {error:#}");
            E_FAIL
        }
        Err(_) => E_FAIL,
    }
}

unsafe fn relay(
    signal: HANDLE,
    reference: HANDLE,
    server: HANDLE,
    launcher: HANDLE,
    startup: &StartupInfo,
) -> anyhow::Result<(OwnedHandle, OwnedHandle)> {
    let launcher = duplicate(launcher).context("duplicate Terminal Handoff launcher")?;
    // SAFETY: launcher is an owned copy of the COM process handle.
    let pid = unsafe { GetProcessId(launcher.as_raw_handle()) };
    ensure!(
        pid != 0,
        "query Terminal Handoff launcher PID: {}",
        std::io::Error::last_os_error()
    );
    let title = if startup.title.is_null() {
        String::new()
    } else {
        // SAFETY: COM's BSTR length and content remain valid until the call returns.
        let title = unsafe {
            std::slice::from_raw_parts(startup.title, SysStringLen(startup.title) as usize)
        };
        String::from_utf16_lossy(&title[..title.len().min(4096)])
    };

    let (reader, input) = std::io::pipe()?;
    let (output, writer) = std::io::pipe()?;
    OFFER
        .set([
            duplicate(server)?,
            duplicate(reference)?,
            duplicate(signal)?,
            launcher,
            output.into(),
            input.into(),
        ])
        .map_err(|_| anyhow::anyhow!("Handoff already consumed"))?;
    let offer = OFFER.get().context("Handoff offer missing")?;
    let payload = offer
        .iter()
        .map(|handle| handle.as_raw_handle() as u64)
        .collect();
    let root = loom_platform::resolve_root(None)?;
    route(&root, Action::Handoff { payload, title })?;
    Ok((reader.into(), writer.into()))
}

fn route(root: &std::path::Path, action: Action) -> anyhow::Result<()> {
    use loom_platform::handoff::{HandoffTarget, open_desktop, route_handoff};
    loom_platform::install::admit()?;
    let probe = loom_platform::probe(root)?;
    let active = probe.as_ref().is_some_and(|p| p.active);
    let mode = match probe {
        Some(p) => p.policy.provider.mode,
        None => loom_platform::offline_policy(root)?.0.provider.mode,
    };
    let local_launch = route_handoff(active, mode) == HandoffTarget::DesktopLocal;
    if local_launch {
        open_desktop(root, None).context("launch Local Desktop")?;
        let deadline = Instant::now() + Duration::from_secs(10);
        // Only retry observation. Never resend a handle offer.
        while !loom_platform::probe(root)
            .is_ok_and(|p| p.is_some_and(|p| p.active && p.running_instance.is_some()))
        {
            ensure!(Instant::now() < deadline, "Local Desktop not ready");
            thread::sleep(Duration::from_millis(25));
        }
    }
    let admitted = loom_client::call(root, action)?;
    let pid = admitted["desktop_pid"]
        .as_u64()
        .and_then(|n| u32::try_from(n).ok());
    if (pid.is_some() || admitted["provider_mode"] == "service")
        && let Err(e) = open_desktop(root, pid)
    {
        // A successful admission must return both ends even if GUI launch fails.
        eprintln!("Desktop launch failed, Handoff retained by provider: {e}");
    }
    Ok(())
}

fn duplicate(handle: HANDLE) -> anyhow::Result<OwnedHandle> {
    ensure!(
        !handle.is_null() && handle as usize <= i32::MAX as usize,
        "invalid Handoff handle"
    );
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

#[cfg(feature = "test-relay")]
mod fixture;
#[cfg(feature = "test-relay")]
pub use fixture::{exercise, exercise_remote};
