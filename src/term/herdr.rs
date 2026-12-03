use gpui::{Context, Task};
use loomterm_runtime::term::herdr::{CHECK, Follow, Scan};

use super::view::TerminalView;

/// Keeps the Embedded view's mouse/link behavior in step with Runtime Records.
pub fn follow(cx: &mut Context<TerminalView>) -> Task<()> {
    cx.spawn(async move |view, cx| {
        let Ok(mut target) = view.update(cx, |view, _| view.pty.herdr_target()) else {
            return;
        };
        let mut follow = Follow::default();
        loop {
            cx.background_executor().timer(CHECK).await;
            let (next, next_target, update) = cx
                .background_executor()
                .spawn(async move {
                    let update = follow.poll(&target, &Scan::capture());
                    (follow, target, update)
                })
                .await;
            follow = next;
            let Some((active, change)) = update else {
                return;
            };
            if view
                .update(cx, |view, cx| {
                    view.herdr = active;
                    if let Some(change) = change {
                        view.metadata_changed(change, cx);
                    }
                })
                .is_err()
            {
                return;
            }
            target = next_target;
        }
    })
}
