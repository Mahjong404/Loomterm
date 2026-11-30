use crate::term::{Shell, State, marks::Click};

use super::{
    lifecycle::{grid_contains, isolated, until},
    *,
};

const SCRIPT: &str = r#"
Add-Type -Name K -Namespace W -MemberDefinition '
[DllImport("kernel32.dll")] public static extern IntPtr GetStdHandle(int n);
[DllImport("kernel32.dll")] public static extern bool SetConsoleMode(IntPtr h, uint m);'
if (-not [W.K]::SetConsoleMode([W.K]::GetStdHandle(-10), 0x200)) { exit 31 }
$e = [char]27
$b = [char]7
function Next-Stage { if ([Console]::In.Read() -ne [int][char]'g') { exit 32 } }
function Read-StatusReply {
    $reply = ''
    for ($i = 0; $i -lt 128; $i++) {
        $reply += [char][Console]::In.Read()
        if ($reply.EndsWith("$e\")) { break }
    }
    if ($reply -cne "$e]7501;?:states=idle,working,done,blocked,error:kinds=permission,question,auth$e\") { exit 33 }
}
[Console]::Out.Write("$($e)]0;metadata-base$b$($e)[22t$($e)]2;metadata-inner$b$($e)[23t")
[Console]::Out.Write("$($e)]7;file://metadata.example/home/a%20folder$b$($e)]133;A;aid=elyterminal;click_events=2$b$($e)]133;B$b$($e)]9;4;1;42$b")
[Console]::Out.WriteLine('META_STAGE_0')
Next-Stage
[Console]::Out.Write("$($e)]133;C$b$($e)]7501;state=working:id=job/one$b$($e)]9;4;1;90$b")
[Console]::Out.WriteLine('META_STAGE_1')
Next-Stage
[Console]::Out.Write("$($e)]133;D;7$b$($e)]7501;state=done:id=job/one$b$($e)]7501;?$b")
Read-StatusReply
[Console]::Out.WriteLine('META_STAGE_2')
Next-Stage
[Console]::Out.Write("$($e)]133;C$b$($e)]133;D;0$b$($e)]7501;state=working:id=job/child$b$($e)]7501;state=idle:id=other$b$($e)]7501;state=clear:id=job$b")
[Console]::Out.WriteLine('META_STAGE_3')
Next-Stage
[Console]::Out.Write("$($e)c$($e)]9;4;1;77$b")
[Console]::Out.Write((("metadata plain line with no state changes" + [Environment]::NewLine) * 4000))
[Console]::Out.WriteLine('META_FINAL')
Next-Stage
[Console]::Out.WriteLine('META_EXIT')
exit 25
"#;

#[test]
fn windows_headless_metadata_follows_the_stream_with_or_without_a_receiver() {
    isolated(
        "term::pty::through_conpty::metadata::windows_headless_metadata_follows_the_stream_with_or_without_a_receiver",
        || {
            let (mut pty, mut events) = start_powershell(SCRIPT, (80, 24), (8, 16));
            let (other, _) = start_powershell(
                "[Console]::Title = 'other-runtime'; Start-Sleep -Milliseconds 500; exit 0",
                (80, 24),
                (8, 16),
            );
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
