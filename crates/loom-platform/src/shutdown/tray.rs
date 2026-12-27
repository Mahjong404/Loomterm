//! Service owns all Shell resources on the shutdown window thread. The
//! provider only updates atomic state and posts an edge on policy changes.
use std::{
    path::{Path, PathBuf},
    ptr::{null, null_mut},
    sync::atomic::{AtomicBool, AtomicU32, AtomicUsize, Ordering},
};
use windows_sys::{
    Win32::{
        Foundation::{HWND, LPARAM, POINT},
        UI::{
            Shell::{
                NIF_ICON, NIF_MESSAGE, NIF_TIP, NIM_ADD, NIM_DELETE, NOTIFYICONDATAW,
                Shell_NotifyIconW,
            },
            WindowsAndMessaging::*,
        },
    },
    core::w,
};

const UPDATE: u32 = WM_APP + 2;
const CLICK: u32 = WM_APP + 3;
const OPEN: usize = 1;
const EXIT: usize = 2;

pub(super) struct Tray {
    root: PathBuf,
    enabled: AtomicBool,
    visible: AtomicBool,
    count: AtomicUsize,
    desktop: AtomicU32,
    restart: u32,
}

impl Tray {
    pub fn new(root: &Path) -> Self {
        Self {
            root: root.to_owned(),
            enabled: Default::default(),
            visible: Default::default(),
            count: Default::default(),
            desktop: Default::default(),
            // SAFETY: static, nul-terminated Explorer broadcast name.
            restart: unsafe { RegisterWindowMessageW(w!("TaskbarCreated")) },
        }
    }

    pub fn update(&self, hwnd: HWND, enabled: bool, count: usize, desktop: Option<u32>) {
        self.count.store(count, Ordering::Release);
        self.desktop
            .store(desktop.unwrap_or_default(), Ordering::Release);
        if self.enabled.swap(enabled, Ordering::AcqRel) != enabled {
            // SAFETY: the owner retains the window until the pump joins.
            if unsafe { PostMessageW(hwnd, UPDATE, 0, 0) } == 0 {
                self.enabled.store(!enabled, Ordering::Release);
            }
        }
    }

    pub fn visible(&self) -> bool {
        self.visible.load(Ordering::Acquire)
    }

    fn icon(hwnd: HWND) -> NOTIFYICONDATAW {
        NOTIFYICONDATAW {
            cbSize: size_of::<NOTIFYICONDATAW>() as u32,
            hWnd: hwnd,
            uID: 1,
            ..Default::default()
        }
    }

    pub fn remove(&self, hwnd: HWND) {
        if self.visible() {
            // SAFETY: the same (HWND,id) pair was added by this pump.
            unsafe { Shell_NotifyIconW(NIM_DELETE, &Self::icon(hwnd)) };
            self.visible.store(false, Ordering::Release);
        }
    }

    fn open(&self) {
        let pid = self.desktop.load(Ordering::Acquire);
        if let Err(err) = crate::handoff::open_desktop(&self.root, (pid != 0).then_some(pid)) {
            eprintln!("Open Loomterm Desktop: {err}");
        }
    }

    pub fn handle(&self, hwnd: HWND, msg: u32, l: LPARAM, requested: &AtomicBool) -> bool {
        let restarted = self.restart != 0 && self.restart == msg;
        if restarted {
            self.visible.store(false, Ordering::Release);
        }
        if msg == UPDATE || restarted {
            if !self.enabled.load(Ordering::Acquire) {
                self.remove(hwnd);
            } else if !self.visible() {
                let mut icon = Self::icon(hwnd);
                icon.uFlags = NIF_MESSAGE | NIF_ICON | NIF_TIP;
                icon.uCallbackMessage = CLICK;
                icon.szTip[..9].copy_from_slice(wide("Loomterm").as_slice());
                // SAFETY: shared system icons do not need DestroyIcon.
                unsafe {
                    icon.hIcon = LoadIconW(null_mut(), IDI_APPLICATION);
                    let added = Shell_NotifyIconW(NIM_ADD, &icon) != 0;
                    self.visible.store(added, Ordering::Release);
                    if !added {
                        eprintln!("Service tray unavailable");
                    }
                }
            }
            return true;
        }
        if msg != CLICK || !self.visible() || !self.enabled.load(Ordering::Acquire) {
            return false;
        }
        match l as u32 {
            WM_LBUTTONUP => self.open(),
            WM_RBUTTONUP | WM_CONTEXTMENU => self.menu(hwnd, requested),
            _ => {}
        }
        true
    }

    fn menu(&self, hwnd: HWND, requested: &AtomicBool) {
        let count = self.count.load(Ordering::Acquire);
        let status = wide(&format!("活跃工作 / Active terminals · {count}"));
        // SAFETY: temporary menu belongs to this thread, labels are copied
        // by User32, and TrackPopupMenu returns before the menu is freed.
        unsafe {
            let menu = CreatePopupMenu();
            if menu.is_null() {
                return;
            }
            AppendMenuW(menu, MF_STRING, OPEN, w!("打开桌面 / Open Desktop"));
            AppendMenuW(menu, MF_GRAYED, 0, status.as_ptr());
            AppendMenuW(menu, MF_SEPARATOR, 0, null());
            AppendMenuW(menu, MF_STRING, EXIT, w!("完全退出 / Quit service"));
            let mut at = POINT::default();
            GetCursorPos(&mut at);
            SetForegroundWindow(hwnd);
            let choice = TrackPopupMenu(
                menu,
                TPM_RETURNCMD | TPM_RIGHTBUTTON,
                at.x,
                at.y,
                0,
                hwnd,
                null(),
            );
            DestroyMenu(menu);
            PostMessageW(hwnd, WM_NULL, 0, 0);
            match choice as usize {
                OPEN => self.open(),
                EXIT => requested.store(true, Ordering::Release),
                _ => {}
            }
        }
    }
}

fn wide(text: &str) -> Vec<u16> {
    text.encode_utf16().chain([0]).collect()
}
