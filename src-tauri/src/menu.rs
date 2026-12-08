//! The native menu bar.
//!
//! Every shortcut lives here, so macOS shows it in the menus and it works
//! regardless of focus. Custom items are forwarded to the UI as a `menu`
//! event carrying the item id. "Open Recent" is rebuilt whenever the UI
//! reports a new recents list.

use tauri::menu::{Menu, MenuBuilder, MenuItemBuilder, Submenu, SubmenuBuilder};
use tauri::{AppHandle, Emitter, Manager, Runtime};

use crate::commands::AppState;

fn item<R: Runtime>(
    app: &AppHandle<R>,
    id: &str,
    text: &str,
    keys: Option<&str>,
) -> tauri::Result<tauri::menu::MenuItem<R>> {
    let mut b = MenuItemBuilder::with_id(id, text);
    if let Some(k) = keys {
        b = b.accelerator(k);
    }
    b.build(app)
}

fn recent_submenu<R: Runtime>(app: &AppHandle<R>, recent: &[String]) -> tauri::Result<Submenu<R>> {
    let mut sub = SubmenuBuilder::new(app, "Open Recent");
    if recent.is_empty() {
        sub = sub.item(
            &MenuItemBuilder::new("No Recent Files")
                .enabled(false)
                .build(app)?,
        );
    }
    for (i, path) in recent.iter().enumerate() {
        let name = std::path::Path::new(path)
            .file_name()
            .map_or(path.clone(), |n| n.to_string_lossy().into_owned());
        sub = sub.item(&MenuItemBuilder::with_id(format!("recent:{i}"), name).build(app)?);
    }
    sub.build()
}

pub fn build<R: Runtime>(app: &AppHandle<R>, recent: &[String]) -> tauri::Result<Menu<R>> {
    let app_menu = SubmenuBuilder::new(app, "Gordian")
        .about(None)
        .separator()
        .services()
        .separator()
        .hide()
        .hide_others()
        .show_all()
        .separator()
        .quit()
        .build()?;
    let file = SubmenuBuilder::new(app, "File")
        .item(&item(app, "open", "Open…", Some("CmdOrCtrl+O"))?)
        .item(&recent_submenu(app, recent)?)
        .item(&item(
            app,
            "paste-open",
            "Open from Clipboard",
            Some("CmdOrCtrl+Shift+V"),
        )?)
        .item(&item(
            app,
            "url-open",
            "Open URL…",
            Some("CmdOrCtrl+Shift+O"),
        )?)
        .separator()
        .item(&item(
            app,
            "export",
            "Export Selection…",
            Some("CmdOrCtrl+Shift+S"),
        )?)
        .separator()
        .item(&item(app, "close-tab", "Close Tab", Some("CmdOrCtrl+W"))?)
        .build()?;
    // The predefined items make copy/paste work inside text fields; copying
    // with nothing selected copies the selected node instead (see App.svelte).
    let edit = SubmenuBuilder::new(app, "Edit")
        .undo()
        .redo()
        .separator()
        .cut()
        .copy()
        .paste()
        .select_all()
        .separator()
        .item(&item(
            app,
            "copy-path",
            "Copy Path",
            Some("CmdOrCtrl+Shift+C"),
        )?)
        .separator()
        .item(&item(app, "find", "Find…", Some("CmdOrCtrl+F"))?)
        .item(&item(app, "find-next", "Find Next", Some("CmdOrCtrl+G"))?)
        .item(&item(
            app,
            "find-prev",
            "Find Previous",
            Some("CmdOrCtrl+Shift+G"),
        )?)
        .build()?;
    let view = SubmenuBuilder::new(app, "View")
        .item(&item(
            app,
            "palette",
            "Command Palette…",
            Some("CmdOrCtrl+K"),
        )?)
        .item(&item(app, "goto", "Go to Path…", Some("CmdOrCtrl+L"))?)
        .separator()
        .item(&item(
            app,
            "expand",
            "Expand All Below",
            Some("CmdOrCtrl+E"),
        )?)
        .item(&item(
            app,
            "collapse",
            "Collapse All",
            Some("CmdOrCtrl+Shift+E"),
        )?)
        .separator()
        .item(&item(app, "table", "Table View", Some("CmdOrCtrl+T"))?)
        .item(&item(
            app,
            "inspector",
            "Toggle Inspector",
            Some("CmdOrCtrl+I"),
        )?)
        .item(&item(app, "theme", "Toggle Light/Dark", None)?)
        .item(&item(
            app,
            "auto-reload",
            "Toggle Auto-Reload Changed Files",
            None,
        )?)
        .separator()
        .fullscreen()
        .build()?;
    let go = SubmenuBuilder::new(app, "Go")
        .item(&item(app, "back", "Back", Some("CmdOrCtrl+["))?)
        .item(&item(app, "forward", "Forward", Some("CmdOrCtrl+]"))?)
        .separator()
        .item(&item(
            app,
            "next-tab",
            "Next Tab",
            Some("CmdOrCtrl+Shift+]"),
        )?)
        .item(&item(
            app,
            "prev-tab",
            "Previous Tab",
            Some("CmdOrCtrl+Shift+["),
        )?)
        .build()?;
    let window = SubmenuBuilder::new(app, "Window")
        .minimize()
        .maximize()
        .build()?;
    MenuBuilder::new(app)
        .items(&[&app_menu, &file, &edit, &view, &go, &window])
        .build()
}

pub fn on_event<R: Runtime>(app: &AppHandle<R>, id: &str) {
    if let Some(i) = id
        .strip_prefix("recent:")
        .and_then(|i| i.parse::<usize>().ok())
    {
        let state = app.state::<AppState>();
        if let Some(path) = state.recent_path(i) {
            state.push_pending([path]);
            let _ = app.emit("open-paths-available", ());
        }
        return;
    }
    let _ = app.emit("menu", id);
}
