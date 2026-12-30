//! The complete list of things the UI can ask for. Each request is parsed into a typed struct
//! before anything happens, and nothing here returns private key material or a saved secret.

use std::collections::HashMap;
use std::path::Path;
use std::sync::Arc;

use serde::Deserialize;
use serde::de::DeserializeOwned;
use serde_json::{Value, json};

use crate::core::{Core, unlock_error};
use crate::error::{AppError, Code, Result};
use crate::files;
use crate::keys;
use crate::model::*;
use crate::secrets::{Secret, passphrase_account};
use crate::session::prompt::Answer;
use crate::validate;

fn args<T: DeserializeOwned>(v: Value) -> Result<T> {
    // The parser's own message can quote the input, which may hold a password.
    serde_json::from_value(v).map_err(|_| AppError::invalid("That request was not understood."))
}

fn out(v: impl serde::Serialize) -> Result<Value> {
    serde_json::to_value(v).map_err(|_| AppError::new(Code::Internal, "Could not prepare the answer."))
}

#[derive(Deserialize)]
struct Id {
    id: String,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct SaveHost {
    host: Host,
    #[serde(default)]
    passwords: HashMap<String, Secret>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct PatchHost {
    id: String,
    pinned: Option<bool>,
    default_profile_id: Option<String>,
    /// `{}` leaves it alone, `{"workspaceId": null}` takes the host out of its workspace.
    #[serde(default, deserialize_with = "present")]
    workspace_id: Option<Option<String>>,
}

fn present<'de, D: serde::Deserializer<'de>>(d: D) -> std::result::Result<Option<Option<String>>, D::Error> {
    Option::<String>::deserialize(d).map(Some)
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct SetKey {
    host_id: String,
    profile_id: Option<String>,
    key_id: String,
}

#[derive(Deserialize)]
struct EditKey {
    id: String,
    name: String,
    #[serde(default)]
    description: String,
    cord: u8,
}

#[derive(Deserialize)]
struct WithPassphrase {
    id: String,
    #[serde(default)]
    passphrase: Option<Secret>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct ImportKey {
    token: String,
    /// Copy into the .ssh folder under this name, or leave empty to use the file where it is.
    #[serde(default)]
    copy_as: Option<String>,
    name: String,
    #[serde(default)]
    description: String,
}

#[derive(Deserialize)]
struct CopyPublic {
    id: String,
    /// "line" or "block".
    form: String,
}

#[derive(Deserialize)]
struct Share {
    id: String,
    form: String,
    x: f64,
    y: f64,
}

#[derive(Deserialize)]
struct SaveWorkspace {
    #[serde(default)]
    id: String,
    name: String,
}

#[derive(Deserialize)]
struct Aliases {
    aliases: Vec<String>,
}

#[derive(Deserialize)]
struct Ids {
    ids: Vec<String>,
}

#[derive(Deserialize)]
struct Text {
    text: String,
}

#[derive(Deserialize)]
struct Resize {
    id: String,
    cols: u32,
    rows: u32,
}

#[derive(Deserialize)]
struct Drawn {
    id: String,
    bytes: usize,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct OpenExternal {
    app: String,
    host_id: String,
    #[serde(default)]
    profile_id: Option<String>,
    #[serde(default)]
    key_id: Option<String>,
}

#[derive(Deserialize)]
struct AnswerPrompt {
    id: String,
    answer: Answer,
}

fn public_text(core: &Core, id: &str, form: &str) -> Result<String> {
    let k = core.key(id)?;
    let public = keys::public_key(&k)?;
    match form {
        "line" => keys::public_line(&public),
        "block" => keys::public_block(&k, &public),
        _ => Err(AppError::invalid("That request was not understood.")),
    }
}

/// Runs one named request.
pub async fn call(core: &Arc<Core>, name: &str, a: Value) -> Result<Value> {
    match name {
        // ---- state ----
        "snapshot" => out(core.snapshot().await?),
        "first_import" => out(core.first_import()?),
        "save_settings" => {
            let mut s: Settings = args(a)?;
            let t = &mut s.terminal;
            t.font_size = t.font_size.clamp(8.0, 32.0);
            t.line_height = t.line_height.clamp(1.0, 2.0);
            t.scrollback = t.scrollback.clamp(100, 200_000);
            t.font_family = validate::printable(&t.font_family, 100);
            core.store.write(|db| {
                db.settings = s;
                Ok(Value::Null)
            })
        }

        // ---- hosts ----
        "save_host" => {
            let r: SaveHost = args(a)?;
            out(core.save_host(r.host, r.passwords)?)
        }
        "patch_host" => {
            let r: PatchHost = args(a)?;
            out(core.edit_host(&r.id, |h| {
                if let Some(p) = r.pinned {
                    h.pinned = p;
                }
                if let Some(w) = r.workspace_id {
                    h.workspace_id = w;
                }
                if let Some(d) = r.default_profile_id {
                    if !h.profiles.iter().any(|p| p.id == d) {
                        return Err(AppError::not_found("profile"));
                    }
                    h.default_profile_id = d;
                }
                Ok(())
            })?)
        }
        "set_host_key" => {
            let r: SetKey = args(a)?;
            out(core.edit_host(&r.host_id, |h| {
                let id = r.profile_id.unwrap_or_else(|| h.default_profile_id.clone());
                let p = h.profiles.iter_mut().find(|p| p.id == id).ok_or_else(|| AppError::not_found("profile"))?;
                p.auth = AuthMethod::Key;
                p.key_id = Some(r.key_id);
                h.updated_at = now_ms();
                Ok(())
            })?)
        }
        "restore_host" => {
            // Undo for a quick change: puts back an earlier version of the same host.
            let r: SaveHost = args(a)?;
            out(core.save_host(r.host, HashMap::new())?)
        }
        "delete_host" => {
            core.delete_host(&args::<Id>(a)?.id)?;
            Ok(Value::Null)
        }
        "duplicate_host" => out(core.duplicate_host(&args::<Id>(a)?.id)?),
        "probe_hosts" => out(core.probe(args::<Ids>(a)?.ids).await),

        // ---- workspaces ----
        "save_workspace" => {
            let r: SaveWorkspace = args(a)?;
            let name = validate::label(&r.name, "workspace", 60)?;
            core.store.write(|db| {
                if db.workspaces.iter().any(|w| w.id != r.id && w.name.eq_ignore_ascii_case(&name)) {
                    return Err(AppError::invalid("There is already a workspace with that name."));
                }
                let w = match db.workspaces.iter_mut().find(|w| w.id == r.id) {
                    Some(w) => {
                        w.name = name;
                        w.clone()
                    }
                    None => {
                        let w = Workspace { id: new_id(), name };
                        db.workspaces.push(w.clone());
                        w
                    }
                };
                out(w)
            })
        }
        "delete_workspace" => {
            let id = args::<Id>(a)?.id;
            core.store.write(|db| {
                db.workspaces.retain(|w| w.id != id);
                // The hosts stay. They are simply no longer in a workspace.
                for h in db.hosts.iter_mut().filter(|h| h.workspace_id.as_ref() == Some(&id)) {
                    h.workspace_id = None;
                }
                Ok(Value::Null)
            })
        }

        // ---- ~/.ssh/config ----
        "config_status" => out(core.config_status()),
        "import_config" => out(core.import_config(&args::<Aliases>(a)?.aliases)?),
        "ignore_config" => {
            core.ignore_config(&args::<Aliases>(a)?.aliases)?;
            Ok(Value::Null)
        }

        // ---- keys ----
        "edit_key" => {
            let r: EditKey = args(a)?;
            let name = validate::label(&r.name, "key", 80)?;
            core.edit_key(&r.id, |k| {
                k.name = name;
                k.description = validate::printable(r.description.trim(), 300);
                k.cord = r.cord % keys::CORDS;
                Ok(Value::Null)
            }.map(|_| ()))?;
            Ok(Value::Null)
        }
        "remove_key" => {
            core.remove_key(&args::<Id>(a)?.id)?;
            Ok(Value::Null)
        }
        "restore_key" => {
            core.edit_key(&args::<Id>(a)?.id, |k| {
                k.hidden = false;
                Ok(())
            })?;
            Ok(Value::Null)
        }
        "generate_key" => out(core.generate_key(args(a)?).await?),
        "pick_import" => match core.platform.pick_key_file(&core.paths.home).await {
            Some(path) => out(core.prepare_import(&path)?),
            None => Ok(Value::Null),
        },
        "import_key" => {
            let r: ImportKey = args(a)?;
            out(core.import_key(&r.token, r.copy_as.as_deref(), &r.name, &r.description)?)
        }
        "public_key" => {
            let id = args::<Id>(a)?.id;
            out(json!({ "line": public_text(core, &id, "line")?, "block": public_text(core, &id, "block")? }))
        }
        "copy_public_key" => {
            let r: CopyPublic = args(a)?;
            core.platform.copy_text(&public_text(core, &r.id, &r.form)?)?;
            Ok(Value::Null)
        }
        "export_public_key" => {
            let id = args::<Id>(a)?.id;
            let line = public_text(core, &id, "line")?;
            let k = core.key(&id)?;
            let suggested = k
                .private_path
                .as_ref()
                .or(k.public_path.as_ref())
                .and_then(|p| Path::new(p).file_name())
                .map(|n| format!("{}.pub", n.to_string_lossy().trim_end_matches(".pub")))
                .unwrap_or_else(|| "key.pub".into());
            let Some(path) = core.platform.save_file(&suggested).await else { return Ok(Value::Null) };
            // The save dialog lets people pick an existing file. Never let that be a private key.
            if matches!(keys::inspect_private(&path), Ok(Some(_))) {
                return Err(AppError::new(Code::FileExists, "That file is a private key, so it was not replaced."));
            }
            files::replace(&path, format!("{line}\n").as_bytes(), 0o644).map_err(|e| AppError::io("save the public key", &e))?;
            out(path.display().to_string())
        }
        "share_public_key" => {
            let r: Share = args(a)?;
            core.platform.share_text(&public_text(core, &r.id, &r.form)?, (r.x, r.y))?;
            Ok(Value::Null)
        }
        "create_public_file" => {
            let r: WithPassphrase = args(a)?;
            let k = core.key(&r.id)?;
            let private = k.private_path.clone().ok_or_else(|| AppError::new(Code::KeyMissing, "The private half of this key is not on this computer."))?;
            let pass = match r.passphrase.filter(|p| !p.is_empty()) {
                Some(p) => Some(p),
                None if k.has_saved_passphrase => core.secrets.get(&passphrase_account(&k.id))?,
                None => None,
            };
            let path = tokio::task::spawn_blocking(move || keys::create_public_file(Path::new(&private), pass.as_deref().map(String::as_str)))
                .await
                .map_err(|_| AppError::new(Code::Internal, "Could not create the file."))?
                .map_err(unlock_error)?;
            out(path.display().to_string())
        }
        "fix_key_permissions" => {
            let k = core.key(&args::<Id>(a)?.id)?;
            let path = k.private_path.ok_or_else(|| AppError::not_found("key"))?;
            files::set_mode(Path::new(&path), 0o600).map_err(|e| AppError::io("change who can read the key", &e))?;
            Ok(Value::Null)
        }
        "reveal_key" => {
            let k = core.key(&args::<Id>(a)?.id)?;
            let path = k.private_path.filter(|p| Path::new(p).exists()).or(k.public_path).ok_or_else(|| AppError::not_found("key"))?;
            core.platform.reveal(Path::new(&path))?;
            Ok(Value::Null)
        }
        "forget_passphrase" => {
            core.forget_passphrase(&args::<Id>(a)?.id)?;
            Ok(Value::Null)
        }

        // ---- agent ----
        "agent_keys" => out(core.agent.list().await?),
        "add_to_agent" => {
            let r: WithPassphrase = args(a)?;
            let k = core.key(&r.id)?;
            let key = core.unlock_key(&k, r.passphrase).await?;
            core.agent.add(&key).await?;
            Ok(Value::Null)
        }
        "remove_from_agent" => {
            let k = core.key(&args::<Id>(a)?.id)?;
            core.agent.remove(&keys::public_key(&k)?).await?;
            Ok(Value::Null)
        }

        // ---- sessions ----
        "resize_session" => {
            let r: Resize = args(a)?;
            core.resize(&r.id, r.cols, r.rows);
            Ok(Value::Null)
        }
        "drawn" => {
            let r: Drawn = args(a)?;
            core.drawn(&r.id, r.bytes);
            Ok(Value::Null)
        }
        "close_session" => {
            core.close_session(&args::<Id>(a)?.id);
            Ok(Value::Null)
        }
        "close_all_sessions" => {
            core.close_all().await;
            Ok(Value::Null)
        }
        "open_external" => {
            let r: OpenExternal = args(a)?;
            out(core.open_external(&r.app, &r.host_id, r.profile_id.as_deref(), r.key_id)?)
        }
        "answer_prompt" => {
            let r: AnswerPrompt = args(a)?;
            core.prompts.answer(&r.id, r.answer)?;
            Ok(Value::Null)
        }

        // ---- system ----
        "copy_text" => {
            core.platform.copy_text(&args::<Text>(a)?.text)?;
            Ok(Value::Null)
        }
        "read_clipboard" => out(core.platform.read_text()?),
        "open_url" => {
            let url = args::<Text>(a)?.text;
            // Links come from servers. Only ordinary web addresses are passed to the system.
            if !(url.starts_with("https://") || url.starts_with("http://")) || url.chars().any(|c| c.is_control() || c.is_whitespace()) {
                return Err(AppError::invalid("Only web links can be opened."));
            }
            core.platform.open_url(&url)?;
            Ok(Value::Null)
        }
        _ => Err(AppError::invalid("That request was not understood.")),
    }
}

impl Core {
    /// Describes a key file the user picked or dropped, and remembers its path under a token.
    pub fn prepare_import(&self, path: &Path) -> Result<keys::ImportCandidate> {
        let records = self.store.read(|db| db.keys.clone());
        let c = keys::inspect_import(path, &records, &self.paths.ssh_dir)?;
        self.imports.lock().unwrap().insert(c.token.clone(), path.to_path_buf());
        Ok(c)
    }

    pub fn import_key(&self, token: &str, copy_as: Option<&str>, name: &str, description: &str) -> Result<String> {
        let name = validate::label(name, "key", 80)?;
        let path = self.imports.lock().unwrap().get(token).cloned().ok_or_else(|| AppError::invalid("Choose the key file again."))?;
        let (private, public) = match copy_as.filter(|n| !n.trim().is_empty()) {
            Some(n) => keys::copy_into(&path, n, &self.paths.ssh_dir)?,
            None if matches!(keys::inspect_private(&path), Ok(Some(_))) => (Some(path), None),
            None => (None, Some(path)),
        };
        let text = |p: Option<std::path::PathBuf>| p.map(|p| p.display().to_string());
        let (private, public) = (text(private), text(public));
        let id = self.store.write(|db| {
            let existing = db.keys.iter_mut().find(|k| {
                (private.is_some() && k.private_path == private) || (public.is_some() && k.public_path == public)
            });
            let description = validate::printable(description.trim(), 300);
            if let Some(k) = existing {
                (k.name, k.description, k.hidden, k.origin) = (name, description, false, KeyOrigin::Imported);
                return Ok(k.id.clone());
            }
            let k = KeyRecord {
                id: new_id(),
                name,
                description,
                cord: keys::next_cord(&db.keys),
                private_path: private,
                public_path: public,
                origin: KeyOrigin::Imported,
                added_at: now_ms(),
                ..Default::default()
            };
            let id = k.id.clone();
            db.keys.push(k);
            Ok(id)
        })?;
        self.imports.lock().unwrap().remove(token);
        // Fills in the fingerprint and the matching .pub file.
        self.rescan_keys()?;
        Ok(id)
    }
}
