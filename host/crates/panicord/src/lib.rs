//! panicor host daemon. Starting the process arms, a clean stop (SIGTERM/SIGINT) disarms.
//! While armed, motion, any link anomaly or loss of the authenticated session triggers:
//! dm-crypt key wipe, then immediate power off.

pub mod checks;
pub mod clock;
pub mod config;
pub mod daemon;
pub mod dmcrypt;
pub mod inhibit;
pub mod log;
pub mod trigger;
