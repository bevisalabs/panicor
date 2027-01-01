//! panicor host daemon. Starting the process arms, a clean stop (SIGTERM/SIGINT outside a
//! system shutdown or reboot) disarms.
//! While armed, motion, any link anomaly or loss of the authenticated session triggers:
//! dm-crypt key wipe, then immediate power off.

pub mod checks;
pub mod clock;
pub mod config;
pub mod ctl;
pub mod daemon;
pub mod dmcrypt;
pub mod guard;
pub mod hotplug;
pub mod inhibit;
pub mod log;
pub mod plaus;
pub mod poweroff;
pub mod powerkey;
pub mod note;
pub mod sysrq;
pub mod shutdown;
pub mod trigger;
pub mod wipe;
