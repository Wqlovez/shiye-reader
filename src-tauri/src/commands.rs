use crate::document_access;
use reader_core::Core;
use reader_model::*;
use std::sync::Arc;
use tauri::{AppHandle, Manager, State};

async fn blocking<T, F>(task: F) -> ReaderResult<T>
where
    T: Send + 'static,
    F: FnOnce() -> ReaderResult<T> + Send + 'static,
{
    match tauri::async_runtime::spawn_blocking(task).await {
        Ok(result) => result,
        Err(error) => Err(ReaderError::internal("worker", error.to_string())),
    }
}

fn worker_error(error: impl std::fmt::Display) -> ReaderError {
    ReaderError::new(ErrorCode::SourceUnavailable, "picker")
        .with_action("retry")
        .with_detail(error.to_string())
}

#[tauri::command]
pub fn start_import(app: AppHandle, core: State<'_, Arc<Core>>) -> ReaderResult<ImportSnapshot> {
    let snapshot = core.create_import_job()?;
    let job_id = snapshot.job_id.clone();
    let core = core.inner().clone();
    tauri::async_runtime::spawn(async move {
        run_import_worker(app, core, job_id).await;
    });
    Ok(snapshot)
}

async fn run_import_worker(app: AppHandle, core: Arc<Core>, job_id: String) {
    let _ = core.mark_copying(&job_id);
    let staging = match core.staging_dir_for_job(&job_id) {
        Ok(dir) => dir,
        Err(error) => {
            let _ = core.fail_import_job(&job_id, error);
            return;
        }
    };
    let picked = match document_access::pick_document(
        &app,
        job_id.clone(),
        staging,
        BookFormat::Epub.max_source_bytes(),
        "book",
    ) {
        Ok(picked) => picked,
        Err(error) => {
            let _ = core.fail_import_job(&job_id, error);
            return;
        }
    };
    if let Err(error) = core.on_picked(&job_id, picked) {
        let _ = core.fail_import_job(&job_id, error);
        return;
    }
    let snapshot = core.get_import(&job_id).unwrap_or_else(|_| {
        // A job that vanished cannot be refreshed; the worker ends quietly.
        ImportSnapshot {
            job_id: job_id.clone(),
            event_no: 0,
            phase: ImportPhase::Failed,
            completed: 0,
            total: None,
            unit: "bytes".into(),
            book_id: None,
            error: None,
            format: None,
            encoding: None,
            encoding_candidates: Vec::new(),
            format_choices: Vec::new(),
            display_name: None,
            title: None,
            warnings: Vec::new(),
        }
    });
    if snapshot.phase == ImportPhase::Checking {
        let core_for_check = core.clone();
        let id = job_id.clone();
        let _ = tauri::async_runtime::spawn_blocking(move || {
            let _ = core_for_check.process_picked_import(&id);
        })
        .await;
    }
}

#[tauri::command]
pub fn get_import(core: State<'_, Arc<Core>>, job_id: String) -> ReaderResult<ImportSnapshot> {
    core.get_import(&job_id)
}

#[tauri::command]
pub fn cancel_import(
    app: AppHandle,
    core: State<'_, Arc<Core>>,
    job_id: String,
) -> ReaderResult<ImportSnapshot> {
    let snapshot = core.cancel_import(&job_id)?;
    if matches!(snapshot.phase, ImportPhase::Picking | ImportPhase::Copying) {
        document_access::cancel_copy(&app, &job_id);
    }
    Ok(snapshot)
}

#[tauri::command]
pub async fn preview_text(
    core: State<'_, Arc<Core>>,
    job_id: String,
    format: BookFormat,
    encoding: String,
) -> ReaderResult<TextPreview> {
    let core = core.inner().clone();
    blocking(move || core.preview_text_for_job(&job_id, format, &encoding)).await
}

#[tauri::command]
pub async fn confirm_text(
    core: State<'_, Arc<Core>>,
    job_id: String,
    format: BookFormat,
    encoding: String,
) -> ReaderResult<ImportSnapshot> {
    let core = core.inner().clone();
    let id = job_id.clone();
    let result = blocking(move || {
        core.confirm_text(&id, format, &encoding)?;
        core.get_import(&id)
    })
    .await;
    result
}

#[tauri::command]
pub async fn redecode_book(
    core: State<'_, Arc<Core>>,
    book_id: String,
) -> ReaderResult<ImportSnapshot> {
    let core = core.inner().clone();
    blocking(move || core.start_redecode_job(&book_id)).await
}

#[tauri::command]
pub fn list_books(
    core: State<'_, Arc<Core>>,
    query: Option<String>,
    cursor: Option<String>,
    limit: Option<u32>,
) -> ReaderResult<BooksPage> {
    core.list_books(query.as_deref(), cursor.as_deref(), limit)
}

#[tauri::command]
pub fn get_cover(
    core: State<'_, Arc<Core>>,
    book_id: String,
) -> ReaderResult<tauri::ipc::Response> {
    match core.get_cover(&book_id)? {
        Some(bytes) => Ok(tauri::ipc::Response::new(bytes)),
        None => Ok(tauri::ipc::Response::new(Vec::<u8>::new())),
    }
}

#[tauri::command]
pub async fn open_book(
    core: State<'_, Arc<Core>>,
    book_id: String,
) -> ReaderResult<OpenBookResponse> {
    let core = core.inner().clone();
    blocking(move || core.open_book(&book_id)).await
}

#[tauri::command]
pub fn confirm_open(core: State<'_, Arc<Core>>, session_id: String) -> ReaderResult<()> {
    core.confirm_open(&session_id)
}

#[tauri::command]
pub async fn get_toc(
    core: State<'_, Arc<Core>>,
    session_id: String,
    cursor: Option<String>,
    limit: Option<u32>,
) -> ReaderResult<TocPage> {
    let core = core.inner().clone();
    blocking(move || core.get_toc(&session_id, cursor.as_deref(), limit)).await
}

#[tauri::command]
pub async fn resolve_target(
    core: State<'_, Arc<Core>>,
    session_id: String,
    target_id: String,
) -> ReaderResult<ResolvedTarget> {
    let core = core.inner().clone();
    blocking(move || core.resolve_target(&session_id, &target_id)).await
}

#[tauri::command]
pub async fn get_chunk(
    core: State<'_, Arc<Core>>,
    session_id: String,
    chunk_no: u32,
) -> ReaderResult<Chunk> {
    let core = core.inner().clone();
    blocking(move || core.get_chunk(&session_id, chunk_no)).await
}

#[tauri::command]
pub async fn get_image(
    core: State<'_, Arc<Core>>,
    session_id: String,
    resource_id: String,
    size_class: String,
) -> ReaderResult<tauri::ipc::Response> {
    let core = core.inner().clone();
    let (bytes, _mime) =
        blocking(move || core.get_image(&session_id, &resource_id, &size_class)).await?;
    Ok(tauri::ipc::Response::new(bytes))
}

#[tauri::command]
pub async fn bind_image(
    app: AppHandle,
    core: State<'_, Arc<Core>>,
    session_id: String,
    resource_id: String,
) -> ReaderResult<Option<ImageBinding>> {
    let core = core.inner().clone();
    let image_job_id = uuid::Uuid::new_v4().to_string();
    let staging_dir = core.paths().staging_root().join(&image_job_id);
    let picked = match document_access::pick_document(
        &app,
        image_job_id.clone(),
        staging_dir.clone(),
        16 * 1024 * 1024,
        "image",
    ) {
        Ok(picked) => picked,
        Err(error) => {
            let _ = std::fs::remove_dir_all(&staging_dir);
            return Err(error);
        }
    };
    if picked.cancelled {
        let _ = std::fs::remove_dir_all(&staging_dir);
        return Ok(None);
    }
    let staged_file = staging_dir.join("source");
    let result = blocking(move || core.bind_image(&session_id, &resource_id, &staged_file)).await;
    let _ = std::fs::remove_dir_all(&staging_dir);
    result.map(Some)
}

#[tauri::command]
pub async fn save_position(
    core: State<'_, Arc<Core>>,
    session_id: String,
    sequence: u64,
    locator: Locator,
) -> ReaderResult<SavePositionResult> {
    let core = core.inner().clone();
    blocking(move || core.save_position(&session_id, sequence, &locator)).await
}

#[tauri::command]
pub async fn close_book(
    core: State<'_, Arc<Core>>,
    session_id: String,
    final_position: Option<Locator>,
) -> ReaderResult<()> {
    let core = core.inner().clone();
    blocking(move || core.close_book(&session_id, final_position.as_ref())).await
}

#[tauri::command]
pub fn get_settings(core: State<'_, Arc<Core>>) -> ReaderResult<ReaderPreferences> {
    core.get_settings()
}

#[tauri::command]
pub fn save_settings(
    core: State<'_, Arc<Core>>,
    preferences: ReaderPreferences,
) -> ReaderResult<ReaderPreferences> {
    core.save_settings(preferences)
}

#[tauri::command]
pub async fn remove_book(core: State<'_, Arc<Core>>, book_id: String) -> ReaderResult<()> {
    let core = core.inner().clone();
    blocking(move || core.remove_book(&book_id)).await
}
