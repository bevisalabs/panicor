//! Devices plugged in while armed (PLAN.md C34 #6, `trigger.on_hotplug`): the USB,
//! Thunderbolt and PCI devices in sysfs, compared with the ones at arming. Polling, so the
//! unit needs no netlink socket.
//!
//! A device counts by its identity, not only its name: unplugging a device that was there at
//! arming and plugging another into the same port gives the same name (`usb:1-2`), so each
//! name keeps the device's sysfs node (a new inode each time the kernel adds a device) and
//! what the device says about itself. A name that is new, or whose identity changed, is a
//! device plugged in while armed; a removal alone is not.

use std::collections::BTreeMap;
use std::fs;
use std::os::unix::fs::MetadataExt;
use std::path::{Path, PathBuf};

const BUSES: [&str; 3] = ["sys/bus/usb/devices", "sys/bus/thunderbolt/devices", "sys/bus/pci/devices"];

/// What a device says about itself, per bus: read from its sysfs directory, a missing file
/// empty. USB's `devnum` is new on every enumeration.
const USB: [&str; 5] = ["busnum", "devnum", "idVendor", "idProduct", "serial"];
const THUNDERBOLT: [&str; 3] = ["unique_id", "vendor", "device"];
const PCI: [&str; 5] = ["vendor", "device", "subsystem_vendor", "subsystem_device", "class"];

/// A device's identity: its sysfs node and its attributes.
#[derive(Clone, Debug, PartialEq, Eq)]
struct Identity {
    inode: u64,
    attrs: Vec<String>,
}

impl Identity {
    /// The device in a few words, for the log: vendor:product (USB), vendor:device (PCI,
    /// Thunderbolt), else the inode.
    fn short(&self, bus: &str) -> String {
        let a = |i: usize| self.attrs.get(i).map(String::as_str).unwrap_or("");
        let pair = match bus {
            "usb" => format!("{}:{}", a(2), a(3)),
            _ => format!("{}:{}", a(1).trim_start_matches("0x"), a(2).trim_start_matches("0x")),
        };
        if pair == ":" { format!("node {}", self.inode) } else { pair }
    }
}

pub struct Watch {
    root: PathBuf,
    known: BTreeMap<String, Identity>,
}

impl Watch {
    pub fn start(root: &Path) -> Self {
        Self { root: root.to_path_buf(), known: list(root) }
    }

    /// Devices that appeared since the start, or were replaced under a name known then:
    /// "usb:1-4", "usb:1-2 (replaced: 046d:c52b -> 05ac:024f)". Removals do not count.
    pub fn new_devices(&self) -> Vec<String> {
        let mut out = Vec::new();
        for (name, now) in list(&self.root) {
            match self.known.get(&name) {
                None => out.push(name),
                Some(then) if *then != now => {
                    let bus = name.split(':').next().unwrap_or("");
                    out.push(format!("{name} (replaced: {} -> {})", then.short(bus), now.short(bus)));
                }
                Some(_) => {}
            }
        }
        out
    }
}

fn list(root: &Path) -> BTreeMap<String, Identity> {
    let mut out = BTreeMap::new();
    for bus in BUSES {
        let Ok(rd) = fs::read_dir(root.join(bus)) else { continue };
        let short = bus.split('/').nth(2).unwrap_or(bus);
        let attrs: &[&str] = match short {
            "usb" => &USB,
            "thunderbolt" => &THUNDERBOLT,
            _ => &PCI,
        };
        for e in rd.flatten() {
            // /sys/bus/*/devices holds links to the device's directory: its node is the
            // device's.
            let dir = e.path();
            let Ok(meta) = fs::metadata(&dir) else { continue }; // gone meanwhile
            let attrs = attrs
                .iter()
                .map(|a| fs::read_to_string(dir.join(a)).map(|s| s.trim().to_string()).unwrap_or_default())
                .collect();
            out.insert(format!("{short}:{}", e.file_name().to_string_lossy()), Identity { inode: meta.ino(), attrs });
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn fresh(name: &str) -> PathBuf {
        let root = std::env::temp_dir().join(format!("panicord-hotplug-{name}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&root);
        root
    }

    fn usb(root: &Path, name: &str, devnum: &str, vendor: &str, product: &str) {
        let d = root.join("sys/bus/usb/devices").join(name);
        fs::create_dir_all(&d).unwrap();
        for (f, v) in [("busnum", "1"), ("devnum", devnum), ("idVendor", vendor), ("idProduct", product)] {
            fs::write(d.join(f), format!("{v}\n")).unwrap();
        }
    }

    #[test]
    fn only_additions_count() {
        let root = fresh("add");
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
        let _ = fs::remove_dir_all(&root);
    }

    /// Another device in a port that was in use at arming (Strix vuln-0001).
    #[test]
    fn a_swap_in_a_known_port_counts() {
        let root = fresh("swap");
        usb(&root, "1-2", "3", "046d", "c52b");
        usb(&root, "1-3", "4", "1234", "5678");
        let w = Watch::start(&root);
        assert!(w.new_devices().is_empty(), "nothing changed");
        fs::remove_dir_all(root.join("sys/bus/usb/devices/1-2")).unwrap();
        usb(&root, "1-2", "7", "05ac", "024f");
        assert_eq!(w.new_devices(), vec!["usb:1-2 (replaced: 046d:c52b -> 05ac:024f)".to_string()]);
        let _ = fs::remove_dir_all(&root);
    }

    /// The same model again: re-enumerated, its devnum is new.
    #[test]
    fn a_reenumerated_device_counts() {
        let root = fresh("renum");
        usb(&root, "1-2", "3", "046d", "c52b");
        let w = Watch::start(&root);
        fs::write(root.join("sys/bus/usb/devices/1-2/devnum"), "9\n").unwrap();
        assert_eq!(w.new_devices().len(), 1);
        let _ = fs::remove_dir_all(&root);
    }

    /// No attributes: a new sysfs node under the old name still counts.
    #[test]
    fn a_new_node_counts() {
        let root = fresh("node");
        let pci = root.join("sys/bus/pci/devices");
        fs::create_dir_all(pci.join("0000:05:00.0")).unwrap();
        fs::create_dir_all(pci.join("other")).unwrap(); // exists alongside: another inode
        let w = Watch::start(&root);
        fs::remove_dir(pci.join("0000:05:00.0")).unwrap();
        fs::rename(pci.join("other"), pci.join("0000:05:00.0")).unwrap();
        let new = w.new_devices();
        assert_eq!(new.len(), 1, "{new:?}");
        assert!(new[0].starts_with("pci:0000:05:00.0 (replaced: node "), "{new:?}");
        let _ = fs::remove_dir_all(&root);
    }
}
