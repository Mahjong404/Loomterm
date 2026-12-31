//! Exercise the actual named pipe / UDS codecs with a deliberately stalled,
//! then disconnected, media sender. No subprocess or user state is involved.
use super::*;
use loom_platform::ipc::Server;
use loom_protocol::{MediaHeader, Open, Tickets, receive_open, send_chunks, send_media_header};
use std::{sync::mpsc, thread};

fn accept(server: &mut Server) -> Connection {
    let end = Instant::now() + START;
    let mut conn = server.accept(end).unwrap().expect("client connected");
    conn.set_deadline(end);
    conn
}

fn hello(server: &mut Server) -> Connection {
    let mut conn = accept(server);
    let Open::Control(hello) = receive_open(&mut conn).unwrap() else {
        panic!("expected control")
    };
    send(&mut conn, &Ok::<_, LoomError>(hello)).unwrap();
    conn
}

fn grant(conn: &mut Connection, tickets: &mut Tickets, lease: &str, renew: bool) {
    let r = receive::<Request>(conn).unwrap();
    let view = match r.action {
        Action::Subscribe { view_id, .. } if !renew => view_id,
        Action::RenewMedia { view_id } if renew => view_id,
        op => panic!("unexpected request {op:?}"),
    };
    let grant = tickets
        .issue("live", lease, &format!("sub-{view}"), &view)
        .unwrap();
    send(conn, &Response::Ok(json!(grant))).unwrap();
}

fn media(server: &mut Server, tickets: &mut Tickets, revision: u64) {
    let mut conn = accept(server);
    let Open::Media(req) = receive_open(&mut conn).unwrap() else {
        panic!("expected media")
    };
    tickets.redeem(&req.grant).unwrap();
    let data = if req.image_id.is_some() {
        vec![222; 2 * 1024 * 1024]
    } else {
        serde_json::to_vec(&json!({"revision":revision,"rows":["latest"],"columns":80,"lines":1,"text_truncated":false,"images":[{"version":6,"width":1024,"height":512,"byte_len":2097152}]})).unwrap()
    };
    let header = MediaHeader {
        instance_id: req.grant.instance_id,
        subscription_id: req.grant.subscription_id,
        view_id: req.grant.view_id,
        base_rev: req.base_rev,
        image_id: req.image_id,
        total: data.len(),
        revision,
    };
    send_media_header(&mut conn, &Ok(header)).unwrap();
    send_chunks(&mut conn, &data, || true).unwrap();
    let _ = conn.finish_response();
}

fn running(root: &Path) -> (SafeStore, Server) {
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(root, std::fs::Permissions::from_mode(0o700)).unwrap();
    }
    let mut store = SafeStore::open(root).unwrap();
    let server = Endpoint::new(&endpoint(store.identity()))
        .unwrap()
        .bind()
        .unwrap();
    store.mark_running("live").unwrap();
    (store, server)
}

#[test]
fn desktop_reconnect_does_not_replay_uncertain_input_or_old_control() {
    let root = tempfile::tempdir().unwrap();
    let (mut store, mut server) = running(root.path());
    thread::scope(|scope| {
        scope.spawn(move || {
            for id in ["first", "second"] {
                let mut conn = hello(&mut server);
                assert!(matches!(
                    receive::<Request>(&mut conn).unwrap().action,
                    Action::DesktopLease
                ));
                send(&mut conn, &Response::Ok(json!({"gui_lease_id":id}))).unwrap();
                if id == "first" {
                    grant(&mut conn, &mut Tickets::default(), id, false);
                    assert!(matches!(
                        receive::<Request>(&mut conn).unwrap().action,
                        Action::Key { .. }
                    ));
                    // Drop the connection before acknowledging the key.
                } else {
                    assert!(matches!(
                        receive::<Request>(&mut conn).unwrap().action,
                        Action::Status
                    ));
                    send(&mut conn, &Response::Ok(json!({}))).unwrap();
                    let _ = conn.finish_response();
                }
            }
        });
        let mut client = RemoteBackend::desktop(root.path(), false).unwrap();
        client.subscribe("t", "view", true).unwrap();
        assert_eq!(
            client
                .request(Action::Key {
                    target: "t".into(),
                    view_id: "view".into(),
                    key: "up".into(),
                    modifiers: 0,
                })
                .unwrap_err()
                .code,
            ErrorCode::DeliveryUnknown
        );
        assert_eq!(
            client.request(Action::Status).unwrap_err().detail,
            "control_disconnected"
        );
        client.reconnect_desktop().unwrap();
        assert_eq!(client.gui_lease_id().unwrap(), "second");
        client.request(Action::Status).unwrap();
        store.mark_running("other").unwrap();
        assert_eq!(
            client.reconnect_desktop().unwrap_err().code,
            ErrorCode::InstanceChanged
        );
    });
}

#[test]
fn control_survives_media_loss_and_renewal_never_replays_input() {
    let root = tempfile::tempdir().unwrap();
    let (mut store, mut server) = running(root.path());
    let (tx, rx) = mpsc::channel();
    thread::scope(|scope| {
        scope.spawn(move || {
            let mut tickets = Tickets::default();
            let mut control = hello(&mut server);
            grant(&mut control, &mut tickets, "first", false);
            // Accept but withhold the media response until a key is delivered.
            let mut stalled = accept(&mut server);
            let Open::Media(req) = receive_open(&mut stalled).unwrap() else {
                panic!("expected media")
            };
            tickets.redeem(&req.grant).unwrap();
            tx.send(()).unwrap();
            let input = receive::<Request>(&mut control).unwrap();
            assert!(matches!(input.action, Action::Key { .. }));
            send(&mut control, &Response::Ok(json!({"accepted":true}))).unwrap();
            drop(stalled);
            grant(&mut control, &mut tickets, "first", true);
            media(&mut server, &mut tickets, 4);
            grant(&mut control, &mut tickets, "first", true);
            media(&mut server, &mut tickets, 4);
            drop(control);
            let mut control = hello(&mut server);
            grant(&mut control, &mut tickets, "second", false);
            media(&mut server, &mut tickets, 5);
        });
        let mut client = RemoteBackend::connect(root.path()).unwrap();
        client.subscribe("t", "view", true).unwrap();
        thread::scope(|scope| {
            let task = scope.spawn(|| client.snapshot("view").unwrap());
            rx.recv_timeout(START).unwrap();
            assert_eq!(
                client
                    .request(Action::Key {
                        target: "t".into(),
                        view_id: "view".into(),
                        key: "up".into(),
                        modifiers: 0
                    })
                    .unwrap()["accepted"],
                true
            );
            let snapshot = task.join().unwrap();
            assert_eq!(snapshot.header.revision, 4);
            client.hide(snapshot).unwrap();
        });
        assert!(client.image("view", 4, 5).is_err());
        assert!(client.image("view", 2, 6).is_err());
        let image = client.image("view", 4, 6).unwrap();
        assert_eq!(image.bytes().len(), 2 * 1024 * 1024);
        assert!(image.bytes().iter().all(|b| *b == 222));
        drop(image);
        client.disconnect().unwrap();
        assert_eq!(client.media_bytes(), 0);
        client.reconnect().unwrap();
        assert_eq!(client.snapshot("view").unwrap().header.revision, 5);
        store.mark_running("another").unwrap();
        assert_eq!(
            client.reconnect().unwrap_err().code,
            ErrorCode::InstanceChanged
        );
    });
}

#[test]
fn hidden_cache_retains_only_four_snapshots_under_the_shared_charge() {
    let root = tempfile::tempdir().unwrap();
    let (_store, mut server) = running(root.path());
    thread::scope(|scope| {
        scope.spawn(move || {
            let mut tickets = Tickets::default();
            let mut control = hello(&mut server);
            for _ in 0..5 {
                grant(&mut control, &mut tickets, "lease", false);
                media(&mut server, &mut tickets, 7);
            }
        });
        let client = RemoteBackend::connect(root.path()).unwrap();
        for i in 0..5 {
            let view = i.to_string();
            client.subscribe("t", &view, false).unwrap();
            client.hide(client.snapshot(&view).unwrap()).unwrap();
        }
        assert!(client.take_hidden("0").unwrap().is_none());
        assert!(client.media_bytes() > 0);
        for i in 1..5 {
            assert!(client.take_hidden(&i.to_string()).unwrap().is_some());
        }
        assert_eq!(client.media_bytes(), 0);
    });
}

#[test]
fn lost_tui_receipt_returns_unknown_and_only_explicit_lookup_follows() {
    let root = tempfile::tempdir().unwrap();
    let (_store, mut server) = running(root.path());
    let id = Uuid::now_v7().to_string();
    thread::scope(|scope| {
        let expected = id.clone();
        scope.spawn(move || {
            let mut conn = hello(&mut server);
            let sent = receive::<Request>(&mut conn).unwrap();
            assert_eq!(sent.request_id, expected);
            assert!(matches!(sent.action, Action::TerminalKey { .. }));
            drop(conn);
            let mut lookup = hello(&mut server);
            let next = receive::<Request>(&mut lookup).unwrap();
            assert!(matches!(next.action,Action::Receipt{id} if id==expected));
            send(
                &mut lookup,
                &Response::Ok(json!({"request_id":expected,"committed_bytes":1})),
            )
            .unwrap();
            let _ = lookup.finish_response();
        });
        let e = call_with_request_id(
            root.path(),
            Action::TerminalKey {
                target: "t".into(),
                key: "enter".into(),
                modifiers: 0,
            },
            &id,
        )
        .unwrap_err();
        assert_eq!(e.code, ErrorCode::DeliveryUnknown);
        assert_eq!(e.request_id.as_deref(), Some(id.as_str()));
        let result = call(root.path(), Action::Receipt { id: id.clone() }).unwrap();
        assert_eq!(result["request_id"], id);
    });
}
