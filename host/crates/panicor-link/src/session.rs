//! An established TLS session carrying application messages.

use std::io::{self, Read, Write};
use std::os::fd::AsRawFd;
use std::sync::Arc;
use std::time::Instant;

use panicor_proto::app::{Message, MessageDecoder};
use panicor_proto::link::Mode;
use rustls::{ClientConfig, ClientConnection, Connection, ServerConfig, ServerConnection};

use crate::framed::Framed;
use crate::LinkError;

pub struct Session<F> {
    conn: Connection,
    io: Framed<F>,
    plain: MessageDecoder,
    /// Where the device's LOG lines go (PLAN.md C31); recv() never returns them.
    log_sink: Option<Box<dyn FnMut(&panicor_proto::app::DeviceLog) + Send>>,
    /// Host side of the update mode: no LOG there (protocol.md, "sessions only").
    update_mode: bool,
}

impl<F> std::fmt::Debug for Session<F> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("Session")
    }
}

impl<F: Read + Write + AsRawFd> Session<F> {
    /// Host role: HELLO(session), then TLS client handshake, both until `deadline`.
    pub fn connect(io: Framed<F>, cfg: Arc<ClientConfig>, deadline: Instant) -> Result<Self, LinkError> {
        Self::connect_mode(io, Mode::Session, cfg, deadline)
    }

    /// Host role in the update mode (frozen since 1.0): same TLS, only update messages.
    pub fn connect_update(io: Framed<F>, cfg: Arc<ClientConfig>, deadline: Instant) -> Result<Self, LinkError> {
        Self::connect_mode(io, Mode::Update, cfg, deadline)
    }

    fn connect_mode(mut io: Framed<F>, mode: Mode, cfg: Arc<ClientConfig>, deadline: Instant) -> Result<Self, LinkError> {
        io.hello(mode, deadline)?;
        let conn = ClientConnection::new(cfg, crate::tls::device_server_name())?;
        let mut s = Self { conn: conn.into(), io, plain: MessageDecoder::new(), log_sink: None, update_mode: mode == Mode::Update };
        s.handshake(deadline)?;
        Ok(s)
    }

    /// Device role (simulator): HELLO_ACK has already been sent by the caller. On failure the
    /// transport is handed back, so the device can wait for the next HELLO.
    #[allow(clippy::type_complexity)]
    pub fn accept(io: Framed<F>, cfg: Arc<ServerConfig>, deadline: Instant) -> Result<Self, Box<(LinkError, Framed<F>)>> {
        let conn = match ServerConnection::new(cfg) {
            Ok(c) => c,
            Err(e) => return Err(Box::new((e.into(), io))),
        };
        let mut s = Self { conn: conn.into(), io, plain: MessageDecoder::new(), log_sink: None, update_mode: false };
        match s.handshake(deadline) {
            Ok(()) => Ok(s),
            Err(e) => Err(Box::new((e, s.io))),
        }
    }

    /// The peer's end-entity public key (host side: the device's epoch key).
    pub fn peer_point(&self) -> Option<[u8; 65]> {
        crate::ids::cert_point(self.conn.peer_certificates()?.first()?)
    }

    /// The certificate chain the peer presented (DER, end entity first), for inspection
    /// tools; verification happened in the handshake.
    /// The device's identity key (IK, second certificate of its chain; pinned by the TLS
    /// verification) as an uncompressed P-256 point.
    pub fn peer_ik_point(&self) -> Option<[u8; 65]> {
        crate::ids::cert_point(self.conn.peer_certificates()?.get(1)?)
    }

    pub fn peer_chain(&self) -> Vec<Vec<u8>> {
        self.conn.peer_certificates().map(|c| c.iter().map(|d| d.as_ref().to_vec()).collect()).unwrap_or_default()
    }

    pub fn framed(&self) -> &Framed<F> {
        &self.io
    }

    /// Give the transport back after the session ended (device side: next HELLO).
    pub fn into_framed(self) -> Framed<F> {
        self.io
    }

    fn handshake(&mut self, deadline: Instant) -> Result<(), LinkError> {
        self.io.set_deadline(Some(deadline));
        while self.conn.is_handshaking() {
            self.flush_tls()?;
            if self.conn.is_handshaking() {
                self.read_some()?;
            }
        }
        self.flush_tls()
    }

    fn flush_tls(&mut self) -> Result<(), LinkError> {
        while self.conn.wants_write() {
            self.conn.write_tls(&mut self.io).map_err(|e| self.map_io(e))?;
        }
        self.io.flush().map_err(LinkError::Io)
    }

    fn map_io(&mut self, e: io::Error) -> LinkError {
        if let Some(t) = self.io.transport_error.take() {
            return t;
        }
        LinkError::from_io(e)
    }

    /// Read one chunk of TLS input and process it.
    fn read_some(&mut self) -> Result<(), LinkError> {
        let n = self.conn.read_tls(&mut self.io).map_err(|e| self.map_io(e))?;
        if n == 0 {
            return Err(LinkError::Eof);
        }
        match self.conn.process_new_packets() {
            Ok(state) => {
                if state.peer_has_closed() {
                    return Err(LinkError::PeerClosed);
                }
                Ok(())
            }
            Err(e) => {
                // Best effort: tell the peer why.
                let _ = self.flush_tls();
                Err(LinkError::Tls(e))
            }
        }
    }

    pub fn send(&mut self, msg: &Message) -> Result<(), LinkError> {
        self.conn.writer().write_all(&msg.encode()).map_err(LinkError::Io)?;
        self.flush_tls()
    }

    /// Send the device's LOG lines to `sink` (default: dropped).
    pub fn set_log_sink(&mut self, sink: impl FnMut(&panicor_proto::app::DeviceLog) + Send + 'static) {
        self.log_sink = Some(Box::new(sink));
    }

    /// Next application message, or `LinkError::Timeout` once `deadline` passes. LOG lines
    /// are handed to the log sink, not returned.
    pub fn recv(&mut self, deadline: Instant) -> Result<Message, LinkError> {
        self.io.set_deadline(Some(deadline));
        loop {
            if let Some(m) = self.plain.next_message()? {
                if let Message::Log(l) = &m {
                    if self.update_mode {
                        return Err(LinkError::Unexpected("LOG in the update mode"));
                    }
                    if let Some(sink) = self.log_sink.as_mut() {
                        sink(l);
                    }
                    // a flood of LOG must not hide that nothing else arrives in time
                    if Instant::now() >= deadline {
                        return Err(LinkError::Timeout);
                    }
                    continue;
                }
                return Ok(m);
            }
            let mut buf = [0u8; 512];
            match self.conn.reader().read(&mut buf) {
                Ok(0) => return Err(LinkError::PeerClosed),
                Ok(n) => {
                    self.plain.push(&buf[..n]);
                    continue;
                }
                Err(e) if e.kind() == io::ErrorKind::WouldBlock => {}
                Err(e) => return Err(LinkError::Io(e)),
            }
            self.read_some()?;
        }
    }

    /// Bypass TLS and framing (test hook for protocol-error handling).
    pub fn write_raw(&mut self, bytes: &[u8]) -> io::Result<()> {
        self.io.port_mut().write_all(bytes)
    }

    /// Send close_notify (best effort).
    pub fn close(&mut self) {
        self.conn.send_close_notify();
        let _ = self.flush_tls();
    }
}
