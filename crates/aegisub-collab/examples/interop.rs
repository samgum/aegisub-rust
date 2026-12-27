//! CI peer for the pinned upstream C++ implementation. No relay, files or credentials.
use aegisub_collab::{
    apply_ops, base64url_decode, base64url_encode, build_lan_welcome, compute_document_hash,
    compute_inverse_ops, decode_app_message, deserialize_ops, encode_app_message,
    generate_invite_code, generate_room_key, serialize_ops, unwrap_room_key_from_invite,
    wrap_room_key_for_invite, CollabController, DialogueSnapshot, DocumentShadow, ExtradataEntry,
    FieldMask, NonceReplayFilter, Role, SyncOp, FLAG_BROADCAST, FLAG_COMPRESSED,
    FLAG_ENCRYPTED_E2E, FLAG_EXCLUDE_SELF,
};
use serde_json::json;
use std::io::Write;
use std::process::{Command, Stdio};

const HOST: u32 = 0x01020304;
const PEER: u32 = 0x05060708;
const SEQUENCE: u32 = 0x10203040;
const UID: u64 = 18_000_000_000_000_000_001;

fn fixture() -> (DocumentShadow, Vec<SyncOp>) {
    let first = DialogueSnapshot {
        uid: UID,
        start_ms: 120,
        end_ms: 1470,
        margin: [12, 34, 56],
        actor: "小林".into(),
        layer: 3,
        text: r"{\pos(640,590)}海風\Nあいう・".repeat(40),
        extradata_ids: vec![2],
        ..Default::default()
    };
    let second = DialogueSnapshot {
        uid: UID + 1,
        comment: true,
        text: "Retired note".into(),
        ..Default::default()
    };
    let before = DocumentShadow {
        info: vec![("Title".into(), "港口".into())],
        styles_raw: vec!["Style: Default,Arial,48".into()],
        line_order: vec![first.uid, second.uid],
        lines: [(first.uid, first.clone()), (second.uid, second)].into(),
        extradata: vec![ExtradataEntry {
            id: 2,
            key: "tag".into(),
            value: "red".into(),
        }],
        next_extradata_id: 3,
    };
    let operations = vec![
        SyncOp::LineInsert {
            uid: UID + 2,
            after_uid: UID,
            line: DialogueSnapshot {
                uid: UID + 2,
                text: "新行".into(),
                effect: "karaoke".into(),
                ..Default::default()
            },
        },
        SyncOp::LineDelete { uid: UID + 1 },
        SyncOp::LinePatch {
            uid: UID,
            field_mask: FieldMask::TEXT | FieldMask::END,
            line: DialogueSnapshot {
                text: r"{\kf30}新的台词\NNew line".repeat(32),
                end_ms: 2550,
                ..first
            },
        },
        SyncOp::LineOrder {
            order: vec![UID + 2, UID],
        },
        SyncOp::StylesReplace {
            styles_raw: vec!["Style: Default,Noto Sans CJK SC,51".into()],
        },
        SyncOp::InfoReplace {
            info: vec![("Title".into(), "Updated".into())],
        },
        SyncOp::ExtradataReplace {
            extradata: vec![ExtradataEntry {
                id: 2,
                key: "tag".into(),
                value: "蓝色".into(),
            }],
            next_extradata_id: 4,
        },
    ];
    (before, operations)
}

fn main() {
    let (before, ops) = fixture();
    let mut after = before.clone();
    apply_ops(&mut after, &ops);
    let snapshot = json!({
        "t": "snapshot_full", "host_epoch": 1, "rev": 1, "project_name": "字幕测试.ass",
        "doc": before.to_json()
    });
    let commit = json!({
        "t": "op_commit", "host_epoch": 1, "rev": 2, "author_id": HOST,
        "ops": serialize_ops(&ops), "hash": compute_document_hash(&after)
    });
    let chat =
        json!({"t":"chat","peer_id":HOST,"name":"小林","text":"Hello! 你好！","ts": 1700000000});

    let invite = generate_invite_code();
    let key = generate_room_key();
    let mut child = Command::new(std::env::args_os().nth(1).expect("C++ peer path"))
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .expect("start pinned C++ peer");
    {
        let mut input = child.stdin.take().unwrap();
        writeln!(input, "{invite}").unwrap();
        writeln!(
            input,
            "{}",
            wrap_room_key_for_invite(&invite, "test-rust", &key)
        )
        .unwrap();
        for (index, msg) in [&snapshot, &commit, &chat].into_iter().enumerate() {
            let broadcast = index == 1;
            let frame = encode_app_message(
                msg,
                Some(&key),
                HOST,
                PEER,
                SEQUENCE + index as u32,
                broadcast,
                broadcast,
            );
            writeln!(input, "{}", base64url_encode(&frame)).unwrap();
        }
    }
    let output = child.wait_with_output().expect("read C++ peer output");
    assert!(output.status.success(), "C++ peer failed");
    let text = std::str::from_utf8(&output.stdout).expect("base64url output");
    let mut replies = text.lines();
    let wrapped = replies.next().expect("wrapped return key");
    assert!(unwrap_room_key_from_invite(&invite, "TEST-RUST", wrapped) == Some(key));

    // Feed real upstream replies into the Rust application controller as
    // well as its standalone wire decoder. No transport is started.
    let (mut controller, _ui) = CollabController::new("Rust");
    controller
        .start_lan_peer("127.0.0.1", 36921, "Rust", None, Some(invite))
        .unwrap();
    controller.on_transport_connected();
    let welcome = build_lan_welcome(
        HOST,
        PEER,
        "TEST-RUST",
        Role::Editor,
        Role::Editor.default_perm_mask(),
        Some(wrapped),
        None,
    );
    controller.handle_control_json(0, &welcome, 0);
    assert!(controller.room_key() == Some(&key));
    let _ = controller.drain_outgoing();

    let mut filter = NonceReplayFilter::new();
    let mut receive = |seq: u32, broadcast: bool, compressed: bool| {
        let frame = base64url_decode(replies.next().expect("missing C++ frame")).expect("frame");
        let decoded = decode_app_message(&frame, Some(&key), Some(&mut filter), None)
            .expect("decode upstream frame");
        let mut flags = FLAG_ENCRYPTED_E2E;
        if compressed {
            flags |= FLAG_COMPRESSED;
        }
        if broadcast {
            flags |= FLAG_BROADCAST | FLAG_EXCLUDE_SELF;
        }
        assert_eq!(decoded.header.flags, flags);
        assert_eq!(decoded.header.seq, seq);
        assert_eq!(decoded.sender_peer_id, PEER);
        assert_eq!(decoded.header.to_peer_id, if broadcast { 0 } else { HOST });
        assert_eq!(decoded.header.reserved, 0);
        controller
            .handle_binary_frame(0, &frame, i64::from(seq))
            .expect("controller dispatch");
        if seq == SEQUENCE {
            assert_eq!(controller.revision(), 2);
            assert_eq!(controller.shadow(), &after);
        } else if seq == SEQUENCE + 1 {
            assert_eq!(controller.revision(), 3);
            assert_eq!(controller.shadow(), &before);
        }
        decoded.message
    };
    let reply = receive(SEQUENCE, false, true);
    assert_eq!(reply["t"], "snapshot_full");
    assert_eq!(reply["rev"], 2);
    assert_eq!(reply["project_name"], "字幕测试.ass");
    let mut result = DocumentShadow::from_json(&reply["doc"]);
    assert_eq!(result, after);
    let undo = receive(SEQUENCE + 1, true, true);
    assert_eq!(undo["t"], "op_commit");
    assert_eq!(undo["author_id"], PEER);
    let inverse = deserialize_ops(&undo["ops"]);
    assert_eq!(inverse, compute_inverse_ops(&before, &ops));
    apply_ops(&mut result, &inverse);
    assert_eq!(result, before);
    assert_eq!(undo["hash"], compute_document_hash(&result));
    assert_eq!(receive(SEQUENCE + 2, false, false), chat);
    assert_eq!(receive(SEQUENCE + 3, true, true)["t"], "room_state");
    let repeated = receive(SEQUENCE + 4, true, true);
    assert!(replies.next().is_none());
    let update = deserialize_ops(&repeated["ops"]);
    assert!(matches!(
        update.as_slice(),
        [SyncOp::LineInsert { uid: UID, .. }]
    ));
    apply_ops(&mut result, &update);
    assert_eq!(result.line_order, before.line_order);
    assert_eq!(result.lines[&UID].actor, "美咲");
    assert_eq!(result.lines[&UID].margin, [7, 8, 9]);
    assert!(result.lines[&UID].text.starts_with("原位更新"));
    assert_eq!(repeated["hash"], compute_document_hash(&result));
    assert_eq!(controller.revision(), 4);
    assert_eq!(controller.shadow(), &result);
    assert!(
        controller.drain_outgoing().is_empty(),
        "unexpected resync request"
    );
    let members = controller.members();
    assert_eq!(members.len(), 7);
    for role in [
        Role::Host,
        Role::CoHost,
        Role::Editor,
        Role::Timer,
        Role::Translator,
        Role::Typesetter,
        Role::Viewer,
    ] {
        let member = members
            .iter()
            .find(|m| m.role == role)
            .expect("upstream role");
        assert_eq!(member.perm_mask, role.default_perm_mask());
    }
    assert_eq!(controller.engine().line_locks.get(&UID), Some(&PEER));
    println!("C++ and Rust exchanged encrypted direct and broadcast frames, compressed snapshots, all seven edits, undo, Unicode chat, roles, line locks and repeated UID updates");
}
