use loom_core::*;
use serde_json::{from_value, json, to_value};
use std::path::Path;

#[test]
fn relocation_never_rekeys_on_volume_or_hash_hints() {
    let mut id = EnvIdentity {
        env_id: "one".into(),
        last_known_path: "root".into(),
        volume_fingerprint: "a".into(),
        path_hash: [0; 16],
    };
    for (old, result) in [
        (OldPath::SameEnvironment, Relocation::Copy),
        (OldPath::Missing, Relocation::Moved),
        (OldPath::OtherEnvironment, Relocation::Ambiguous),
        (OldPath::Unknown, Relocation::Ambiguous),
    ] {
        id.volume_fingerprint.push('b');
        id.path_hash[0] += 1;
        assert_eq!(
            relocation(&id, Path::new("root"), old),
            Relocation::Unchanged
        );
        assert_eq!(relocation(&id, Path::new("moved"), old), result);
    }
}

#[test]
fn policy_round_trip_rejects_partial_and_reserved_forms() {
    let raw = json!({
        "schema_version":1,
        "provider":{"mode":"service","idle_exit_secs":60},
        "access":{"cli_workspace_api":true},
        "service_ui":{"show_tray_icon":false},
        "recovery":{"restore_workspace_layout":true},
        "storage":{"strategy":"system"}
    });
    assert_eq!(to_value(Policy::default()).unwrap(), raw);
    assert_eq!(
        from_value::<Policy>(raw.clone()).unwrap(),
        Policy::default()
    );
    for key in raw.as_object().unwrap().keys() {
        let mut copy = raw.clone();
        copy.as_object_mut().unwrap().remove(key);
        assert!(from_value::<Policy>(copy).is_err());
    }
    let mut malformed = raw.clone();
    malformed["access"]["allow_all"] = json!(true);
    assert!(from_value::<Policy>(malformed).is_err());
    for ptr in [
        "/schema_version",
        "/provider/idle_exit_secs",
        "/storage/strategy",
    ] {
        let mut copy = raw.clone();
        *copy.pointer_mut(ptr).unwrap() = if ptr.ends_with("strategy") {
            json!("safe")
        } else {
            json!(0)
        };
        assert_eq!(
            from_value::<Policy>(copy).unwrap().validate(),
            Err(ErrorCode::PolicyReloadFailed)
        );
    }
}

#[test]
fn policy_revisions_distinguish_access_from_configuration() {
    let base = Policy::default();
    for mask in 0..32 {
        let mut p = base.clone();
        p.access.cli_workspace_api = mask & 1 == 0;
        p.service_ui.show_tray_icon = mask & 2 != 0;
        p.recovery.restore_workspace_layout = mask & 4 == 0;
        if mask & 8 != 0 {
            p.provider.mode = ProviderMode::Local
        }
        if mask & 16 != 0 {
            p.provider.idle_exit_secs = 5
        }
        p.validate().unwrap();
        assert_eq!(
            PolicyDiff::between(&base, &p),
            PolicyDiff {
                policy_changed: mask != 0,
                auth_changed: mask & 1 != 0
            }
        );
        assert_eq!(
            PolicyDiff::between(&p, &base),
            PolicyDiff::between(&base, &p)
        );
    }
}

#[test]
fn three_principals_no_ambient_access() {
    use Access::*;
    let actions = [
        ControlPlane,
        Workspace,
        Current("t"),
        Current("x"),
        AgentEmit("t"),
        AgentEmit("x"),
    ];
    for (principal, expected) in [
        (Principal::Owner, [true; 6]),
        (
            Principal::TerminalPrincipal("t".into()),
            [false, false, true, false, true, false],
        ),
        (Principal::UnknownPrincipal, [false; 6]),
    ] {
        assert_eq!(
            actions.map(|a| principal.allows(a, &Policy::default())),
            expected
        );
        for p in [
            Policy::restricted(),
            Policy {
                schema_version: 0,
                ..Policy::default()
            },
        ] {
            assert_eq!(
                actions.map(|a| principal.allows(a, &p)),
                [expected[0], false, false, false, false, false]
            )
        }
    }
}

#[test]
fn loom_error_snapshots_have_machine_facts_only() {
    use ErrorCode::*;
    let codes = [
        NotFound,
        Ambiguous,
        InstanceChanged,
        AccessDenied,
        ControlRevoked,
        Conflict,
        ProviderUnavailable,
        ProviderStopping,
        StartUnknown,
        Busy,
        WaitTimeout,
        DeliveryUnknown,
        CursorExpired,
        ResultExpired,
        StorageFault,
        PolicyReloadFailed,
        ProtocolMismatch,
    ];
    let names = "NotFound Ambiguous InstanceChanged AccessDenied ControlRevoked Conflict ProviderUnavailable ProviderStopping StartUnknown Busy WaitTimeout DeliveryUnknown CursorExpired ResultExpired StorageFault PolicyReloadFailed ProtocolMismatch";
    assert_eq!(names.split_whitespace().count(), codes.len());
    for (code, name) in codes.into_iter().zip(names.split_whitespace()) {
        let error = LoomError {
            code,
            target: Some("t".into()),
            request_id: Some("r".into()),
            detail: "fixture_fact".into(),
        };
        let raw = to_value(&error).unwrap();
        assert_eq!(
            raw,
            json!({"code":name,"target":"t","request_id":"r","detail":"fixture_fact"})
        );
        assert_eq!(from_value::<LoomError>(raw.clone()).unwrap(), error);
        for field in ["suggestion", "next_step"] {
            let mut extra = raw.clone();
            extra[field] = json!("retry");
            assert!(from_value::<LoomError>(extra).is_err());
        }
        for prose in ["", "Please try again", "请稍后重试"] {
            assert!(to_value(LoomError::new(code, prose)).is_err());
            let mut invalid = raw.clone();
            invalid["detail"] = json!(prose);
            assert!(from_value::<LoomError>(invalid).is_err());
        }
    }
}
