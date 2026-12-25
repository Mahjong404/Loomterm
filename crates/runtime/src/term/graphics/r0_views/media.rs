//! R0 transport probe, limited to quiet, single-frame transmissions with
//! explicit IDs. Drive real APCs through the VT parser on a live Term. The
//! worker owns no Term or screen handles. Only the owner can publish pixels.

use std::{
    collections::HashMap,
    fs,
    sync::mpsc::{Receiver, SyncSender, sync_channel},
};

use super::*;
use crate::term::graphics::{Command, Graphics, Ids, Loading, Shared, store::Image};
use alacritty_terminal::vte::ansi::Processor;
use base64::{Engine, engine::general_purpose::STANDARD};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Ticket {
    terminal: u64,
    id: u32,
    generation: u64,
    screen: u64,
}

struct Request {
    ticket: Ticket,
    command: Command,
}

struct Decoded {
    ticket: Ticket,
    image: Image,
}

struct Pending {
    terminal: u64,
    generation: u64,
    screen: u64,
    // Limit outstanding IDs as well as buffered requests.
    latest: HashMap<u32, Ticket>,
    rejected: usize,
}

impl Pending {
    fn invalidate(&mut self) {
        self.screen += 1;
        self.latest.clear();
    }

    fn publish(&mut self, decoded: Decoded, shared: &mut Shared, pid: u32) -> bool {
        let Decoded { ticket, mut image } = decoded;
        if ticket.terminal != self.terminal
            || ticket.screen != self.screen
            || self.latest.get(&ticket.id) != Some(&ticket)
        {
            return false;
        }
        self.latest.remove(&ticket.id);
        image.id = ticket.id;
        shared
            .screen()
            .store(image, pid)
            .expect("image fits the budget");
        true
    }
}

struct Adapter {
    graphics: Graphics,
    pending: Arc<Mutex<Pending>>,
    requests: SyncSender<Request>,
}

impl Callback for Adapter {
    fn command(&mut self, raw: &[u8], cursor: Point) -> Answer {
        let mut pending = self.pending.lock().unwrap();
        // Bound even the encoded path before decoding under the parser lock.
        if raw.len() > 4096 {
            pending.rejected += 1;
            return Answer::default();
        }
        let command = Command::parse(raw).expect("well-formed fixture");
        let id = command.int(b'i');
        assert_ne!(id, 0);
        pending.latest.remove(&id);
        if command.action == b'd' || command.letter(b't').is_none() {
            return self.graphics.command(raw, cursor);
        }
        assert_eq!(command.action, b't');
        pending.generation += 1;
        let ticket = Ticket {
            terminal: pending.terminal,
            id,
            generation: pending.generation,
            screen: pending.screen,
        };
        self.graphics.lock().screen().remove(id);
        if pending.latest.len() < 2 && self.requests.try_send(Request { ticket, command }).is_ok() {
            pending.latest.insert(id, ticket);
        } else {
            pending.rejected += 1;
        }
        Answer::default()
    }

    fn changed(&mut self, event: Change) {
        self.pending.lock().unwrap().invalidate();
        self.graphics.changed(event);
    }

    fn scrolled(&mut self, region: &Range<Line>, lines: i32, oldest: Line) {
        self.graphics.scrolled(region, lines, oldest);
    }

    fn anchors(&self) -> Vec<Point> {
        self.graphics.anchors()
    }

    fn resized(&mut self, moved: &[Option<Point>], columns: usize, lines: usize) {
        self.pending.lock().unwrap().invalidate();
        self.graphics.resized(moved, columns, lines);
    }
}

struct Probe {
    pending: Arc<Mutex<Pending>>,
    started: Receiver<Ticket>,
    release: SyncSender<()>,
    results: Receiver<Decoded>,
    holds: Vec<Duration>,
    worker: thread::JoinHandle<()>,
}

impl Probe {
    fn install(pty: &mut Pty) -> Self {
        let pending = Arc::new(Mutex::new(Pending {
            terminal: 1,
            screen: 0,
            generation: 0,
            latest: HashMap::new(),
            rejected: 0,
        }));
        let (requests, input) = sync_channel::<Request>(1);
        let (announce, started) = sync_channel(1);
        let (release, pause) = sync_channel(1);
        let pause = Arc::new(Mutex::new(pause));
        let (output, results) = sync_channel(1);
        let pid = pty.pid;
        let worker = thread::spawn(move || {
            for Request { ticket, command } in input {
                // Stall file jobs after opening and seeking. Shared memory
                // pauses before opening its mapping. A timeout breaks cycles.
                let ready = announce.clone();
                let resume = pause.clone();
                let stall = move || {
                    ready.send(ticket).unwrap();
                    resume
                        .lock()
                        .unwrap()
                        .recv_timeout(WAIT)
                        .expect("owner should progress during slow I/O");
                };
                if command.letter(b't') == Some(b'f') {
                    crate::term::graphics::media::BEFORE_READ
                        .with(|hook| *hook.borrow_mut() = Some(Box::new(stall)));
                } else {
                    stall();
                }
                let start = Instant::now();
                let ids = Ids {
                    id: ticket.id,
                    ..Default::default()
                };
                let image = Loading::start(&command, ids, pid)
                    .and_then(|loading| loading.finish(pid))
                    .expect("read and decode");
                eprintln!(
                    "R0 worker {} bytes incl. injected file wait in {:?}",
                    image.size(),
                    start.elapsed()
                );
                output.send(Decoded { ticket, image }).unwrap();
            }
        });
        let graphics = Graphics::new(pid, SIZE, CELL);
        pty.graphics = graphics.shared();
        pty.term.lock().set_graphics(Box::new(Adapter {
            graphics,
            pending: pending.clone(),
            requests,
        }));
        Self {
            pending,
            started,
            release,
            results,
            holds: Vec::new(),
            worker,
        }
    }

    fn locked<T>(
        &mut self,
        pty: &Pty,
        f: impl FnOnce(&mut Term<pty::Listener>, &Mutex<Pending>) -> T,
    ) -> T {
        let mut term = pty.term.lock();
        let start = Instant::now();
        let result = f(&mut term, &self.pending);
        drop(term);
        self.holds.push(start.elapsed());
        result
    }

    fn transmit(&mut self, pty: &Pty, keys: &str, name: &[u8]) {
        let text = format!("\x1b_Gq=2,{keys};{}\x1b\\", STANDARD.encode(name));
        self.parse(pty, text.as_bytes());
    }

    fn parse(&mut self, pty: &Pty, bytes: &[u8]) {
        let mut parser: Processor = Processor::new();
        self.locked(pty, |term, _| parser.advance(term, bytes));
    }

    fn paused(&self, id: u32) {
        assert_eq!(self.started.recv_timeout(WAIT).unwrap().id, id);
    }

    fn complete(&mut self, pty: &Pty, expected: bool) {
        self.release.send(()).unwrap();
        let decoded = self.results.recv_timeout(WAIT).unwrap();
        self.locked(pty, |_, pending| {
            let mut pending = pending.lock().unwrap();
            let mut graphics = pty.graphics();
            assert_eq!(pending.publish(decoded, &mut graphics, pty.pid), expected);
        });
    }

    fn pixels(&mut self, pty: &Pty, id: u32) -> Option<Arc<Vec<u8>>> {
        self.locked(pty, |_, _| {
            pty.graphics()
                .screen()
                .store
                .get(id)
                .map(|im| im.pixels.clone())
        })
    }
}

fn stats(label: &str, samples: &mut [Duration]) {
    samples.sort_unstable();
    let pct = |p: usize| samples[(samples.len() * p).div_ceil(100) - 1];
    eprintln!(
        "R0 {label}: n={} p50={:?} p95={:?} p99={:?} max={:?}",
        samples.len(),
        pct(50),
        pct(95),
        pct(99),
        pct(100)
    );
}

#[test]
fn paused_media_does_not_own_terminal_progress() {
    let dir = std::env::temp_dir().join(format!("loom-media-{}", std::process::id()));
    fs::create_dir(&dir).unwrap();
    let file = dir.join("large.rgb");
    fs::write(&file, vec![7u8; 2048 * 2048 * 3]).unwrap();
    let name = file.to_str().unwrap().as_bytes();
    let small = "i=1,t=f,s=1,v=1,S=4";
    let mut pty = with_apc(format!("\x1b_Gq=2,{small};{}\x1b\\", STANDARD.encode(name)));
    let mut probe = Probe::install(&mut pty);

    super::mapping::with_mapping(|shared_name| {
        probe.transmit(&pty, "i=4,t=s,s=1,v=1", shared_name);
        probe.paused(4);
        input(&pty, "shared");
        probe.complete(&pty, true);
        assert_eq!(probe.pixels(&pty, 4).unwrap().as_slice(), [9; 4]);
    });

    // 1 in flight, 1 waiting, a 3rd rejected without stalling the parser.
    // Initial request comes through the PTY worker, remaining cases use
    // explicit parser turns on that same Term for lock timing.
    input(&pty, "apc");
    probe.paused(1);
    probe.transmit(&pty, "i=2,t=f,s=1,v=1,S=4", name);
    probe.transmit(&pty, "i=3,t=f,s=1,v=1,S=4", name);
    assert_eq!(probe.pending.lock().unwrap().rejected, 1);
    probe.transmit(&pty, "a=d,d=I,i=1", b"");
    probe.transmit(&pty, "i=2,s=1,v=1", &[1, 2, 3, 4]);
    probe.complete(&pty, false);
    probe.paused(2);
    probe.complete(&pty, false);
    assert!(probe.pixels(&pty, 1).is_none());
    assert_eq!(probe.pixels(&pty, 2).unwrap().as_slice(), [1, 2, 3, 4]);

    // Two asynchronous requests for the same ID require different generations.
    probe.transmit(&pty, small, name);
    probe.paused(1);
    probe.transmit(&pty, "i=1,t=f,f=24,s=2048,v=2048", name);
    probe.complete(&pty, false);
    probe.paused(1);
    let mut latency = Vec::new();
    for i in 0..100 {
        let started = Instant::now();
        input(&pty, &format!("key{i}"));
        latency.push(started.elapsed());
    }
    stats("input to PTY acknowledgement", &mut latency);
    let decode = Instant::now();
    probe.release.send(()).unwrap();
    input(&pty, "duringDecode");
    let large_image = probe.results.recv_timeout(WAIT).unwrap();
    eprintln!(
        "R0 release to decoded image including one PTY exchange {:?}",
        decode.elapsed()
    );
    probe.locked(&pty, |_, pending| {
        assert!(
            pending
                .lock()
                .unwrap()
                .publish(large_image, &mut pty.graphics(), pty.pid)
        )
    });
    let large = probe.pixels(&pty, 1).unwrap();
    assert_eq!(large.len(), 2048 * 2048 * 4);
    assert_eq!(&large[..4], &[7, 7, 7, 255]);
    drop(large);

    probe.transmit(&pty, small, name);
    probe.paused(1);
    probe.parse(&pty, b"\x1b[?1049h\x1b[?1049l");
    probe.complete(&pty, false);
    probe.transmit(&pty, small, name);
    probe.paused(1);
    let resize = Instant::now();
    assert!(pty.try_resize((50, 8), CELL));
    eprintln!("R0 resize {:?}", resize.elapsed());
    probe.complete(&pty, false);

    probe.transmit(&pty, small, name);
    probe.paused(1);
    // Reject even a matching generation from a previous Terminal incarnation.
    probe.locked(&pty, |_, pending| pending.lock().unwrap().terminal += 1);
    probe.complete(&pty, false);
    probe.transmit(&pty, small, name);
    probe.paused(1);
    let stopping = Instant::now();
    probe.locked(&pty, |_, pending| pending.lock().unwrap().invalidate());
    stop(&pty);
    eprintln!("R0 stop to joined PTY {:?}", stopping.elapsed());
    assert!(probe.results.try_recv().is_err());
    probe.complete(&pty, false);
    assert!(probe.pixels(&pty, 1).is_none());
    stats(
        "Term holds (APC, publish, inspect, invalidate)",
        &mut probe.holds,
    );
    drop(pty);
    probe.worker.join().unwrap();
    fs::remove_file(file).unwrap();
    fs::remove_dir(dir).unwrap();
}
