//! The daemon's state: which stew is placed on which site, nothing else (everything else
//! is in git). One JSON file, replaced by rename, so a crash leaves the old or the new
//! file, never half of one.

use std::collections::BTreeMap;
use std::fs::{self, File};
use std::io::Write;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use crate::error::{Result, fail};

#[derive(Debug, Default, Clone, PartialEq, Serialize, Deserialize)]
pub struct State {
    /// Placed stews, by id.
    #[serde(default)]
    pub stews: BTreeMap<String, Placed>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Placed {
    pub site: String,
}

pub struct StateFile {
    path: PathBuf,
    pub state: State,
}

impl StateFile {
    /// Reads the file (none yet: an empty state).
    pub fn load(path: &Path) -> Result<Self> {
        let state = match fs::read_to_string(path) {
            Ok(text) => {
                serde_json::from_str(&text).map_err(|e| fail!("{}: {e}", path.display()))?
            }
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => State::default(),
            Err(e) => return Err(fail!("cannot read {}: {e}", path.display())),
        };
        Ok(StateFile {
            path: path.to_path_buf(),
            state,
        })
    }

    /// Writes the state to a temp file next to it, then renames it over the old one.
    pub fn save(&self) -> Result<()> {
        let dir = self.path.parent().ok_or_else(|| fail!("bad state path"))?;
        fs::create_dir_all(dir)?;
        use std::os::unix::fs::{OpenOptionsExt, PermissionsExt};
        fs::set_permissions(dir, fs::Permissions::from_mode(0o700))?;
        let tmp = self.path.with_extension("json.tmp");
        let mut text = serde_json::to_vec_pretty(&self.state).expect("State serializes");
        text.push(b'\n');
        let write = || -> std::io::Result<()> {
            let mut f = fs::OpenOptions::new()
                .write(true)
                .create(true)
                .truncate(true)
                .mode(0o600)
                .open(&tmp)?;
            f.set_permissions(fs::Permissions::from_mode(0o600))?;
            f.write_all(&text)?;
            f.sync_all()?;
            fs::rename(&tmp, &self.path)?;
            File::open(dir)?.sync_all()
        };
        write().map_err(|e| fail!("cannot write {}: {e}", self.path.display()))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn roundtrip() {
        let tmp = tempfile::tempdir().unwrap();
        let path = tmp.path().join("state/state.json");
        let mut f = StateFile::load(&path).unwrap();
        assert_eq!(f.state, State::default());
        f.state.stews.insert(
            "brisk-otter".into(),
            Placed {
                site: "desktop".into(),
            },
        );
        f.save().unwrap();
        assert!(!path.with_extension("json.tmp").exists());
        assert_eq!(StateFile::load(&path).unwrap().state, f.state);
    }

    #[test]
    fn corrupt_is_an_error() {
        let tmp = tempfile::tempdir().unwrap();
        let path = tmp.path().join("state.json");
        fs::write(&path, "{").unwrap();
        assert!(StateFile::load(&path).is_err());
    }
}
