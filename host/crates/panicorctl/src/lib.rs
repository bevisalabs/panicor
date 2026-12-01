//! panicorctl: the guided setup and control of panicor (docs/control-concept.md), the
//! coordinated reboot and power-off while armed, and the systemd hooks. Its own crate so the
//! daemon does not link the provisioning library (PLAN.md C39).

pub mod control;
