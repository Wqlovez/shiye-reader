const COMMANDS: &[&str] = &[
    "start_import",
    "get_import",
    "cancel_import",
    "preview_text",
    "confirm_text",
    "redecode_book",
    "list_books",
    "get_cover",
    "open_book",
    "confirm_open",
    "get_toc",
    "resolve_target",
    "get_chunk",
    "get_image",
    "bind_image",
    "save_position",
    "close_book",
    "get_settings",
    "save_settings",
    "remove_book",
];

fn main() {
    tauri_build::try_build(
        tauri_build::Attributes::new()
            .app_manifest(tauri_build::AppManifest::new().commands(COMMANDS)),
    )
    .expect("failed to run tauri-build");
}
