use tauri::menu::{AboutMetadata, Menu, MenuBuilder, MenuItem, SubmenuBuilder};
use tauri::{AppHandle, Emitter};

pub fn build(app: &AppHandle) -> tauri::Result<Menu<tauri::Wry>> {
    let item = |id: &str, text: &str, keys: Option<&str>| MenuItem::with_id(app, id, text, true, keys);
    let about = AboutMetadata { name: Some("Patchbay".into()), version: Some(app.package_info().version.to_string()), ..Default::default() };
    MenuBuilder::new(app)
        .item(
            &SubmenuBuilder::new(app, "Patchbay")
                .about(Some(about))
                .separator()
                .item(&item("settings", "Settings\u{2026}", Some("Cmd+,"))?)
                .separator()
                .services()
                .separator()
                .hide()
                .hide_others()
                .show_all()
                .separator()
                // Not the system's own item: open sessions deserve a question first.
                .item(&item("quit", "Quit Patchbay", Some("Cmd+Q"))?)
                .build()?,
        )
        .item(
            &SubmenuBuilder::new(app, "File")
                .item(&item("new-host", "New Host\u{2026}", Some("Cmd+N"))?)
                .item(&item("new-key", "Generate Key\u{2026}", Some("Cmd+Shift+N"))?)
                .separator()
                .item(&item("palette", "Find or Connect\u{2026}", Some("Cmd+K"))?)
                .item(&item("local", "New Terminal on This Mac", Some("Cmd+Shift+T"))?)
                .separator()
                .item(&item("close-tab", "Close", Some("Cmd+W"))?)
                .build()?,
        )
        .item(&SubmenuBuilder::new(app, "Edit").undo().redo().separator().cut().copy().paste().select_all().separator().item(&item("find", "Find\u{2026}", Some("Cmd+F"))?).build()?)
        .item(
            &SubmenuBuilder::new(app, "View")
                .item(&item("overview", "Overview", None)?)
                .item(&item("hosts", "Hosts", None)?)
                .item(&item("keys", "SSH Keys", None)?)
                .item(&item("ports", "Ports", None)?)
                .item(&item("commands", "Commands", None)?)
                .item(&item("sessions", "Active Sessions", None)?)
                .separator()
                .item(&item("sidebar", "Show or Hide Sidebar", Some("Cmd+B"))?)
                .separator()
                .item(&item("zoom-in", "Bigger Terminal Text", Some("Cmd+="))?)
                .item(&item("zoom-out", "Smaller Terminal Text", Some("Cmd+-"))?)
                .item(&item("zoom-reset", "Default Terminal Text", Some("Cmd+0"))?)
                .separator()
                .fullscreen()
                .build()?,
        )
        .item(
            &SubmenuBuilder::new(app, "Session")
                .item(&item("reconnect", "Reconnect", Some("Cmd+R"))?)
                .item(&item("disconnect", "Disconnect", None)?)
                .separator()
                .item(&item("split-right", "Split Right", Some("Cmd+D"))?)
                .item(&item("split-down", "Split Down", Some("Cmd+Shift+D"))?)
                .item(&item("next-pane", "Next Pane", Some("Cmd+]"))?)
                .item(&item("previous-pane", "Previous Pane", Some("Cmd+["))?)
                .item(&item("type-in-all", "Type in All Panes", Some("Cmd+Alt+I"))?)
                .separator()
                .item(&item("files", "Files", Some("Cmd+Shift+F"))?)
                .item(&item("server", "Server Status", Some("Cmd+Shift+I"))?)
                .separator()
                .item(&item("next-tab", "Next Session", Some("Cmd+Shift+]"))?)
                .item(&item("previous-tab", "Previous Session", Some("Cmd+Shift+["))?)
                .build()?,
        )
        .item(&SubmenuBuilder::new(app, "Window").minimize().maximize().separator().bring_all_to_front().build()?)
        .build()
}

pub fn chosen(app: &AppHandle, id: &str) {
    if id == "quit" {
        crate::ask_to_quit(app);
    } else {
        let _ = app.emit("menu", id);
    }
}
