//! The build's git commit for the header (PLAN.md C39 step 7), so an installed build can be told
//! apart from an older one of the same version. `PANICOR_COMMIT` overrides it (builds outside a
//! git checkout); without git it stays empty. "+dirty": uncommitted changes in the checkout.

use std::process::Command;

fn git(args: &[&str]) -> Option<String> {
    let o = Command::new("git").args(args).output().ok()?;
    o.status
        .success()
        .then(|| String::from_utf8_lossy(&o.stdout).trim().to_string())
}

fn main() {
    println!("cargo:rerun-if-env-changed=PANICOR_COMMIT");
    if let Some(dir) = git(&["rev-parse", "--absolute-git-dir"]) {
        println!("cargo:rerun-if-changed={dir}/HEAD");
        println!("cargo:rerun-if-changed={dir}/index");
        if let Some(r) = git(&["symbolic-ref", "-q", "HEAD"]) {
            println!("cargo:rerun-if-changed={dir}/{r}");
        }
    }
    println!("cargo:rerun-if-changed=src");
    let commit = std::env::var("PANICOR_COMMIT")
        .ok()
        .filter(|c| !c.is_empty())
        .unwrap_or_else(|| {
            let Some(c) = git(&["rev-parse", "--short=7", "HEAD"]) else {
                return String::new();
            };
            // only the host tree (../.. from this crate) counts: firmware or doc edits do not change this binary
            let dirty =
                git(&["status", "--porcelain", "--", "../.."]).is_some_and(|s| !s.is_empty());
            if dirty {
                format!("{c}+dirty")
            } else {
                c
            }
        });
    // only hex digits, '+' and letters reach the binary
    let commit: String = commit
        .chars()
        .filter(|c| c.is_ascii_alphanumeric() || *c == '+')
        .take(40)
        .collect();
    println!("cargo:rustc-env=PANICOR_COMMIT={commit}");
}
