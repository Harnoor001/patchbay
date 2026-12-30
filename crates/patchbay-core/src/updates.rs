//! New versions: finding out about them, and putting one in place when the user presses
//! "Update now". Nothing here happens by itself.
//!
//! One check makes the second part safe: the downloaded app must meet the running app's own
//! code signing requirement, so it was signed with the same key. The address, the checksum and
//! the contents of the zip are looked at too, but those mostly catch mistakes. Whatever fails,
//! the installed app stays as it was.
//!
//! Putting it in place is for the Mac app. On Windows the user is sent to the release instead.

use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

use serde::Serialize;
use sha2::{Digest, Sha256};

use crate::error::{AppError, Code, Result};
use crate::files;
use crate::model::new_id;

/// GitHub answers this with a redirect to the newest release. Unlike its API, it has no limit
/// that a whole campus shares.
pub const LATEST: &str = "https://github.com/ips610/patchbay/releases/latest";
const RELEASES: &str = "https://github.com/ips610/patchbay/releases";
const APP: &str = "Patchbay.app";
const APP_ID: &str = "app.patchbay.desktop";

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Release {
    pub version: String,
    pub url: String,
}

fn numbers(version: &str) -> Option<[u32; 3]> {
    let mut n = version.split('.').map(|p| p.bytes().all(|b| b.is_ascii_digit()).then(|| p.parse().ok())?);
    let all = [n.next()??, n.next()??, n.next()??];
    n.next().is_none().then_some(all)
}

/// Reads where `LATEST` leads. None means there is nothing newer than `current`.
pub fn newer(leads_to: &str, current: &str) -> Result<Option<Release>> {
    let url = leads_to.trim();
    if url == RELEASES {
        return Ok(None); // No release has been published.
    }
    let version = url.strip_prefix(RELEASES).and_then(|r| r.strip_prefix("/tag/v"));
    let there = version.and_then(numbers).ok_or_else(|| AppError::new(Code::Internal, "GitHub did not say which version is the newest.").hint("Try again later."))?;
    Ok((Some(there) > numbers(current)).then(|| Release { version: version.unwrap_or_default().into(), url: url.into() }))
}

/// What an update needs to know, and the parts of it that belong to the app.
pub struct Update<'a> {
    pub version: &'a str,
    pub running: &'a str,
    pub installed: &'a Path,
    /// The running app's designated requirement, as codesign writes it.
    pub requirement: &'a str,
    pub apple_silicon: bool,
    /// Gets a file from an address.
    pub fetch: &'a dyn Fn(&str, &Path) -> Result<()>,
    /// Puts the replaced app in the Trash.
    pub trash: &'a dyn Fn(&Path) -> bool,
}

fn stop(why: &str) -> AppError {
    AppError::new(Code::NotAllowed, format!("{why}, so it was not installed.")).hint("Patchbay is as it was.")
}

fn output(tool: &str, args: &[&str], path: &Path) -> Option<String> {
    let o = Command::new(tool).args(args).arg(path).stdin(Stdio::null()).stderr(Stdio::null()).output().ok()?;
    o.status.success().then(|| String::from_utf8_lossy(&o.stdout).into_owned())
}

/// The requirement a newer version has to meet. None for a copy without a certificate, which
/// has nothing to hold a download to, and for one that cannot be replaced where it is.
pub fn own_requirement(app: &Path) -> Option<String> {
    let there = app.parent()?;
    let fixed = app.extension().is_some_and(|e| e == "app") && !app.components().any(|c| c.as_os_str() == "AppTranslocation");
    let writable = Command::new("/bin/test").arg("-w").arg(there).status().is_ok_and(|s| s.success());
    if !fixed || !writable {
        return None;
    }
    let o = Command::new("/usr/bin/codesign").args(["-d", "-r-", "-vv"]).arg(app).stdin(Stdio::null()).output().ok()?;
    let (told, about) = (String::from_utf8_lossy(&o.stdout), String::from_utf8_lossy(&o.stderr));
    let certified = about.lines().any(|l| l.starts_with("Authority=")) && !about.lines().any(|l| l == "Signature=adhoc");
    let requirement = told.lines().find_map(|l| l.strip_prefix("designated => "))?;
    (o.status.success() && certified).then(|| requirement.to_string())
}

/// The sum listed for a file, in the form `shasum` writes.
fn listed<'a>(sums: &'a str, file: &str) -> Option<&'a str> {
    sums.lines().filter_map(|l| l.split_once("  ")).find(|(sum, name)| *name == file && sum.len() == 64).map(|(sum, _)| sum)
}

/// Everything in the zip belongs to the app and is a plain file or folder. A link could lead
/// what follows it anywhere.
fn holds_only_the_app(zip: &Path) -> bool {
    let (Some(names), Some(long)) = (output("/usr/bin/zipinfo", &["-1"], zip), output("/usr/bin/zipinfo", &["-s"], zip)) else { return false };
    let inside = |n: &str| n.strip_prefix(APP).is_some_and(|r| r.starts_with('/')) && !n.split('/').any(|p| p == ".." || p == ".") && !n.contains('\\');
    let kinds = long.lines().filter(|l| l.contains(APP) && !l.starts_with("Archive")).all(|l| l.starts_with(['-', 'd']));
    !names.trim().is_empty() && names.lines().all(inside) && kinds
}

/// Replaces the installed app with a newer release.
pub fn install(u: &Update) -> Result<()> {
    // Numbers and dots only, so nothing else can get into the address.
    if numbers(u.version).is_none() || numbers(u.version) <= numbers(u.running) {
        return Err(stop("That is not a newer version"));
    }
    let io = |e: std::io::Error| AppError::io("update Patchbay", &e).hint("Patchbay is as it was.");
    // Beside the app, so putting it in place is a single rename.
    let work = u.installed.parent().ok_or_else(|| stop("The app has no folder"))?.join(format!(".patchbay-update-{}", new_id()));
    files::create_private_dir(&work).map_err(io)?;
    let old = work.join("old");
    let done = (|| {
        let file = if u.apple_silicon { "patchbay-apple-silicon.zip" } else { "patchbay-intel.zip" };
        let (zip, sums, new) = (work.join("new.zip"), work.join("sums"), work.join("new"));
        let from = |f: &str| format!("{RELEASES}/download/v{}/{f}", u.version);
        (u.fetch)(&from("SHA256SUMS"), &sums)?;
        (u.fetch)(&from(file), &zip)?;
        let sum: String = Sha256::digest(fs::read(&zip).map_err(io)?).iter().map(|b| format!("{b:02x}")).collect();
        if listed(&String::from_utf8_lossy(&fs::read(&sums).map_err(io)?), file) != Some(&sum) {
            return Err(stop("The download does not match its checksum"));
        }
        if !holds_only_the_app(&zip) {
            return Err(stop("The download is not shaped like a release"));
        }
        let unpacked = Command::new("/usr/bin/ditto").args(["-x", "-k"]).arg(&zip).arg(&new).stdin(Stdio::null()).stderr(Stdio::null()).status();
        let app = new.join(APP);
        if !unpacked.is_ok_and(|s| s.success()) || !app.is_dir() {
            return Err(stop("The download could not be unpacked"));
        }
        // THE check.
        let same_key = Command::new("/usr/bin/codesign").args(["--verify", "--strict", "--deep", "--all-architectures", "-R"]).arg(format!("={}", u.requirement)).arg(&app).stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null()).status();
        if !same_key.is_ok_and(|s| s.success()) {
            return Err(stop("The download is not signed with the same key as this Patchbay"));
        }
        let fact = |key: &str| output("/usr/bin/plutil", &["-extract", key, "raw", "-o", "-"], &app.join("Contents/Info.plist")).map(|s| s.trim().to_string());
        if fact("CFBundleIdentifier").as_deref() != Some(APP_ID) || fact("CFBundleShortVersionString").as_deref() != Some(u.version) {
            return Err(stop("The download is another app or another version"));
        }
        // Who may change the files is not part of what is signed.
        own(&app).map_err(io)?;
        fs::create_dir(&old).map_err(io)?;
        let aside = old.join(u.installed.file_name().unwrap_or(APP.as_ref()));
        fs::rename(u.installed, &aside).map_err(io)?;
        if let Err(e) = fs::rename(&app, u.installed) {
            return Err(match fs::rename(&aside, u.installed) {
                Ok(()) => io(e),
                Err(_) => AppError::new(Code::Io, "The new version could not be put in place.").hint(format!("Your Patchbay is now at {}. Move it back to where it was.", aside.display())),
            });
        }
        (u.trash)(&aside);
        for f in [&zip, &sums] {
            let _ = fs::remove_file(f);
        }
        Ok(())
    })();
    // The old app is never deleted here. If it is still in its folder, both stay.
    let _ = fs::remove_dir(&old);
    if !old.exists() {
        let _ = fs::remove_dir_all(&work);
    }
    done
}

/// Only the owner may change anything in the app.
fn own(path: &Path) -> std::io::Result<()> {
    let m = fs::symlink_metadata(path)?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(path, fs::Permissions::from_mode(m.permissions().mode() & 0o755))?;
    }
    if m.is_dir() {
        for f in fs::read_dir(path)? {
            own(&f?.path())?;
        }
    }
    Ok(())
}

/// The app that a program inside it belongs to.
pub fn bundle_of(program: &Path) -> Option<PathBuf> {
    program.ancestors().find(|p| p.extension().is_some_and(|e| e == "app")).map(Path::to_path_buf)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_newer_versions_count() {
        let tag = |v: &str| format!("{RELEASES}/tag/v{v}");
        let found = newer(&tag("0.10.0"), "0.9.3").unwrap().unwrap();
        assert_eq!((found.version.as_str(), found.url), ("0.10.0", tag("0.10.0")));
        assert_eq!(newer(&tag("0.10.0"), "0.10.0").unwrap(), None);
        assert_eq!(newer(&tag("0.10.0"), "1.0.0").unwrap(), None);
        assert_eq!(newer(RELEASES, "0.1.0").unwrap(), None);
        for bad in ["", "<html>", "https://example.com/releases/tag/v9.0.0", &tag("9"), &tag("9.0.0/../x"), &tag("+9.0.0"), &tag("9.0.0.1")] {
            assert!(newer(bad, "0.1.0").is_err(), "{bad}");
        }
    }

    #[cfg(target_os = "macos")]
    mod install {
        use super::*;

        /// Makes an app with an ad-hoc signature, whose requirement is stated by the test.
        fn app(at: &Path, id: &str, version: &str) {
            fs::create_dir_all(at.join("Contents/MacOS")).unwrap();
            fs::copy("/usr/bin/true", at.join("Contents/MacOS/patchbay")).unwrap();
            fs::write(at.join("Contents/Info.plist"), format!(r#"<?xml version="1.0"?><plist version="1.0"><dict><key>CFBundleIdentifier</key><string>{id}</string><key>CFBundleShortVersionString</key><string>{version}</string><key>CFBundleExecutable</key><string>patchbay</string><key>CFBundlePackageType</key><string>APPL</string></dict></plist>"#)).unwrap();
            assert!(Command::new("/usr/bin/codesign").args(["--force", "--sign", "-"]).arg(at).stderr(Stdio::null()).status().unwrap().success());
        }

        struct Try {
            id: &'static str,
            says: &'static str,
            requirement: &'static str,
            spoil: fn(&Path),
            sums: fn(String) -> String,
        }
        const GOOD: Try = Try { id: APP_ID, says: "0.3.0", requirement: r#"identifier "app.patchbay.desktop""#, spoil: |_| (), sums: |s| s };

        /// Runs an update in a folder of its own. Says what happened, and the version afterwards.
        fn attempt(t: Try, version: &str) -> (Result<()>, String, Vec<String>) {
            let d = tempfile::tempdir().unwrap();
            let (apps, there) = (d.path().join("Applications"), d.path().join("release"));
            let installed = apps.join(APP);
            app(&installed, APP_ID, "0.2.0");
            app(&there.join(APP), t.id, t.says);
            (t.spoil)(&there.join(APP));
            let zip = d.path().join("made.zip");
            assert!(Command::new("/usr/bin/ditto").args(["-c", "-k", "--norsrc", "--keepParent"]).arg(there.join(APP)).arg(&zip).status().unwrap().success());
            let bytes = fs::read(&zip).unwrap();
            let sum: String = Sha256::digest(&bytes).iter().map(|b| format!("{b:02x}")).collect();
            let bin = d.path().join("Trash");
            let result = super::super::install(&Update {
                version,
                running: "0.2.0",
                installed: &installed,
                requirement: t.requirement,
                apple_silicon: true,
                fetch: &|url, to| {
                    assert!(url.starts_with("https://github.com/ips610/patchbay/releases/download/v0.3.0/"), "{url}");
                    let body = if url.ends_with("SHA256SUMS") { (t.sums)(format!("{sum}  patchbay-apple-silicon.zip\n")).into_bytes() } else { bytes.clone() };
                    fs::write(to, body).map_err(|e| AppError::io("save", &e))
                },
                trash: &|old| fs::rename(old, &bin).is_ok(),
            });
            let now = output("/usr/bin/plutil", &["-extract", "CFBundleShortVersionString", "raw", "-o", "-"], &installed.join("Contents/Info.plist")).unwrap();
            assert_eq!(bin.exists(), result.is_ok(), "the old app is in the Trash exactly when it was replaced");
            (result, now.trim().into(), fs::read_dir(&apps).unwrap().map(|f| f.unwrap().file_name().into_string().unwrap()).collect())
        }

        #[test]
        fn a_good_release_takes_its_place() {
            let (r, now, left) = attempt(GOOD, "0.3.0");
            r.unwrap();
            assert_eq!((now.as_str(), left), ("0.3.0", vec![APP.to_string()]));
        }

        #[test]
        fn anything_wrong_leaves_the_installed_app_alone() {
            let other_key = r#"identifier "app.patchbay.desktop" and certificate leaf = H"b2eed0cabbaa6331d602525a521f30cc33ec2d35""#;
            let cases: [(&str, Try, &str); 7] = [
                ("same key", Try { requirement: other_key, ..GOOD }, "0.3.0"),
                ("same key", Try { spoil: |a| fs::write(a.join("Contents/MacOS/patchbay"), "changed").unwrap(), ..GOOD }, "0.3.0"),
                ("checksum", Try { sums: |s| s.replace(|c: char| c.is_ascii_digit(), "0"), ..GOOD }, "0.3.0"),
                ("shaped", Try { spoil: |a| std::os::unix::fs::symlink("/tmp", a.join("Contents/out")).unwrap(), ..GOOD }, "0.3.0"),
                ("another version", Try { says: "0.2.9", ..GOOD }, "0.3.0"),
                ("newer", GOOD, "0.2.0"),
                ("newer", GOOD, "../../x"),
            ];
            for (why, t, version) in cases {
                let (r, now, left) = attempt(t, version);
                let e = r.unwrap_err();
                assert!(e.message.contains(why), "{why}: {e:?}");
                assert_eq!((now.as_str(), left), ("0.2.0", vec![APP.to_string()]), "{why}");
            }
        }

        #[test]
        fn a_copy_without_a_certificate_is_not_updated() {
            let d = tempfile::tempdir().unwrap();
            app(&d.path().join(APP), APP_ID, "0.2.0");
            assert_eq!(own_requirement(&d.path().join(APP)), None);
            assert_eq!(bundle_of(Path::new("/Applications/Patchbay.app/Contents/MacOS/patchbay")), Some("/Applications/Patchbay.app".into()));
            assert_eq!(bundle_of(Path::new("/x/target/debug/patchbay")), None);
        }
    }
}
