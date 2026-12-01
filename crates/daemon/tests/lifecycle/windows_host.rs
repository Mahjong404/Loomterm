use super::{Instance, observe_idle_exit, response};

pub(super) fn check_production_start() {
    let instance = Instance::new();
    let output = instance.output(&["start", "--require-independent"]);
    let message = String::from_utf8_lossy(&output.stderr);
    if !output.status.success()
        && let Some(detail) = message
            .trim()
            .strip_prefix("loomterm-daemon: start independent Daemon process: Windows Job policy: ")
    {
        assert!(!instance.output(&["status"]).status.success());
        println!("LOOMTERM_HOST_RESULT=BLOCKED_ENV: {detail}");
        return;
    }
    let ready = response(output);
    assert_eq!(ready["phase"], "ready");
    assert_eq!(ready["instance"]["lifecycle"], "independent");
    let wait = observe_idle_exit(&instance, ready["instance"]["pid"].as_u64().unwrap() as u32);
    assert_eq!(instance.call(&["stop"])["phase"], "stopped");
    wait();
}
