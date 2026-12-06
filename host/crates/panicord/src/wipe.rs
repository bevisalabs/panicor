//! The key-wipe stage: which dm-crypt devices are covered, and wiping them (PLAN.md C18).
//!
//! The covered devices live in a fixed table of slots, filled at arming and by a rescan
//! while armed (a device opened after arming is covered too); a rescan frees the slots of
//! devices that are gone. A device selected at arming that gets no slot fails the arming: no
//! device is dropped silently (security scan 2026-12-05, F1).
//!
//! Each slot keeps its name and its prepared wipe under separate locks: the rescan reads names
//! only, so neither the trigger nor a stuck wipe ever waits on the other. At trigger time every
//! slot is wiped in its own thread, at once: a device whose suspend never returns (in-flight
//! I/O that never completes) holds up no other device (F5); the power-off does not wait for
//! the wipe beyond `power_off_ms` (trigger.rs). Then one more scan for devices that appeared
//! since the last rescan.

use std::fs::File;
use std::io;
use std::sync::Mutex;

use crate::config::DmCrypt;
use crate::dmcrypt::{self, PreparedWipe};

/// Covered devices at most: more at arming fail it; more opened while armed are logged.
pub const SLOTS: usize = 64;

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

#[derive(Default)]
struct Slot {
    /// The covered device; read by the rescan, never held across an ioctl.
    name: Mutex<Option<String>>,
    /// Its prepared wipe; held while it is being wiped.
    prepared: Mutex<Option<PreparedWipe>>,
}

pub struct WipeStage {
    backend: Option<Box<dyn DmBackend>>,
    /// `dm_crypt = "all"`: devices that appear later are taken over.
    follow_new: bool,
    slots: Vec<Slot>,
    /// Serialises adding and freeing (rescan thread vs. the scan at trigger time).
    adding: Mutex<()>,
}

fn lock<T>(m: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|e| e.into_inner())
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
            slots: (0..SLOTS).map(|_| Slot::default()).collect(),
            adding: Mutex::new(()),
        };
        for n in &names {
            if !stage.add(n)? {
                return Err(io::Error::other(format!(
                    "dm-crypt device '{n}' cannot be covered: more than {SLOTS} encrypted devices"
                )));
            }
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
        self.slots.iter().filter_map(|s| lock(&s.name).clone()).collect()
    }

    /// Cover one more device; false if all slots are taken.
    fn add(&self, name: &str) -> io::Result<bool> {
        let Some(b) = &self.backend else { return Ok(false) };
        let prepared = b.prepare(name)?;
        let _one = lock(&self.adding);
        for slot in &self.slots {
            let mut n = lock(&slot.name);
            // a free slot whose last wipe is not still running
            if n.is_none() {
                if let Ok(mut p) = slot.prepared.try_lock() {
                    *p = prepared;
                    *n = Some(name.to_string());
                    return Ok(true);
                }
            }
        }
        Ok(false)
    }

    /// Free the slots of devices that are gone (a name that comes back is covered anew).
    fn release_gone(&self, present: &[String]) {
        let _one = lock(&self.adding);
        for slot in &self.slots {
            let mut n = lock(&slot.name);
            if n.as_ref().is_some_and(|x| !present.contains(x)) {
                if let Ok(mut p) = slot.prepared.try_lock() {
                    *p = None;
                    *n = None;
                }
            }
        }
    }

    /// Take over crypt devices that are not covered yet, free the slots of those that are
    /// gone. Returns the names taken over.
    pub fn rescan(&self) -> io::Result<Vec<String>> {
        let (Some(b), true) = (&self.backend, self.follow_new) else { return Ok(vec![]) };
        let present = b.crypt_devices()?;
        self.release_gone(&present);
        let covered = self.covered();
        let mut added = vec![];
        for n in present.into_iter().filter(|n| !covered.contains(n)) {
            if self.add(&n)? {
                added.push(n);
            } else {
                crate::log::warn(&format!("dm-crypt: no free slot for '{n}' ({SLOTS} devices): NOT covered"));
            }
        }
        Ok(added)
    }

    /// Wipe every covered device, each in its own thread, then the ones a last scan finds.
    /// Returns when all wipes returned (a stuck one never; the power-off does not wait for it).
    pub fn execute(&self) {
        let Some(b) = &self.backend else { return };
        let b = b.as_ref();
        std::thread::scope(|sc| {
            let mut started = vec![false; self.slots.len()];
            self.wipe_slots(b, sc, &mut started);
            if matches!(self.rescan(), Ok(v) if !v.is_empty()) {
                self.wipe_slots(b, sc, &mut started);
            }
        });
    }

    fn wipe_slots<'s>(&'s self, b: &'s dyn DmBackend, sc: &'s std::thread::Scope<'s, '_>, started: &mut [bool]) {
        for (i, slot) in self.slots.iter().enumerate() {
            if started[i] {
                continue;
            }
            let Some(name) = lock(&slot.name).clone() else { continue };
            started[i] = true;
            let spawned = std::thread::Builder::new().name("panicor-wipe".into()).spawn_scoped(sc, move || {
                b.wipe(&name, &mut lock(&slot.prepared));
            });
            if spawned.is_err() {
                // no thread left: wipe it here rather than not at all
                if let Some(name) = lock(&slot.name).clone() {
                    b.wipe(&name, &mut lock(&slot.prepared));
                }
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
        let mut got = f.wiped.lock().unwrap().clone();
        got.sort();
        assert_eq!(got, vec!["cryptdata", "cryptroot"]);
    }

    #[test]
    fn the_wipe_scans_once_more() {
        let f = fake(&["cryptroot"]);
        let w = WipeStage::with_backend(&DmCrypt::All, Box::new(f.clone())).unwrap();
        f.devices.lock().unwrap().push("cryptusb".into()); // after the last rescan
        w.execute();
        let mut got = f.wiped.lock().unwrap().clone();
        got.sort();
        assert_eq!(got, vec!["cryptroot", "cryptusb"], "each device once, the late one too");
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

    /// F1: more devices at arming than slots fail the arming; while armed the slots of
    /// devices that are gone are freed, so opening and closing devices never uses them up.
    #[test]
    fn slots_are_bounded_freed_and_never_dropped_silently() {
        let names: Vec<String> = (0..SLOTS + 3).map(|i| format!("c{i}")).collect();
        let refs: Vec<&str> = names.iter().map(String::as_str).collect();
        assert!(WipeStage::with_backend(&DmCrypt::All, Box::new(fake(&refs))).is_err(), "arming fails, nothing dropped");
        let f = fake(&refs[..SLOTS]);
        let w = WipeStage::with_backend(&DmCrypt::All, Box::new(f.clone())).unwrap();
        *f.devices.lock().unwrap() = names.clone();
        assert!(w.rescan().unwrap().is_empty(), "full while armed: logged, not covered");
        // devices come and go: the table never fills up
        for round in 0..3 * SLOTS {
            *f.devices.lock().unwrap() = vec!["root".into(), format!("tmp{round}")];
            w.rescan().unwrap();
        }
        *f.devices.lock().unwrap() = vec!["root".into(), "owner-usb".into()];
        w.rescan().unwrap();
        w.execute();
        let mut got = f.wiped.lock().unwrap().clone();
        got.sort();
        assert_eq!(got, vec!["owner-usb", "root"]);
    }

    /// F5: a wipe that never returns holds up no other device.
    #[test]
    fn a_stuck_wipe_blocks_no_other_device() {
        struct Stuck(Arc<FakeDm>);
        impl DmBackend for Stuck {
            fn crypt_devices(&self) -> io::Result<Vec<String>> {
                self.0.crypt_devices()
            }
            fn prepare(&self, n: &str) -> io::Result<Option<PreparedWipe>> {
                self.0.prepare(n)
            }
            fn wipe(&self, name: &str, p: &mut Option<PreparedWipe>) {
                if name == "aaa-attacker" {
                    std::thread::sleep(std::time::Duration::from_secs(3600));
                }
                self.0.wipe(name, p)
            }
        }
        let f = fake(&["aaa-attacker", "root"]);
        let w = Arc::new(WipeStage::with_backend(&DmCrypt::All, Box::new(Stuck(f.clone()))).unwrap());
        let w2 = w.clone();
        std::thread::spawn(move || w2.execute()); // never returns
        let end = std::time::Instant::now() + std::time::Duration::from_secs(5);
        while !f.wiped.lock().unwrap().contains(&"root".to_string()) {
            assert!(std::time::Instant::now() < end, "root not wiped while another wipe hangs");
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
    }
}
