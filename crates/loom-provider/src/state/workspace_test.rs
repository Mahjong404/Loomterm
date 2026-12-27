use super::*;
use loom_client::ControlSession;
use loom_core::Axis;

#[test]
fn workspace_revision_precedes_launch_and_panels_follow_actual_work() {
    let dir = enrolled();
    let root = dir.path();
    let mut service = ServiceHost::open(root).unwrap();
    with_cleanup(service.host(), |host| {
        drive(host, || {
            let mut client = ControlSession::connect(root).unwrap();
            client.request(Action::Layout).unwrap();
            #[cfg(windows)]
            let argv = vec!["cmd.exe".to_string(), "/d".into(), "/q".into()];
            #[cfg(unix)]
            let argv = vec!["/bin/sh".to_string(), "-s".into()];
            let receipt = client
                .request(Action::New {
                    argv: argv.clone(),
                    cwd: root.into(),
                    background: false,
                    expected_layout_rev: 0,
                })
                .unwrap();
            let id = receipt["terminal_id"].as_str().unwrap();
            let split = |expected_layout_rev| Action::PaneSplit {
                target: format!("pane_{id}"),
                axis: Axis::Vertical,
                argv: argv.clone(),
                cwd: root.into(),
                expected_layout_rev,
            };
            assert_eq!(
                client.request(split(0)).unwrap_err().code,
                ErrorCode::Conflict
            );
            assert_eq!(
                client.request(Action::List).unwrap()["terminals"]
                    .as_array()
                    .unwrap()
                    .len(),
                1
            );
            let second = client.request(split(1)).unwrap();
            let other = second["terminal_id"].as_str().unwrap();
            let snapshot = client.request(Action::Layout).unwrap();
            assert_eq!(snapshot["metadata"][other]["running"], true);
            assert_eq!(snapshot["metadata"][other]["cwd"], serde_json::json!(root));
            assert_eq!(snapshot["workspace"]["layout_rev"], 2);
            client
                .request(Action::PaneDetach {
                    target: format!("pane_{other}"),
                    expected_layout_rev: 2,
                })
                .unwrap();
            client
                .request(Action::PaneAttach {
                    target: format!("pane_{id}"),
                    terminal_id: other.into(),
                    axis: Axis::Horizontal,
                    expected_layout_rev: 3,
                })
                .unwrap();
            let poll = |client: &mut ControlSession, action: Action| {
                let deadline = Instant::now() + TIMEOUT;
                loop {
                    let result = client.request(action.clone()).unwrap();
                    if result["pending"] == false {
                        break result;
                    }
                    assert!(Instant::now() < deadline);
                    thread::sleep(Duration::from_millis(20));
                }
            };
            let repos = poll(&mut client, Action::RepoStatus);
            assert!(repos["groups"].get(id).is_some());
            let files = poll(
                &mut client,
                Action::FilesList {
                    root: root.into(),
                    path: root.into(),
                    generation: 9,
                },
            );
            assert_eq!(files["generation"], 9);
            assert!(files["entries"].is_array(), "{files}");
            let git = poll(
                &mut client,
                Action::GitStatus {
                    path: root.into(),
                    generation: 10,
                },
            );
            assert_eq!(git["generation"], 10);
            assert!(git["changes"].is_array(), "{git}");
            client
                .request(Action::PaneClose {
                    target: format!("pane_{other}"),
                    terminate: true,
                    expected_layout_rev: 4,
                })
                .unwrap();
        });
    });
}
