//! Bridge to the app-local Kotlin plugin that performs ACTION_OPEN_DOCUMENT
//! selection and chunked copying into a Rust-preallocated staging directory.

use reader_model::{ErrorCode, PickedDocument, ReaderError, ReaderResult};
use serde::Serialize;
use tauri::plugin::{Builder, PluginHandle, TauriPlugin};
use tauri::{AppHandle, Manager, Runtime};

#[cfg(target_os = "android")]
pub struct DocumentAccess<R: Runtime>(PluginHandle<R>);

pub fn init<R: Runtime>() -> TauriPlugin<R> {
    Builder::new("document-access")
        .setup(|app, api| {
            #[cfg(target_os = "android")]
            {
                let handle =
                    api.register_android_plugin("com.shiye.reader", "DocumentAccessPlugin")?;
                app.manage(DocumentAccess(handle));
            }
            #[cfg(not(target_os = "android"))]
            {
                let _ = (app, api);
            }
            Ok(())
        })
        .build()
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct PickArgs {
    job_id: String,
    target_dir: String,
    max_bytes: u64,
    mode: String,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct CancelArgs {
    job_id: String,
}

fn picker_error(error: impl std::fmt::Display) -> ReaderError {
    ReaderError::new(ErrorCode::SourceUnavailable, "picker")
        .with_action("retry")
        .with_detail(error.to_string())
}

/// Opens the system document picker and waits for the native plugin to finish
/// copying one file. Must be called from a worker thread (Tauri async commands
/// or our background import task), never the UI/main thread.
pub fn pick_document<R: Runtime>(
    app: &AppHandle<R>,
    job_id: String,
    target_dir: std::path::PathBuf,
    max_bytes: u64,
    mode: &str,
) -> ReaderResult<PickedDocument> {
    #[cfg(target_os = "android")]
    {
        let access = app.state::<DocumentAccess<R>>();
        let args = PickArgs {
            job_id,
            target_dir: target_dir.to_string_lossy().to_string(),
            max_bytes,
            mode: mode.to_string(),
        };
        access
            .0
            .run_mobile_plugin::<PickedDocument>("pickAndCopy", args)
            .map_err(picker_error)
    }
    #[cfg(not(target_os = "android"))]
    {
        let _ = (app, job_id, target_dir, max_bytes, mode);
        Err(picker_error("系统文档选择器仅在 Android 构建中可用"))
    }
}

/// Requests cancellation of an in-flight native picker/copy. Idempotent.
pub fn cancel_copy<R: Runtime>(app: &AppHandle<R>, job_id: &str) {
    #[cfg(target_os = "android")]
    {
        let access = app.state::<DocumentAccess<R>>();
        let _ = access.0.run_mobile_plugin::<serde_json::Value>(
            "cancelCopy",
            CancelArgs {
                job_id: job_id.to_string(),
            },
        );
    }
    #[cfg(not(target_os = "android"))]
    {
        let _ = (app, job_id);
    }
}
