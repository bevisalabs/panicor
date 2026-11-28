//! Write the certificate chain a dongle presents to DER files, for checking it with openssl
//! (docs/hardware-tests.md section 4). Connects exactly like panicord (identity, epoch pin,
//! project CA chain, host certificate), then closes before CONFIG: no session is counted on the
//! device or in the host record.
//!
//!   dump_chain CONFIG OUTDIR      writes OUTDIR/chain-0.der (EK), chain-1.der (IK), ...

use std::time::{Duration, Instant};

use panicor_link::framed::Framed;
use panicor_link::record::Record;
use panicor_link::session::Session;
use panicor_link::tls::{client_config, EpochPin, Identity};
use panicord::config::Config;

fn main() -> Result<(), String> {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let [config, out] = args.as_slice() else { return Err("usage: dump_chain CONFIG OUTDIR".into()) };
    let cfg = Config::load(config.as_ref())?;
    let device = cfg.device_identity()?;
    let record = Record::load(&cfg.system.record_dir, &device)?;
    let id = Identity::load(cfg.pki.ca_cert.as_deref(), &cfg.pki.host_cert, &cfg.pki.host_key)?;
    let tls = client_config(&id, device, EpochPin::Expect(record.epoch)).map_err(|e| e.to_string())?;
    let port = panicor_link::serial::open_tty(&cfg.device).map_err(|e| format!("{}: {e}", cfg.device.display()))?;
    let mut s = Session::connect(Framed::new(port), tls, Instant::now() + Duration::from_secs(10)).map_err(|e| e.to_string())?;
    let chain = s.peer_chain();
    std::fs::create_dir_all(out).map_err(|e| e.to_string())?;
    for (i, der) in chain.iter().enumerate() {
        let p = std::path::Path::new(out).join(format!("chain-{i}.der"));
        std::fs::write(&p, der).map_err(|e| e.to_string())?;
        println!("{} ({} bytes)", p.display(), der.len());
    }
    s.close();
    println!("handshake ok: identity, epoch and chain verified by the panicord code path");
    Ok(())
}
