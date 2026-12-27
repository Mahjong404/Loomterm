//! Isolated data roots have no registry installation. Bind the bundled
//! marshal factory only inside each participant's COM apartment.
use super::*;
use std::{os::windows::ffi::OsStrExt, path::Path};
use windows_sys::Win32::System::{
    Com::{CLSCTX_INPROC_SERVER, CoRegisterPSClsid, REGCLS_MULTIPLEUSE},
    LibraryLoader::{
        GetProcAddress, LOAD_LIBRARY_SEARCH_DLL_LOAD_DIR, LOAD_LIBRARY_SEARCH_SYSTEM32,
        LoadLibraryExW,
    },
};

// MIDL proxy DLLs expose IPSFactoryBuffer, not an application class factory.
const IID_IPS_FACTORY_BUFFER: GUID = GUID::from_u128(0xd5f569d0_593b_101a_b569_08002b2dbf7a);
const PROXY: GUID = GUID::from_u128(0x3171de52_6efa_4aef_8a9f_d02bd67e7a4f);
type DllGetClassObject =
    unsafe extern "system" fn(*const GUID, *const GUID, *mut *mut c_void) -> HRESULT;

pub(super) struct Proxy(u32);
impl Proxy {
    pub fn install(dll: &Path) -> anyhow::Result<Self> {
        ensure!(dll.is_absolute(), "proxy path must be absolute");
        let path: Vec<_> = dll.as_os_str().encode_wide().chain([0]).collect();
        // SAFETY: the absolute bundled DLL path is terminated and DllGetClassObject
        // uses the COM ABI. Pin the DLL until process exit because COM caches
        // proxy vtables beyond the lifetime of individual interface references.
        unsafe {
            let module = LoadLibraryExW(
                path.as_ptr(),
                ptr::null_mut(),
                LOAD_LIBRARY_SEARCH_DLL_LOAD_DIR | LOAD_LIBRARY_SEARCH_SYSTEM32,
            );
            ensure!(
                !module.is_null(),
                "load bundled OpenConsoleProxy: {}",
                std::io::Error::last_os_error()
            );
            let entry = GetProcAddress(module, c"DllGetClassObject".as_ptr().cast())
                .context("proxy factory export")?;
            let get: DllGetClassObject = std::mem::transmute(entry);
            let mut factory = ptr::null_mut();
            let hr = get(&PROXY, &IID_IPS_FACTORY_BUFFER, &mut factory);
            ensure!(hr >= 0, "proxy factory: {hr:#x}");
            let mut cookie = 0;
            let hr = CoRegisterClassObject(
                &PROXY,
                factory,
                CLSCTX_INPROC_SERVER,
                REGCLS_MULTIPLEUSE as u32,
                &mut cookie,
            );
            ((**factory.cast::<*const IUnknown_Vtbl>()).Release)(factory);
            ensure!(hr >= 0, "register proxy factory: {hr:#x}");
            let proxy = Self(cookie);
            let hr = CoRegisterPSClsid(&IID_ITERMINALHANDOFF3, &PROXY);
            ensure!(hr >= 0, "bind Handoff proxy: {hr:#x}");
            Ok(proxy)
        }
    }
}

impl Drop for Proxy {
    fn drop(&mut self) {
        // SAFETY: the apartment is still initialized and owns this cookie.
        unsafe {
            CoRevokeClassObject(self.0);
        }
    }
}
