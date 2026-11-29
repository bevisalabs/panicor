//! The role of a project CA (PLAN.md C30b): a `release` CA enrols and arms only locked-down
//! dongles; a `dev` CA (development boards, this project's test machine) anything, with a
//! warning. Stored as `ca.role` next to the CA certificate; a CA without it is `dev` (the CAs
//! from before the role existed), a host without a CA too.

use std::fs;
use std::io::ErrorKind;
use std::path::Path;

pub const ROLE_FILE: &str = "ca.role";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CaRole {
    Dev,
    Release,
}

impl CaRole {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Dev => "dev",
            Self::Release => "release",
        }
    }

    pub fn parse(s: &str) -> Result<Self, String> {
        match s.trim() {
            "dev" => Ok(Self::Dev),
            "release" => Ok(Self::Release),
            other => Err(format!("CA role {other:?}: expected \"dev\" or \"release\"")),
        }
    }
}

/// The role of the CA in `dir`.
pub fn read(dir: &Path) -> Result<CaRole, String> {
    match fs::read_to_string(dir.join(ROLE_FILE)) {
        Ok(s) => CaRole::parse(&s).map_err(|e| format!("{}: {e}", dir.join(ROLE_FILE).display())),
        Err(e) if e.kind() == ErrorKind::NotFound => Ok(CaRole::Dev),
        Err(e) => Err(format!("{}: {e}", dir.join(ROLE_FILE).display())),
    }
}

/// The role of the CA whose certificate is `ca_cert` (none: no CA, `dev`).
pub fn of_ca_cert(ca_cert: Option<&Path>) -> Result<CaRole, String> {
    match ca_cert.and_then(Path::parent) {
        Some(dir) => read(dir),
        None => Ok(CaRole::Dev),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn role_file() {
        let d = std::env::temp_dir().join(format!("panicor-role-{}", std::process::id()));
        fs::create_dir_all(&d).unwrap();
        assert_eq!(read(&d), Ok(CaRole::Dev));
        fs::write(d.join(ROLE_FILE), "release\n").unwrap();
        assert_eq!(of_ca_cert(Some(&d.join("ca.crt"))), Ok(CaRole::Release));
        fs::write(d.join(ROLE_FILE), "prod").unwrap();
        assert!(read(&d).is_err());
        assert_eq!(of_ca_cert(None), Ok(CaRole::Dev));
        fs::remove_dir_all(&d).unwrap();
    }
}
