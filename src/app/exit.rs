use std::time::Duration;

use gpui::{App, Global};

use crate::term::{stop_all, wait_all};

struct Exiting;
impl Global for Exiting {}

pub(super) fn observe(cx: &App) {
    cx.on_app_quit(|cx| {
        let workers = stop_all();
        cx.background_executor().spawn(async move {
            if !wait_all(&workers, Duration::from_millis(150)) {
                log::warn!("app: system quit deadline reached with terminals still closing");
            }
        })
    })
    .detach();
}

pub(crate) fn exit(restart: bool, cx: &mut App) {
    if cx.has_global::<Exiting>() {
        return;
    }
    cx.set_global(Exiting);
    cx.spawn(async move |cx| {
        loop {
            let workers = stop_all();
            if workers.is_empty() {
                break;
            }
            cx.background_executor()
                .spawn(async move {
                    while !wait_all(&workers, Duration::from_secs(3)) {
                        log::warn!("app: waiting for terminal resources to be released");
                    }
                })
                .await;
        }
        cx.update(|cx| {
            if restart {
                cx.restart();
            } else {
                cx.quit();
            }
        });
    })
    .detach();
}
