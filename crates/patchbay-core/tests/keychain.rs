//! Uses the real login keychain, under a service name of its own, and cleans up after itself.
//! Run with: cargo test -p patchbay-core --test keychain -- --ignored

use patchbay_core::secrets::{Keychain, SecretStore};

#[test]
#[ignore = "writes to the real keychain"]
fn saves_replaces_reads_and_forgets() {
    let k = Keychain { service: format!("Patchbay test {}", std::process::id()) };
    let read = |k: &Keychain| k.get("account").unwrap().map(|s| s.to_string());
    assert_eq!(read(&k), None);
    k.set("account", "p\u{e4}ss 'w\u{f6}rd' \"1\"").unwrap();
    assert_eq!(read(&k).as_deref(), Some("p\u{e4}ss 'w\u{f6}rd' \"1\""));
    k.set("account", "second").unwrap();
    assert_eq!(read(&k).as_deref(), Some("second"));
    k.delete("account").unwrap();
    assert_eq!(read(&k), None);
    k.delete("account").unwrap(); // Forgetting twice is fine.
}
