//! R0 test fixture. Replace only the buffered input pump for one spawned PTY.
//! The startup DA1 exchange and reader / teardown stay on the original paths.
use std::cell::RefCell;
use std::io::Write;
use std::sync::{Arc, Mutex};

use windows_sys::Win32::System::Console::{COORD, HPCON};
use windows_sys::core::HRESULT;

use crate::event::WindowSize;

type Resize = unsafe extern "system" fn(HPCON, COORD) -> HRESULT;
type Hook = Box<dyn FnOnce(&mut dyn Write, &dyn Fn(WindowSize) -> HRESULT) + Send>;

thread_local! {
    static NEXT: RefCell<Option<Hook>> = const { RefCell::new(None) };
}

/// Only the next console started on this thread consumes the hook.
pub fn on_next_console(
    hook: impl FnOnce(&mut dyn Write, &dyn Fn(WindowSize) -> HRESULT) + Send + 'static,
) {
    NEXT.with(|slot| assert!(slot.replace(Some(Box::new(hook))).is_none()));
}

pub(super) struct Bound {
    hook: Hook,
    console: HPCON,
    resize: Resize,
    live: Arc<Mutex<bool>>,
}

pub(super) fn take(console: HPCON, resize: Resize, live: Arc<Mutex<bool>>) -> Option<Bound> {
    NEXT.with(|slot| slot.take()).map(|hook| Bound {
        hook,
        console,
        resize,
        live,
    })
}

impl Bound {
    pub(super) fn run(self, pipe: &mut dyn Write) {
        (self.hook)(pipe, &|size| {
            let live = self.live.lock().unwrap();
            if !*live {
                return windows_sys::Win32::Foundation::E_HANDLE;
            }
            // SAFETY: close disables resizing under this lock before dropping HPCON.
            unsafe { (self.resize)(self.console, size.into()) }
        });
    }
}
