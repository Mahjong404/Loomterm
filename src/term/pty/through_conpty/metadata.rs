use crate::term::{Shell, State, marks::Click};

use super::{
    lifecycle::{grid_contains, isolated, until},
    *,
};

pub(super) fn child(console: &mut console_probe::Console) -> i32 {
    console.send(concat!(
        "\x1b]0;metadata-base\x07\x1b[22t\x1b]2;metadata-inner\x07\x1b[23t",
        "\x1b]7;file://metadata.example/home/a%20folder\x07",
        "\x1b]133;A;aid=elyterminal;click_events=2\x07\x1b]133;B\x07\x1b]9;4;1;42\x07",
        "META_STAGE_0\r\n",
    ));
    console.next();
    console.send(
        "\x1b]133;C\x07\x1b]7501;state=working:id=job/one\x07\x1b]9;4;1;90\x07META_STAGE_1\r\n",
    );
    console.next();
    console.send("\x1b]133;D;7\x07\x1b]7501;state=done:id=job/one\x07\x1b]7501;?\x07");
    assert_eq!(
        console.read_until(b"\x1b\\"),
        "\x1b]7501;?:states=idle,working,done,blocked,error:kinds=permission,question,auth\x1b\\"
    );
    console.send("META_STAGE_2\r\n");
    console.next();
    console.send(concat!(
        "\x1b]133;C\x07\x1b]133;D;0\x07\x1b]7501;state=working:id=job/child\x07",
        "\x1b]7501;state=idle:id=other\x07\x1b]7501;state=clear:id=job\x07META_STAGE_3\r\n",
    ));
    console.next();
    console.send("\x1bc\x1b]9;4;1;77\x07");
    console.send(&"metadata plain line with no state changes\r\n".repeat(4000));
    console.send("META_FINAL\r\n");
    console.next();
    console.send("META_EXIT\r\n");
    25
}

#[test]
fn windows_headless_metadata_follows_the_stream_with_or_without_a_receiver() {
    isolated(
        "term::pty::through_conpty::metadata::windows_headless_metadata_follows_the_stream_with_or_without_a_receiver",
        || {
            let palette = TerminalPalette::default();
            let (mut pty, mut events) =
                console_probe::start("metadata", (80, 24), (8, 16), palette);
            let (other, _) = console_probe::start("metadata-other", (80, 24), (8, 16), palette);
            until("independent metadata title", || {
                other.with_metadata(|m| &*m.title == "other-runtime")
            });
            other.write(&b"g"[..]);
            until("first metadata batch", || {
                grid_contains(&pty, "META_STAGE_0")
            });
            let mut saw_title = false;
            while let Ok(event) = events.try_recv() {
                if matches!(event, PtyEvent::Title(title) if &*title == "metadata-base") {
                    saw_title = true;
                }
            }
            assert!(saw_title);
            assert_ne!(pty.pid, other.pid);
            assert!(matches!(
                other.wait_for_shutdown(Duration::from_secs(8)),
                Some(ShutdownOutcome::Exited(Some(code))) if code.success()
            ));
            other.with_metadata(|m| {
                assert_eq!(&*m.title, "other-runtime");
                assert_eq!(m.folder_reports, 0);
                assert_eq!(m.records.iter().count(), 0);
            });
            pty.with_metadata(|m| {
                let (path, host) = m.reported_folder().expect("shell folder");
                assert_eq!(host, Some("metadata.example"));
                assert_eq!(path, std::path::Path::new("/home/a folder"));
                assert_eq!(m.folder_reports, 1);
                assert_eq!(m.shell, Shell::Reading(Click::Relative));
                assert_eq!(m.records.shown().unwrap().1.progress, Some(42));
            });
            let external = std::path::PathBuf::from(r"C:\metadata-external");
            let agents = [(
                "herdr:test".to_string(),
                crate::term::Record {
                    state: State::Idle,
                    kind: None,
                    progress: None,
                    app: None,
                    title: None,
                    msg: None,
                },
            )];
            assert!(
                pty.update_herdr(Some(0), Some(external.clone()), &agents)
                    .is_none()
            );
            assert!(
                pty.update_herdr(Some(1), Some(external.clone()), &agents)
                    .is_some()
            );
            pty.with_metadata(|m| {
                assert_eq!(m.effective_folder(), (external.as_path(), None));
                assert_eq!(m.reported_folder().unwrap().1, Some("metadata.example"));
                assert!(m.records.iter().any(|(id, _)| id == "herdr:test"));
            });
            assert!(pty.update_herdr(None, None, &[]).is_some());
            pty.with_metadata(|m| {
                assert_eq!(m.effective_folder().1.unwrap().0, "metadata.example");
                assert!(!m.records.iter().any(|(id, _)| id == "herdr:test"));
            });

            pty.write(&b"g"[..]);
            until("running command while the receiver is paused", || {
                grid_contains(&pty, "META_STAGE_1")
            });
            let started = pty.with_metadata(|m| {
                assert_eq!(m.shell, Shell::Busy);
                assert_eq!(
                    m.records.shown().map(|(id, r)| (id, r.state)),
                    Some(("job/one", State::Working))
                );
                assert_eq!(
                    m.records.iter().count(),
                    2,
                    "the existing OSC 9;4 root and the OSC 7501 record"
                );
                m.started_at.unwrap()
            });
            pty.resize((76, 22), (8, 16));
            pty.update_config(RuntimeConfig {
                scrollback: 41,
                ..RuntimeConfig::default()
            });
            drop(events);
            std::thread::sleep(Duration::from_millis(25));
            pty.write(&b"g"[..]);
            until("status query reply and failure", || {
                grid_contains(&pty, "META_STAGE_2")
            });
            pty.with_metadata(|m| {
                assert_eq!(m.ended, Some(7));
                assert!(m.started_at.is_none());
                assert!(m.command_duration.unwrap() <= started.elapsed());
                assert!(m.command_duration.unwrap() >= Duration::from_millis(25));
                assert!(
                    m.records
                        .iter()
                        .any(|(id, r)| id == "job/one" && r.state == State::Done),
                    "an automatic protocol reply cannot acknowledge finished records"
                );
            });

            assert!(pty.user_input(&b"g"[..]).is_some());
            until("successful command and clear", || {
                grid_contains(&pty, "META_STAGE_3")
            });
            pty.with_metadata(|m| {
                assert_eq!(m.ended, Some(0));
                assert_eq!(
                    m.records.iter().map(|(id, _)| id).collect::<Vec<_>>(),
                    ["", "other"]
                );
            });
            let outcome = std::thread::scope(|scope| {
                let reader = scope.spawn(|| {
                    until("progress before the long output", || {
                        pty.with_metadata(|m| {
                            m.records
                                .shown()
                                .is_some_and(|(_, record)| record.progress == Some(77))
                        })
                    });
                    let start = Instant::now();
                    for _ in 0..4096 {
                        pty.with_metadata(|m| {
                            assert_eq!(m.ended, Some(0));
                            assert_eq!(m.reported_folder().unwrap().1, Some("metadata.example"));
                        });
                        std::thread::yield_now();
                    }
                    eprintln!("4096 metadata reads during output: {:?}", start.elapsed());
                });
                pty.write(&b"g"[..]);
                until("the complete output stream", || {
                    grid_contains(&pty, "META_FINAL")
                });
                pty.write(&b"g"[..]);
                let outcome = pty.wait_for_shutdown(Duration::from_secs(12));
                reader.join().unwrap();
                outcome
            });
            let Some(ShutdownOutcome::Exited(Some(status))) = outcome else {
                panic!("unexpected outcome {outcome:?}");
            };
            assert_eq!(status.code(), Some(25));
            assert!(grid_contains(&pty, "META_EXIT"));
            pty.with_metadata(|m| {
                assert_eq!(
                    m.ended,
                    Some(0),
                    "shell command status stays distinct from root exit"
                );
                assert_eq!(
                    m.records.shown().map(|(id, r)| (id, r.progress)),
                    Some(("", Some(77)))
                );
                assert_eq!(m.reported_folder().unwrap().1, Some("metadata.example"));
            });
            assert!(pty.user_input(&b"ignored"[..]).is_none());
        },
    );
}
