//! Test-only in-memory activation. No production CLSID or registry changes.
//! The integration child stands in for an OpenConsole process, retaining
//! the returned pipe ends until the parent confirms terminal output.
use super::*;
use windows_sys::Win32::Foundation::{SysAllocString, SysFreeString};
use windows_sys::Win32::System::{
    Com::CoGetClassObject,
    Threading::{OpenProcess, PROCESS_QUERY_LIMITED_INFORMATION, PROCESS_SYNCHRONIZE},
};

pub fn exercise() -> anyhow::Result<(OwnedHandle, OwnedHandle)> {
    ensure!(
        std::env::var_os("LOOMTERM_ROOT").is_some(),
        "test requires an isolated root"
    );
    let class = activation_class()?;
    registered(&[class], || invoke(&class, false))
}

pub fn exercise_remote(install: &std::path::Path) -> anyhow::Result<(OwnedHandle, OwnedHandle)> {
    ensure!(
        std::env::var_os("LOOMTERM_ROOT").is_some(),
        "test root required"
    );
    let class = activation_class()?;
    // SAFETY: all interface references and registrations are released on
    // this thread before uninitializing its COM apartment.
    let hr = unsafe { CoInitializeEx(ptr::null(), COINIT_MULTITHREADED as u32) };
    ensure!(hr >= 0, "initialize test apartment: {hr:#x}");
    let result = proxy::Proxy::install(&install.join("OpenConsoleProxy.dll"))
        .and_then(|_proxy| invoke(&class, true));
    unsafe {
        CoUninitialize();
    }
    result
}

fn invoke(class: &GUID, wait_for_server: bool) -> anyhow::Result<(OwnedHandle, OwnedHandle)> {
    let (_signals, signal) = std::io::pipe()?;
    // ITerminalHandoff3 marshals reference as sh_file, signal as sh_pipe.
    let reference = std::fs::File::open(std::env::current_exe()?)?;
    let mut factory = ptr::null_mut();
    let mut object = ptr::null_mut();
    let mut input = ptr::null_mut();
    let mut output = ptr::null_mut();
    struct Title(BSTR);
    impl Drop for Title {
        fn drop(&mut self) {
            // SAFETY: sole owner of the BSTR allocated below.
            unsafe { SysFreeString(self.0) };
        }
    }
    // SAFETY: the fixture lends the BSTR through the synchronous call.
    let title = Title(unsafe { SysAllocString(windows_sys::core::w!("R4 Handoff")) });
    ensure!(!title.0.is_null(), "allocate fixture title");
    let startup = StartupInfo {
        title: title.0,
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
    let host = unsafe { OwnedHandle::from_raw_handle(raw) };
    let launcher = host.try_clone()?;
    // SAFETY: class lookup and invocation of the exact
    // interface registered above. Each successful reference is released.
    unsafe {
        let deadline = Instant::now() + Duration::from_secs(5);
        loop {
            let hr = CoGetClassObject(
                class,
                CLSCTX_LOCAL_SERVER,
                ptr::null(),
                &IID_ICLASSFACTORY,
                &mut factory,
            );
            if hr >= 0 {
                break;
            }
            ensure!(
                wait_for_server && Instant::now() < deadline,
                "test COM lookup: {hr:#x}"
            );
            thread::sleep(Duration::from_millis(25));
        }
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
            launcher.as_raw_handle(),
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
}
