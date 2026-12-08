//! Gordian desktop app: window, plugins, and file-open plumbing.

mod commands;
#[cfg(feature = "devbridge")]
mod devbridge;
mod menu;

use commands::AppState;
use tauri::{Emitter, Manager};

pub fn run() {
    env_logger::Builder::from_env(env_logger::Env::default().default_filter_or("info")).init();

    // `gordian file.json` from a terminal. Flags (e.g. those macOS adds) are ignored.
    let initial: Vec<String> = std::env::args()
        .skip(1)
        .filter(|a| !a.starts_with('-'))
        .collect();

    let app = tauri::Builder::default()
        .plugin(tauri_plugin_dialog::init())
        .plugin(tauri_plugin_clipboard_manager::init())
        .manage(AppState::new(initial))
        .menu(|app| menu::build(app, &[]))
        .on_menu_event(|app, event| menu::on_event(app, event.id().as_ref()))
        .setup(|_app| {
            #[cfg(feature = "devbridge")]
            devbridge::start(_app.handle().clone());
            Ok(())
        })
        .invoke_handler(tauri::generate_handler![
            commands::open_file,
            commands::open_clipboard,
            commands::open_url,
            commands::file_state,
            commands::cancel_open,
            commands::close_doc,
            commands::take_pending_paths,
            commands::set_recent,
            commands::get_rows,
            commands::toggle,
            commands::expand_all,
            commands::collapse_all,
            commands::reveal,
            commands::parent_row,
            commands::find_path,
            commands::node_detail,
            commands::node_span,
            commands::copy_node,
            commands::copy_text,
            commands::export_node,
            commands::search_start,
            commands::search_cancel,
            commands::hit_views,
            commands::run_query,
            commands::table_info,
            commands::table_sort,
            commands::table_rows,
            commands::table_export,
        ])
        .build(tauri::generate_context!())
        .expect("failed to build the Gordian application");

    app.run(|handle, event| {
        // Finder "Open With" and double-clicking an associated file. This can
        // fire before the UI has loaded, so paths are queued and the UI drains
        // the queue both on startup and whenever it is notified.
        #[cfg(target_os = "macos")]
        if let tauri::RunEvent::Opened { urls } = &event {
            let paths: Vec<String> = urls
                .iter()
                .filter_map(|u| u.to_file_path().ok())
                .map(|p| p.to_string_lossy().into_owned())
                .collect();
            handle.state::<AppState>().push_pending(paths);
            let _ = handle.emit("open-paths-available", ());
        }
        let _ = (handle, event);
    });
}
