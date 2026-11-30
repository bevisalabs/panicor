//! Devices plugged in while armed (PLAN.md C34 #6, `trigger.on_hotplug`): the USB,
//! Thunderbolt and PCI device lists in sysfs, compared with the ones at arming. Polling, so
//! the unit needs no netlink socket.

use std::collections::BTreeSet;
use std::fs;
use std::path::{Path, PathBuf};

const BUSES: [&str; 3] = ["sys/bus/usb/devices", "sys/bus/thunderbolt/devices", "sys/bus/pci/devices"];

pub struct Watch {
    root: PathBuf,
    known: BTreeSet<String>,
}

impl Watch {
    pub fn start(root: &Path) -> Self {
        Self { root: root.to_path_buf(), known: list(root) }
    }

    /// Devices that appeared since the start (removals do not count).
    pub fn new_devices(&self) -> Vec<String> {
        list(&self.root).difference(&self.known).cloned().collect()
    }
}

fn list(root: &Path) -> BTreeSet<String> {
    let mut out = BTreeSet::new();
    for bus in BUSES {
        let Ok(rd) = fs::read_dir(root.join(bus)) else { continue };
        let short = bus.split('/').nth(2).unwrap_or(bus);
        for e in rd.flatten() {
            out.insert(format!("{short}:{}", e.file_name().to_string_lossy()));
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_additions_count() {
        let root = std::env::temp_dir().join(format!("panicord-hotplug-{}", std::process::id()));
        let _ = fs::remove_dir_all(&root);
        for d in ["sys/bus/usb/devices/1-1", "sys/bus/usb/devices/usb1", "sys/bus/pci/devices/0000:00:14.0"] {
            fs::create_dir_all(root.join(d)).unwrap();
        }
        let w = Watch::start(&root);
        assert!(w.new_devices().is_empty());
        fs::remove_dir(root.join("sys/bus/usb/devices/1-1")).unwrap();
        assert!(w.new_devices().is_empty(), "a removal is not a trigger");
        fs::create_dir_all(root.join("sys/bus/usb/devices/1-4")).unwrap();
        fs::create_dir_all(root.join("sys/bus/thunderbolt/devices/0-1")).unwrap();
        assert_eq!(w.new_devices(), vec!["thunderbolt:0-1".to_string(), "usb:1-4".to_string()]);
    }
}
