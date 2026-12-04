//! Decode and re-encode the shared vectors in docs/test-vectors/vectors.txt.

use panicor_proto::app::{update, DeviceState, Message, MessageDecoder};
use panicor_proto::link::{Decoder, Kind};
use panicor_proto::{parse_hex, prov};

const VECTORS: &str = include_str!("../../../../docs/test-vectors/vectors.txt");

fn vector(name: &str) -> Vec<u8> {
    VECTORS
        .lines()
        .filter(|l| !l.starts_with('#'))
        .find_map(|l| {
            let (n, h) = l.split_once('=')?;
            (n.trim() == name).then(|| parse_hex(h.trim()).expect("valid hex"))
        })
        .unwrap_or_else(|| panic!("vector {name} missing"))
}

fn one_frame(name: &str) -> (Kind, Vec<u8>) {
    let wire = vector(name);
    let mut d = Decoder::new();
    d.push(&wire);
    let f = d.next_frame().unwrap().unwrap();
    assert_eq!(d.pending(), 0);
    let mut re = Vec::new();
    panicor_proto::link::encode(f.kind, &f.payload, &mut re).unwrap();
    assert_eq!(re, wire, "{name} re-encodes identically");
    (f.kind, f.payload)
}

fn one_message(name: &str) -> Message {
    let wire = vector(name);
    let mut d = MessageDecoder::new();
    d.push(&wire);
    let m = d.next_message().unwrap().unwrap();
    assert_eq!(m.encode(), wire, "{name} re-encodes identically");
    m
}

#[test]
fn link_vectors() {
    let v = panicor_proto::PROTOCOL_VERSION;
    assert_eq!(v, 12);
    assert_eq!(one_frame("link_hello_session"), (Kind::Hello, vec![v, 1]));
    assert_eq!(one_frame("link_hello_provision"), (Kind::Hello, vec![v, 2]));
    assert_eq!(one_frame("link_hello_ack_ok"), (Kind::HelloAck, vec![v, 1, 0]));
    assert_eq!(one_frame("link_tls_3"), (Kind::Tls, vec![0x16, 0x03, 0x03]));
    assert_eq!(one_frame("link_prov_req_info"), (Kind::ProvReq, vec![1]));
    assert_eq!(vector("link_hello_session"), panicor_proto::link::hello(panicor_proto::link::Mode::Session));

    for (name, burn) in [("link_prov_req_genkey", false), ("link_prov_req_genkey_burn", true)] {
        let (kind, payload) = one_frame(name);
        assert_eq!(kind, Kind::ProvReq);
        assert_eq!(payload[0], prov::CMD_GENKEY);
        assert_eq!(prov::genkey::parse(&payload[1..]), Ok(burn), "{name}");
        assert_eq!(payload[1..], prov::genkey::request(burn), "{name}");
    }
}

#[test]
fn message_vectors() {
    let Message::Config(c) = one_message("msg_config") else { panic!() };
    assert_eq!((c.frame_rate_hz, c.sensor_rate_hz, c.debounce_samples), (50, 100, 3));
    assert_eq!(c.mag_delta_cut, 1000);
    assert_eq!(c.nonce[0], 0xA0);
    assert_eq!(c.nonce[15], 0xAF);
    assert_eq!(c.inputs, panicor_proto::app::input::SWITCH);
    assert!(c.validate().is_ok());
    assert!(panicor_proto::app::Config { inputs: 2, ..c }.validate().is_err());
    assert_eq!(c.sensor_label, std::array::from_fn(|i| 0xC0 + i as u8));

    let Message::Status(s) = one_message("msg_status") else { panic!() };
    assert_eq!(s.firmware, [1, 2, 3]);
    assert_eq!(s.config_echo, c.encode());
    assert_eq!((s.state.boot_count, s.state.session_count, s.state.tamper_count), (7, 42, 0));
    assert_eq!((s.chain_before[0], s.chain_before[31]), (0x40, 0x5F));
    assert_eq!(s.recent_boots, [0, 0, 5, 6, 6, 6, 7, 7]);
    assert_eq!(s.sensor_label, std::array::from_fn(|i| 0xD0 + i as u8));
    assert_eq!(
        panicor_proto::app::state_flag::describe(s.state.flags),
        "secure-boot,flash-encryption,jtag-disabled,secure-download,efuse-identity"
    );

    let Message::Telemetry(t) = one_message("msg_telemetry") else { panic!() };
    assert_eq!(t.seq, 0x0102_0304);
    assert_eq!(t.state, DeviceState::Quiet);
    assert_eq!(t.gyro_mrad_s, [-5, 6, -7]);
    assert_eq!(t.rotation_q14, [0, 0, 16383, -1]);

    let Message::Telemetry(t) = one_message("msg_telemetry_motion") else { panic!() };
    assert_eq!(t.state, DeviceState::Motion);
    assert_eq!(t.reasons, panicor_proto::app::reason::GYRO | panicor_proto::app::reason::TILT);

    let Message::Status(s) = one_message("msg_status_tampered") else { panic!() };
    assert_eq!(s.result, panicor_proto::app::status_result::TAMPERED);
    assert_eq!((s.state.session_count, s.state.tamper_count), (43, 1));
    assert!(s.state.flags & panicor_proto::app::state_flag::TAMPER_MARKER != 0);
    let Message::Telemetry(t) = one_message("msg_telemetry_tamper") else { panic!() };
    assert_eq!(t.state, DeviceState::SensorFault);
    assert_eq!(t.reasons, panicor_proto::app::reason::TAMPER);
    assert_eq!(panicor_proto::app::reason::describe(t.reasons), "tamper");

    let Message::Challenge(c) = one_message("msg_challenge") else { panic!() };
    assert_eq!((c[0], c[31]), (0x00, 0x1F));
    let Message::Response(sig) = one_message("msg_response") else { panic!() };
    assert_eq!((sig.len(), sig[0], sig[69]), (70, 0x30, 0x22));

    let Message::Telemetry(t) = one_message("msg_telemetry_magnetic") else { panic!() };
    assert_eq!(t.state, DeviceState::Motion);
    assert_eq!(t.reasons, panicor_proto::app::reason::MAGNETIC);
    assert_eq!(t.mag_delta_max_cut, 1234);
    assert_eq!(t.mag_cut, [2600, -300, 4100]);
    assert_eq!(panicor_proto::app::reason::describe(t.reasons), "magnetic");
}

#[test]
fn update_vectors() {
    let sha: [u8; 32] = core::array::from_fn(|i| 0xA0 + i as u8);
    assert_eq!(one_message("msg_update_begin"), Message::UpdateBegin { size: 458_752, secure_version: 1, sha256: sha });
    let chunk: Vec<u8> = (0x30..0x30 + 37).collect();
    assert_eq!(one_message("msg_update_data"), Message::UpdateData { offset: 720, data: chunk });
    assert_eq!(one_message("msg_update_end"), Message::UpdateEnd);
    assert_eq!(one_message("msg_update_ack"), Message::UpdateAck { stage: update::STAGE_DATA, status: update::OK, offset: 757 });
    assert_eq!(
        one_message("msg_update_ack_refused"),
        Message::UpdateAck { stage: update::STAGE_BEGIN, status: update::OLDER_VERSION, offset: 0 }
    );
    // strict: a non-zero byte in the padding of UPDATE_DATA is a protocol error
    let mut bad = vector("msg_update_data");
    let last = bad.len() - 1;
    bad[last] = 1;
    let mut d = MessageDecoder::new();
    d.push(&bad);
    assert!(d.next_message().is_err());
}

/// Update mode (C30b.6): FROZEN since firmware 1.0. The fixed hex is the contract every host
/// and firmware keep; vectors.txt must still produce it and the codecs must match it.
const FROZEN: &[(&str, &str)] = &[
    ("link_hello_update", "504b0102000103"),
    ("link_hello_ack_update", "504b020300010300"),
    ("msg_update_query", "150400000000"),
    ("msg_update_confirm", "160400000000"),
    ("msg_update_ack_confirm", "04080400000000000000"),
    ("msg_update_state", "058001000000312e302e3000000000000000000000000000000000000000000000000000000070616e69636f720000000000000000000000000000000000000000000000000002000000010000000100000001013e00080000002b00000000000000606162636465666768696a6b6c6d6e6f707172737475767778797a7b7c7d7e7f"),
    ("msg_update_begin", "12280000070001000000a0a1a2a3a4a5a6a7a8a9aaabacadaeafb0b1b2b3b4b5b6b7b8b9babbbcbdbebf"),
    ("msg_update_data", "13f8d002000025000000303132333435363738393a3b3c3d3e3f404142434445464748494a4b4c4d4e4f50515253540000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000"),
    ("msg_update_end", "140400000000"),
    ("msg_update_ack", "040802000000f5020000"),
    ("msg_update_begin_bootloader", "172800b0000002000000a0a1a2a3a4a5a6a7a8a9aaabacadaeafb0b1b2b3b4b5b6b7b8b9babbbcbdbebf"),
];

#[test]
fn update_mode_is_frozen() {
    use panicor_proto::app::UpdateState;
    use panicor_proto::link::Mode;
    for (name, hex) in FROZEN {
        assert_eq!(vector(name), parse_hex(hex).unwrap(), "{name} changed: the update mode is frozen");
    }
    assert_eq!(panicor_proto::UPDATE_PROTOCOL_VERSION, 1);
    assert_eq!(Mode::Update as u8, 3);
    assert_eq!(Mode::Update.version(), 1);
    assert_eq!(panicor_proto::link::hello(Mode::Update), parse_hex(FROZEN[0].1).unwrap());

    let msg = |name: &str| {
        let mut d = MessageDecoder::new();
        d.push(&parse_hex(FROZEN.iter().find(|(n, _)| *n == name).unwrap().1).unwrap());
        d.next_message().unwrap().unwrap()
    };
    assert_eq!(msg("msg_update_query"), Message::UpdateQuery);
    assert_eq!(msg("msg_update_confirm"), Message::UpdateConfirm);
    assert_eq!(msg("msg_update_ack_confirm"), Message::UpdateAck { stage: update::STAGE_CONFIRM, status: update::OK, offset: 0 });
    let want = UpdateState {
        update_protocol: 1,
        version: "1.0.0".into(),
        project: "panicor".into(),
        app_secure_version: 2,
        efuse_secure_version: 1,
        bootloader_version: 1,
        pending: true,
        self_check_ok: true,
        flags: 0x003E,
        boot_count: 8,
        session_count: 43,
        tamper_count: 0,
        chain: std::array::from_fn(|i| 0x60 + i as u8),
    };
    assert_eq!(msg("msg_update_state"), Message::UpdateState(want.clone()));
    assert_eq!(Message::UpdateState(want).encode(), parse_hex(FROZEN.iter().find(|(n, _)| *n == "msg_update_state").unwrap().1).unwrap());
    let bl = Message::UpdateBeginBootloader { size: 45056, version: 2, sha256: std::array::from_fn(|i| 0xA0 + i as u8) };
    assert_eq!(msg("msg_update_begin_bootloader"), bl);
    assert_eq!(bl.encode(), vector("msg_update_begin_bootloader"));
    assert_eq!(Message::UpdateQuery.encode(), parse_hex(FROZEN[2].1).unwrap());
    assert_eq!(Message::UpdateConfirm.encode(), parse_hex(FROZEN[3].1).unwrap());
}

#[test]
fn log_vector() {
    use panicor_proto::app::DeviceLog;
    let m = one_message("msg_log");
    let want = DeviceLog { seq: 17, dropped: 2, level: 'W', text: "W (1234) session: session failed: -0x7280".into() };
    assert_eq!(m, Message::Log(want.clone()));
    assert_eq!(Message::Log(want).encode(), vector("msg_log"));
    // strict: padding after the text, bad level
    let mut b = vector("msg_log");
    let last = b.len() - 1;
    b[last] = 1;
    let mut d = MessageDecoder::new();
    d.push(&b);
    assert!(d.next_message().is_err());
}

#[test]
fn attest_vectors() {
    use panicor_proto::app::attest;
    let nonce: [u8; 32] = core::array::from_fn(|i| 0xA0 + i as u8);
    let req = Message::AttestRequest { nonce, offset: 400 };
    assert_eq!(one_message("msg_attest_request"), req);
    assert_eq!(req.encode(), vector("msg_attest_request"));
    let chunk: Vec<u8> = (0..200u32).map(|i| (i * 7) as u8).collect();
    let data = Message::AttestData { status: attest::OK, total: 1234, offset: 400, data: chunk.clone() };
    assert_eq!(one_message("msg_attest_data"), data);
    assert_eq!(data.encode(), vector("msg_attest_data"));
    let last = Message::AttestData { status: attest::OK, total: 1234, offset: 1200, data: chunk[..34].to_vec() };
    assert_eq!(one_message("msg_attest_data_last"), last);
    assert_eq!(last.encode(), vector("msg_attest_data_last"));
    let unsup = Message::AttestData { status: attest::UNSUPPORTED, total: 0, offset: 0, data: vec![] };
    assert_eq!(one_message("msg_attest_data_unsupported"), unsup);
    assert_eq!(unsup.encode(), vector("msg_attest_data_unsupported"));
    // strict: reserved bytes, padding after the data
    for (name, idx) in [("msg_attest_request", 2 + 35), ("msg_attest_data_last", 2 + 8 + 34)] {
        let mut b = vector(name);
        b[idx] = 1;
        let mut d = MessageDecoder::new();
        d.push(&b);
        assert!(d.next_message().is_err(), "{name}");
    }
}

#[test]
fn update_begin_tee_vector() {
    let sha: [u8; 32] = core::array::from_fn(|i| 0xA0 + i as u8);
    let m = Message::UpdateBeginTee { size: 196608, secure_version: 1, sha256: sha };
    assert_eq!(one_message("msg_update_begin_tee"), m);
    assert_eq!(m.encode(), vector("msg_update_begin_tee"));
}
