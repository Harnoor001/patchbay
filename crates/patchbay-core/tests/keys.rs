//! Key handling, checked against the system's own `ssh-keygen`.

use std::path::{Path, PathBuf};
use std::process::Command;

use patchbay_core::keys::{self, GenerateSpec, NewKeyType};
use patchbay_core::model::KeyRecord;

fn keygen(args: &[&str]) -> (bool, String) {
    let o = Command::new("ssh-keygen").args(args).output().unwrap();
    (o.status.success(), String::from_utf8_lossy(&o.stdout).trim().to_string())
}

fn spec(name: &str, kind: NewKeyType, bits: u32, pass: &str) -> GenerateSpec {
    GenerateSpec {
        file_name: name.into(),
        kind,
        bits,
        comment: "made by a test".into(),
        passphrase: Some(zeroize::Zeroizing::new(pass.into())),
        save_passphrase: false,
        name: name.into(),
        description: String::new(),
    }
}

fn mode(p: &Path) -> u32 {
    patchbay_core::files::mode(p).unwrap()
}

/// Lets every account on the computer read a file.
fn open_up(p: &Path) {
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(p, std::fs::Permissions::from_mode(0o644)).unwrap();
    }
    #[cfg(windows)]
    assert!(Command::new("icacls").arg(p).args(["/grant", "*S-1-1-0:R"]).stdout(std::process::Stdio::null()).status().unwrap().success());
}

#[test]
fn generated_keys_work_with_openssh() {
    let d = tempfile::tempdir().unwrap();
    let cases = [
        ("ed", NewKeyType::Ed25519, 0, ""),
        ("ed_locked", NewKeyType::Ed25519, 0, "open sesame"),
        ("ec256", NewKeyType::Ecdsa, 256, ""),
        ("ec521", NewKeyType::Ecdsa, 521, "p"),
        ("rsa", NewKeyType::Rsa, 3072, "x y"),
    ];
    for (name, kind, bits, pass) in cases {
        let (private, public, key) = keys::generate(&spec(name, kind, bits, pass), d.path()).unwrap();
        assert_eq!(mode(&private), 0o600, "{name}");
        // OpenSSH can unlock the private half and gets the same public key out of it.
        let (ok, derived) = keygen(&["-y", "-P", pass, "-f", private.to_str().unwrap()]);
        assert!(ok, "{name}: ssh-keygen could not read it");
        let written = std::fs::read_to_string(&public).unwrap();
        assert_eq!(derived.split(' ').nth(1), written.split(' ').nth(1), "{name}");
        assert!(written.trim_end().ends_with("made by a test"));
        // And it agrees about the fingerprint.
        let (_, listed) = keygen(&["-l", "-f", public.to_str().unwrap()]);
        assert!(listed.contains(&keys::fingerprint(&key)), "{name}: {listed}");
        if !pass.is_empty() {
            assert!(!keygen(&["-y", "-P", "wrong", "-f", private.to_str().unwrap()]).0, "{name} opened with a wrong passphrase");
        }
    }
}

#[test]
fn never_overwrites_and_never_escapes_the_folder() {
    let d = tempfile::tempdir().unwrap();
    std::fs::write(d.path().join("mine"), "precious").unwrap();
    std::fs::write(d.path().join("other.pub"), "precious").unwrap();
    for name in ["mine", "other", "../out", "config"] {
        assert!(keys::generate(&spec(name, NewKeyType::Ed25519, 0, ""), d.path()).is_err(), "{name}");
    }
    assert_eq!(std::fs::read_to_string(d.path().join("mine")).unwrap(), "precious");
    assert_eq!(std::fs::read_to_string(d.path().join("other.pub")).unwrap(), "precious");
    assert!(!d.path().join("other").exists());
}

fn make(dir: &Path, name: &str, extra: &[&str]) -> PathBuf {
    let p = dir.join(name);
    let mut a = vec!["-q", "-f", p.to_str().unwrap()];
    a.extend(extra);
    assert!(keygen(&a).0);
    p
}

#[test]
fn discovery_pairs_and_problems() {
    let d = tempfile::tempdir().unwrap();
    let dir = d.path();
    make(dir, "good", &["-t", "ed25519", "-N", ""]);
    let locked = make(dir, "locked", &["-t", "ed25519", "-N", "secret pw"]);
    let lonely = make(dir, "lonely", &["-t", "ed25519", "-N", ""]);
    std::fs::remove_file(dir.join("lonely.pub")).unwrap();
    let orphan = make(dir, "orphan", &["-t", "ed25519", "-N", ""]);
    std::fs::remove_file(&orphan).unwrap();
    let pem = make(dir, "aws.pem", &["-t", "rsa", "-b", "2048", "-m", "PEM", "-N", ""]);
    make(dir, "pem_locked", &["-t", "rsa", "-b", "2048", "-m", "PEM", "-N", "secret pw"]);
    let swapped = make(dir, "swapped", &["-t", "ed25519", "-N", ""]);
    std::fs::copy(dir.join("good.pub"), dir.join("swapped.pub")).unwrap();
    std::fs::create_dir(dir.join("sub")).unwrap();
    make(&dir.join("sub"), "nested", &["-t", "ecdsa", "-N", ""]);
    std::fs::write(dir.join("config"), "Host x\n").unwrap();
    std::fs::write(dir.join("known_hosts"), "").unwrap();
    std::fs::write(dir.join("notes.txt"), "not a key").unwrap();
    open_up(&pem);

    let mut records: Vec<KeyRecord> = vec![];
    assert!(keys::reconcile(&mut records, dir, &[]));
    let mut names: Vec<_> = records.iter().map(|r| r.name.clone()).collect();
    names.sort();
    assert_eq!(names, ["aws.pem", "good", "locked", "lonely", "nested", "orphan", "pem_locked", "swapped"]);
    let view = |n: &str| keys::view(records.iter().find(|r| r.name == n).unwrap(), &Default::default());

    let g = view("good");
    assert!(g.has_private && g.has_public && !g.encrypted && !g.too_open && !g.mismatched);
    let l = view("locked");
    assert!(l.encrypted && l.fingerprint.is_some());
    assert!(!view("lonely").has_public && view("lonely").fingerprint.is_some());
    assert!(!view("orphan").has_private && view("orphan").has_public);
    assert!(view("aws.pem").too_open && view("aws.pem").format.as_deref() == Some("PEM") && view("aws.pem").bits == Some(2048));
    patchbay_core::files::set_mode(&pem, 0o600).unwrap();
    assert!(!view("aws.pem").too_open, "and that can be put right");
    assert!(view("pem_locked").encrypted && view("pem_locked").fingerprint.is_some());
    assert!(view("swapped").mismatched);
    // Colours are spread out before any is reused.
    let mut cords: Vec<u8> = records.iter().map(|r| r.cord).collect();
    cords.sort();
    assert_eq!(cords, (0..8).collect::<Vec<_>>());

    // Nothing changes on a second look, and a renamed file keeps its record.
    assert!(!keys::reconcile(&mut records, dir, &[]));
    let id = records.iter().find(|r| r.name == "locked").unwrap().id.clone();
    std::fs::rename(&locked, dir.join("renamed")).unwrap();
    std::fs::rename(dir.join("locked.pub"), dir.join("renamed.pub")).unwrap();
    assert!(keys::reconcile(&mut records, dir, &[]));
    assert_eq!(records.len(), 8);
    assert!(records.iter().find(|r| r.id == id).unwrap().private_path.as_ref().unwrap().ends_with("renamed"));

    // A missing .pub can be made again, and matches what ssh-keygen says.
    let made = keys::create_public_file(&lonely, None).ok().unwrap();
    let (_, derived) = keygen(&["-y", "-f", lonely.to_str().unwrap()]);
    assert_eq!(std::fs::read_to_string(made).unwrap().split(' ').nth(1), derived.split(' ').nth(1));
    // The public key that is shared is the one that matches the private key, not a stray file.
    let r = records.iter().find(|r| r.name == "swapped").unwrap();
    let (_, derived) = keygen(&["-y", "-f", swapped.to_str().unwrap()]);
    let line = keys::public_line(&keys::public_key(r).ok().unwrap()).unwrap();
    assert_eq!(line.split(' ').nth(1), derived.split(' ').nth(1));
}

#[test]
fn views_and_blocks_never_contain_private_material() {
    let d = tempfile::tempdir().unwrap();
    let p = make(d.path(), "k", &["-t", "ed25519", "-N", ""]);
    let body = std::fs::read_to_string(&p).unwrap();
    let secret_line = body.lines().nth(3).unwrap();
    let mut records = vec![];
    keys::reconcile(&mut records, d.path(), &[]);
    records[0].description = "evil\nssh-rsa AAAA injected".into();
    let json = serde_json::to_string(&keys::view(&records[0], &Default::default())).unwrap();
    let block = keys::public_block(&records[0], &keys::public_key(&records[0]).ok().unwrap()).unwrap();
    for text in [&json, &block] {
        assert!(!text.contains("PRIVATE") && !text.contains(secret_line));
    }
    // A description cannot smuggle an extra key line into the block.
    assert_eq!(block.lines().filter(|l| !l.starts_with('#')).count(), 1);
}

#[test]
fn importing_copies_and_leaves_the_original() {
    let (from, to) = (tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap());
    let p = make(from.path(), "k.pem", &["-t", "rsa", "-b", "2048", "-m", "PEM", "-N", ""]);
    let before = std::fs::read(&p).unwrap();
    let c = keys::inspect_import(&p, &[], to.path()).unwrap();
    assert!(c.is_private && !c.encrypted && c.algorithm.as_deref() == Some("RSA"));
    let (private, public) = keys::copy_into(&p, "aws", to.path()).unwrap();
    assert_eq!(std::fs::read(&p).unwrap(), before);
    assert_eq!(std::fs::read(private.as_ref().unwrap()).unwrap(), before);
    assert_eq!(mode(private.as_ref().unwrap()), 0o600);
    assert!(public.unwrap().ends_with("aws.pub"));
    assert!(keys::copy_into(&p, "aws", to.path()).is_err(), "must not overwrite");
    std::fs::write(from.path().join("x"), "hello").unwrap();
    assert!(keys::inspect_import(&from.path().join("x"), &[], to.path()).is_err());
}
