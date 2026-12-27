//! Exercise the complete ServiceHost -> RemoteBackend transport. Inject Kitty
//! bytes into the PTY parser because a console host can strip application APCs.
use crate::{Host, ServiceHost};
use alacritty_terminal::vte::ansi::Processor;
use loom_client::RemoteBackend;
use loom_core::ErrorCode;
use loom_platform::{
    endpoint,
    ipc::{Connection, Endpoint, ProcessIdentity},
};
use loom_protocol::{
    Action, Budget, Hello, MediaGrant, MediaRequest, Request, Response, Result, receive,
    receive_object, send, send_media_open,
};
use serde_json::Value;
use std::{
    fs,
    path::Path,
    thread,
    time::{Duration, Instant},
};
use uuid::Uuid;

const TIMEOUT: Duration = Duration::from_secs(15);
const BYTES: usize = 768 * 768 * 4;

fn request(action: Action) -> Request {
    Request {
        request_id: Uuid::now_v7().to_string(),
        action,
    }
}

fn feed_image(host: &mut Host, root: &Path) -> String {
    #[cfg(windows)]
    let args = ["cmd.exe", "/d", "/q", "/k", "echo R2_MEDIA_READY"];
    #[cfg(unix)]
    let args = ["/bin/sh", "-c", "echo R2_MEDIA_READY; exec /bin/sh -s"];
    let work = host
        .direct(request(Action::New {
            expected_layout_rev: 0,
            argv: args.into_iter().map(String::from).collect(),
            cwd: root.to_owned(),
            background: true,
        }))
        .unwrap();
    let id = work["terminal_id"].as_str().unwrap();
    let terminal = host.state.live.get(id).unwrap();
    let deadline = Instant::now() + TIMEOUT;
    while !terminal.tail().contains("R2_MEDIA_READY") {
        assert!(Instant::now() < deadline, "child did not report readiness");
        thread::sleep(Duration::from_millis(5));
    }
    // Each 4096 slash payload encodes 3072 bytes of opaque white. Base64 is
    // confined to the child-side graphics protocol. IPC must use raw RGBA.
    let mut term = terminal.pty.term.lock();
    let mut parser: Processor = Processor::new();
    let payload = "/".repeat(4096);
    parser.advance(&mut *term, b"\x1b[H");
    for n in 0..768 {
        let command = match n {
            0 => "a=T,f=32,s=768,v=768,i=5,p=1,q=2,C=1,c=2,r=2,m=1",
            767 => "m=0",
            _ => "m=1",
        };
        parser.advance(
            &mut *term,
            format!("\x1b_G{command};{payload}\x1b\\").as_bytes(),
        );
    }
    id.to_owned()
}

// Keep the host on its owning thread. After each phase, wait for IPC workers
// and outstanding lease cleanup before attempting a new control connection.
fn drive<T: Send>(host: &mut Host, client: impl FnOnce() -> T + Send) -> T {
    let deadline = Instant::now() + TIMEOUT;
    thread::scope(|scope| {
        let work = scope.spawn(client);
        while !work.is_finished() || !host.clients.is_empty() {
            assert!(Instant::now() < deadline, "IPC did not settle");
            host.step().unwrap();
        }
        work.join().unwrap()
    })
}

fn read_image(client: &RemoteBackend) -> String {
    let snapshot = client.snapshot("screen").unwrap();
    let projection: Value = serde_json::from_slice(snapshot.bytes()).unwrap();
    let placement = &projection["images"][0];
    assert_eq!(placement["byte_len"], BYTES);
    let version = placement["version"].as_u64().unwrap();
    let revision = snapshot.header.revision;
    let img = client.image("screen", revision, version).unwrap();
    assert_eq!(img.bytes().len(), BYTES);
    assert!(img.bytes().iter().all(|b| *b == 255));
    assert_eq!(client.media_bytes(), BYTES + snapshot.bytes().len());
    snapshot.header.subscription_id.clone()
}

fn pull(endpoint: &Endpoint, grant: &MediaGrant) -> Result<()> {
    let deadline = Instant::now() + TIMEOUT;
    let mut conn = endpoint.connect(deadline).unwrap();
    conn.set_deadline(deadline);
    let media = MediaRequest {
        grant: grant.clone(),
        image_id: None,
        base_rev: None,
    };
    send_media_open(&mut conn, &media)?;
    receive_object(&mut conn, &media, &Budget::new(1024 * 1024))?;
    Ok(())
}

fn grant(conn: &mut Connection, action: Action) -> MediaGrant {
    send(conn, &request(action)).unwrap();
    serde_json::from_value(receive::<Response>(conn).unwrap().unwrap()).unwrap()
}

fn verify_tickets(host: &mut Host, id: &str) {
    let ep = Endpoint::new(&endpoint(host.state.store.identity())).unwrap();
    let hello = host.identity().clone();
    let orphan = drive(host, || {
        let deadline = Instant::now() + TIMEOUT;
        let mut conn = ep.connect(deadline).unwrap();
        conn.set_deadline(deadline);
        send(&mut conn, &hello).unwrap();
        hello
            .verify(&receive::<Result<Hello>>(&mut conn).unwrap().unwrap())
            .unwrap();
        let first = grant(
            &mut conn,
            Action::Subscribe {
                target: id.into(),
                view_id: "reader".into(),
                control: false,
            },
        );
        let renew = || Action::RenewMedia {
            view_id: "reader".into(),
        };
        let ticket = grant(&mut conn, renew());
        assert_eq!(pull(&ep, &first).unwrap_err().code, ErrorCode::AccessDenied);
        pull(&ep, &ticket).unwrap();
        assert_eq!(
            pull(&ep, &ticket).unwrap_err().code,
            ErrorCode::AccessDenied
        );
        grant(&mut conn, renew())
    });
    drive(host, || {
        assert!(matches!(
            pull(&ep, &orphan).unwrap_err().code,
            ErrorCode::AccessDenied | ErrorCode::ControlRevoked
        ));
    });
}

fn enrolled() -> tempfile::TempDir {
    #[cfg(windows)]
    loomterm_runtime::term::pty::beside_test().unwrap();
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(root, fs::Permissions::from_mode(0o700)).unwrap();
    }
    // Client threads belong to this process, whose actual parent is the
    // independently recorded launcher. Neither PID is part of a request.
    let owner = ProcessIdentity::parent().unwrap();
    fs::write(
        root.join(".owner.json"),
        serde_json::to_vec(&owner).unwrap(),
    )
    .unwrap();
    dir
}

fn with_cleanup(host: &mut Host, run: impl FnOnce(&mut Host)) {
    let outcome = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| run(host)));
    host.terminate();
    let deadline = Instant::now() + TIMEOUT;
    while !host.stopped() {
        assert!(Instant::now() < deadline, "PTY failed to drain");
        host.step().unwrap();
    }
    if let Err(e) = outcome {
        std::panic::resume_unwind(e);
    }
}

#[test]
fn service_reconnect_replaces_lease_and_reassembles_three_rgba_chunks() {
    let dir = enrolled();
    let root = dir.path();
    let mut service = ServiceHost::open(root).unwrap();
    let host = service.host();
    with_cleanup(host, |host| {
        let id = feed_image(host, root);
        let (mut client, prior) = drive(host, || {
            let client = RemoteBackend::connect(root).unwrap();
            client.subscribe(&id, "screen", true).unwrap();
            let observer = RemoteBackend::connect(root).unwrap();
            let second = observer.subscribe(&id, "other", true);
            assert_eq!(second.unwrap_err().code, ErrorCode::Busy);
            let observer = RemoteBackend::connect(root).unwrap();
            observer.subscribe(&id, "other", false).unwrap();
            observer.snapshot("other").unwrap();
            observer.unsubscribe("other").unwrap();
            assert!(observer.snapshot("other").is_err());
            let prior = read_image(&client);
            assert_eq!(client.media_bytes(), 0);
            client.disconnect().unwrap();
            (client, prior)
        });
        drive(host, || {
            client.reconnect().unwrap();
            assert_ne!(read_image(&client), prior);
            client.disconnect().unwrap();
        });
        verify_tickets(host, &id);
        assert_eq!(host.state.live.len(), 1);
        assert!(host.state.live.contains_key(&id));
    });
}

#[test]
fn online_local_routes_cli_work_without_spawning_a_service() {
    use loom_client::call;
    use loom_core::{Policy, ProviderMode};
    let dir = enrolled();
    let root = dir.path();
    let set = |mode| {
        let mut policy = Policy::default();
        policy.provider.mode = mode;
        fs::write(root.join("policy.toml"), toml::to_string(&policy).unwrap()).unwrap();
    };
    set(ProviderMode::Local);
    let create = || {
        #[cfg(windows)]
        let args = ["cmd.exe", "/d", "/q", "/k"];
        #[cfg(unix)]
        let args = ["/bin/sh", "-s"];
        call(
            root,
            Action::New {
                expected_layout_rev: 0,
                argv: args.into_iter().map(String::from).collect(),
                cwd: root.to_owned(),
                background: true,
            },
        )
    };
    assert_eq!(create().unwrap_err().code, ErrorCode::ProviderUnavailable);
    let mut local = crate::LocalBackend::open(root).unwrap();
    let instance = local.host().identity().instance_id.clone();
    let mut id = String::new();
    with_cleanup(local.host(), |host| {
        id = drive(host, || {
            let status = call(root, Action::Status).unwrap();
            assert_eq!(status["provider_mode"], "local");
            let work = create().unwrap();
            assert_eq!(work["instance_id"], instance);
            let list = call(root, Action::List).unwrap();
            assert_eq!(list["terminals"][0], work["terminal_id"]);
            set(ProviderMode::Service);
            let pending = call(root, Action::Status).unwrap();
            assert_eq!(pending["instance_id"], instance);
            assert_eq!(pending["pending_mode"], "service");
            assert_eq!(create().unwrap_err().code, ErrorCode::ProviderStopping);
            set(ProviderMode::Local);
            work["terminal_id"].as_str().unwrap().to_owned()
        });
    });
    drop(local);
    assert_eq!(call(root, Action::Status).unwrap()["state"], "stopped");
    assert_eq!(create().unwrap_err().code, ErrorCode::ProviderUnavailable);
    assert_eq!(
        call(root, Action::Attach { target: id }).unwrap_err().code,
        ErrorCode::InstanceChanged
    );
}

// Hold an actual media pipe unread beyond its first byte, then exercise
// control and PTY output before allowing the blocked write to resume.
#[test]
fn stalled_media_does_not_serialize_control_or_child_output() {
    use std::io::Read;
    let dir = enrolled();
    let root = dir.path();
    let mut service = ServiceHost::open(root).unwrap();
    let host = service.host();
    with_cleanup(host, |host| {
        let target = feed_image(host, root);
        let ep = Endpoint::new(&endpoint(host.state.store.identity())).unwrap();
        let hello = host.identity().clone();
        drive(host, || {
            let deadline = Instant::now() + TIMEOUT;
            let open = || {
                let mut c = ep.connect(deadline).unwrap();
                c.set_deadline(deadline);
                c
            };
            let mut control = open();
            send(&mut control, &hello).unwrap();
            hello
                .verify(&receive::<Result<Hello>>(&mut control).unwrap().unwrap())
                .unwrap();
            let ticket = grant(
                &mut control,
                Action::Subscribe {
                    target: target.clone(),
                    view_id: "one".into(),
                    control: true,
                },
            );
            let req = MediaRequest {
                grant: ticket,
                image_id: None,
                base_rev: None,
            };
            let mut screen = open();
            send_media_open(&mut screen, &req).unwrap();
            let grid = receive_object(&mut screen, &req, &Budget::new(1024 * 1024)).unwrap();
            drop(screen);
            let projection: Value = serde_json::from_slice(grid.bytes()).unwrap();
            let image_id = projection["images"][0]["version"].as_u64().unwrap();
            let renew = || Action::RenewMedia {
                view_id: "one".into(),
            };
            let req = MediaRequest {
                grant: grant(&mut control, renew()),
                image_id: Some(image_id),
                base_rev: Some(grid.header.revision),
            };
            let mut slow = open();
            send_media_open(&mut slow, &req).unwrap();
            slow.read_exact(&mut [0; 1]).unwrap();
            let now = Instant::now();
            let mut rpc = |action| {
                send(&mut control, &request(action)).unwrap();
                receive::<Response>(&mut control).unwrap().unwrap()
            };
            rpc(Action::Send {
                target: target.clone(),
                text: "echo FLOW_OK".into(),
                enter: true,
            });
            loop {
                let tail = rpc(Action::Read {
                    target: target.clone(),
                });
                if tail["tail"]
                    .as_str()
                    .unwrap()
                    .lines()
                    .any(|s| s.trim() == "FLOW_OK")
                {
                    break;
                }
                assert!(
                    now.elapsed() < Duration::from_secs(3),
                    "media writer stalled PTY"
                );
                thread::sleep(Duration::from_millis(10));
            }
            let status = rpc(Action::StopWait);
            assert_eq!(status["drain"], "wait");
            rpc(Action::StopCancel);
            assert!(now.elapsed() < Duration::from_secs(3));
            eprintln!("R2 blocked media: echo + wait/cancel {:?}", now.elapsed());
            let fresh = grant(&mut control, renew());
            pull(&ep, &fresh).unwrap();
            drop(slow);
        });
    });
}

// A real control worker parks the request. Disable CLI access, refresh
// policy on the owning thread and measure until the worker closes the IPC.
#[test]
fn revocation_closes_a_parked_watch_within_budget() {
    let dir = enrolled();
    let mut service = ServiceHost::open(dir.path()).unwrap();
    let host = service.host();
    with_cleanup(host, |host| {
        let cursor = host.state.cursor();
        let root = dir.path();
        thread::scope(|scope| {
            let worker = scope.spawn(move || {
                loom_client::call(
                    root,
                    Action::Watch {
                        target: None,
                        cursor: Some(cursor),
                        timeout_ms: 4000,
                    },
                )
            });
            let deadline = Instant::now() + TIMEOUT;
            while !host.state.journal.has_waiters() {
                assert!(Instant::now() < deadline && !worker.is_finished());
                host.step().unwrap();
            }
            let mut policy = host.policy().policy.clone();
            policy.access.cli_workspace_api = false;
            fs::write(root.join("policy.toml"), toml::to_string(&policy).unwrap()).unwrap();
            let epoch = host.policy().auth_epoch;
            let start = Instant::now();
            host.state.refresh();
            assert!(host.policy().auth_epoch > epoch);
            host.state.tick();
            assert_eq!(
                worker.join().unwrap().unwrap_err().code,
                ErrorCode::AccessDenied
            );
            for client in host.clients.drain(..) {
                client.join().unwrap();
            }
            let elapsed = start.elapsed();
            println!("INV-10 end-to-end {elapsed:?}");
            assert!(elapsed <= Duration::from_millis(100), "{elapsed:?}");
        });
    });
}

#[path = "workspace_test.rs"]
mod workspace_test;

#[test]
fn exited_view_does_not_end_sibling_control_and_drain_blocks_run() {
    let dir = enrolled();
    let root = dir.path();
    let mut service = ServiceHost::open(root).unwrap();
    with_cleanup(service.host(), |host| {
        let first = feed_image(host, root);
        let second = feed_image(host, root);
        drive(host, || {
            let client = RemoteBackend::connect(root).unwrap();
            client.subscribe(&first, "first", true).unwrap();
            client.subscribe(&second, "second", true).unwrap();
            let lease = client.gui_lease_id().unwrap();
            client.snapshot("first").unwrap();
            client
                .request(Action::AccessHandback {
                    target: first.clone(),
                })
                .unwrap();
            let layout = client.request(Action::Layout).unwrap();
            assert_eq!(layout["metadata"][&first]["control"]["handed_back"], true);
            assert_eq!(
                client
                    .request(Action::Resize {
                        target: first.clone(),
                        view_id: "first".into(),
                        columns: 84,
                        rows: 31
                    })
                    .unwrap_err()
                    .code,
                ErrorCode::AccessDenied
            );
            client.request(Action::Kill { target: first }).unwrap();
            let deadline = Instant::now() + TIMEOUT;
            while client.request(Action::Status).unwrap()["active"] != 1 {
                assert!(Instant::now() < deadline);
                thread::sleep(Duration::from_millis(10));
            }
            assert!(client.snapshot("first").is_err());
            client.unsubscribe("first").unwrap();
            assert_eq!(client.gui_lease_id().unwrap(), lease);
            client.request(Action::StopWait).unwrap();
            assert_eq!(
                client
                    .request(Action::Run {
                        target: second.clone(),
                        command: "echo NEVER".into()
                    })
                    .unwrap_err()
                    .code,
                ErrorCode::ProviderStopping
            );
            client
                .request(Action::Resize {
                    target: second,
                    view_id: "second".into(),
                    columns: 92,
                    rows: 26,
                })
                .unwrap();
            client.snapshot("second").unwrap();
            client.request(Action::StopCancel).unwrap();
            client.unsubscribe("second").unwrap();
        });
    });
}
