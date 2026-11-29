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
    assert_eq!(v, 7);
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
    assert!(c.validate().is_ok());

    let Message::Status(s) = one_message("msg_status") else { panic!() };
    assert_eq!(s.firmware, [1, 2, 3]);
    assert_eq!(s.config_echo, c.encode());
    assert_eq!((s.state.boot_count, s.state.session_count, s.state.tamper_count), (7, 42, 0));
    assert_eq!((s.chain_before[0], s.chain_before[31]), (0x40, 0x5F));
    assert_eq!(s.recent_boots, [0, 0, 5, 6, 6, 6, 7, 7]);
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
