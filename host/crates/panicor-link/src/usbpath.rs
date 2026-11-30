//! The dongle's USB path (PLAN.md C34 #8): host controller, hubs, the dongle, read from sysfs.
//! Pinned in the device record at enrolment and compared at every arming: an extender or a
//! relay with a hub inside adds a hop, a different port changes the names. TLS cannot see
//! either (the bytes pass unchanged); passive cables and hubless extenders stay invisible.

use std::fs;
use std::path::{Path, PathBuf};

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Hop {
    /// Kernel name: `usb1` (root hub), `1-2`, `1-2.3`.
    pub name: String,
    /// `vvvv:pppp`.
    pub id: String,
    pub product: String,
    /// Mbit/s as sysfs reports it (`12`, `480`, `5000`).
    pub speed: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct UsbPath {
    /// The host controller (PCI address or platform device) and its driver.
    pub controller: String,
    pub driver: String,
    /// From the root hub down to the dongle (last).
    pub hops: Vec<Hop>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Verdict {
    Same,
    /// Other port or controller, same number of hubs.
    Moved,
    /// More hubs in between than at enrolment (an extender or relay with a hub).
    MoreHops(usize),
    FewerHops(usize),
}

impl UsbPath {
    /// The tty of `dev` (a `/dev/serial/by-id/...` link or `/dev/ttyACM0`).
    pub fn of_tty(dev: &Path) -> Result<Self, String> {
        let real = fs::canonicalize(dev).map_err(|e| format!("{}: {e}", dev.display()))?;
        let name = real.file_name().ok_or("no device name")?.to_string_lossy().into_owned();
        Self::of_tty_in(Path::new("/sys"), &name)
    }

    pub fn of_tty_in(sys: &Path, tty: &str) -> Result<Self, String> {
        let iface = fs::canonicalize(sys.join("class/tty").join(tty).join("device"))
            .map_err(|e| format!("{tty}: not a USB tty ({e})"))?;
        let mut dir: PathBuf = iface.parent().ok_or("no parent")?.to_path_buf();
        let read = |d: &Path, f: &str| fs::read_to_string(d.join(f)).map(|s| s.trim().to_string()).unwrap_or_default();
        let mut hops = vec![];
        while dir.join("idVendor").exists() {
            hops.push(Hop {
                name: dir.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default(),
                id: format!("{}:{}", read(&dir, "idVendor"), read(&dir, "idProduct")),
                product: read(&dir, "product"),
                speed: read(&dir, "speed"),
            });
            dir = dir.parent().ok_or("no parent")?.to_path_buf();
        }
        if hops.is_empty() {
            return Err(format!("{tty}: not a USB device"));
        }
        hops.reverse();
        let driver = fs::read_link(dir.join("driver")).ok().and_then(|l| l.file_name().map(|n| n.to_string_lossy().into_owned())).unwrap_or_default();
        Ok(Self { controller: dir.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default(), driver, hops })
    }

    /// The pinned form: controller and every hop with its id (`/`-separated, no spaces).
    pub fn pinned(&self) -> String {
        let mut s = self.controller.clone();
        for h in &self.hops {
            s += &format!("/{}[{}]", h.name, h.id);
        }
        s
    }

    /// Hubs between the root hub and the dongle.
    pub fn hubs(&self) -> usize {
        self.hops.len().saturating_sub(2)
    }

    pub fn compare(&self, pinned: &str) -> Verdict {
        let now = self.pinned();
        if now == pinned {
            return Verdict::Same;
        }
        let was = pinned.matches('/').count().saturating_sub(2);
        match self.hubs().cmp(&was) {
            std::cmp::Ordering::Greater => Verdict::MoreHops(self.hubs() - was),
            std::cmp::Ordering::Less => Verdict::FewerHops(was - self.hubs()),
            std::cmp::Ordering::Equal => Verdict::Moved,
        }
    }

    /// A picture for `panicorctl control`, one line each.
    pub fn diagram(&self) -> Vec<String> {
        let mut out = vec![format!("host controller {} ({})", self.controller, if self.driver.is_empty() { "?" } else { &self.driver })];
        let last = self.hops.len() - 1;
        for (i, h) in self.hops.iter().enumerate() {
            let what = if i == 0 {
                "root hub".to_string()
            } else if i == last {
                "dongle".to_string()
            } else {
                format!("HUB {}", i)
            };
            out.push(format!(
                "{}└─ {:<10} {} {:<28} {:>5} Mbit/s  {}",
                "   ".repeat(i),
                h.name,
                h.id,
                h.product.chars().take(28).collect::<String>(),
                h.speed,
                what
            ));
        }
        out
    }
}

impl std::fmt::Display for Verdict {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Same => f.write_str("same USB path as pinned"),
            Self::Moved => f.write_str("another port or controller than pinned (same number of hubs)"),
            Self::MoreHops(n) => write!(f, "{n} more hub(s) between host and dongle than pinned: an extender or relay?"),
            Self::FewerHops(n) => write!(f, "{n} hub(s) fewer than pinned"),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::unix::fs::symlink;

    /// A sysfs tree: the dongle at `chain` (e.g. ["usb1", "1-2"]) under 0000:00:14.0.
    fn sysfs(name: &str, chain: &[(&str, &str)]) -> PathBuf {
        let root = std::env::temp_dir().join(format!("usbpath-{name}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&root);
        let ctrl = root.join("devices/pci0000:00/0000:00:14.0");
        fs::create_dir_all(root.join("bus/pci/drivers/xhci_hcd")).unwrap();
        fs::create_dir_all(&ctrl).unwrap();
        symlink(root.join("bus/pci/drivers/xhci_hcd"), ctrl.join("driver")).unwrap();
        let mut d = ctrl;
        for (n, id) in chain {
            d = d.join(n);
            fs::create_dir_all(&d).unwrap();
            let (v, p) = id.split_once(':').unwrap();
            fs::write(d.join("idVendor"), format!("{v}\n")).unwrap();
            fs::write(d.join("idProduct"), format!("{p}\n")).unwrap();
            fs::write(d.join("speed"), "480\n").unwrap();
            fs::write(d.join("product"), format!("product {n}\n")).unwrap();
        }
        let iface = d.join(format!("{}:1.0", chain.last().unwrap().0));
        fs::create_dir_all(&iface).unwrap();
        fs::create_dir_all(root.join("class/tty/ttyACM0")).unwrap();
        symlink(&iface, root.join("class/tty/ttyACM0/device")).unwrap();
        root
    }

    #[test]
    fn the_path_is_read_pinned_and_compared() {
        let direct = UsbPath::of_tty_in(&sysfs("direct", &[("usb1", "1d6b:0002"), ("1-2", "303a:1001")]), "ttyACM0").unwrap();
        assert_eq!(direct.pinned(), "0000:00:14.0/usb1[1d6b:0002]/1-2[303a:1001]");
        assert_eq!((direct.driver.as_str(), direct.hubs()), ("xhci_hcd", 0));
        let pin = direct.pinned();
        assert_eq!(direct.compare(&pin), Verdict::Same);

        let other_port = UsbPath::of_tty_in(&sysfs("port", &[("usb1", "1d6b:0002"), ("1-3", "303a:1001")]), "ttyACM0").unwrap();
        assert_eq!(other_port.compare(&pin), Verdict::Moved);

        let extender = UsbPath::of_tty_in(
            &sysfs("ext", &[("usb1", "1d6b:0002"), ("1-2", "05e3:0610"), ("1-2.1", "303a:1001")]),
            "ttyACM0",
        )
        .unwrap();
        assert_eq!(extender.compare(&pin), Verdict::MoreHops(1));
        assert_eq!(direct.compare(&extender.pinned()), Verdict::FewerHops(1));
        let pic = extender.diagram();
        assert!(pic[0].contains("0000:00:14.0 (xhci_hcd)"));
        assert!(pic[2].contains("HUB 1") && pic[3].contains("dongle"), "{pic:?}");
    }

    #[test]
    fn a_pty_is_not_a_usb_path() {
        let root = std::env::temp_dir().join(format!("usbpath-pty-{}", std::process::id()));
        let _ = fs::remove_dir_all(&root);
        fs::create_dir_all(&root).unwrap();
        assert!(UsbPath::of_tty_in(&root, "pts/3").is_err());
    }
}
