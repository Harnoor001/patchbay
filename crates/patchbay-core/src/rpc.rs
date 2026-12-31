//! The complete list of things the UI can ask for. Each request is parsed into a typed struct
//! before anything happens, and nothing here returns private key material or a saved secret.

use std::collections::HashMap;
use std::path::Path;
use std::sync::Arc;

use serde::Deserialize;
use serde::de::DeserializeOwned;
use serde_json::{Value, json};

use crate::containers;
use crate::core::{Core, Note, Touch, unlock_error};
use crate::error::{AppError, Code, Result};
use crate::files;
use crate::keys;
use crate::model::*;
use crate::secrets::{Secret, passphrase_account};
use crate::session::files::{OnConflict, full_path, join, local_name};
use crate::session::here;
use crate::session::prompt::Answer;
use crate::updates;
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
    /// For sudo, where it wants another password than the one for signing in.
    #[serde(default)]
    sudo: HashMap<String, Secret>,
}

#[derive(Deserialize)]
struct SaveDatabase {
    database: SavedDatabase,
    /// An empty one forgets what is saved.
    #[serde(default)]
    password: Option<Secret>,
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
struct Switch {
    on: bool,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct OpenTabs {
    tabs: Vec<OpenTab>,
}

#[derive(Deserialize)]
struct At {
    id: String,
    #[serde(default)]
    path: Option<String>,
}

#[derive(Deserialize)]
struct Rename {
    id: String,
    dir: String,
    #[serde(default)]
    from: String,
    name: String,
}

#[derive(Deserialize)]
struct Paths {
    id: String,
    paths: Vec<String>,
    /// Ask where to put them, instead of the Downloads folder.
    #[serde(default)]
    choose: bool,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct ForgetUser {
    host_id: String,
    profile_id: String,
    user: String,
}

/// From one list of files into a folder of another.
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Copy {
    id: String,
    paths: Vec<String>,
    to: String,
    dir: String,
    #[serde(default)]
    on_conflict: OnConflict,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Upload {
    id: String,
    dir: String,
    /// From a drop, or from an earlier answer. Without one, a dialog opens.
    #[serde(default)]
    token: Option<String>,
    #[serde(default)]
    folders: bool,
    #[serde(default)]
    on_conflict: OnConflict,
}

#[derive(Deserialize)]
struct OfTransfer {
    id: String,
    transfer: String,
}

#[derive(Deserialize)]
struct OnContainer {
    id: String,
    container: String,
    action: containers::Action,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct MakeBackup {
    passphrase: Secret,
    #[serde(default)]
    with_passwords: bool,
}

#[derive(Deserialize)]
struct RestoreBackup {
    token: String,
    passphrase: Secret,
}

#[derive(Deserialize)]
struct AddAuthority {
    patterns: String,
    key: String,
}

#[derive(Deserialize)]
struct OfServer {
    hostname: String,
    port: u16,
}

#[derive(Deserialize)]
struct RemoveAuthority {
    patterns: String,
    fingerprint: String,
}

#[derive(Deserialize)]
struct EnterPassword {
    id: String,
    typed: Option<String>,
}

#[derive(Deserialize)]
struct KeepPassword {
    id: String,
    keep: bool,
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
/// A file or folder here, and not a whole drive.
fn on_this_computer(path: &str) -> Result<std::path::PathBuf> {
    let p = here::native(full_path(path)?).ok().filter(|p| p.file_name().is_some());
    p.ok_or_else(|| AppError::invalid("Choose a file or folder."))
}

pub async fn call(core: &Arc<Core>, name: &str, a: Value) -> Result<Value> {
    match name {
        // ---- state ----
        "snapshot" => out(core.snapshot().await?),
        "first_import" => out(core.first_import()?),
        "save_settings" => {
            let mut s: Settings = args(a)?;
            // These are changed by their own requests, which ask the owner first.
            (s.touch_id, s.local_terminal) = core.store.read(|db| (db.settings.touch_id, db.settings.local_terminal));
            s.interface_size = s.interface_size.clamp(80, 160);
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
            out(core.save_host_with(r.host, r.passwords, r.sudo)?)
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
                crate::core::only_ssh(p, "A key")?;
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
            let Some(path) = core.platform.save_file("Export public key", &suggested).await else { return Ok(Value::Null) };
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
                None if k.has_saved_passphrase => core.saved_secret(&passphrase_account(&k.id)).await?,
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
            out(core.open_external(&r.app, &r.host_id, r.profile_id.as_deref(), r.key_id).await?)
        }
        "authorities" => out(core.known.authorities()),
        "add_authority" => {
            let r: AddAuthority = args(a)?;
            core.known.add_authority(&r.patterns, &r.key)?;
            Ok(Value::Null)
        }
        "remove_authority" => {
            let r: RemoveAuthority = args(a)?;
            core.known.remove_authority(&r.patterns, &r.fingerprint)?;
            Ok(Value::Null)
        }
        "forget_certificate" => {
            let r: OfServer = args(a)?;
            core.forget_certificate(&r.hostname, r.port)?;
            Ok(Value::Null)
        }
        "unlock_passwords" => {
            core.unlock_passwords().await?;
            Ok(Value::Null)
        }
        "enter_password" => {
            let r: EnterPassword = args(a)?;
            core.enter_password(&r.id, r.typed.map(crate::core::secret)).await?;
            Ok(Value::Null)
        }
        "forget_user" => {
            let r: ForgetUser = args(a)?;
            core.forget_user(&r.host_id, &r.profile_id, &r.user)?;
            Ok(Value::Null)
        }
        "keep_password" => {
            let r: KeepPassword = args(a)?;
            core.keep_password(&r.id, r.keep)?;
            Ok(Value::Null)
        }
        "send_break" => {
            core.send_break(&args::<Id>(a)?.id).await?;
            Ok(Value::Null)
        }
        "serial_ports" => {
            let ports = tokio::task::spawn_blocking(crate::session::serial::ports).await.unwrap_or_default();
            out(ports)
        }
        "answer_prompt" => {
            let r: AnswerPrompt = args(a)?;
            core.prompts.answer(&r.id, r.answer)?;
            Ok(Value::Null)
        }

        "save_open_tabs" => {
            let r: OpenTabs = args(a)?;
            if core.store.read(|db| db.open_tabs != r.tabs) {
                core.store.write(|db| {
                    db.open_tabs = r.tabs.into_iter().filter(|t| db.hosts.iter().any(|h| h.id == t.host_id)).take(40).collect();
                    Ok(())
                })?;
            }
            Ok(Value::Null)
        }

        // ---- files on a server ----
        "files_list" => {
            let r: At = args(a)?;
            out(core.session_files(&r.id)?.list(r.path.as_deref()).await?)
        }
        "files_make_folder" => {
            let r: Rename = args(a)?;
            core.session_files(&r.id)?.make_folder(&r.dir, &r.name).await?;
            Ok(Value::Null)
        }
        "files_rename" => {
            let r: Rename = args(a)?;
            let files = core.session_files(&r.id)?;
            if files.side.is_here() {
                let (from, to) = (join(full_path(&r.dir)?, &r.from), join(&r.dir, &r.name));
                core.agree_private([from.as_str(), to.as_str()], Touch::Change).await?;
            }
            files.rename(&r.dir, &r.from, &r.name).await?;
            Ok(Value::Null)
        }
        "files_delete" => {
            let r: Paths = args(a)?;
            let files = core.session_files(&r.id)?;
            if files.side.is_here() {
                for p in &r.paths {
                    full_path(p)?;
                }
                core.agree_private(r.paths.iter().map(String::as_str), Touch::Change).await?;
                let n = r.paths.len();
                let gone = r.paths.iter().map(|p| on_this_computer(p)).collect::<Result<_>>()?;
                core.platform.discard(gone).await?;
                return out(n);
            }
            out(files.delete(&r.paths).await?)
        }
        "files_copy" => {
            let r: Copy = args(a)?;
            let (from, to) = (core.session_files(&r.id)?, core.session_files(&r.to)?);
            if r.on_conflict == OnConflict::Ask {
                let taken = to.conflicts(r.paths.iter().map(String::as_str), &r.dir).await?;
                if !taken.is_empty() {
                    return out(json!({ "conflicts": taken }));
                }
            }
            if from.side.is_here() && !to.side.is_here() {
                core.agree_private(r.paths.iter().map(String::as_str), Touch::Send(&to.side.name)).await?;
            }
            if to.side.is_here() {
                // The names count as well: `.zshrc` in the home folder is as private as a folder there.
                let there: Vec<String> = r.paths.iter().map(|p| join(&r.dir, &local_name(p.rsplit('/').next().unwrap_or_default()))).collect();
                let who = if from.side.is_here() { "another folder" } else { &from.side.name };
                core.agree_private(there.iter().map(String::as_str), Touch::Receive(who)).await?;
            }
            out(json!({ "transfer": from.copy_to(&to, r.paths, r.dir, r.on_conflict)? }))
        }
        "files_choose_folder" => out(core.platform.pick_folder().await.map(|p| here::shown(&p)).transpose()?),
        "files_show" => {
            let r: At = args(a)?;
            if !core.session_files(&r.id)?.side.is_here() {
                return Err(AppError::invalid("Only files on this computer can be shown there."));
            }
            core.platform.reveal(&on_this_computer(&r.path.unwrap_or_default())?)?;
            Ok(Value::Null)
        }
        "files_download" => {
            let r: Paths = args(a)?;
            let files = core.session_files(&r.id)?;
            let into = if r.choose {
                let Some(d) = core.platform.pick_folder().await else { return Ok(Value::Null) };
                d
            } else {
                core.paths.downloads.clone()
            };
            out(files.download(r.paths, &into)?)
        }
        "files_upload" => {
            let r: Upload = args(a)?;
            let files = core.session_files(&r.id)?;
            let token = match r.token {
                Some(t) => t,
                None => {
                    let picked = core.platform.pick_files(r.folders).await;
                    if picked.is_empty() {
                        return Ok(Value::Null);
                    }
                    core.choose_files(picked).0
                }
            };
            let paths = core.chosen.lock().unwrap().get(&token).cloned().ok_or_else(|| AppError::invalid("Choose the files again."))?;
            if r.on_conflict == OnConflict::Ask {
                let names: Vec<String> = paths.iter().filter_map(|p| here::shown(p).ok()).collect();
                let taken = files.conflicts(names.iter().map(String::as_str), &r.dir).await?;
                if !taken.is_empty() {
                    return out(json!({ "token": token, "conflicts": taken }));
                }
            }
            core.chosen.lock().unwrap().remove(&token);
            out(json!({ "transfer": files.upload(&paths, r.dir, r.on_conflict)? }))
        }
        "files_cancel" => {
            let r: OfTransfer = args(a)?;
            core.session_files(&r.id)?.cancel(&r.transfer);
            Ok(Value::Null)
        }
        "files_reveal" => {
            let r: OfTransfer = args(a)?;
            let path = core.session_files(&r.id)?.place(&r.transfer).filter(|p| p.exists()).ok_or_else(|| AppError::not_found("download"))?;
            core.platform.reveal(&path)?;
            Ok(Value::Null)
        }
        "files_edit" => {
            let r: At = args(a)?;
            let path = r.path.ok_or_else(|| AppError::invalid("Choose a file."))?;
            let local = core.session_files(&r.id)?.edit(&path, &core.edit_dir()).await?;
            core.platform.edit_text(&local)?;
            Ok(Value::Null)
        }

        // ---- containers ----
        "containers" => out(containers::list(&*core.connection(&args::<Id>(a)?.id)?).await?),
        "container_action" => {
            let r: OnContainer = args(a)?;
            containers::act(&*core.connection(&r.id)?, &r.container, r.action).await?;
            Ok(Value::Null)
        }

        // ---- ports and saved commands ----
        "save_forward" => {
            let mut f: Forward = args(a)?;
            validate::forward(&mut f)?;
            f.from_config = false;
            core.store.write(|db| {
                if !db.hosts.iter().any(|h| h.id == f.host_id) {
                    return Err(AppError::not_found("host"));
                }
                match db.forwards.iter_mut().find(|x| x.id == f.id) {
                    Some(x) => *x = f.clone(),
                    None => {
                        f.id = new_id();
                        db.forwards.push(f.clone());
                    }
                }
                out(f)
            })
        }
        "delete_forward" => {
            let id = args::<Id>(a)?.id;
            core.store.write(|db| {
                db.forwards.retain(|f| f.id != id);
                Ok(Value::Null)
            })
        }
        "save_database" => {
            let r: SaveDatabase = args(a)?;
            out(core.save_database(r.database, r.password)?)
        }
        "delete_database" => {
            core.delete_database(&args::<Id>(a)?.id)?;
            Ok(Value::Null)
        }
        // These two ask for Touch ID or the login password every time.
        "show_password" => out(core.reveal(&args(a)?).await?.as_str()),
        "copy_password" => {
            let password = core.reveal(&args(a)?).await?;
            core.platform.copy_secret(&password)?;
            Ok(Value::Null)
        }
        "save_command" => {
            let mut c: SavedCommand = args(a)?;
            validate::command(&mut c)?;
            core.store.write(|db| {
                match db.commands.iter_mut().find(|x| x.id == c.id) {
                    Some(x) => *x = c.clone(),
                    None => {
                        c.id = new_id();
                        db.commands.push(c.clone());
                    }
                }
                out(c)
            })
        }
        "delete_command" => {
            let id = args::<Id>(a)?.id;
            core.store.write(|db| {
                db.commands.retain(|c| c.id != id);
                Ok(Value::Null)
            })
        }

        // ---- protection ----
        "set_touch_id" => {
            core.set_touch_id(args::<Switch>(a)?.on).await?;
            Ok(Value::Null)
        }
        "set_local_terminal" => {
            core.set_local_terminal(args::<Switch>(a)?.on).await?;
            Ok(Value::Null)
        }
        "forget_program" => {
            let command = args::<Text>(a)?.text;
            core.store.write(|db| {
                db.approved_programs.retain(|p| *p != command);
                Ok(Value::Null)
            })
        }
        "make_backup" => {
            let r: MakeBackup = args(a)?;
            out(core.make_backup(r.passphrase, r.with_passwords).await?.map(|p| p.display().to_string()))
        }
        "pick_backup" => match core.platform.pick_backup().await {
            Some(p) => {
                let (token, names) = core.choose_files(vec![p]);
                out(json!({ "token": token, "name": names.first() }))
            }
            None => Ok(Value::Null),
        },
        "restore_backup" => {
            let r: RestoreBackup = args(a)?;
            let path = core.chosen.lock().unwrap().get(&r.token).and_then(|p| p.first().cloned()).ok_or_else(|| AppError::invalid("Choose the backup again."))?;
            let done = core.restore_backup(&path, r.passphrase).await?;
            core.chosen.lock().unwrap().remove(&r.token);
            out(done)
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
        "check_updates" => out(core.newer_version().await?),
        "update_now" => {
            // Asked again here, so the UI cannot choose what is installed.
            let found = core.newer_version().await?.ok_or_else(|| AppError::invalid("This is already the newest version."))?;
            core.platform.update(found.version).await?;
            Ok(Value::Null)
        }
        "notifications" => out(core.platform.notifications().await),
        "allow_notifications" => out(core.platform.allow_notifications().await),
        "notify" => {
            let n: Note = args(a)?;
            let n = Note { title: validate::printable(&n.title, 120), body: validate::printable(&n.body, 300), about: validate::printable(&n.about, 120) };
            out(core.platform.notify(n).await)
        }
        "open_notification_settings" => {
            core.platform.open_notification_settings()?;
            Ok(Value::Null)
        }
        _ => Err(AppError::invalid("That request was not understood.")),
    }
}

impl Core {
    async fn newer_version(&self) -> Result<Option<updates::Release>> {
        let answer = self.platform.fetch_release().await;
        let answer = answer.ok_or_else(|| AppError::new(Code::Unreachable, "GitHub could not be reached.").hint("Check your internet connection."))?;
        updates::newer(&answer, env!("CARGO_PKG_VERSION"))
    }

    /// Remembers files the user chose or dropped. The UI gets a token and their names only.
    pub fn choose_files(&self, paths: Vec<std::path::PathBuf>) -> (String, Vec<String>) {
        let names = paths.iter().filter_map(|p| p.file_name()).map(|n| n.to_string_lossy().into_owned()).collect();
        let token = new_id();
        self.chosen.lock().unwrap().insert(token.clone(), paths);
        (token, names)
    }

    /// Files let go over the window. The page knows what they were dropped on: a file browser
    /// uploads them, and anywhere else a single key file starts an import.
    pub fn dropped(&self, paths: Vec<std::path::PathBuf>) -> Value {
        let key = match &paths[..] {
            [one] => self.prepare_import(one),
            _ => Err(AppError::invalid("Drop one key file at a time.")),
        };
        let (token, names) = self.choose_files(paths);
        match key {
            Ok(k) => json!({ "token": token, "names": names, "key": k }),
            Err(e) => json!({ "token": token, "names": names, "error": e }),
        }
    }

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
                keys::same_file(&k.private_path, &private) || keys::same_file(&k.public_path, &public)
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
