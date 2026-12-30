//! The saved state: one JSON file, readable by its owner only, replaced atomically.

use std::path::{Path, PathBuf};
use std::sync::{Mutex, RwLock};

use crate::error::{AppError, Code, Result};
use crate::files;
use crate::model::{Database, SCHEMA_VERSION, now_ms};

pub struct Store {
    path: PathBuf,
    db: RwLock<Database>,
    writing: Mutex<()>,
    notice: Option<String>,
}

fn parse(path: &Path) -> std::result::Result<Database, String> {
    let text = std::fs::read_to_string(path).map_err(|e| e.to_string())?;
    let mut db: Database = serde_json::from_str(&text).map_err(|e| e.to_string())?;
    if db.version > SCHEMA_VERSION {
        return Err(format!("it was written by a newer version of Patchbay (format {})", db.version));
    }
    // Every addition so far has a default, so older files need nothing but the new number.
    db.version = SCHEMA_VERSION;
    Ok(db)
}

impl Store {
    pub fn open(dir: &Path) -> Result<Self> {
        files::create_private_dir(dir).map_err(|e| AppError::io("create the data folder", &e))?;
        let path = dir.join("patchbay.json");
        let backup = dir.join("patchbay.backup.json");
        let mut notice = None;
        let db = if path.exists() {
            match parse(&path) {
                Ok(db) => {
                    // A copy of the last state that was known to load.
                    let _ = std::fs::copy(&path, &backup);
                    let _ = files::set_mode(&backup, 0o600);
                    db
                }
                Err(why) => {
                    // Never overwrite a file we could not read: set it aside first.
                    let aside = dir.join(format!("patchbay.unreadable-{}.json", now_ms()));
                    std::fs::rename(&path, &aside)
                        .map_err(|e| AppError::io("set the damaged settings file aside", &e))?;
                    let restored = parse(&backup).ok();
                    notice = Some(format!(
                        "Your saved hosts could not be read ({why}). {} The original is kept at {}.",
                        if restored.is_some() { "The last good copy was restored." } else { "Patchbay started fresh." },
                        aside.display()
                    ));
                    restored.unwrap_or_default()
                }
            }
        } else {
            Database::default()
        };
        Ok(Self { path, db: RwLock::new(db), writing: Mutex::new(()), notice })
    }

    pub fn notice(&self) -> Option<String> {
        self.notice.clone()
    }

    pub fn read<R>(&self, f: impl FnOnce(&Database) -> R) -> R {
        f(&self.db.read().unwrap_or_else(|e| e.into_inner()))
    }

    /// Applies a change and saves it. If either step fails, nothing changes.
    pub fn write<R>(&self, f: impl FnOnce(&mut Database) -> Result<R>) -> Result<R> {
        let _one_at_a_time = self.writing.lock().unwrap_or_else(|e| e.into_inner());
        let mut next = self.read(Clone::clone);
        let out = f(&mut next)?;
        let json = serde_json::to_vec_pretty(&next)
            .map_err(|e| AppError::new(Code::Internal, format!("Could not save: {e}.")))?;
        files::replace(&self.path, &json, 0o600).map_err(|e| AppError::io("save your changes", &e))?;
        *self.db.write().unwrap_or_else(|e| e.into_inner()) = next;
        Ok(out)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::Workspace;

    #[test]
    fn saves_and_reloads() {
        let d = tempfile::tempdir().unwrap();
        let s = Store::open(d.path()).unwrap();
        s.write(|db| {
            db.workspaces.push(Workspace { id: "w".into(), name: "Lab".into() });
            Ok(())
        })
        .unwrap();
        assert_eq!(Store::open(d.path()).unwrap().read(|db| db.workspaces[0].name.clone()), "Lab");
        #[cfg(unix)]
        {
            let m = std::fs::metadata(d.path().join("patchbay.json")).unwrap();
            assert_eq!(files::mode(&m), Some(0o600));
        }
    }

    #[test]
    fn failed_change_leaves_nothing_behind() {
        let d = tempfile::tempdir().unwrap();
        let s = Store::open(d.path()).unwrap();
        let r: Result<()> = s.write(|db| {
            db.first_import_done = true;
            Err(AppError::invalid("no"))
        });
        assert!(r.is_err());
        assert!(!s.read(|db| db.first_import_done));
    }

    #[test]
    fn damaged_file_is_kept_and_backup_restored() {
        let d = tempfile::tempdir().unwrap();
        let s = Store::open(d.path()).unwrap();
        s.write(|db| {
            db.workspaces.push(Workspace { id: "w".into(), name: "Lab".into() });
            Ok(())
        })
        .unwrap();
        drop(Store::open(d.path()).unwrap());
        std::fs::write(d.path().join("patchbay.json"), "{ not json").unwrap();
        let s = Store::open(d.path()).unwrap();
        assert_eq!(s.read(|db| db.workspaces.len()), 1);
        assert!(s.notice().unwrap().contains("restored"));
        let kept = std::fs::read_dir(d.path())
            .unwrap()
            .filter(|f| f.as_ref().unwrap().file_name().to_string_lossy().contains("unreadable"))
            .count();
        assert_eq!(kept, 1);
    }
}
