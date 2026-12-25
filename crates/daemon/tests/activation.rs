//! R0 A14. Dedicated test executable: CoSuspendClassObjects is process-wide.
//! Use an ephemeral CLSID and only in-memory registration. No LocalServer32,
//! default Terminal, production CLSID or real Handoff activation is involved.
#![cfg(windows)]

use std::{
    env,
    ffi::c_void,
    io::Write,
    process::Command,
    ptr::{null, null_mut},
    sync::atomic::{AtomicBool, Ordering},
};
use windows_sys::{
    Win32::{
        Foundation::{CLASS_E_NOAGGREGATION, E_ACCESSDENIED, E_NOINTERFACE, E_POINTER, S_OK},
        System::Com::{
            CLSCTX_LOCAL_SERVER, COINIT_MULTITHREADED, CoGetClassObject, CoInitializeEx,
            CoRegisterClassObject, CoResumeClassObjects, CoRevokeClassObject,
            CoSuspendClassObjects, CoUninitialize, REGCLS_MULTIPLEUSE, REGCLS_SUSPENDED,
        },
    },
    core::{GUID, HRESULT, IID_IUnknown, IUnknown_Vtbl},
};

const IID_FACTORY: GUID = GUID::from_u128(0x00000001_0000_0000_c000_000000000046);
const PROBE: &str = "LOOMTERM_TEST_EPHEMERAL_CLASS";
static ADMIT: AtomicBool = AtomicBool::new(true);

#[repr(C)]
struct FactoryTable {
    unknown: IUnknown_Vtbl,
    create: unsafe extern "system" fn(
        *mut c_void,
        *mut c_void,
        *const GUID,
        *mut *mut c_void,
    ) -> HRESULT,
    lock: unsafe extern "system" fn(*mut c_void, i32) -> HRESULT,
}

#[repr(C)]
struct Factory(&'static FactoryTable);

static FACTORY: Factory = Factory(&FactoryTable {
    unknown: IUnknown_Vtbl {
        QueryInterface: query,
        AddRef: retained,
        Release: retained,
    },
    create,
    lock,
});

// The test factory is a process-lifetime singleton.
unsafe extern "system" fn retained(_: *mut c_void) -> u32 {
    1
}
unsafe extern "system" fn lock(_: *mut c_void, _: i32) -> HRESULT {
    S_OK
}

unsafe extern "system" fn query(
    this: *mut c_void,
    iid: *const GUID,
    out: *mut *mut c_void,
) -> HRESULT {
    if out.is_null() || iid.is_null() {
        return E_POINTER;
    }
    // SAFETY: COM supplies a live IID and an output slot. Only advertise
    // interfaces implemented by the static factory.
    unsafe {
        *out = null_mut();
        let id = *iid;
        if [IID_IUnknown, IID_FACTORY].iter().any(|other| {
            (id.data1, id.data2, id.data3, id.data4)
                == (other.data1, other.data2, other.data3, other.data4)
        }) {
            *out = this;
            S_OK
        } else {
            E_NOINTERFACE
        }
    }
}

unsafe extern "system" fn create(
    this: *mut c_void,
    outer: *mut c_void,
    iid: *const GUID,
    out: *mut *mut c_void,
) -> HRESULT {
    if out.is_null() {
        return E_POINTER;
    }
    // SAFETY: COM supplies an output slot even when admission fails.
    unsafe {
        *out = null_mut();
    }
    if !outer.is_null() {
        return CLASS_E_NOAGGREGATION;
    }
    if !ADMIT.load(Ordering::Acquire) {
        return E_ACCESSDENIED;
    }
    // SAFETY: the test returns the same process-lifetime singleton for IUnknown.
    unsafe { query(this, iid, out) }
}

struct Apartment;
impl Apartment {
    fn enter() -> Self {
        // SAFETY: the test thread owns this apartment until Drop.
        assert!(unsafe { CoInitializeEx(null(), COINIT_MULTITHREADED as u32) } >= 0);
        Self
    }
}
impl Drop for Apartment {
    fn drop(&mut self) {
        // SAFETY: the MTA initialization succeeded on this thread.
        unsafe {
            CoUninitialize();
        }
    }
}

struct Registration(u32);
impl Drop for Registration {
    fn drop(&mut self) {
        // SAFETY: the cookie was registered in the still-live apartment.
        unsafe {
            CoRevokeClassObject(self.0);
        }
    }
}

struct Reference(*mut c_void);
impl Drop for Reference {
    fn drop(&mut self) {
        // SAFETY: all successful interface queries return an IUnknown prefix.
        unsafe {
            ((**self.0.cast::<*const IUnknown_Vtbl>()).Release)(self.0);
        }
    }
}

impl Reference {
    fn lookup(id: GUID) -> Result<Self, HRESULT> {
        let mut raw = null_mut();
        // SAFETY: CoGetClassObject writes the requested IClassFactory reference.
        let hr =
            unsafe { CoGetClassObject(&id, CLSCTX_LOCAL_SERVER, null(), &IID_FACTORY, &mut raw) };
        if hr < 0 {
            return Err(hr);
        }
        assert!(!raw.is_null());
        Ok(Self(raw))
    }
    fn activate(&self) -> HRESULT {
        let mut instance = null_mut();
        // SAFETY: lookup returns a live IClassFactory until this handle drops.
        let hr = unsafe {
            ((**self.0.cast::<*const FactoryTable>()).create)(
                self.0,
                null_mut(),
                &IID_IUnknown,
                &mut instance,
            )
        };
        if hr >= 0 {
            assert!(!instance.is_null());
            drop(Reference(instance));
        } else {
            assert!(instance.is_null());
        }
        hr
    }
}

fn record(event: std::fmt::Arguments<'_>) {
    writeln!(std::io::stderr().lock(), "A14 COM: {event}").unwrap();
}

// A separate, fresh MTA prevents a cached local reference masking the effect
// of withdrawing the class from COM's service control manager.
#[test]
#[ignore = "child of the registration probe"]
fn fresh_lookup() {
    let _apartment = Apartment::enter();
    let id = env::var(PROBE).unwrap().parse::<u128>().unwrap();
    let result = Reference::lookup(GUID::from_u128(id));
    let hr = result.as_ref().map_or_else(|hr| *hr, |_| S_OK);
    record(format_args!("fresh CoGetClassObject={hr:#010x}"));
    assert_eq!(
        result.is_ok(),
        env::var("LOOMTERM_EXPECT_FACTORY").unwrap() == "yes"
    );
}

fn check_client(id: u128, available: bool) {
    let status = Command::new(env::current_exe().unwrap())
        .args(["--exact", "fresh_lookup", "--ignored", "--nocapture"])
        .env(PROBE, id.to_string())
        .env(
            "LOOMTERM_EXPECT_FACTORY",
            if available { "yes" } else { "no" },
        )
        .status()
        .unwrap();
    assert!(status.success());
}

#[test]
fn suspend_does_not_revoke_held_factory_references() {
    let _apartment = Apartment::enter();
    let mut bytes = [0u8; 16];
    getrandom::fill(&mut bytes).unwrap();
    let nonce = u128::from_le_bytes(bytes);
    let id = GUID::from_u128(nonce);
    let registration = register(id);
    record(format_args!("registered and resumed"));
    check_client(nonce, true);
    let held = Reference::lookup(id).unwrap();
    assert_eq!(held.activate(), S_OK);

    // SAFETY: the registration and apartment are both live.
    assert_eq!(unsafe { CoSuspendClassObjects() }, S_OK);
    record(format_args!("suspended"));
    check_client(nonce, false);
    let after = held.activate();
    assert_eq!(after, S_OK);
    ADMIT.store(false, Ordering::Release);
    let blocked = held.activate();
    assert_eq!(blocked, E_ACCESSDENIED);
    record(format_args!(
        "held factory after suspend={after:#010x}, explicit gate={blocked:#010x}"
    ));

    // An in-place resume is an observation, never the recovery mechanism.
    // SAFETY: this is still the same test process and apartment.
    let hr = unsafe { CoResumeClassObjects() };
    record(format_args!("in-place resume={hr:#010x}"));
    check_client(nonce, hr == S_OK);
    assert_eq!(held.activate(), E_ACCESSDENIED);
    drop(held);
    drop(registration);
    record(format_args!("revoked"));
    check_client(nonce, false);

    let status = Command::new(env::current_exe().unwrap())
        .args(["--exact", "recovery", "--ignored", "--nocapture"])
        .env(PROBE, nonce.to_string())
        .status()
        .unwrap();
    assert!(status.success());
    check_client(nonce, false);
}

#[test]
#[ignore = "fresh process for the rollback registration"]
fn recovery() {
    let _apartment = Apartment::enter();
    let nonce = env::var(PROBE).unwrap().parse::<u128>().unwrap();
    let id = GUID::from_u128(nonce);
    let _registration = register(id);
    record(format_args!("recovery registration in a fresh process"));
    check_client(nonce, true);
    assert_eq!(Reference::lookup(id).unwrap().activate(), S_OK);
}

fn register(id: GUID) -> Registration {
    let mut cookie = 0;
    // SAFETY: static storage spans the entire registration. This test owns
    // the only registration in this dedicated executable.
    let registered = unsafe {
        CoRegisterClassObject(
            &id,
            (&raw const FACTORY).cast_mut().cast(),
            CLSCTX_LOCAL_SERVER,
            (REGCLS_MULTIPLEUSE | REGCLS_SUSPENDED) as u32,
            &mut cookie,
        )
    };
    assert_eq!(registered, S_OK);
    let registration = Registration(cookie);
    // SAFETY: control only the test process' local registrations.
    assert_eq!(unsafe { CoResumeClassObjects() }, S_OK);
    registration
}
