fn main() {
    // Listing the commands makes each one refuse callers that a capability does not allow.
    let commands = &["rpc", "open_session", "test_connection", "write_session", "quit"];
    tauri_build::try_build(tauri_build::Attributes::new().app_manifest(tauri_build::AppManifest::new().commands(commands))).expect("build the app shell");
}
