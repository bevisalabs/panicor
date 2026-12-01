//! `/etc/panicor/control.toml`: panicorctl's own preferences, never security settings
//! (docs/control-concept.md §2): the level (standard / expert) and the machine profile when
//! the owner corrected the detected one.

use std::path::Path;

use super::facts::Env;

pub const PATH: &str = "/etc/panicor/control.toml";

/// The value of `key` (a quoted string) in the preferences, if set.
pub fn get(env: &Env, key: &str) -> Option<String> {
    let text = env.read(PATH)?;
    text.lines().find_map(|l| {
        let l = l.split('#').next().unwrap_or("");
        let (k, v) = l.split_once('=')?;
        (k.trim() == key).then(|| v.trim().trim_matches('"').to_string())
    })
}

/// Set `key` to `value`, keeping the other preferences.
pub fn set(path: &Path, key: &str, value: &str) -> Result<(), String> {
    if !key.chars().all(|c| c.is_ascii_lowercase() || c == '_') || !value.chars().all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '-') {
        return Err(format!("invalid preference {key} = {value}"));
    }
    let old = std::fs::read_to_string(path).unwrap_or_else(|_| "# panicorctl preferences (UI only, never security settings)\n".into());
    let line = format!("{key} = \"{value}\"");
    let mut found = false;
    let mut out: Vec<String> = old
        .lines()
        .map(|l| {
            if l.split('=').next().is_some_and(|k| k.trim() == key) {
                found = true;
                line.clone()
            } else {
                l.to_string()
            }
        })
        .collect();
    if !found {
        out.push(line);
    }
    super::edit::write_atomic(path, &(out.join("\n") + "\n"), 0o600)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    #[test]
    fn preferences_are_kept_side_by_side() {
        let root = std::env::temp_dir().join(format!("panicor-prefs-{}", std::process::id()));
        let _ = fs::remove_dir_all(&root);
        fs::create_dir_all(root.join("etc/panicor")).unwrap();
        let env = Env { root: root.clone(), config: root.join("etc/panicor/panicor.toml"), live: false };
        assert_eq!(get(&env, "level"), None);
        set(&env.path(PATH), "level", "expert").unwrap();
        set(&env.path(PATH), "profile", "laptop").unwrap();
        set(&env.path(PATH), "level", "standard").unwrap();
        assert_eq!(get(&env, "level").as_deref(), Some("standard"));
        assert_eq!(get(&env, "profile").as_deref(), Some("laptop"));
        assert!(set(&env.path(PATH), "level", "x\"y").is_err());
        fs::remove_dir_all(&root).unwrap();
    }
}
