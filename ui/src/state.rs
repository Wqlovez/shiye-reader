//! Shared client state and the orchestration that ties the UI to Tauri commands.

use crate::bridge;
use gloo_timers::future::TimeoutFuture;
use leptos::prelude::*;
use reader_model::*;
use wasm_bindgen_futures::spawn_local;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Screen {
    Library,
    Reader,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ReaderPanel {
    Toc,
    Layout,
    More,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Toast {
    pub id: u32,
    pub text: String,
}

#[derive(Debug, Clone, PartialEq)]
pub enum Dialog {
    Remove(BookCard),
    Error { title: String, error: ReaderError },
}

#[derive(Debug, Clone, PartialEq)]
pub struct ViewerImage {
    pub url: String,
    pub alt: String,
}

#[derive(Debug, Clone, PartialEq)]
pub struct JumpRequest {
    pub id: u32,
    pub target_id: String,
    pub record_return: bool,
}

#[derive(Debug, Clone, PartialEq)]
pub struct ReturnPoint {
    pub chunk_no: u32,
    pub locator: Locator,
}

#[derive(Debug, Clone, PartialEq)]
pub struct ImportUi {
    pub snapshot: ImportSnapshot,
    pub preview: Option<TextPreview>,
    pub selected_encoding: String,
    pub selected_format: Option<BookFormat>,
    pub preview_loading: bool,
    pub preview_error: Option<String>,
    pub confirming: bool,
    pub redecode: bool,
    pub redecode_book_id: Option<String>,
}

impl ImportUi {
    fn new(snapshot: ImportSnapshot, redecode: bool, redecode_book_id: Option<String>) -> Self {
        let selected_format = snapshot
            .format
            .or_else(|| snapshot.format_choices.first().copied());
        let selected_encoding = snapshot
            .encoding
            .clone()
            .or_else(|| snapshot.encoding_candidates.first().cloned())
            .unwrap_or_else(|| "utf-8".to_string());
        let preview_loading = snapshot.phase == ImportPhase::Preview;
        Self {
            snapshot,
            preview: None,
            selected_encoding,
            selected_format,
            preview_loading,
            preview_error: None,
            confirming: false,
            redecode,
            redecode_book_id,
        }
    }
}

#[derive(Clone, Copy)]
pub struct AppCtx {
    pub screen: RwSignal<Screen>,
    pub books: RwSignal<Vec<BookCard>>,
    pub books_total: RwSignal<usize>,
    pub books_loading: RwSignal<bool>,
    pub books_fetching: RwSignal<bool>,
    pub library_error: RwSignal<Option<String>>,
    pub next_cursor: RwSignal<Option<String>>,
    pub books_request: RwSignal<u32>,
    pub search_open: RwSignal<bool>,
    pub query: RwSignal<String>,
    pub prefs: RwSignal<ReaderPreferences>,
    pub prefs_pending: RwSignal<Option<ReaderPreferences>>,
    pub prefs_saving: RwSignal<bool>,
    pub system_dark: RwSignal<bool>,
    pub reader_open: RwSignal<Option<OpenBookResponse>>,
    pub opening_book: RwSignal<Option<String>>,
    pub reader_paged: RwSignal<bool>,
    pub reader_anchor: RwSignal<Option<bridge::AnchorCapture>>,
    pub reader_tools: RwSignal<bool>,
    pub reader_panel: RwSignal<Option<ReaderPanel>>,
    pub reader_viewer: RwSignal<Option<ViewerImage>>,
    pub reader_jump: RwSignal<Option<JumpRequest>>,
    pub reader_return_point: RwSignal<Option<ReturnPoint>>,
    pub reader_image_version: RwSignal<u32>,
    pub reader_leave_request: RwSignal<u32>,
    pub reader_save_error: RwSignal<bool>,
    pub reader_leaving: RwSignal<bool>,
    pub import_ui: RwSignal<Option<ImportUi>>,
    pub import_starting: RwSignal<bool>,
    pub dialog: RwSignal<Option<Dialog>>,
    pub toast: RwSignal<Option<Toast>>,
    pub next_id_value: RwSignal<u32>,
    pub focus_return_id: RwSignal<String>,
    pub library_menu: RwSignal<Option<BookCard>>,
    pub library_scroll: RwSignal<f64>,
}

impl AppCtx {
    pub fn new() -> Self {
        Self {
            screen: RwSignal::new(Screen::Library),
            books: RwSignal::new(Vec::new()),
            books_total: RwSignal::new(0),
            books_loading: RwSignal::new(true),
            books_fetching: RwSignal::new(false),
            library_error: RwSignal::new(None),
            next_cursor: RwSignal::new(None),
            books_request: RwSignal::new(0),
            search_open: RwSignal::new(false),
            query: RwSignal::new(String::new()),
            prefs: RwSignal::new(ReaderPreferences::default()),
            prefs_pending: RwSignal::new(None),
            prefs_saving: RwSignal::new(false),
            system_dark: RwSignal::new(false),
            reader_open: RwSignal::new(None),
            opening_book: RwSignal::new(None),
            reader_paged: RwSignal::new(false),
            reader_anchor: RwSignal::new(None),
            reader_tools: RwSignal::new(false),
            reader_panel: RwSignal::new(None),
            reader_viewer: RwSignal::new(None),
            reader_jump: RwSignal::new(None),
            reader_return_point: RwSignal::new(None),
            reader_image_version: RwSignal::new(0),
            reader_leave_request: RwSignal::new(0),
            reader_save_error: RwSignal::new(false),
            reader_leaving: RwSignal::new(false),
            import_ui: RwSignal::new(None),
            import_starting: RwSignal::new(false),
            dialog: RwSignal::new(None),
            toast: RwSignal::new(None),
            next_id_value: RwSignal::new(0),
            focus_return_id: RwSignal::new(String::new()),
            library_menu: RwSignal::new(None),
            library_scroll: RwSignal::new(0.0),
        }
    }
}

pub fn next_id(ctx: AppCtx) -> u32 {
    let next = ctx.next_id_value.get_untracked().wrapping_add(1).max(1);
    ctx.next_id_value.set(next);
    next
}

pub fn effective_theme(preferences: &ReaderPreferences, system_dark: bool) -> &'static str {
    match preferences.theme {
        Theme::System => {
            if system_dark {
                "night"
            } else {
                "day"
            }
        }
        Theme::Day => "day",
        Theme::Paper => "paper",
        Theme::Night => "night",
    }
}

pub fn error_message(error: &ReaderError) -> String {
    match error.code {
        ErrorCode::UnsupportedFormat | ErrorCode::EmptyContent => {
            "请选择有内容的 MD、TXT 或 EPUB 文件"
        }
        ErrorCode::SourceUnavailable => "暂时读不到文件，请检查授权或先下载到手机",
        ErrorCode::EncodingRequired => "无法确定文字编码",
        ErrorCode::BrokenEpub => "书籍结构不完整，无法读取指定章节",
        ErrorCode::ProtectedContent => "此书受保护，暂不支持阅读",
        ErrorCode::UnsupportedLayout => "此书使用暂不支持的版式",
        ErrorCode::LimitExceeded => "文件超出可处理范围",
        ErrorCode::NoSpace => "手机空间不足，请清理后重试",
        ErrorCode::IndexCorrupt => "需要修复本地副本",
        ErrorCode::SourceMissing => "本地副本缺失，需要重新关联原文件",
        ErrorCode::StaleSession => "当前位置已变化，请重新打开这本书",
        ErrorCode::InvalidTarget => "跳转目标不存在",
        ErrorCode::SaveFailed => "阅读进度尚未保存",
        ErrorCode::Busy => "正在导入另一本书",
        ErrorCode::Cancelled => "已取消",
        ErrorCode::ResourceUnavailable => "图片暂时无法显示",
        ErrorCode::NotFound => "找不到这本书，可能已被移除",
        ErrorCode::InvalidInput => "请求内容无效",
        ErrorCode::Io => "读写本地数据时遇到问题",
        ErrorCode::Internal => "出了点小问题，请稍后重试",
    }
    .to_string()
}

pub fn error_title(error: &ReaderError, import_context: bool) -> &'static str {
    match error.code {
        ErrorCode::UnsupportedFormat | ErrorCode::EmptyContent => "无法打开这份文件",
        ErrorCode::SourceMissing => "需要修复本地副本",
        ErrorCode::ProtectedContent => "暂不支持受保护的内容",
        ErrorCode::UnsupportedLayout => "暂不支持这种版式",
        ErrorCode::BrokenEpub => "文件结构不完整",
        ErrorCode::EncodingRequired => "需要确认文字编码",
        ErrorCode::SaveFailed => "阅读进度尚未保存",
        ErrorCode::NoSpace | ErrorCode::LimitExceeded => "超出可处理范围",
        _ if import_context => "操作没有完成",
        _ => "出了点小问题",
    }
}

pub fn show_toast(ctx: AppCtx, text: impl Into<String>) {
    let id = next_id(ctx);
    ctx.toast.set(Some(Toast {
        id,
        text: text.into(),
    }));
    spawn_local(async move {
        TimeoutFuture::new(2500).await;
        let same = ctx
            .toast
            .get_untracked()
            .map(|toast| toast.id == id)
            .unwrap_or(false);
        if same {
            ctx.toast.set(None);
        }
    });
}

pub fn focus_later(id: &'static str, delay_ms: u32) {
    spawn_local(async move {
        TimeoutFuture::new(delay_ms).await;
        bridge::focus_by_id(id);
    });
}

pub fn focus_if_outside_later(container_id: &'static str, target_id: &'static str, delay_ms: u32) {
    spawn_local(async move {
        TimeoutFuture::new(delay_ms).await;
        bridge::focus_if_outside(container_id, target_id);
    });
}

pub fn set_system_dark(ctx: AppCtx, dark: bool) {
    if ctx.system_dark.get_untracked() != dark {
        ctx.system_dark.set(dark);
        let prefs = ctx.prefs.get_untracked();
        bridge::apply_appearance(&prefs, effective_theme(&prefs, dark));
    }
}

pub fn apply_preferences_now(ctx: AppCtx, preferences: ReaderPreferences) {
    let dark = ctx.system_dark.get_untracked();
    bridge::apply_appearance(&preferences, effective_theme(&preferences, dark));
}

/// Whether the open book currently uses the paged layout. Markdown never
/// does, even when the shared global preference is `paged`.
pub fn sync_reader_mode(ctx: AppCtx) {
    let eligible = ctx
        .reader_open
        .get_untracked()
        .map(|open| matches!(open.format, BookFormat::Epub | BookFormat::Txt))
        .unwrap_or(false);
    let paged =
        eligible && ctx.prefs.get_untracked().reading_mode == reader_model::ReadingMode::Paged;
    if ctx.reader_paged.get_untracked() != paged {
        ctx.reader_paged.set(paged);
    }
}

/// Restore the frozen reading anchor after a reflow. The DOM layout has
/// already been switched by the time this task runs (the caller waits one
/// layout turn): paged mode searches the page containing the anchor, scroll
/// mode uses the existing sentence-level scroll helper.
pub fn restore_reader_anchor_after_layout(ctx: AppCtx, anchor: &bridge::AnchorCapture) {
    if ctx.screen.get_untracked() != Screen::Reader {
        return;
    }
    if ctx.reader_paged.get_untracked() {
        if let Some(next) = bridge::paged_restore(anchor.block_no, anchor.offset_utf16) {
            ctx.reader_anchor.set(Some(next));
        } else {
            show_toast(ctx, "暂时无法分页，已保留阅读位置");
        }
    } else {
        bridge::scroll_to_anchor(anchor.block_no, anchor.offset_utf16, "top");
        ctx.reader_anchor.set(Some(anchor.clone()));
    }
}

/// Applies a reading preference change, preserves the visible sentence through
/// the reflow, and persists the new global preference asynchronously.
pub fn change_preferences(ctx: AppCtx, new_preferences: ReaderPreferences) {
    if new_preferences == ctx.prefs.get_untracked() {
        return;
    }
    let anchor = if ctx.screen.get_untracked() == Screen::Reader {
        ctx.reader_anchor.get_untracked()
    } else {
        None
    };
    ctx.prefs.set(new_preferences.clone());
    apply_preferences_now(ctx, new_preferences.clone());
    if ctx.screen.get_untracked() == Screen::Reader {
        sync_reader_mode(ctx);
    }
    if let Some(anchor) = anchor {
        spawn_local(async move {
            TimeoutFuture::new(42).await;
            restore_reader_anchor_after_layout(ctx, &anchor);
        });
    }
    queue_settings_save(ctx, new_preferences);
}

/// Persist preferences through a single in-flight worker. Rapid taps replace
/// the pending snapshot instead of spawning concurrent writes, so an older
/// response can never overwrite a newer font size or reading mode.
pub fn queue_settings_save(ctx: AppCtx, preferences: ReaderPreferences) {
    ctx.prefs_pending.set(Some(preferences));
    flush_settings_save(ctx);
}

fn flush_settings_save(ctx: AppCtx) {
    if ctx.prefs_saving.get_untracked() {
        return;
    }
    let Some(next) = ctx.prefs_pending.get_untracked() else {
        return;
    };
    ctx.prefs_pending.set(None);
    ctx.prefs_saving.set(true);
    spawn_local(async move {
        let result = bridge::save_settings(&next).await;
        ctx.prefs_saving.set(false);
        match result {
            Ok(saved) => {
                // Only reconcile when this is still the latest requested state.
                // If the user kept changing settings, `saved` is intentionally
                // stale and must not replace the newer optimistic value.
                if ctx.prefs_pending.get_untracked().is_none()
                    && ctx.prefs.get_untracked() == next
                    && ctx.prefs.get_untracked() != saved
                {
                    ctx.prefs.set(saved.clone());
                    apply_preferences_now(ctx, saved);
                    if ctx.screen.get_untracked() == Screen::Reader {
                        sync_reader_mode(ctx);
                        if let Some(anchor) = ctx.reader_anchor.get_untracked() {
                            TimeoutFuture::new(42).await;
                            restore_reader_anchor_after_layout(ctx, &anchor);
                        }
                    }
                }
            }
            Err(error) => {
                if ctx.prefs_pending.get_untracked().is_none() {
                    show_toast(ctx, format!("设置尚未保存：{}", error_message(&error)));
                }
            }
        }
        if ctx.prefs_pending.get_untracked().is_some() {
            flush_settings_save(ctx);
        }
    });
}

pub fn open_error_dialog(
    ctx: AppCtx,
    title: impl Into<String>,
    error: ReaderError,
    return_focus: impl Into<String>,
) {
    let return_focus = return_focus.into();
    if !return_focus.is_empty() {
        ctx.focus_return_id.set(return_focus);
    }
    ctx.dialog.set(Some(Dialog::Error {
        title: title.into(),
        error,
    }));
    focus_later("dialog-default", 40);
}

pub fn close_dialog(ctx: AppCtx) {
    ctx.dialog.set(None);
    let target = ctx.focus_return_id.get_untracked();
    if !target.is_empty() {
        spawn_local(async move {
            TimeoutFuture::new(38).await;
            bridge::focus_by_id(&target);
        });
    }
}

pub fn open_reader_panel(ctx: AppCtx, panel: ReaderPanel, return_id: &str) {
    ctx.focus_return_id.set(return_id.to_string());
    ctx.reader_panel.set(Some(panel));
    focus_later("sheet-close-button", 40);
}

pub fn close_reader_panel(ctx: AppCtx) {
    ctx.reader_panel.set(None);
    let target = ctx.focus_return_id.get_untracked();
    if !target.is_empty() {
        spawn_local(async move {
            TimeoutFuture::new(38).await;
            bridge::focus_by_id(&target);
        });
    }
}

pub fn reset_reader_ui(ctx: AppCtx) {
    ctx.reader_tools.set(false);
    ctx.reader_panel.set(None);
    ctx.reader_viewer.set(None);
    ctx.reader_jump.set(None);
    ctx.reader_return_point.set(None);
    ctx.reader_save_error.set(false);
    ctx.reader_leaving.set(false);
    ctx.reader_image_version.set(0);
    ctx.reader_paged.set(false);
    ctx.reader_anchor.set(None);
}

// ---------------------------------------------------------------------------
// Library loading and search
// ---------------------------------------------------------------------------

pub fn start_books_fetch(ctx: AppCtx, query: String, append: bool, delay_ms: u32) {
    let request = next_id(ctx);
    ctx.books_request.set(request);
    let cursor = if append {
        ctx.next_cursor.get_untracked()
    } else {
        None
    };
    if append && cursor.is_none() {
        return;
    }
    ctx.books_fetching.set(true);
    spawn_local(async move {
        if delay_ms > 0 {
            TimeoutFuture::new(delay_ms).await;
        }
        if ctx.books_request.get_untracked() != request {
            return;
        }
        let query_opt = if query.trim().is_empty() {
            None
        } else {
            Some(query.clone())
        };
        let result = bridge::list_books(query_opt, cursor, Some(100)).await;
        if ctx.books_request.get_untracked() != request {
            return;
        }
        match result {
            Ok(page) => {
                if append {
                    ctx.books.update(|books| books.extend(page.books.clone()));
                } else {
                    ctx.books.set(page.books.clone());
                }
                ctx.books_total.set(page.total);
                ctx.next_cursor.set(page.next_cursor);
                ctx.library_error.set(None);
            }
            Err(error) => {
                if !append {
                    ctx.library_error.set(Some(error_message(&error)));
                }
            }
        }
        ctx.books_fetching.set(false);
        ctx.books_loading.set(false);
    });
}

pub fn refresh_library(ctx: AppCtx) {
    start_books_fetch(ctx, ctx.query.get_untracked(), false, 0);
}

pub fn close_search(ctx: AppCtx) {
    if !ctx.search_open.get_untracked() {
        return;
    }
    let restore = ctx.library_scroll.get_untracked();
    ctx.search_open.set(false);
    if !ctx.query.get_untracked().is_empty() {
        ctx.query.set(String::new());
        start_books_fetch(ctx, String::new(), false, 0);
    }
    spawn_local(async move {
        TimeoutFuture::new(45).await;
        if let Some(window) = web_sys::window() {
            let _ = window.scroll_to_with_x_and_y(0.0, restore);
        }
    });
}

pub fn open_library_menu(ctx: AppCtx, book: BookCard) {
    ctx.focus_return_id.set(format!("book-more-{}", book.id));
    ctx.library_menu.set(Some(book));
    focus_later("sheet-close-button", 40);
}

pub fn close_library_menu(ctx: AppCtx) {
    ctx.library_menu.set(None);
    let target = ctx.focus_return_id.get_untracked();
    if !target.is_empty() {
        spawn_local(async move {
            TimeoutFuture::new(38).await;
            bridge::focus_by_id(&target);
        });
    }
}

// ---------------------------------------------------------------------------
// Opening, closing and re-decoding books
// ---------------------------------------------------------------------------

pub async fn open_and_enter(ctx: AppCtx, book_id: String) {
    if ctx.opening_book.get_untracked().is_some() {
        return;
    }
    ctx.opening_book.set(Some(book_id.clone()));
    let result = bridge::open_book(&book_id).await;
    ctx.opening_book.set(None);
    match result {
        Ok(response) => {
            reset_reader_ui(ctx);
            ctx.reader_open.set(Some(response));
            sync_reader_mode(ctx);
            ctx.screen.set(Screen::Reader);
        }
        Err(error) => {
            let title = error_title(&error, false);
            open_error_dialog(ctx, title, error, format!("book-more-{book_id}"));
        }
    }
}

pub async fn reopen_after_recode(ctx: AppCtx, book_id: String) {
    ctx.reader_open.set(None);
    reset_reader_ui(ctx);
    ctx.opening_book.set(Some(book_id.clone()));
    TimeoutFuture::new(35).await;
    let result = bridge::open_book(&book_id).await;
    ctx.opening_book.set(None);
    match result {
        Ok(response) => {
            reset_reader_ui(ctx);
            ctx.reader_open.set(Some(response));
            sync_reader_mode(ctx);
            ctx.screen.set(Screen::Reader);
            show_toast(ctx, "编码已更新");
            refresh_library(ctx);
        }
        Err(error) => {
            ctx.screen.set(Screen::Library);
            refresh_library(ctx);
            open_error_dialog(ctx, error_title(&error, false), error, "library-import-btn");
        }
    }
}

// ---------------------------------------------------------------------------
// Import / re-decode task UI
// ---------------------------------------------------------------------------

pub fn start_import_flow(ctx: AppCtx, redecode_book_id: Option<String>) {
    if ctx.import_starting.get_untracked() {
        return;
    }
    if let Some(ui) = ctx.import_ui.get_untracked() {
        if !ui.snapshot.phase.is_terminal() {
            return;
        }
    }
    let is_redecode = redecode_book_id.is_some();
    ctx.import_starting.set(true);
    spawn_local(async move {
        let result = match &redecode_book_id {
            Some(book_id) => bridge::redecode_book(book_id).await,
            None => bridge::start_import().await,
        };
        ctx.import_starting.set(false);
        match result {
            Ok(snapshot) => {
                let job_id = snapshot.job_id.clone();
                let needs_preview = snapshot.phase == ImportPhase::Preview;
                let ui = ImportUi::new(snapshot, is_redecode, redecode_book_id.clone());
                ctx.import_ui.set(Some(ui));
                if needs_preview {
                    load_preview(ctx, job_id.clone());
                }
                if !is_redecode
                    && matches!(ctx.import_ui.get_untracked(), Some(ref ui) if ui.snapshot.phase.is_terminal())
                {
                    if let Some(ui) = ctx.import_ui.get_untracked() {
                        let snapshot = ui.snapshot.clone();
                        handle_import_terminal(ctx, job_id, snapshot).await;
                        return;
                    }
                }
                if is_redecode
                    && matches!(ctx.import_ui.get_untracked(), Some(ref ui) if ui.snapshot.phase.is_terminal())
                {
                    if let Some(ui) = ctx.import_ui.get_untracked() {
                        let snapshot = ui.snapshot.clone();
                        handle_import_terminal(ctx, job_id, snapshot).await;
                        return;
                    }
                }
                poll_job(ctx, job_id).await;
            }
            Err(error) => {
                open_error_dialog(ctx, error_title(&error, true), error, "library-import-btn");
            }
        }
    });
}

async fn poll_job(ctx: AppCtx, job_id: String) {
    loop {
        TimeoutFuture::new(190).await;
        let Some(current) = ctx.import_ui.get_untracked() else {
            return;
        };
        if current.snapshot.job_id != job_id {
            return;
        }
        let snapshot = match bridge::get_import(&job_id).await {
            Ok(snapshot) => snapshot,
            Err(error) => {
                if let Some(mut ui) = ctx.import_ui.get_untracked() {
                    if ui.snapshot.job_id == job_id {
                        ui.snapshot.phase = ImportPhase::Failed;
                        ui.snapshot.error = Some(error);
                        ctx.import_ui.set(Some(ui));
                    }
                }
                return;
            }
        };
        let Some(mut ui) = ctx.import_ui.get_untracked() else {
            return;
        };
        if ui.snapshot.job_id != job_id {
            return;
        }
        let previous_phase = ui.snapshot.phase;
        let became_preview =
            snapshot.phase == ImportPhase::Preview && previous_phase != ImportPhase::Preview;
        if became_preview {
            ui.selected_format = snapshot
                .format
                .or_else(|| snapshot.format_choices.first().copied());
            ui.selected_encoding = snapshot
                .encoding
                .clone()
                .or_else(|| snapshot.encoding_candidates.first().cloned())
                .unwrap_or_else(|| "utf-8".to_string());
            ui.preview = None;
            ui.preview_error = None;
            ui.preview_loading = true;
            ui.confirming = false;
        }
        let terminal = snapshot.phase.is_terminal();
        let snapshot_changed = snapshot != ui.snapshot;
        if snapshot_changed {
            ui.snapshot = snapshot.clone();
            ctx.import_ui.set(Some(ui));
        }
        if terminal {
            handle_import_terminal(ctx, job_id.clone(), snapshot).await;
            return;
        }
        if became_preview {
            load_preview(ctx, job_id.clone());
        }
    }
}

pub fn load_preview(ctx: AppCtx, job_id: String) {
    let Some(mut ui) = ctx.import_ui.get_untracked() else {
        return;
    };
    if ui.snapshot.job_id != job_id || ui.snapshot.phase != ImportPhase::Preview {
        return;
    }
    let Some(format) = ui.selected_format else {
        return;
    };
    let encoding = ui.selected_encoding.clone();
    ui.preview_loading = true;
    ui.preview_error = None;
    ctx.import_ui.set(Some(ui));
    spawn_local(async move {
        let result = bridge::preview_text(&job_id, format, &encoding).await;
        let Some(mut current) = ctx.import_ui.get_untracked() else {
            return;
        };
        if current.snapshot.job_id != job_id
            || current.snapshot.phase != ImportPhase::Preview
            || current.selected_format != Some(format)
            || current.selected_encoding != encoding
        {
            return;
        }
        current.preview_loading = false;
        match result {
            Ok(preview) => {
                current.preview = Some(preview);
                current.preview_error = None;
            }
            Err(error) => {
                current.preview = None;
                current.preview_error = Some(error_message(&error));
            }
        }
        ctx.import_ui.set(Some(current));
    });
}

pub fn select_preview_encoding(ctx: AppCtx, encoding: String) {
    let Some(mut ui) = ctx.import_ui.get_untracked() else {
        return;
    };
    if ui.confirming || ui.selected_encoding == encoding {
        return;
    }
    ui.selected_encoding = encoding;
    ui.preview = None;
    ui.preview_error = None;
    let job_id = ui.snapshot.job_id.clone();
    ctx.import_ui.set(Some(ui));
    load_preview(ctx, job_id);
}

pub fn select_preview_format(ctx: AppCtx, format: BookFormat) {
    let Some(mut ui) = ctx.import_ui.get_untracked() else {
        return;
    };
    if ui.confirming || ui.selected_format == Some(format) {
        return;
    }
    ui.selected_format = Some(format);
    ui.preview = None;
    ui.preview_error = None;
    let job_id = ui.snapshot.job_id.clone();
    ctx.import_ui.set(Some(ui));
    load_preview(ctx, job_id);
}

pub fn confirm_preview(ctx: AppCtx) {
    let Some(mut ui) = ctx.import_ui.get_untracked() else {
        return;
    };
    if ui.snapshot.phase != ImportPhase::Preview
        || ui.confirming
        || ui.preview_loading
        || ui.preview.is_none()
    {
        return;
    }
    let Some(format) = ui.selected_format else {
        return;
    };
    let encoding = ui.selected_encoding.clone();
    let job_id = ui.snapshot.job_id.clone();
    ui.confirming = true;
    ui.preview_error = None;
    ctx.import_ui.set(Some(ui));
    spawn_local(async move {
        let result = bridge::confirm_text(&job_id, format, &encoding).await;
        match result {
            Ok(snapshot) => {
                let Some(mut current) = ctx.import_ui.get_untracked() else {
                    return;
                };
                if current.snapshot.job_id != job_id {
                    return;
                }
                current.confirming = false;
                current.preview_loading = false;
                let terminal = snapshot.phase.is_terminal();
                current.snapshot = snapshot.clone();
                ctx.import_ui.set(Some(current));
                if terminal {
                    handle_import_terminal(ctx, job_id, snapshot).await;
                }
            }
            Err(error) => {
                if let Some(mut current) = ctx.import_ui.get_untracked() {
                    if current.snapshot.job_id == job_id {
                        current.confirming = false;
                        current.preview_error = Some(error_message(&error));
                        ctx.import_ui.set(Some(current));
                    }
                }
            }
        }
    });
}

pub fn cancel_current_import(ctx: AppCtx) {
    let Some(ui) = ctx.import_ui.get_untracked() else {
        return;
    };
    if ui.snapshot.phase.is_terminal() {
        return;
    }
    let job_id = ui.snapshot.job_id.clone();
    spawn_local(async move {
        if let Ok(snapshot) = bridge::cancel_import(&job_id).await {
            if snapshot.phase.is_terminal() {
                handle_import_terminal(ctx, job_id, snapshot).await;
            } else if let Some(mut current) = ctx.import_ui.get_untracked() {
                if current.snapshot.job_id == job_id {
                    current.snapshot = snapshot;
                    ctx.import_ui.set(Some(current));
                }
            }
        }
    });
}

pub fn close_import_dialog(ctx: AppCtx) {
    ctx.import_ui.set(None);
    focus_later("library-import-btn", 40);
}

pub fn continue_existing_book(ctx: AppCtx) {
    let Some(ui) = ctx.import_ui.get_untracked() else {
        return;
    };
    let book_id = ui
        .snapshot
        .book_id
        .clone()
        .or_else(|| ui.redecode_book_id.clone());
    ctx.import_ui.set(None);
    if let Some(book_id) = book_id {
        spawn_local(async move {
            open_and_enter(ctx, book_id).await;
        });
    }
}

pub fn retry_import(ctx: AppCtx) {
    let Some(ui) = ctx.import_ui.get_untracked() else {
        return;
    };
    let redecode_book_id = if ui.redecode {
        ui.redecode_book_id.clone()
    } else {
        None
    };
    ctx.import_ui.set(None);
    start_import_flow(ctx, redecode_book_id);
}

pub async fn handle_import_terminal(ctx: AppCtx, job_id: String, snapshot: ImportSnapshot) {
    let Some(ui) = ctx.import_ui.get_untracked() else {
        return;
    };
    if ui.snapshot.job_id != job_id {
        return;
    }
    match snapshot.phase {
        ImportPhase::Cancelled => {
            ctx.import_ui.set(None);
        }
        ImportPhase::Ready => {
            let redecode = ui.redecode;
            let book_id = snapshot
                .book_id
                .clone()
                .or_else(|| ui.redecode_book_id.clone());
            ctx.import_ui.set(None);
            if let Some(book_id) = book_id {
                if redecode {
                    reopen_after_recode(ctx, book_id).await;
                } else {
                    refresh_library(ctx);
                    open_and_enter(ctx, book_id).await;
                }
            }
        }
        ImportPhase::Existing => {
            let mut updated = ui;
            updated.snapshot = snapshot;
            ctx.import_ui.set(Some(updated));
            focus_later("existing-continue", 45);
        }
        ImportPhase::Failed => {
            let mut updated = ui;
            updated.snapshot = snapshot;
            ctx.import_ui.set(Some(updated));
            focus_later("import-error-primary", 45);
        }
        _ => {}
    }
}

/// Hardware/system back is routed from MainActivity.kt into JS and then here.
pub fn back_pressed(ctx: AppCtx) -> bool {
    if let Some(ui) = ctx.import_ui.get_untracked() {
        if ui.snapshot.phase.is_terminal() {
            ctx.import_ui.set(None);
            return true;
        }
        if ui.snapshot.phase.accepts_cancel() {
            cancel_current_import(ctx);
        }
        return true;
    }
    if ctx.import_starting.get_untracked() {
        return true;
    }
    if ctx.dialog.get_untracked().is_some() {
        close_dialog(ctx);
        return true;
    }
    if ctx.opening_book.get_untracked().is_some() {
        return true;
    }
    match ctx.screen.get_untracked() {
        Screen::Library => {
            if ctx.library_menu.get_untracked().is_some() {
                close_library_menu(ctx);
                return true;
            }
            if ctx.search_open.get_untracked() {
                close_search(ctx);
                return true;
            }
            false
        }
        Screen::Reader => {
            if ctx.reader_viewer.get_untracked().is_some() {
                ctx.reader_viewer.set(None);
                return true;
            }
            if ctx.reader_panel.get_untracked().is_some() {
                close_reader_panel(ctx);
                return true;
            }
            if ctx.reader_save_error.get_untracked() {
                ctx.reader_save_error.set(false);
                return true;
            }
            if ctx.reader_leaving.get_untracked() {
                return true;
            }
            ctx.reader_leave_request
                .update(|value| *value = value.wrapping_add(1));
            true
        }
    }
}

pub fn initialize_app(ctx: AppCtx) {
    spawn_local(async move {
        let dark = bridge::system_prefers_dark();
        ctx.system_dark.set(dark);
        if let Ok(preferences) = bridge::get_settings().await {
            ctx.prefs.set(preferences.clone());
            bridge::apply_appearance(&preferences, effective_theme(&preferences, dark));
        } else {
            let preferences = ReaderPreferences::default();
            bridge::apply_appearance(&preferences, effective_theme(&preferences, dark));
        }
        refresh_library(ctx);
    });
}
