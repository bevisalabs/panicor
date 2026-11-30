//! Link framing on top of a byte port, and a TLS byte-stream view of the TLS frames.

use std::io::{self, Read, Write};
use std::os::fd::AsRawFd;
use std::time::Instant;

use panicor_proto::link::{self, Decoder, Frame, HelloAck, Kind, Mode};

use crate::serial::Port;

/// Resend HELLO after this long without a HELLO_ACK.
const HELLO_RETRY: std::time::Duration = std::time::Duration::from_secs(1);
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
    /// A TLS frame arrived since the last HELLO: from then on only TLS frames are valid.
    tls_seen: bool,
}

impl<F: Read + Write + AsRawFd> Framed<F> {
    pub fn new(port: Port<F>) -> Self {
        Self { port, decoder: Decoder::new(), tls_in: Vec::new(), tls_in_pos: 0, transport_error: None, tls_seen: false }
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

    /// Skip to the next frame start after a protocol error (garbage, a truncated frame).
    pub fn resync(&mut self) {
        self.decoder.resync();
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
                trace(&format!("rx {:?} {}", f.kind, f.payload.len()));
                return Ok(f);
            }
            let mut buf = [0u8; 1024];
            let n = match self.port.read(&mut buf).map_err(LinkError::from_io) {
                Err(e) => {
                    trace(&format!("rx {e:?} with {} bytes of an incomplete frame", self.decoder.pending()));
                    return Err(e);
                }
                Ok(n) => n,
            };
            if n == 0 {
                return Err(LinkError::Eof);
            }
            self.decoder.push(&buf[..n]);
        }
    }

    /// Send HELLO and wait for HELLO_ACK until `deadline`.
    ///
    /// Until the device has seen the HELLO it may still be sending the previous session (the
    /// host went away without the device noticing), possibly ending in a truncated frame whose
    /// header would swallow the HELLO_ACK. So frames other than HELLO_ACK are skipped, garbage
    /// is resynchronised, and without an answer the buffer is dropped and HELLO sent again
    /// every HELLO_RETRY. The device restarts on every HELLO.
    pub fn hello(&mut self, mode: Mode, deadline: Instant) -> Result<(), LinkError> {
        let mut out = Vec::new();
        link::encode(Kind::Hello, &[mode.version(), mode as u8], &mut out)?;
        let f = loop {
            let now = Instant::now();
            if now >= deadline {
                return Err(LinkError::Timeout);
            }
            self.decoder = Decoder::new();
            self.port.write_all(&out).map_err(LinkError::Io)?;
            let retry = (now + HELLO_RETRY).min(deadline);
            self.set_deadline(Some(retry));
            let ack = loop {
                match self.recv() {
                    Ok(f) if f.kind == Kind::HelloAck => break Some(f),
                    // a device still streaming would keep this loop busy past every deadline
                    Ok(_) if Instant::now() >= retry => break None,
                    Ok(_) => continue,
                    Err(LinkError::Proto(_)) => self.decoder.resync(),
                    Err(LinkError::Timeout) => break None,
                    Err(e) => return Err(e),
                }
            };
            if let Some(f) = ack {
                break f;
            }
        };
        self.set_deadline(Some(deadline));
        self.tls_seen = false;
        let ack = HelloAck::decode(&f.payload)?;
        if ack.version != mode.version() || ack.mode != mode as u8 {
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
                    self.tls_seen = true;
                    self.tls_in = f.payload;
                    self.tls_in_pos = 0;
                }
                // A device slower than HELLO_RETRY answers both HELLOs: the second ACK arrives
                // after the one hello() took (it restarted the device's side again, the TLS
                // handshake that follows is the one for this ACK).
                Ok(f) if f.kind == Kind::HelloAck && !self.tls_seen => continue,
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
        trace(&format!("tx Tls {n}"));
        self.port.write_all(&out)?;
        Ok(n)
    }
    fn flush(&mut self) -> io::Result<()> {
        self.port.flush()
    }
}

/// `PANICOR_LINK_TRACE=1`: every frame with a timestamp on stderr (diagnosing the USB link).
fn trace(what: &str) {
    use std::sync::OnceLock;
    static ON: OnceLock<Option<Instant>> = OnceLock::new();
    if let Some(t0) = ON.get_or_init(|| std::env::var_os("PANICOR_LINK_TRACE").map(|_| Instant::now())) {
        eprintln!("[{:>9.3}] {what}", t0.elapsed().as_secs_f64());
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::unix::net::UnixStream;
    use std::time::Duration;

    fn frame(kind: Kind, payload: &[u8]) -> Vec<u8> {
        let mut v = Vec::new();
        link::encode(kind, payload, &mut v).unwrap();
        v
    }

    fn pair() -> (Framed<UnixStream>, UnixStream) {
        let (a, b) = UnixStream::pair().unwrap();
        (Framed::new(Port::new(a)), b)
    }

    /// A device still streaming the previous session never answers HELLO: hello() must end at
    /// its deadline anyway (it used to wait as long as frames kept coming).
    #[test]
    fn hello_ends_at_the_deadline_while_frames_keep_coming() {
        let (mut f, mut dev) = pair();
        dev.set_nonblocking(true).unwrap();
        let stop = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
        let s = stop.clone();
        let t = std::thread::spawn(move || {
            // blocks of frames, faster than the reader takes them: data is always waiting
            let block: Vec<u8> = (0..256).flat_map(|_| frame(Kind::Tls, &[0x17; 40])).collect();
            let mut sink = [0u8; 256];
            while !s.load(std::sync::atomic::Ordering::SeqCst) {
                let _ = dev.write(&block);
                let _ = dev.read(&mut sink);
            }
        });
        let start = Instant::now();
        let r = f.hello(Mode::Session, start + Duration::from_millis(300));
        stop.store(true, std::sync::atomic::Ordering::SeqCst);
        t.join().unwrap();
        assert!(matches!(r, Err(LinkError::Timeout)), "{r:?}");
        assert!(start.elapsed() < Duration::from_millis(600), "{:?}", start.elapsed());
    }

    /// A device slower than HELLO_RETRY answers both HELLOs; the second ACK, before the first
    /// TLS frame, is not a protocol error.
    #[test]
    fn a_late_second_hello_ack_is_skipped() {
        let (mut f, mut dev) = pair();
        let ack = frame(Kind::HelloAck, &HelloAck { version: Mode::Session.version(), mode: Mode::Session as u8, status: link::ack::OK }.encode());
        dev.write_all(&ack).unwrap();
        f.hello(Mode::Session, Instant::now() + Duration::from_secs(2)).unwrap();
        dev.write_all(&ack).unwrap();
        dev.write_all(&frame(Kind::Tls, b"tls")).unwrap();
        let mut b = [0u8; 8];
        assert_eq!(f.read(&mut b).unwrap(), 3);
        assert_eq!(&b[..3], b"tls");
        // after TLS has started, any other frame is an error again
        dev.write_all(&ack).unwrap();
        assert!(f.read(&mut b).is_err());
    }

    /// Nobody reads the other end: a write fails after the stall bound instead of blocking.
    #[test]
    fn a_write_nobody_reads_times_out() {
        let (mut f, _dev) = pair();
        let start = Instant::now();
        let r = (0..10_000).try_for_each(|_| f.send(Kind::Tls, &[0u8; 512]));
        assert!(matches!(r, Err(LinkError::Io(ref e)) if e.kind() == io::ErrorKind::TimedOut), "{r:?}");
        assert!(start.elapsed() < Duration::from_secs(4), "{:?}", start.elapsed());
    }
}
