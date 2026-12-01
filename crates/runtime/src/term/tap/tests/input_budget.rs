use std::borrow::Cow;
use std::sync::Barrier;
use std::thread;

use alacritty_terminal::{
    event::VoidListener,
    event_loop::EventLoop,
    sync::FairMutex,
    term::{Config, Term, test::TermSize},
};

use super::*;

impl EventedPty for Chunks {
    fn next_child_event(&mut self) -> Option<ChildEvent> {
        None
    }
}

impl OnResize for Chunks {
    fn on_resize(&mut self, _: WindowSize) {}
}

#[test]
fn concurrent_input_shares_one_budget_until_consumed_or_canceled() {
    const LIMIT: usize = 64 * 1024;
    const CHUNK: usize = 8192;
    const WRITERS: usize = 12;

    let term = Term::new(Config::default(), &TermSize::new(12, 4), VoidListener);
    let pty = Chunks::tapped([]);
    let worker = EventLoop::new(
        Arc::new(FairMutex::new(term)),
        VoidListener,
        pty,
        true,
        false,
    )
    .expect("create paused PTY");
    let start = Barrier::new(WRITERS);
    let accepted = thread::scope(|scope| {
        let mut writers = Vec::new();
        for _ in 0..WRITERS {
            let channel = worker.channel();
            let start = &start;
            writers.push(scope.spawn(move || {
                start.wait();
                match channel.send_bounded_input(Cow::Owned(vec![0; CHUNK]), LIMIT) {
                    Ok(()) => 1,
                    Err(error) if error.kind() == io::ErrorKind::WouldBlock => 0,
                    Err(error) => panic!("queue input: {error}"),
                }
            }));
        }
        writers
            .into_iter()
            .map(|w| w.join().unwrap())
            .sum::<usize>()
    });
    assert_eq!(accepted * CHUNK, LIMIT);

    let channel = worker.channel();
    drop(worker);
    // With no receiver, a full-size reservation now succeeds and reaches the send error.
    let rejected = channel
        .send_bounded_input(Cow::Owned(vec![0; LIMIT]), LIMIT)
        .unwrap_err();
    use alacritty_terminal::event_loop::EventLoopSendError;
    assert!(matches!(
        rejected
            .get_ref()
            .and_then(|error| error.downcast_ref::<EventLoopSendError>()),
        Some(EventLoopSendError::Send(_))
    ));
}
