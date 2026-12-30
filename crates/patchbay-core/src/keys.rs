//! Finding, reading, making and importing key files.
//!
//! Rules this module keeps:
//! - private key bytes are read only to inspect or to sign, wiped afterwards, and never returned;
//! - no function deletes, moves or overwrites a key file.

use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};

use russh::keys::ssh_key::{HashAlg, LineEnding, certificate::CertType, private::KeypairData, public::KeyData};
use russh::keys::{Algorithm, Certificate, EcdsaCurve, PrivateKey, PublicKey};
use serde::{Deserialize, Serialize};
use zeroize::Zeroizing;

use crate::error::{AppError, Code, Result};
use crate::files;
use crate::model::{KeyOrigin, KeyRecord, new_id, now_ms};
use crate::validate;

const MAX_KEY_FILE: u64 = 64 * 1024;
pub const CORDS: u8 = 8;

#[derive(Debug, Clone)]
pub struct PrivateFile {
    pub public: Option<PublicKey>,
    pub encrypted: bool,
    pub format: &'static str,
    /// Held on a hardware token: the file is only a pointer to it.
    pub hardware: bool,
    pub created_at: Option<i64>,
    pub mode: Option<u32>,
}

fn looks_private(text: &str) -> bool {
    text.trim_start().starts_with("PuTTY-User-Key-File-")
        || text.lines().any(|l| l.starts_with("-----BEGIN ") && l.trim_end().ends_with("PRIVATE KEY-----"))
}

fn file_time(meta: &std::fs::Metadata) -> Option<i64> {
    let t = meta.created().or_else(|_| meta.modified()).ok()?;
    t.duration_since(std::time::UNIX_EPOCH).ok().map(|d| d.as_millis() as i64)
}

/// Looks at a private key file without unlocking it. `None` if it is not a private key.
pub fn inspect_private(path: &Path) -> std::io::Result<Option<PrivateFile>> {
    let text = files::read_small(path, MAX_KEY_FILE)?;
    if !looks_private(&text) {
        return Ok(None);
    }
    let meta = std::fs::metadata(path)?;
    let mut out = PrivateFile {
        public: None,
        encrypted: false,
        format: "OpenSSH",
        hardware: false,
        created_at: file_time(&meta),
        mode: files::mode(path),
    };
    if text.contains("BEGIN OPENSSH PRIVATE KEY") {
        // This format keeps the public half readable even when the private half is encrypted.
        if let Ok(k) = PrivateKey::from_openssh(text.as_bytes()) {
            out.encrypted = k.is_encrypted();
            out.hardware = matches!(k.public_key().key_data(), KeyData::SkEd25519(_) | KeyData::SkEcdsaSha2NistP256(_));
            out.public = Some(k.public_key().clone());
        }
        return Ok(Some(out));
    }
    out.format = if text.trim_start().starts_with("PuTTY") { "PuTTY" } else { "PEM" };
    out.encrypted = text.contains("ENCRYPTED")
        || text.lines().any(|l| l.starts_with("Encryption:") && !l.trim_end().ends_with("none"));
    if !out.encrypted {
        out.public = russh::keys::decode_secret_key(&text, None).ok().map(|k| k.public_key().clone());
    }
    Ok(Some(out))
}

pub fn inspect_public(path: &Path) -> Option<PublicKey> {
    let text = files::read_small(path, MAX_KEY_FILE).ok()?;
    let line = text.lines().map(str::trim).find(|l| !l.is_empty() && !l.starts_with('#'))?;
    PublicKey::from_openssh(line).ok()
}

pub enum Unlock {
    NeedsPassphrase,
    WrongPassphrase,
    Failed(AppError),
}

/// Reads a private key for signing. Only the SSH layer calls this.
pub fn load_private(path: &Path, passphrase: Option<&str>) -> std::result::Result<PrivateKey, Unlock> {
    let text = files::read_small(path, MAX_KEY_FILE).map_err(|e| {
        let err = AppError::io(&format!("read the key {}", path.display()), &e);
        Unlock::Failed(if e.kind() == std::io::ErrorKind::NotFound {
            AppError { code: Code::KeyMissing, ..err }.hint("Choose another key for this connection, or put the file back.")
        } else {
            err
        })
    })?;
    let unreadable = || {
        Unlock::Failed(AppError::new(Code::KeyUnreadable, format!("{} is not a private key Patchbay can read.", path.display())))
    };
    if text.contains("BEGIN OPENSSH PRIVATE KEY") {
        let key = PrivateKey::from_openssh(text.as_bytes()).map_err(|_| unreadable())?;
        if !key.is_encrypted() {
            return Ok(key);
        }
        let pass = passphrase.ok_or(Unlock::NeedsPassphrase)?;
        return key.decrypt(pass).map_err(|_| Unlock::WrongPassphrase);
    }
    let info = inspect_private(path).ok().flatten().ok_or_else(unreadable)?;
    match (info.encrypted, passphrase) {
        (true, None) => Err(Unlock::NeedsPassphrase),
        (true, Some(p)) => russh::keys::decode_secret_key(&text, Some(p)).map_err(|_| Unlock::WrongPassphrase),
        (false, _) => russh::keys::decode_secret_key(&text, None).map_err(|_| unreadable()),
    }
}

pub fn fingerprint(k: &PublicKey) -> String {
    k.fingerprint(HashAlg::Sha256).to_string()
}

/// A short name for the key type, and its size where that means something.
pub fn describe(k: &PublicKey) -> (String, Option<u32>) {
    match k.key_data() {
        KeyData::Ed25519(_) => ("Ed25519".into(), Some(256)),
        KeyData::Rsa(r) => ("RSA".into(), Some(r.key_size())),
        KeyData::Ecdsa(e) => {
            let bits = match e.curve() {
                EcdsaCurve::NistP256 => 256,
                EcdsaCurve::NistP384 => 384,
                EcdsaCurve::NistP521 => 521,
            };
            ("ECDSA".into(), Some(bits))
        }
        KeyData::SkEd25519(_) => ("Ed25519 security key".into(), None),
        KeyData::SkEcdsaSha2NistP256(_) => ("ECDSA security key".into(), None),
        KeyData::Dsa(_) => ("DSA".into(), None),
        _ => (k.algorithm().to_string(), None),
    }
}

/// A key as the UI sees it. Has no field that could hold private material.
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct KeyView {
    pub id: String,
    pub name: String,
    pub description: String,
    pub cord: u8,
    pub hidden: bool,
    pub origin: KeyOrigin,
    pub added_at: i64,
    pub has_saved_passphrase: bool,
    pub file_name: String,
    pub private_path: Option<String>,
    pub public_path: Option<String>,
    pub has_private: bool,
    pub has_public: bool,
    pub algorithm: Option<String>,
    pub bits: Option<u32>,
    pub fingerprint: Option<String>,
    pub comment: String,
    pub encrypted: bool,
    pub format: Option<String>,
    pub hardware: bool,
    pub created_at: Option<i64>,
    /// Others on this computer can read the private key. OpenSSH refuses to use such a file.
    pub too_open: bool,
    /// The .pub file beside it belongs to a different key.
    pub mismatched: bool,
    pub in_agent: bool,
    pub certificate: Option<CertificateView>,
}

/// What an authority says about a key, and for how long.
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct CertificateView {
    pub name: String,
    /// The accounts it is good for. Servers take an empty list to mean none.
    pub users: Vec<String>,
    pub until: Option<i64>,
    pub expired: bool,
    pub authority: String,
}

#[derive(Default, Clone)]
struct Found {
    private: Option<PathBuf>,
    public: Option<PathBuf>,
}

fn public_beside(private: &Path) -> PathBuf {
    let mut s = private.as_os_str().to_owned();
    s.push(".pub");
    let direct = PathBuf::from(s);
    if !direct.exists() && private.extension().is_some_and(|e| e == "pem" || e == "key" || e == "ppk") {
        let alt = private.with_extension("pub");
        if alt.exists() {
            return alt;
        }
    }
    direct
}

fn scan(dir: &Path, depth: u8, out: &mut Vec<PathBuf>) {
    let Ok(entries) = std::fs::read_dir(dir) else { return };
    for e in entries.flatten() {
        let Ok(kind) = e.file_type() else { continue };
        let path = e.path();
        if kind.is_dir() {
            if depth > 0 {
                scan(&path, depth - 1, out);
            }
        } else if std::fs::metadata(&path).is_ok_and(|m| m.is_file() && m.len() <= MAX_KEY_FILE) {
            out.push(path);
        }
    }
}

/// Whether two saved paths are both set and lead to the same file.
pub(crate) fn same_file(a: &Option<String>, b: &Option<String>) -> bool {
    matches!((a, b), (Some(a), Some(b)) if files::same_path(Path::new(a), Path::new(b)))
}

const NOT_KEYS: [&str; 6] = ["known_hosts", "known_hosts.old", "config", "authorized_keys", "environment", ".DS_Store"];

/// Finds key files in the .ssh folder (and one level below) and at `extra` paths, matches them
/// with the saved records, and adds records for new ones. Returns true if records changed.
pub fn reconcile(records: &mut Vec<KeyRecord>, ssh_dir: &Path, extra: &[PathBuf]) -> bool {
    let mut candidates = vec![];
    scan(ssh_dir, 1, &mut candidates);
    candidates.extend(extra.iter().cloned());
    let mut seen = HashSet::new();
    candidates.retain(|p| seen.insert(files::path_key(p)));
    candidates.sort();

    let mut found: Vec<Found> = vec![];
    let mut claimed: HashSet<PathBuf> = HashSet::new();
    let mut publics = vec![];
    for path in candidates {
        let name = path.file_name().and_then(|n| n.to_str()).unwrap_or("");
        if NOT_KEYS.contains(&name) {
            continue;
        }
        if name.ends_with(".pub") {
            publics.push(path);
        } else if matches!(inspect_private(&path), Ok(Some(_))) {
            let public = public_beside(&path);
            let public = public.exists().then_some(public);
            claimed.extend(public.as_deref().map(files::path_key));
            found.push(Found { private: Some(path), public });
        }
    }
    for p in publics {
        // Certificates (-cert.pub) parse as something else and are skipped here.
        if !claimed.contains(&files::path_key(&p)) && inspect_public(&p).is_some() {
            found.push(Found { private: None, public: Some(p) });
        }
    }

    let mut changed = false;
    let text = |p: &Option<PathBuf>| p.as_ref().map(|p| p.display().to_string());
    for f in found {
        let (private, public) = (text(&f.private), text(&f.public));
        let print = f
            .private
            .as_ref()
            .and_then(|p| inspect_private(p).ok().flatten()?.public)
            .or_else(|| f.public.as_ref().and_then(|p| inspect_public(p)))
            .map(|k| fingerprint(&k));
        let same = |r: &KeyRecord| {
            same_file(&r.private_path, &private) || same_file(&r.public_path, &public)
        };
        // A key that was moved or renamed on disk keeps its name and description here.
        let moved = |r: &KeyRecord| {
            print.is_some()
                && r.fingerprint == print
                && [&r.private_path, &r.public_path].into_iter().flatten().all(|p| !Path::new(p).exists())
        };
        let i = records.iter().position(same).or_else(|| records.iter().position(moved));
        match i {
            Some(i) => {
                let r = &mut records[i];
                // Keep a remembered private path even while its file is missing, so it can be reported.
                let next_private = private.clone().or_else(|| r.private_path.clone());
                if r.private_path != next_private || r.public_path != public || (print.is_some() && r.fingerprint != print) {
                    r.private_path = next_private;
                    r.public_path = public;
                    r.fingerprint = print.or(r.fingerprint.take());
                    changed = true;
                }
            }
            None => {
                let cord = next_cord(records);
                let path = f.private.as_ref().or(f.public.as_ref()).expect("one of the two is set");
                let name = path.file_name().and_then(|n| n.to_str()).unwrap_or("key").trim_end_matches(".pub").to_string();
                records.push(KeyRecord {
                    id: new_id(),
                    name,
                    cord,
                    private_path: private,
                    public_path: public,
                    fingerprint: print,
                    added_at: now_ms(),
                    ..Default::default()
                });
                changed = true;
            }
        }
    }
    changed
}

/// The certificate that belongs to a key, where ssh looks for it too: `id_x-cert.pub` for `id_x`.
pub fn certificate(private: &Path) -> Option<Certificate> {
    let mut name = private.file_name()?.to_os_string();
    name.push("-cert.pub");
    let path = private.with_file_name(name);
    let cert = Certificate::from_openssh(files::read_small(&path, MAX_KEY_FILE).ok()?.trim()).ok()?;
    (cert.cert_type() == CertType::User).then_some(cert)
}

fn certificate_view(c: &Certificate) -> CertificateView {
    // "For ever" is written as the largest number there is.
    let until = i64::try_from(c.valid_before()).ok().and_then(|s| s.checked_mul(1000));
    CertificateView {
        name: validate::printable(c.key_id(), 200),
        users: c.valid_principals().iter().map(|p| validate::printable(p, 100)).collect(),
        until,
        expired: until.is_some_and(|t| t <= now_ms()),
        authority: c.signature_key().fingerprint(HashAlg::Sha256).to_string(),
    }
}

/// The least used cord colour, so keys stay easy to tell apart.
pub fn next_cord(records: &[KeyRecord]) -> u8 {
    let mut used: HashMap<u8, usize> = HashMap::new();
    for r in records.iter().filter(|r| !r.hidden) {
        *used.entry(r.cord % CORDS).or_default() += 1;
    }
    (0..CORDS).min_by_key(|c| used.get(c).copied().unwrap_or(0)).unwrap_or(0)
}

pub fn view(r: &KeyRecord, agent: &HashSet<String>) -> KeyView {
    let private = r.private_path.as_ref().and_then(|p| inspect_private(Path::new(p)).ok().flatten());
    let public_path = r.public_path.clone().filter(|p| Path::new(p).exists());
    let public = public_path.as_ref().and_then(|p| inspect_public(Path::new(p)));
    let inner = private.as_ref().and_then(|p| p.public.clone());
    let mismatched = matches!((&inner, &public), (Some(a), Some(b)) if a.key_data() != b.key_data());
    let known = inner.or_else(|| public.clone());
    let (algorithm, bits) = known.as_ref().map(describe).map_or((None, None), |(a, b)| (Some(a), b));
    let print = known.as_ref().map(fingerprint).or_else(|| r.fingerprint.clone());
    let shown = r.private_path.as_ref().or(r.public_path.as_ref());
    let public_time = public_path.as_ref().and_then(|p| file_time(&std::fs::metadata(p).ok()?));
    KeyView {
        id: r.id.clone(),
        name: r.name.clone(),
        description: r.description.clone(),
        cord: r.cord % CORDS,
        hidden: r.hidden,
        origin: r.origin,
        added_at: r.added_at,
        has_saved_passphrase: r.has_saved_passphrase,
        file_name: shown
            .and_then(|p| Path::new(p).file_name())
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_default(),
        private_path: r.private_path.clone(),
        has_private: private.is_some(),
        has_public: public.is_some(),
        public_path,
        algorithm,
        bits,
        comment: public.or(known).map(|k| validate::printable(&k.comment().to_string(), 200)).unwrap_or_default(),
        encrypted: private.as_ref().is_some_and(|p| p.encrypted),
        format: private.as_ref().map(|p| p.format.to_string()),
        hardware: private.as_ref().is_some_and(|p| p.hardware),
        created_at: private.as_ref().and_then(|p| p.created_at).or(public_time),
        too_open: private.as_ref().and_then(|p| p.mode).is_some_and(|m| !files::is_private(m)),
        mismatched,
        in_agent: print.as_ref().is_some_and(|f| agent.contains(f)),
        certificate: r.private_path.as_ref().and_then(|p| certificate(Path::new(p))).map(|c| certificate_view(&c)),
        fingerprint: print,
    }
}

/// The public half: from the .pub file, or read out of the private file when it is visible there.
pub fn public_key(r: &KeyRecord) -> Result<PublicKey> {
    let inner = r
        .private_path
        .as_ref()
        .and_then(|p| inspect_private(Path::new(p)).ok().flatten())
        .and_then(|p| p.public);
    let file = r.public_path.as_ref().and_then(|p| inspect_public(Path::new(p)));
    match (inner, file) {
        // If the two disagree, only the one that matches the private key will work.
        (Some(a), Some(b)) => Ok(if a.key_data() == b.key_data() { b } else { a }),
        (Some(k), None) | (None, Some(k)) => Ok(k),
        (None, None) => Err(AppError::new(Code::KeyMissing, "The public half of this key is not available.")
            .hint("If the private key has a passphrase, use \u{201c}Create .pub file\u{201d} to work it out.")),
    }
}

/// `ssh-ed25519 AAAA… comment` on one line.
pub fn public_line(k: &PublicKey) -> Result<String> {
    let mut line = k.to_openssh().map_err(|_| AppError::new(Code::Internal, "Could not write out the public key."))?;
    line = validate::printable(&line, 20_000).replace(['\n', '\t'], " ").trim().to_string();
    // The one gate every outgoing key passes through.
    if line.contains("PRIVATE KEY") {
        return Err(AppError::new(Code::Internal, "Refused to share something that is not a public key."));
    }
    Ok(line)
}

/// The public key with its name, ready to paste into a message or into authorized_keys.
pub fn public_block(r: &KeyRecord, k: &PublicKey) -> Result<String> {
    let one_line = |s: &str| validate::printable(s, 400).split_whitespace().collect::<Vec<_>>().join(" ");
    let (algorithm, bits) = describe(k);
    let size = bits.filter(|_| algorithm != "Ed25519").map(|b| format!(" {b}")).unwrap_or_default();
    let title = match one_line(&r.description) {
        d if d.is_empty() => one_line(&r.name),
        d => format!("{} \u{2013} {d}", one_line(&r.name)),
    };
    Ok(format!("# {title}\n# {algorithm}{size} public key, {}\n{}\n", fingerprint(k), public_line(k)?))
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum NewKeyType {
    Ed25519,
    Rsa,
    Ecdsa,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct GenerateSpec {
    pub file_name: String,
    pub kind: NewKeyType,
    #[serde(default)]
    pub bits: u32,
    #[serde(default)]
    pub comment: String,
    #[serde(default)]
    pub passphrase: Option<Zeroizing<String>>,
    #[serde(default)]
    pub save_passphrase: bool,
    pub name: String,
    #[serde(default)]
    pub description: String,
}

fn encode(e: impl std::fmt::Display) -> AppError {
    AppError::new(Code::Internal, format!("Could not create the key: {e}."))
}

/// Makes a key pair and writes both files. Refuses to replace an existing file.
/// RSA takes a while, so call this off the async threads.
pub fn generate(spec: &GenerateSpec, ssh_dir: &Path) -> Result<(PathBuf, PathBuf, PublicKey)> {
    let name = validate::key_file_name(&spec.file_name)?;
    let mut rng = russh::keys::key::safe_rng();
    let mut key = match spec.kind {
        NewKeyType::Ed25519 => PrivateKey::random(&mut rng, Algorithm::Ed25519).map_err(encode)?,
        NewKeyType::Ecdsa => {
            let curve = match spec.bits {
                256 => EcdsaCurve::NistP256,
                384 => EcdsaCurve::NistP384,
                521 => EcdsaCurve::NistP521,
                _ => return Err(AppError::invalid("ECDSA keys are 256, 384 or 521 bits.")),
            };
            PrivateKey::random(&mut rng, Algorithm::Ecdsa { curve }).map_err(encode)?
        }
        NewKeyType::Rsa => {
            if ![3072, 4096].contains(&spec.bits) {
                return Err(AppError::invalid("RSA keys are 3072 or 4096 bits. Shorter ones are no longer safe."));
            }
            let pair = russh::keys::ssh_key::private::RsaKeypair::random(&mut rng, spec.bits as usize).map_err(encode)?;
            PrivateKey::new(KeypairData::from(pair), "").map_err(encode)?
        }
    };
    key.set_comment(validate::printable(spec.comment.trim(), 200).replace('\n', " "));
    let public = key.public_key().clone();
    if let Some(p) = spec.passphrase.as_ref().filter(|p| !p.is_empty()) {
        key = key.encrypt(&mut rng, p.as_bytes()).map_err(encode)?;
    }
    files::create_private_dir(ssh_dir).map_err(|e| AppError::io("create the .ssh folder", &e))?;
    let private_path = ssh_dir.join(&name);
    let public_path = ssh_dir.join(format!("{name}.pub"));
    for p in [&private_path, &public_path] {
        if p.symlink_metadata().is_ok() {
            return Err(AppError::new(Code::FileExists, format!("{} already exists.", p.display()))
                .hint("Pick another file name. Patchbay never replaces a key."));
        }
    }
    let pem = key.to_openssh(LineEnding::LF).map_err(encode)?;
    files::write_new(&private_path, pem.as_bytes(), 0o600).map_err(|e| AppError::io("save the private key", &e))?;
    files::write_new(&public_path, format!("{}\n", public_line(&public)?).as_bytes(), 0o644)
        .map_err(|e| AppError::io("save the public key", &e))?;
    Ok((private_path, public_path, public))
}

/// Writes the missing `.pub` file for a private key.
pub fn create_public_file(private: &Path, passphrase: Option<&str>) -> std::result::Result<PathBuf, Unlock> {
    let visible = inspect_private(private).ok().flatten().and_then(|p| p.public);
    let public = match visible {
        Some(k) => k,
        None => load_private(private, passphrase)?.public_key().clone(),
    };
    let mut s = private.as_os_str().to_owned();
    s.push(".pub");
    let path = PathBuf::from(s);
    let line = public_line(&public).map_err(Unlock::Failed)?;
    files::write_new(&path, format!("{line}\n").as_bytes(), 0o644)
        .map_err(|e| Unlock::Failed(AppError::io("create the .pub file", &e)))?;
    Ok(path)
}

/// What the user is about to import, described without its contents.
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ImportCandidate {
    /// Stands for the file, so the UI never sends a path back.
    pub token: String,
    pub file_name: String,
    pub folder: String,
    pub is_private: bool,
    pub encrypted: bool,
    pub algorithm: Option<String>,
    pub bits: Option<u32>,
    pub fingerprint: Option<String>,
    pub comment: String,
    pub already_known: Option<String>,
    pub in_ssh_dir: bool,
}

pub fn inspect_import(path: &Path, records: &[KeyRecord], ssh_dir: &Path) -> Result<ImportCandidate> {
    let private = inspect_private(path).map_err(|e| AppError::io("read that file", &e))?;
    let is_private = private.is_some();
    let public = private.as_ref().and_then(|p| p.public.clone()).or_else(|| inspect_public(path)).or_else(|| {
        if is_private { inspect_public(&public_beside(path)) } else { None }
    });
    if !is_private && public.is_none() {
        return Err(AppError::new(Code::KeyUnreadable, "That file is not an SSH key.")
            .hint("Choose a private key (OpenSSH, PEM or PuTTY format) or a .pub file."));
    }
    let print = public.as_ref().map(fingerprint);
    let here = Some(path.display().to_string());
    let known = records.iter().find(|r| {
        same_file(&r.private_path, &here)
            || same_file(&r.public_path, &here)
            || (print.is_some() && r.fingerprint == print)
    });
    let (algorithm, bits) = public.as_ref().map(describe).map_or((None, None), |(a, b)| (Some(a), b));
    Ok(ImportCandidate {
        token: new_id(),
        file_name: path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default(),
        folder: path.parent().map(|p| p.display().to_string()).unwrap_or_default(),
        is_private,
        encrypted: private.is_some_and(|p| p.encrypted),
        algorithm,
        bits,
        fingerprint: print,
        comment: public.map(|k| validate::printable(&k.comment().to_string(), 200)).unwrap_or_default(),
        already_known: known.map(|r| r.id.clone()),
        in_ssh_dir: path.parent().is_some_and(|p| files::same_path(p, ssh_dir)),
    })
}

/// Copies a key (and its .pub file) into the .ssh folder. The original stays where it is.
pub fn copy_into(path: &Path, name: &str, ssh_dir: &Path) -> Result<(Option<PathBuf>, Option<PathBuf>)> {
    let is_private = inspect_private(path).map_err(|e| AppError::io("read that file", &e))?.is_some();
    let name = validate::key_file_name(name.trim_end_matches(".pub"))?;
    files::create_private_dir(ssh_dir).map_err(|e| AppError::io("create the .ssh folder", &e))?;
    let (to_private, to_public) = (ssh_dir.join(&name), ssh_dir.join(format!("{name}.pub")));
    for p in [&to_private, &to_public] {
        if p.symlink_metadata().is_ok() {
            return Err(AppError::new(Code::FileExists, format!("{} already exists.", p.display()))
                .hint("Pick another file name. Patchbay never replaces a key."));
        }
    }
    let copy_public = |k: &PublicKey| -> Result<PathBuf> {
        files::write_new(&to_public, format!("{}\n", public_line(k)?).as_bytes(), 0o644)
            .map_err(|e| AppError::io("copy the public key", &e))?;
        Ok(to_public.clone())
    };
    if !is_private {
        let k = inspect_public(path).ok_or_else(|| AppError::new(Code::KeyUnreadable, "That file is not an SSH key."))?;
        return Ok((None, Some(copy_public(&k)?)));
    }
    let text = files::read_small(path, MAX_KEY_FILE).map_err(|e| AppError::io("read that file", &e))?;
    files::write_new(&to_private, text.as_bytes(), 0o600).map_err(|e| AppError::io("copy the private key", &e))?;
    let public = inspect_private(&to_private).ok().flatten().and_then(|p| p.public).or_else(|| inspect_public(&public_beside(path)));
    let public = public.as_ref().map(copy_public).transpose()?;
    Ok((Some(to_private), public))
}
