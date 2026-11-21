//! Link framing on top of a byte port, and a TLS byte-stream view of the TLS frames.

use std::io::{self, Read, Write};
use std::os::fd::AsRawFd;
use std::time::Instant;

use panicor_proto::link::{self, Decoder, Frame, HelloAck, Kind, Mode};

use crate::serial::Port;
use crate::LinkError;

/// Link-framed connection. In session mode it doubles as the transport for rustls
/// (`Read`/`Write` carry TLS bytes only; any other frame kind is a protocol error).
#[derive(Debug)]
pub struct Framed<F> {
    port: Port<F>,
    decoder: Decoder,
    /// TLS bytes received but not yet consumed by rustls.
    tls_in: Vec<u8>,
    tls_in_pos: usize,
    /// First protocol error seen while acting as a TLS transport.
    pub(crate) transport_error: Option<LinkError>,
}

impl<F: Read + Write + AsRawFd> Framed<F> {
    pub fn new(port: Port<F>) -> Self {
        Self { port, decoder: Decoder::new(), tls_in: Vec::new(), tls_in_pos: 0, transport_error: None }
    }

    pub fn port(&self) -> &Port<F> {
        &self.port
    }

    pub fn port_mut(&mut self) -> &mut Port<F> {
        &mut self.port
    }

    pub fn set_deadline(&mut self, deadline: Option<Instant>) {
        self.port.set_deadline(deadline);
    }

    pub fn send(&mut self, kind: Kind, payload: &[u8]) -> Result<(), LinkError> {
        let mut out = Vec::with_capacity(link::HEADER_LEN + payload.len());
        link::encode(kind, payload, &mut out)?;
        self.port.write_all(&out).map_err(LinkError::Io)?;
        self.port.flush().map_err(LinkError::Io)
    }

    /// Receive the next frame, honouring the current deadline.
    pub fn recv(&mut self) -> Result<Frame, LinkError> {
        loop {
            if let Some(f) = self.decoder.next_frame()? {
                return Ok(f);
            }
            let mut buf = [0u8; 1024];
            let n = self.port.read(&mut buf).map_err(LinkError::from_io)?;
            if n == 0 {
                return Err(LinkError::Eof);
            }
            self.decoder.push(&buf[..n]);
        }
    }

    /// Send HELLO and wait for HELLO_ACK until `deadline`.
    pub fn hello(&mut self, mode: Mode, deadline: Instant) -> Result<(), LinkError> {
        self.set_deadline(Some(deadline));
        let mut out = Vec::new();
        link::encode(Kind::Hello, &[panicor_proto::PROTOCOL_VERSION, mode as u8], &mut out)?;
        self.port.write_all(&out).map_err(LinkError::Io)?;
        let f = self.recv()?;
        if f.kind != Kind::HelloAck {
            return Err(LinkError::Unexpected("expected HELLO_ACK"));
        }
        let ack = HelloAck::decode(&f.payload)?;
        if ack.version != panicor_proto::PROTOCOL_VERSION || ack.mode != mode as u8 {
            return Err(LinkError::Unexpected("HELLO_ACK does not match HELLO"));
        }
        if ack.status != link::ack::OK {
            return Err(LinkError::Refused(ack.status));
        }
        Ok(())
    }
}

impl<F: Read + Write + AsRawFd> Read for Framed<F> {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        while self.tls_in_pos == self.tls_in.len() {
            match self.recv() {
                Ok(f) if f.kind == Kind::Tls => {
                    self.tls_in = f.payload;
                    self.tls_in_pos = 0;
                }
                Ok(_) => {
                    self.transport_error = Some(LinkError::Unexpected("non-TLS frame during session"));
                    return Err(io::Error::new(io::ErrorKind::InvalidData, "non-TLS frame"));
                }
                Err(LinkError::Eof) => return Ok(0),
                Err(LinkError::Timeout) => {
                    return Err(io::Error::new(io::ErrorKind::TimedOut, "deadline"))
                }
                Err(LinkError::Interrupted) => {
                    return Err(io::Error::new(io::ErrorKind::Interrupted, "interrupted"))
                }
                Err(LinkError::Io(e)) => return Err(e),
                Err(e) => {
                    self.transport_error = Some(e);
                    return Err(io::Error::new(io::ErrorKind::InvalidData, "link protocol error"));
                }
            }
        }
        let n = buf.len().min(self.tls_in.len() - self.tls_in_pos);
        buf[..n].copy_from_slice(&self.tls_in[self.tls_in_pos..self.tls_in_pos + n]);
        self.tls_in_pos += n;
        Ok(n)
    }
}

impl<F: Read + Write + AsRawFd> Write for Framed<F> {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        let n = buf.len().min(link::MAX_PAYLOAD);
        let mut out = Vec::with_capacity(link::HEADER_LEN + n);
        link::encode(Kind::Tls, &buf[..n], &mut out).expect("bounded");
        self.port.write_all(&out)?;
        Ok(n)
    }
    fn flush(&mut self) -> io::Result<()> {
        self.port.flush()
    }
}
