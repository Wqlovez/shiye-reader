mod commands;
mod document_access;

use reader_core::Core;
use std::sync::Arc;
use tauri::Manager;

#[cfg_attr(mobile, tauri::mobile_entry_point)]
pub fn run() {
    tauri::Builder::default()
        .plugin(document_access::init())
        .setup(|app| {
            let data_dir = app.path().app_data_dir()?;
            std::fs::create_dir_all(&data_dir)?;
            let core = Core::open(data_dir.join("library"))?;
            app.manage(Arc::new(core));
            Ok(())
        })
        .invoke_handler(tauri::generate_handler![
            commands::start_import,
            commands::get_import,
            commands::cancel_import,
            commands::preview_text,
            commands::confirm_text,
            commands::redecode_book,
            commands::list_books,
            commands::get_cover,
            commands::open_book,
            commands::confirm_open,
            commands::get_toc,
            commands::resolve_target,
            commands::get_chunk,
            commands::get_image,
            commands::bind_image,
            commands::save_position,
            commands::close_book,
            commands::get_settings,
            commands::save_settings,
            commands::remove_book,
        ])
        .run(tauri::generate_context!())
        .expect("error while running 拾页");
}
