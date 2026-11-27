//! The key-wipe stage: which dm-crypt devices are covered, and wiping them (PLAN.md C18).
//!
//! The covered devices live in a fixed table of slots, filled at arming and by a rescan
//! while armed (a device opened after arming is covered too). A slot is only locked for
//! moving a prepared entry in or for wiping it, never across an ioctl of the rescan, so the
//! trigger never waits on a scan. At trigger time the wipe covers every slot, then scans once
//! more for devices that appeared since the last rescan.

use std::fs::File;
use std::io;
use std::sync::Mutex;

use crate::config::DmCrypt;
use crate::dmcrypt::{self, PreparedWipe};

/// Covered devices at most (more are logged and skipped).
pub const SLOTS: usize = 32;

/// Device-mapper access, so the stage can be tested without a kernel.
pub trait DmBackend: Send + Sync {
    /// Names of all devices with a `crypt` target.
    fn crypt_devices(&self) -> io::Result<Vec<String>>;
    /// Prepare the wipe of one device (ioctl buffers), at arming or rescan time.
    fn prepare(&self, name: &str) -> io::Result<Option<PreparedWipe>>;
    /// Wipe it; failures are ignored by the caller (the power-off follows regardless).
    fn wipe(&self, name: &str, prepared: &mut Option<PreparedWipe>);
}

/// The kernel: `/dev/mapper/control`, or only logging in a dry run.
pub struct KernelDm {
    ctl: Option<File>,
    dry_run: bool,
}

impl DmBackend for KernelDm {
    fn crypt_devices(&self) -> io::Result<Vec<String>> {
        match &self.ctl {
            Some(c) => dmcrypt::crypt_devices(c),
            None => Ok(vec![]),
        }
    }

    fn prepare(&self, name: &str) -> io::Result<Option<PreparedWipe>> {
        if self.dry_run {
            return Ok(None);
        }
        PreparedWipe::new(name).map(Some)
    }

    fn wipe(&self, name: &str, prepared: &mut Option<PreparedWipe>) {
        match (prepared, &self.ctl) {
            (Some(w), Some(c)) => {
                use std::os::fd::AsRawFd;
                let _ = w.execute(c.as_raw_fd());
            }
            _ if self.dry_run => crate::log::warn(&format!("DRY RUN: would wipe dm-crypt key of '{name}'")),
            _ => {}
        }
    }
}

struct Covered {
    name: String,
    prepared: Option<PreparedWipe>,
}

pub struct WipeStage {
    backend: Option<Box<dyn DmBackend>>,
    /// `dm_crypt = "all"`: devices that appear later are taken over.
    follow_new: bool,
    slots: Vec<Mutex<Option<Covered>>>,
    /// Serialises adding (rescan thread vs. the scan at trigger time); held without ioctls.
    adding: Mutex<()>,
}

impl WipeStage {
    /// No key wipe (`dm_crypt = "none"`).
    pub fn none() -> Self {
        Self { backend: None, follow_new: false, slots: vec![], adding: Mutex::new(()) }
    }

    /// Resolve the configured selection against the kernel.
    pub fn prepare(selection: &DmCrypt, dry_run: bool) -> io::Result<Self> {
        if *selection == DmCrypt::None {
            return Ok(Self::none());
        }
        let ctl = match (dmcrypt::open_control(), dry_run) {
            (Ok(c), _) => Some(c),
            (Err(e), true) => {
                crate::log::warn(&format!("dm-crypt: cannot open /dev/mapper/control ({e}); dry run continues"));
                None
            }
            (Err(e), false) => return Err(e),
        };
        Self::with_backend(selection, Box::new(KernelDm { ctl, dry_run }))
    }

    pub fn with_backend(selection: &DmCrypt, backend: Box<dyn DmBackend>) -> io::Result<Self> {
        let present = backend.crypt_devices()?;
        let (names, follow_new) = match selection {
            DmCrypt::None => return Ok(Self::none()),
            DmCrypt::All => (present, true),
            DmCrypt::List(v) => {
                if let Some(missing) = v.iter().find(|n| !present.contains(n)) {
                    return Err(io::Error::new(
                        io::ErrorKind::NotFound,
                        format!("configured dm-crypt device '{missing}' not found"),
                    ));
                }
                (v.clone(), false)
            }
        };
        let stage = Self {
            backend: Some(backend),
            follow_new,
            slots: (0..SLOTS).map(|_| Mutex::new(None)).collect(),
            adding: Mutex::new(()),
        };
        for n in &names {
            stage.add(n)?;
        }
        if names.is_empty() {
            crate::log::warn("dm-crypt: no encrypted devices found yet, key wipe stage is empty");
        }
        Ok(stage)
    }

    /// Whether a rescan while armed can find anything.
    pub fn follows_new_devices(&self) -> bool {
        self.follow_new && self.backend.is_some()
    }

    fn covered(&self) -> Vec<String> {
        self.slots
            .iter()
            .filter_map(|s| s.lock().ok().and_then(|g| g.as_ref().map(|c| c.name.clone())))
            .collect()
    }

    /// Cover one more device; false if all slots are taken.
    fn add(&self, name: &str) -> io::Result<bool> {
        let Some(b) = &self.backend else { return Ok(false) };
        let prepared = b.prepare(name)?;
        let _one = self.adding.lock().unwrap_or_else(|e| e.into_inner());
        for slot in &self.slots {
            let mut g = slot.lock().unwrap_or_else(|e| e.into_inner());
            if g.is_none() {
                *g = Some(Covered { name: name.to_string(), prepared });
                return Ok(true);
            }
        }
        Ok(false)
    }

    /// Take over crypt devices that are not covered yet. Returns their names.
    pub fn rescan(&self) -> io::Result<Vec<String>> {
        let (Some(b), true) = (&self.backend, self.follow_new) else { return Ok(vec![]) };
        let covered = self.covered();
        let mut added = vec![];
        for n in b.crypt_devices()?.into_iter().filter(|n| !covered.contains(n)) {
            if self.add(&n)? {
                added.push(n);
            } else {
                crate::log::warn(&format!("dm-crypt: no free slot for '{n}' ({SLOTS} devices): NOT covered"));
            }
        }
        Ok(added)
    }

    /// Wipe every covered device, then the ones a last scan finds.
    pub fn execute(&self) {
        let Some(b) = &self.backend else { return };
        self.wipe_slots(b.as_ref());
        if matches!(self.rescan(), Ok(v) if !v.is_empty()) {
            self.wipe_slots(b.as_ref());
        }
    }

    fn wipe_slots(&self, b: &dyn DmBackend) {
        for slot in &self.slots {
            let mut g = slot.lock().unwrap_or_else(|e| e.into_inner());
            if let Some(c) = g.as_mut() {
                b.wipe(&c.name, &mut c.prepared);
            }
        }
    }

    pub fn describe(&self) -> String {
        match &self.backend {
            None => "disabled".into(),
            Some(_) => {
                let n = self.covered();
                let list = if n.is_empty() { "-".into() } else { n.join(", ") };
                if self.follow_new { format!("{list} (+ devices opened while armed)") } else { list }
            }
        }
    }
}

#[cfg(test)]
pub mod tests {
    use super::*;
    use std::sync::Arc;

    /// Devices in a list; wipes are recorded.
    #[derive(Default)]
    pub struct FakeDm {
        pub devices: Mutex<Vec<String>>,
        pub wiped: Mutex<Vec<String>>,
    }

    impl DmBackend for Arc<FakeDm> {
        fn crypt_devices(&self) -> io::Result<Vec<String>> {
            Ok(self.devices.lock().unwrap().clone())
        }
        fn prepare(&self, _: &str) -> io::Result<Option<PreparedWipe>> {
            Ok(None)
        }
        fn wipe(&self, name: &str, _: &mut Option<PreparedWipe>) {
            self.wiped.lock().unwrap().push(name.to_string());
        }
    }

    pub fn fake(devices: &[&str]) -> Arc<FakeDm> {
        let f = Arc::new(FakeDm::default());
        *f.devices.lock().unwrap() = devices.iter().map(|s| s.to_string()).collect();
        f
    }

    #[test]
    fn all_covers_devices_opened_later() {
        let f = fake(&["cryptroot"]);
        let w = WipeStage::with_backend(&DmCrypt::All, Box::new(f.clone())).unwrap();
        f.devices.lock().unwrap().push("cryptdata".into());
        assert_eq!(w.rescan().unwrap(), vec!["cryptdata".to_string()]);
        assert!(w.rescan().unwrap().is_empty());
        w.execute();
        assert_eq!(*f.wiped.lock().unwrap(), vec!["cryptroot", "cryptdata"]);
    }

    #[test]
    fn the_wipe_scans_once_more() {
        let f = fake(&["cryptroot"]);
        let w = WipeStage::with_backend(&DmCrypt::All, Box::new(f.clone())).unwrap();
        f.devices.lock().unwrap().push("cryptusb".into()); // after the last rescan
        w.execute();
        assert_eq!(*f.wiped.lock().unwrap(), vec!["cryptroot", "cryptroot", "cryptusb"]);
    }

    #[test]
    fn a_list_takes_nothing_over() {
        let f = fake(&["cryptroot", "other"]);
        let w = WipeStage::with_backend(&DmCrypt::List(vec!["cryptroot".into()]), Box::new(f.clone())).unwrap();
        f.devices.lock().unwrap().push("new".into());
        assert!(w.rescan().unwrap().is_empty());
        w.execute();
        assert_eq!(*f.wiped.lock().unwrap(), vec!["cryptroot"]);
        assert!(WipeStage::with_backend(&DmCrypt::List(vec!["gone".into()]), Box::new(fake(&[]))).is_err());
    }

    #[test]
    fn slots_are_bounded() {
        let names: Vec<String> = (0..SLOTS + 3).map(|i| format!("c{i}")).collect();
        let refs: Vec<&str> = names.iter().map(String::as_str).collect();
        let f = fake(&refs[..SLOTS]);
        let w = WipeStage::with_backend(&DmCrypt::All, Box::new(f.clone())).unwrap();
        *f.devices.lock().unwrap() = names.clone();
        assert!(w.rescan().unwrap().is_empty());
        w.execute();
        assert_eq!(f.wiped.lock().unwrap().len(), SLOTS);
    }
}
