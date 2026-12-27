//! Windows-only, opt-in complement to scripts/r5-baseline.py. Preserve
//! real transport, PTYs and provider admission while bypassing host APC filtering.
use super::*;
use alacritty_terminal::grid::Dimensions;
use serde_json::json;
use std::io::Read;

const MIB: usize = 1024 * 1024;
const IMAGE: usize = 3 * MIB;
const TOTAL: usize = 96 * MIB;

fn percentiles(mut samples: Vec<f64>) -> Value {
    samples.sort_by(f64::total_cmp);
    let at = |q: usize| samples[(samples.len() * q).div_ceil(100) - 1];
    json!({"n":samples.len(),"p50":at(50),"p95":at(95),"p99":at(99)})
}

fn ms(start: Instant) -> f64 {
    start.elapsed().as_secs_f64() * 1000.0
}

fn inject(host: &Host, id: &str, count: usize) {
    let mut term = host.state.live[id].pty.term.lock();
    let mut parser: Processor = Processor::new();
    let payload = "/".repeat(4096);
    let middle = format!("\x1b_Gm=1;{payload}\x1b\\");
    for i in 1..=count {
        let start = format!(
            "\x1b[1;{i}H\x1b_Ga=T,f=32,s=1024,v=768,i={i},p=1,q=2,C=1,c=1,r=1,m=1;{payload}\x1b\\"
        );
        parser.advance(&mut *term, start.as_bytes());
        for _ in 1..1023 {
            parser.advance(&mut *term, middle.as_bytes());
        }
        parser.advance(&mut *term, format!("\x1b_Gm=0;{payload}\x1b\\").as_bytes());
    }
}

fn launch(host: &mut Host, root: &Path, n: usize) -> String {
    let mut target = String::new();
    for _ in 0..n {
        let created = host
            .direct(request(Action::New {
                expected_layout_rev: 0,
                argv: ["cmd.exe", "/d", "/q", "/k", "echo R5_READY"]
                    .map(String::from)
                    .into(),
                cwd: root.to_owned(),
                background: true,
            }))
            .unwrap();
        target = created["terminal_id"].as_str().unwrap().to_owned();
    }
    let deadline = Instant::now() + TIMEOUT;
    while !host
        .state
        .live
        .values()
        .all(|t| t.tail().contains("R5_READY"))
    {
        assert!(Instant::now() < deadline, "not all {n} shells started");
        thread::sleep(Duration::from_millis(10));
    }
    target
}

fn history(host: &mut Host, root: &Path, id: &str, samples: &mut Vec<f64>) {
    let terminal = host.state.live.get_mut(id).unwrap();
    terminal.send("type rows.txt", true).unwrap();
    let deadline = Instant::now() + TIMEOUT;
    while !terminal.tail().contains("R5_HISTORY_DONE") {
        assert!(Instant::now() < deadline, "history output stalled");
        thread::sleep(Duration::from_millis(10));
    }
    assert_eq!(terminal.pty.term.lock().grid().history_size(), 384);
    drive(host, || {
        let backend = RemoteBackend::connect(root).unwrap();
        backend.subscribe(id, "active", true).unwrap();
        for i in 0..20 {
            let columns = if i % 2 == 0 { 80 } else { 120 };
            let start = Instant::now();
            backend
                .request(Action::Resize {
                    target: id.into(),
                    view_id: "active".into(),
                    columns,
                    rows: 28,
                })
                .unwrap();
            samples.push(ms(start));
            let snapshot = backend.snapshot("active").unwrap();
            let grid: Value = serde_json::from_slice(snapshot.bytes()).unwrap();
            assert_eq!(grid["columns"], columns);
        }
        backend.disconnect().unwrap();
    });
}

// Saturate RemoteBackend's real receive budget with validated four-chunk
// images. The rejected object must neither replace a frame nor leak a charge.
fn budget(root: &Path, id: &str, capped: bool) -> usize {
    let client = RemoteBackend::connect(root).unwrap();
    client.subscribe(id, "pixels", false).unwrap();
    let frame = client.snapshot("pixels").unwrap();
    let grid: Value = serde_json::from_slice(frame.bytes()).unwrap();
    let images = grid["images"].as_array().unwrap();
    let bytes = images.len() * IMAGE;
    assert!(bytes <= 64 * MIB);
    if capped {
        assert_eq!(grid["images_truncated"], true);
        assert_eq!(images.len(), 21);
    }
    let version = images[0]["version"].as_u64().unwrap();
    let rev = frame.header.revision;
    drop(frame);
    let mut held = Vec::new();
    for _ in 0..TOTAL / IMAGE {
        let image = client.image("pixels", rev, version).unwrap();
        assert_eq!(image.bytes().len(), IMAGE);
        assert!(image.bytes().iter().all(|b| *b == 255));
        held.push(image);
    }
    assert_eq!(client.media_bytes(), TOTAL);
    let refused = client.image("pixels", rev, version).unwrap_err();
    assert_eq!(refused.code, ErrorCode::Busy);
    assert_eq!(refused.detail, "media_budget");
    drop(held);
    assert_eq!(client.media_bytes(), 0);
    assert_eq!(
        client.image("pixels", rev, version).unwrap().bytes().len(),
        IMAGE
    );
    assert_eq!(client.media_bytes(), 0);
    bytes
}

fn stalled(ep: &Endpoint, hello: &Hello, id: &str) -> (Connection, Connection) {
    let deadline = Instant::now() + TIMEOUT;
    let open = || {
        let mut c = ep.connect(deadline).unwrap();
        c.set_deadline(deadline);
        c
    };
    let mut control = open();
    send(&mut control, hello).unwrap();
    hello
        .verify(&receive::<Result<Hello>>(&mut control).unwrap().unwrap())
        .unwrap();
    let grant1 = grant(
        &mut control,
        Action::Subscribe {
            target: id.into(),
            view_id: "slow".into(),
            control: true,
        },
    );
    let mut screen = open();
    let request = MediaRequest {
        grant: grant1,
        image_id: None,
        base_rev: None,
    };
    send_media_open(&mut screen, &request).unwrap();
    let grid = receive_object(&mut screen, &request, &Budget::new(MIB)).unwrap();
    drop(screen);
    let pixels: Value = serde_json::from_slice(grid.bytes()).unwrap();
    let version = pixels["images"][0]["version"].as_u64().unwrap();
    let pull = MediaRequest {
        grant: grant(
            &mut control,
            Action::RenewMedia {
                view_id: "slow".into(),
            },
        ),
        image_id: Some(version),
        base_rev: Some(grid.header.revision),
    };
    let mut slow = open();
    send_media_open(&mut slow, &pull).unwrap();
    // Prove a real image response was admitted before withholding reads.
    let mut header = [0; 4];
    slow.read_exact(&mut header).unwrap();
    assert_eq!(header[0], 0x23);
    header[0] = 0;
    let len = u32::from_be_bytes(header) as usize;
    assert!(len <= loom_protocol::CONTROL_LIMIT);
    let mut body = vec![0; len];
    slow.read_exact(&mut body).unwrap();
    let actual = serde_json::from_slice::<Result<loom_protocol::MediaHeader>>(&body)
        .unwrap()
        .unwrap();
    actual.verify(&pull).unwrap();
    assert_eq!(actual.total, IMAGE);
    (control, slow)
}

#[derive(Default)]
struct Sample {
    dispatch: Vec<f64>,
    resize: Vec<f64>,
    input: Vec<f64>,
    wait: Vec<f64>,
    drain: Vec<f64>,
    reconnect: Vec<f64>,
    projection: usize,
}

fn mix(host: &mut Host, root: &Path, target: &str, sample: &mut Sample) {
    // Each reconnect obtains a new subscription and media ticket.
    let mut backend = drive(host, || {
        let client = RemoteBackend::connect(root).unwrap();
        client.subscribe(target, "active", false).unwrap();
        client.disconnect().unwrap();
        client
    });
    let mut prior = String::new();
    for _ in 0..10 {
        drive(host, || {
            let start = Instant::now();
            backend.reconnect().unwrap();
            let frame = backend.snapshot("active").unwrap();
            sample.reconnect.push(ms(start));
            assert_ne!(prior, frame.header.subscription_id);
            prior = frame.header.subscription_id.clone();
            backend.disconnect().unwrap();
        });
    }
    let ep = Endpoint::new(&endpoint(host.state.store.identity())).unwrap();
    let hello = host.identity().clone();
    // One blocked image per trial. Withhold the payload through actual drain.
    let pipes = thread::scope(|s| {
        let worker = s.spawn(|| {
            let (mut control, slow) = stalled(&ep, &hello, target);
            let begin = Instant::now();
            let mut rpc = |action| {
                send(&mut control, &request(action)).unwrap();
                receive::<Response>(&mut control).unwrap().unwrap()
            };
            for i in 0..5 {
                let now = Instant::now();
                let marker = format!("SLOW_ACK_{i}");
                rpc(Action::Send {
                    target: target.into(),
                    text: format!("echo {marker}"),
                    enter: true,
                });
                loop {
                    let out = rpc(Action::Read {
                        target: target.into(),
                    });
                    if out["tail"]
                        .as_str()
                        .unwrap()
                        .lines()
                        .any(|s| s.trim() == marker)
                    {
                        break;
                    }
                    assert!(
                        begin.elapsed() < Duration::from_secs(2),
                        "media stalled PTY"
                    );
                }
                sample.input.push(ms(now));
                let now = Instant::now();
                assert_eq!(rpc(Action::StopWait)["drain"], "wait");
                sample.wait.push(ms(now));
                rpc(Action::StopCancel);
            }
            assert!(
                begin.elapsed() < Duration::from_secs(2),
                "writer deadline elapsed"
            );
            (control, slow)
        });
        let deadline = Instant::now() + TIMEOUT;
        while !worker.is_finished() {
            assert!(Instant::now() < deadline);
            host.step().unwrap();
        }
        worker.join().unwrap()
    });
    let begin = Instant::now();
    host.direct(request(Action::StopTerminate)).unwrap();
    while !host.stopped() {
        assert!(begin.elapsed() < TIMEOUT, "host failed to drain");
        host.step().unwrap();
    }
    sample.drain.push(ms(begin));
    assert!(host.state.live.is_empty());
    drop(pipes);
    for worker in host.clients.drain(..) {
        worker.join().unwrap();
    }
}

#[test]
#[ignore = "A32 Windows real ConPTY soak, run in isolation with --test-threads=1"]
fn r5_dual_connection() {
    loomterm_runtime::term::pty::beside_test().unwrap();
    let runs = Path::new(env!("CARGO_MANIFEST_DIR"))
        .ancestors()
        .nth(2)
        .unwrap()
        .join("target/runs/r5-validation");
    fs::create_dir_all(&runs).unwrap();
    for n in [1, 10, 100] {
        let mut sample = Sample::default();
        for trial in 0..5 {
            let dir = tempfile::tempdir_in(&runs).unwrap();
            let root = dir.path().to_path_buf();
            fs::write(
                root.join(".owner.json"),
                serde_json::to_vec(&ProcessIdentity::parent().unwrap()).unwrap(),
            )
            .unwrap();
            let mut rows = b"R5 steady output\r\n".repeat(10_000);
            rows.extend_from_slice(b"R5_HISTORY_DONE\r\n");
            fs::write(root.join("rows.txt"), rows).unwrap();
            let mut service = ServiceHost::open(&root).unwrap();
            let host = service.host();
            let outcome = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                let id = launch(host, &root, n);
                for _ in 0..20 {
                    let req = request(Action::Status);
                    let begin = Instant::now();
                    let status = host.direct(req).unwrap();
                    sample.dispatch.push(ms(begin));
                    assert_eq!(status["active"], n);
                }
                if trial == 0 {
                    history(host, &root, &id, &mut sample.resize);
                }
                let capped = n == 1 && trial == 0;
                inject(host, &id, if capped { 22 } else { 1 });
                if trial == 0 {
                    sample.projection = drive(host, || budget(&root, &id, capped));
                }
                mix(host, &root, &id, &mut sample);
            }));
            if let Err(e) = outcome {
                if !host.stopped() {
                    with_cleanup(host, |_| {});
                }
                std::panic::resume_unwind(e);
            }
        }
        let result = json!({
            "terminals":n,"projection_bytes":sample.projection,
            "service_dispatch_ms":percentiles(sample.dispatch),
            "client_budget_bytes":TOTAL, "history_resize_ms":percentiles(sample.resize),
            "slow_media_input_to_read_ms":percentiles(sample.input),
            "stop_wait_ms":percentiles(sample.wait),"drain_to_stopped_ms":percentiles(sample.drain),
            "reconnect_snapshot_ms":percentiles(sample.reconnect),
        });
        println!("R5 {result}");
        fs::write(
            runs.join(format!("r5-media-{n}.json")),
            serde_json::to_vec_pretty(&result).unwrap(),
        )
        .unwrap();
    }
}
