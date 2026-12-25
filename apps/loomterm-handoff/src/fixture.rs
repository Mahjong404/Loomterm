//! Test-only in-memory activation. No production CLSID or registry changes.
//! The integration child stands in for an OpenConsole process, retaining
//! the returned pipe ends until the parent confirms terminal output.
use super::*;
use windows_sys::Win32::System::{
    Com::{CoCreateGuid, CoGetClassObject},
    Threading::{OpenProcess, PROCESS_QUERY_LIMITED_INFORMATION, PROCESS_SYNCHRONIZE},
};

pub fn exercise() -> anyhow::Result<(OwnedHandle, OwnedHandle)> {
    ensure!(
        std::env::var_os("LOOMTERM_ROOT").is_some(),
        "test requires an isolated root"
    );
    let mut class = GUID::default();
    // SAFETY: the output is a writable GUID.
    ensure!(
        unsafe { CoCreateGuid(&mut class) } == S_OK,
        "create test CLSID"
    );
    registered(&class, || {
        let (reference, signal) = std::io::pipe()?;
        let mut factory = ptr::null_mut();
        let mut object = ptr::null_mut();
        let mut input = ptr::null_mut();
        let mut output = ptr::null_mut();
        let startup = StartupInfo {
            title: ptr::null(),
            icon_path: ptr::null(),
            icon_index: 0,
            place: [0; 8],
            show_window: 0,
        };
        // SAFETY: use a real owned handle to this fixture process, never
        // pseudo-handles. Both the process and pipe ends outlive Establish.
        let raw = unsafe {
            OpenProcess(
                PROCESS_QUERY_LIMITED_INFORMATION | PROCESS_SYNCHRONIZE,
                0,
                std::process::id(),
            )
        };
        ensure!(!raw.is_null(), "open fixture");
        // SAFETY: OpenProcess returned an owned handle.
        let _host = unsafe { OwnedHandle::from_raw_handle(raw) };
        // SAFETY: same-apartment class lookup and invocation of the exact
        // interface registered above. Each successful reference is released.
        unsafe {
            let hr = CoGetClassObject(
                &class,
                CLSCTX_LOCAL_SERVER,
                ptr::null(),
                &IID_ICLASSFACTORY,
                &mut factory,
            );
            ensure!(hr >= 0, "test COM lookup: {hr:#x}");
            let methods = &**factory.cast::<*const FactoryVtbl>();
            let hr = (methods.create)(
                factory,
                ptr::null_mut(),
                &IID_ITERMINALHANDOFF3,
                &mut object,
            );
            (methods.unknown.Release)(factory);
            ensure!(hr >= 0, "test COM activation: {hr:#x}");
            let methods = &**object.cast::<*const HandoffVtbl>();
            let hr = (methods.establish)(
                object,
                &mut input,
                &mut output,
                signal.as_raw_handle(),
                reference.as_raw_handle(),
                raw,
                raw,
                &startup,
            );
            (methods.unknown.Release)(object);
            if hr != S_OK {
                ensure!(
                    input.is_null() && output.is_null(),
                    "leaked rejected handles"
                );
                anyhow::bail!("test admission failed: {hr:#x}");
            }
            ensure!(
                !input.is_null() && !output.is_null(),
                "missing admitted handles"
            );
            Ok((
                OwnedHandle::from_raw_handle(input),
                OwnedHandle::from_raw_handle(output),
            ))
        }
    })
}
