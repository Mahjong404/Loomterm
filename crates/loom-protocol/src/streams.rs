use super::*;

fn pair(total: usize) -> (MediaRequest, MediaHeader) {
    let grant = Tickets::default()
        .issue("instance", "lease", "sub", "view")
        .unwrap();
    (
        MediaRequest {
            grant,
            image_id: Some(9),
            base_rev: Some(5),
        },
        MediaHeader {
            instance_id: "instance".into(),
            subscription_id: "sub".into(),
            view_id: "view".into(),
            base_rev: Some(5),
            revision: 5,
            image_id: Some(9),
            total,
        },
    )
}

#[test]
fn streams_do_not_interchange_and_legacy_gets_a_decodable_mismatch() {
    let mut buf = Vec::new();
    let hello = Hello {
        version: 1,
        env_id: "e".into(),
        instance_id: "i".into(),
    };
    send(&mut buf, &hello).unwrap();
    buf[0] = 0;
    assert!(matches!(receive_open(&mut &buf[..]), Ok(Open::Legacy)));
    buf.clear();
    reject_legacy(&mut buf).unwrap();
    assert_eq!(
        u32::from_be_bytes(buf[..4].try_into().unwrap()) as usize,
        buf.len() - 4
    );
    assert_eq!(
        serde_json::from_slice::<Result<Hello>>(&buf[4..])
            .unwrap()
            .unwrap_err()
            .code,
        ErrorCode::ProtocolMismatch
    );
    buf.clear();
    let (request, _) = pair(1);
    send_media_open(&mut buf, &request).unwrap();
    assert!(matches!(receive_open(&mut &buf[..]), Ok(Open::Media(_))));
    assert_eq!(
        receive::<MediaRequest>(&mut &buf[..]).err().unwrap().code,
        ErrorCode::ProtocolMismatch
    );
    buf.clear();
    send(&mut buf, &"x".repeat(CONTROL_LIMIT - 2)).unwrap();
    let mut header = buf[..4].to_vec();
    header[3] = 1;
    assert_eq!(
        receive::<String>(&mut &header[..]).unwrap_err().code,
        ErrorCode::ProtocolMismatch
    );
    buf.clear();
    assert!(send(&mut buf, &"x".repeat(CONTROL_LIMIT)).is_err());
    assert!(buf.is_empty());
}

#[test]
fn single_use_tickets_are_scoped_and_expire_on_revocation_or_reissue() {
    let mut tickets = Tickets::default();
    let issue = |t: &mut Tickets| t.issue("instance", "lease", "sub", "view").unwrap();
    let first = issue(&mut tickets);
    let second = issue(&mut tickets);
    assert!(tickets.redeem(&first).is_err());
    tickets.redeem(&second).unwrap();
    assert!(tickets.redeem(&second).is_err());
    let mut other = issue(&mut tickets);
    other.gui_lease_id = "other".into();
    assert!(tickets.redeem(&other).is_err());
    let grant = issue(&mut tickets);
    tickets.revoke("lease");
    assert!(tickets.redeem(&grant).is_err());
}

#[test]
fn raw_binary_is_reassembled_once_and_charged_until_release() {
    let bytes = (0..MEDIA_LIMIT * 2 + 193)
        .map(|i| i as u8)
        .collect::<Vec<_>>();
    let (request, header) = pair(bytes.len());
    let mut wire = Vec::new();
    send_media_header(&mut wire, &Ok(header)).unwrap();
    let start = wire.len();
    send_chunks(&mut wire, &bytes, || true).unwrap();
    assert_eq!(wire.len() - start, bytes.len() + 3 * 8);
    let budget = Budget::new(bytes.len());
    let obj = receive_object(&mut &wire[..], &request, &budget).unwrap();
    assert_eq!(obj.bytes(), bytes);
    assert_eq!(budget.used(), bytes.len());
    assert!(matches!(budget.clone().reserve(1),Err(e) if e.code==ErrorCode::Busy));
    assert!(budget.reserve(usize::MAX).is_err());
    drop(obj);
    assert_eq!(budget.used(), 0);
    for fault in [start + 7, start + MEDIA_LIMIT + 4 + 7] {
        wire[fault] ^= 1;
        assert_eq!(
            receive_object(&mut &wire[..], &request, &budget)
                .unwrap_err()
                .code,
            ErrorCode::CursorExpired
        );
        assert_eq!(budget.used(), 0);
        wire[fault] ^= 1;
    }
    wire.pop();
    assert!(receive_object(&mut &wire[..], &request, &budget).is_err());
    assert_eq!(budget.used(), 0);
}

#[test]
fn invalid_or_missing_delta_base_never_replaces_a_snapshot() {
    let (mut request, mut header) = pair(128);
    request.image_id = None;
    header.image_id = None;
    header.revision = 6;
    header.verify(&request).unwrap();
    for field in [
        "instance",
        "subscription",
        "view",
        "revision",
        "base",
        "budget",
    ] {
        let mut bad = header.clone();
        match field {
            "instance" => bad.instance_id.push('!'),
            "subscription" => bad.subscription_id.push('!'),
            "view" => bad.view_id.push('!'),
            "revision" => bad.revision = 5,
            "base" => bad.base_rev = Some(4),
            _ => bad.total = MAX_OBJECT + 1,
        }
        assert!(bad.verify(&request).is_err());
    }
    request.base_rev = None;
    assert!(header.verify(&request).is_err());
    header.base_rev = None;
    header.verify(&request).unwrap();
}

#[test]
fn revoke_cuts_off_the_next_chunk_and_keeps_the_receiver_unpublished() {
    let bytes = vec![0u8; MEDIA_LIMIT];
    let (request, header) = pair(bytes.len());
    let mut wire = Vec::new();
    send_media_header(&mut wire, &Ok(header)).unwrap();
    let mut live = true;
    let e = send_chunks(&mut wire, &bytes, || std::mem::take(&mut live)).unwrap_err();
    assert_eq!(e.code, ErrorCode::ControlRevoked);
    let budget = Budget::new(bytes.len());
    assert!(receive_object(&mut &wire[..], &request, &budget).is_err());
    assert_eq!(budget.used(), 0);
}
