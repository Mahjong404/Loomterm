//! OS shutdown notifications never run provider code inside a signal or
//! window callback. The service polls requested(), settles and calls complete().
pub use native::Shutdown;
#[cfg(windows)]
mod tray;

#[cfg(unix)]
mod native {
    use signal_hook::{
        SigId,
        consts::{SIGHUP, SIGTERM},
        flag, low_level,
    };
    use std::{
        io,
        sync::{
            Arc,
            atomic::{AtomicBool, Ordering},
        },
    };

    pub struct Shutdown {
        requested: Arc<AtomicBool>,
        handlers: Vec<SigId>,
    }

    impl Shutdown {
        pub fn for_root(_: &std::path::Path) -> io::Result<Self> {
            Self::install()
        }
        pub fn sync_tray(&self, _: bool, _: usize, _: Option<u32>) {}
        pub fn tray_visible(&self) -> bool {
            false
        }

        pub fn install() -> io::Result<Self> {
            let mut monitor = Self {
                requested: Arc::default(),
                handlers: Vec::new(),
            };
            for signal in [SIGTERM, SIGHUP] {
                monitor
                    .handlers
                    .push(flag::register(signal, monitor.requested.clone())?);
            }
            Ok(monitor)
        }

        pub fn requested(&self) -> bool {
            self.requested.load(Ordering::Acquire)
        }

        pub fn complete(&self) {
            // No synchronous reply to the sender of a Unix signal.
        }
    }

    impl Drop for Shutdown {
        fn drop(&mut self) {
            for id in self.handlers.drain(..) {
                low_level::unregister(id);
            }
        }
    }

    #[test]
    fn observes_both_shutdown_signals_in_a_private_child() {
        const KEY: &str = "LOOM_TEST_SELF_SIGNAL";
        if let Ok(value) = std::env::var(KEY) {
            let monitor = Shutdown::install().unwrap();
            assert!(!monitor.requested());
            low_level::raise(match value.as_str() {
                "term" => SIGTERM,
                "hup" => SIGHUP,
                _ => panic!("bad test signal"),
            })
            .unwrap();
            assert!(monitor.requested());
            monitor.complete();
            return;
        }
        for value in ["term", "hup"] {
            assert!(
                std::process::Command::new(std::env::current_exe().unwrap())
                    .args([
                        "--exact",
                        "shutdown::native::observes_both_shutdown_signals_in_a_private_child"
                    ])
                    .env(KEY, value)
                    .status()
                    .unwrap()
                    .success()
            );
        }
    }
}

#[cfg(windows)]
mod native {
    use super::tray;
    use std::{
        cell::OnceCell,
        io,
        ptr::null_mut,
        sync::{
            Arc,
            atomic::{AtomicBool, Ordering},
            mpsc,
        },
        thread::{self, JoinHandle},
        time::Duration,
    };
    use windows_sys::{
        Win32::{
            Foundation::{HWND, LPARAM, LRESULT, WPARAM},
            System::{LibraryLoader::GetModuleHandleW, Threading::SetProcessShutdownParameters},
            UI::WindowsAndMessaging::{
                CreateWindowExW, DefWindowProcW, DestroyWindow, DispatchMessageW, GetMessageW, MSG,
                PostMessageW, RegisterClassW, UnregisterClassW, WM_APP, WM_ENDSESSION,
                WM_QUERYENDSESSION, WNDCLASSW, WS_OVERLAPPED,
            },
        },
        core::w,
    };

    const STOP: u32 = WM_APP + 1;
    const BUDGET: Duration = Duration::from_secs(4);
    pub struct Shutdown {
        hwnd: usize,
        tray: Arc<tray::Tray>,
        requested: Arc<AtomicBool>,
        done: mpsc::SyncSender<()>,
        pump: Option<JoinHandle<()>>,
    }

    struct Signal {
        tray: Arc<tray::Tray>,
        requested: Arc<AtomicBool>,
        done: mpsc::Receiver<()>,
    }

    thread_local! {
        static SIGNAL: OnceCell<Signal> = const { OnceCell::new() };
    }

    impl Shutdown {
        pub fn install() -> io::Result<Self> {
            Self::for_root(&crate::resolve_root(None).map_err(io::Error::other)?)
        }
        pub fn for_root(root: &std::path::Path) -> io::Result<Self> {
            let requested = Arc::default();
            let tray = Arc::new(tray::Tray::new(root));
            let (done, settled) = mpsc::sync_channel(1);
            let state = Signal {
                tray: tray.clone(),
                requested: Arc::clone(&requested),
                done: settled,
            };
            let (ready, opened) = mpsc::sync_channel(1);
            let pump = thread::Builder::new()
                .name("shutdown-window".into())
                .spawn(move || {
                    SIGNAL.with(|local| {
                        let _ = local.set(state);
                    });
                    if let Err(error) = window(&ready) {
                        let _ = ready.send(Err(error));
                    }
                })?;
            let hwnd = match opened
                .recv()
                .unwrap_or_else(|_| Err(io::Error::other("shutdown window failed")))
            {
                Ok(hwnd) => hwnd,
                Err(error) => {
                    let _ = pump.join();
                    return Err(error);
                }
            };
            Ok(Self {
                hwnd,
                tray,
                requested,
                done,
                pump: Some(pump),
            })
        }

        pub fn sync_tray(&self, enabled: bool, count: usize, desktop: Option<u32>) {
            self.tray.update(self.hwnd as HWND, enabled, count, desktop);
        }

        pub fn tray_visible(&self) -> bool {
            self.tray.visible()
        }

        pub fn requested(&self) -> bool {
            self.requested.load(Ordering::Acquire)
        }

        pub fn complete(&self) {
            let _ = self.done.try_send(());
        }
    }

    impl Drop for Shutdown {
        fn drop(&mut self) {
            self.complete();
            // SAFETY: the pump owns the HWND until it observes this private message.
            unsafe {
                PostMessageW(self.hwnd as HWND, STOP, 0, 0);
            }
            if let Some(pump) = self.pump.take() {
                let _ = pump.join();
            }
        }
    }

    fn window(ready: &mpsc::SyncSender<io::Result<usize>>) -> io::Result<()> {
        // SAFETY: class strings are static and the window, class and pump
        // all belong to this thread. A NULL parent receives session broadcasts.
        unsafe {
            let class = WNDCLASSW {
                hInstance: GetModuleHandleW(std::ptr::null()),
                lpszClassName: w!("LoomtermServiceShutdown"),
                lpfnWndProc: Some(on_message),
                ..Default::default()
            };
            if RegisterClassW(&class) == 0 {
                return Err(io::Error::last_os_error());
            }
            let hwnd = CreateWindowExW(
                0,
                class.lpszClassName,
                w!(""),
                WS_OVERLAPPED,
                0,
                0,
                0,
                0,
                null_mut(),
                null_mut(),
                class.hInstance,
                std::ptr::null(),
            );
            let result = if hwnd.is_null() || SetProcessShutdownParameters(0x100, 0) == 0 {
                Err(io::Error::last_os_error())
            } else {
                if ready.send(Ok(hwnd as usize)).is_ok() {
                    let mut message = MSG::default();
                    while GetMessageW(&mut message, null_mut(), 0, 0) > 0 {
                        if message.message == STOP {
                            break;
                        }
                        DispatchMessageW(&message);
                    }
                }
                Ok(())
            };
            if !hwnd.is_null() {
                SIGNAL.with(|local| {
                    if let Some(state) = local.get() {
                        state.tray.remove(hwnd);
                    }
                });
                DestroyWindow(hwnd);
            }
            UnregisterClassW(class.lpszClassName, class.hInstance);
            result
        }
    }

    unsafe extern "system" fn on_message(
        hwnd: HWND,
        message: u32,
        w: WPARAM,
        l: LPARAM,
    ) -> LRESULT {
        if SIGNAL.with(|local| {
            local
                .get()
                .is_some_and(|state| state.tray.handle(hwnd, message, l, &state.requested))
        }) {
            return 0;
        }
        match message {
            // Another app may veto the query. Do not kill live work until
            // Windows commits. No synchronous wait on cancelled shutdown.
            WM_QUERYENDSESSION => 1,
            WM_ENDSESSION => {
                if w != 0 {
                    SIGNAL.with(|local| {
                        if let Some(state) = local.get()
                            && !state.requested.swap(true, Ordering::AcqRel)
                        {
                            let _ = state.done.recv_timeout(BUDGET);
                        }
                    });
                }
                0
            }
            // This is not a visible, user-closeable window.
            windows_sys::Win32::UI::WindowsAndMessaging::WM_CLOSE => 0,
            // SAFETY: forward the parameters supplied by User32.
            _ => unsafe { DefWindowProcW(hwnd, message, w, l) },
        }
    }

    #[test]
    fn hidden_window_only_waits_for_committed_end_session() {
        use std::time::Instant;
        use windows_sys::Win32::UI::WindowsAndMessaging::{
            GetParent, IsWindowVisible, SendMessageW,
        };
        let monitor = Shutdown::install().unwrap();
        let handle = monitor.hwnd;
        // SAFETY: send to this test's own hidden window only. Never broadcast.
        unsafe {
            let hwnd = handle as HWND;
            assert!(GetParent(hwnd).is_null());
            assert_eq!(IsWindowVisible(hwnd), 0);
            assert_eq!(SendMessageW(hwnd, WM_QUERYENDSESSION, 0, 0), 1);
            SendMessageW(hwnd, WM_ENDSESSION, 0, 0);
        }
        assert!(!monitor.requested());
        let sender = thread::spawn(move || {
            // SAFETY: the test joins before destroying its own window.
            unsafe { SendMessageW(handle as HWND, WM_ENDSESSION, 1, 0) }
        });
        let start = Instant::now();
        while !monitor.requested() {
            assert!(start.elapsed() < BUDGET);
            thread::sleep(Duration::from_millis(5));
        }
        assert!(!sender.is_finished());
        monitor.complete();
        assert_eq!(sender.join().unwrap(), 0);
        assert!(start.elapsed() < BUDGET);
    }
}
