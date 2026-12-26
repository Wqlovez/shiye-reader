//! Typed wrappers around the small JavaScript bridge and Tauri commands.

use js_sys::{Array, ArrayBuffer, Function, Promise, Uint8Array};
use reader_model::*;
use serde::de::DeserializeOwned;
use serde::Deserialize;
use serde_json::{json, Value};
use std::cell::RefCell;
use wasm_bindgen::prelude::*;
use wasm_bindgen::JsCast;
use wasm_bindgen_futures::JsFuture;

#[wasm_bindgen]
extern "C" {
    #[wasm_bindgen(js_namespace = ["window", "readerBridge"], js_name = invoke)]
    fn invoke_raw(cmd: &str, args: JsValue) -> Promise;

    #[wasm_bindgen(js_namespace = ["window", "readerBridge"], js_name = systemPrefersDark)]
    fn js_system_prefers_dark() -> bool;

    #[wasm_bindgen(js_namespace = ["window", "readerBridge"], js_name = applyAppearance)]
    fn js_apply_appearance(options: JsValue);

    #[wasm_bindgen(js_namespace = ["window", "readerBridge"], js_name = captureAnchor)]
    fn js_capture_anchor() -> JsValue;

    #[wasm_bindgen(js_namespace = ["window", "readerBridge"], js_name = scrollToAnchor)]
    fn js_scroll_to_anchor(block_no: u32, offset: u32, mode: &str) -> bool;

    #[wasm_bindgen(js_namespace = ["window", "readerBridge"], js_name = scrollIntoViewAfterPaint)]
    fn js_scroll_after_paint(block_no: u32, offset: u32, mode: &str) -> Promise;

    #[wasm_bindgen(js_namespace = ["window", "readerBridge"], js_name = scrollToTop)]
    fn js_scroll_to_top();

    #[wasm_bindgen(js_namespace = ["window", "readerBridge"], js_name = pagedRestore)]
    fn js_paged_restore(block_no: u32, offset: u32) -> JsValue;

    #[wasm_bindgen(js_namespace = ["window", "readerBridge"], js_name = pagedAnchor)]
    fn js_paged_anchor() -> JsValue;

    #[wasm_bindgen(js_namespace = ["window", "readerBridge"], js_name = pagedGo)]
    fn js_paged_go(direction: i32, animated: bool) -> Promise;

    #[wasm_bindgen(js_namespace = ["window", "readerBridge"], js_name = pagedState)]
    fn js_paged_state() -> JsValue;

    #[wasm_bindgen(js_namespace = ["window", "readerBridge"], js_name = pagedContentWidth)]
    fn js_paged_content_width() -> f64;

    #[wasm_bindgen(js_namespace = ["window", "readerBridge"], js_name = hasSelection)]
    fn js_has_selection() -> bool;

    #[wasm_bindgen(js_namespace = ["window", "readerBridge"], js_name = focusById)]
    fn js_focus_by_id(id: &str);

    #[wasm_bindgen(js_namespace = ["window", "readerBridge"], js_name = blurActive)]
    fn js_blur_active();

    #[wasm_bindgen(js_namespace = ["window", "readerBridge"], js_name = focusIfOutside)]
    fn js_focus_if_outside(container_id: &str, id: &str);

    #[wasm_bindgen(js_namespace = ["window", "readerBridge"], js_name = centerElement)]
    fn js_center_element(id: &str);

    #[wasm_bindgen(js_namespace = ["window", "readerBridge"], js_name = copyText)]
    fn js_copy_text(text: &str) -> Promise;

    #[wasm_bindgen(js_namespace = ["window", "readerBridge"], js_name = makeBlobUrl)]
    fn js_make_blob_url(bytes: &[u8], mime: &str) -> String;

    #[wasm_bindgen(js_namespace = ["window", "readerBridge"], js_name = revokeBlobUrl)]
    fn js_revoke_blob_url(url: &str);

    #[wasm_bindgen(js_namespace = ["window", "readerBridge"], js_name = setBackHandler)]
    fn js_set_back_handler(handler: &Function);

    #[wasm_bindgen(js_namespace = ["window", "readerBridge"], js_name = nearBottom)]
    fn js_near_bottom(distance: f64) -> bool;

    #[wasm_bindgen(js_namespace = ["window", "readerBridge"], js_name = nearTop)]
    fn js_near_top(distance: f64) -> bool;

    #[wasm_bindgen(js_namespace = ["window", "readerBridge"], js_name = isAtBottom)]
    fn js_is_at_bottom() -> bool;

    #[wasm_bindgen(js_namespace = ["window", "readerBridge"], js_name = documentHeight)]
    fn js_document_height() -> f64;
}

pub fn now_ms() -> f64 {
    js_sys::Date::now()
}

pub fn system_prefers_dark() -> bool {
    js_system_prefers_dark()
}

pub fn apply_appearance(preferences: &ReaderPreferences, effective_theme: &str) {
    let options = json!({
        "theme": effective_theme,
        "fontSize": preferences.font_size,
        "lineHeight": preferences.line_height,
        "margin": preferences.margin,
        "font": preferences.font,
    });
    if let Ok(value) = json_to_js(&options) {
        js_apply_appearance(value);
    }
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AnchorCapture {
    pub block_no: u32,
    pub offset_utf16: u32,
    pub quote: String,
    pub end_reached: bool,
}

#[derive(Debug, Clone, Deserialize, Default)]
#[serde(rename_all = "camelCase", default)]
pub struct PagedStateInfo {
    pub page_index: u32,
    pub page_count: u32,
}

#[derive(Debug, Clone, Deserialize, Default)]
#[serde(rename_all = "camelCase", default)]
pub struct PagedTurn {
    pub moved: bool,
    pub boundary: Option<String>,
    pub anchor: Option<AnchorCapture>,
}

pub fn capture_anchor() -> Option<AnchorCapture> {
    let value = js_capture_anchor();
    if value.is_null() || value.is_undefined() {
        return None;
    }
    serde_wasm_bindgen::from_value(value).ok()
}

pub fn scroll_to_anchor(block_no: u32, offset: u32, mode: &str) -> bool {
    js_scroll_to_anchor(block_no, offset, mode)
}

pub async fn scroll_after_paint(block_no: u32, offset: u32, mode: &str) -> bool {
    let promise = js_scroll_after_paint(block_no, offset, mode);
    JsFuture::from(promise)
        .await
        .ok()
        .and_then(|v| v.as_bool())
        .unwrap_or(false)
}

pub fn scroll_to_top() {
    js_scroll_to_top()
}

fn anchor_from_js(value: JsValue) -> Option<AnchorCapture> {
    if value.is_null() || value.is_undefined() {
        return None;
    }
    serde_wasm_bindgen::from_value(value).ok()
}

pub fn paged_restore(block_no: u32, offset: u32) -> Option<AnchorCapture> {
    anchor_from_js(js_paged_restore(block_no, offset))
}

pub fn paged_anchor() -> Option<AnchorCapture> {
    anchor_from_js(js_paged_anchor())
}

pub async fn paged_go(direction: i32, animated: bool) -> Option<PagedTurn> {
    let value = JsFuture::from(js_paged_go(direction, animated))
        .await
        .ok()?;
    if value.is_null() || value.is_undefined() {
        return None;
    }
    serde_wasm_bindgen::from_value(value).ok()
}

pub fn paged_state() -> Option<PagedStateInfo> {
    let value = js_paged_state();
    if value.is_null() || value.is_undefined() {
        return None;
    }
    serde_wasm_bindgen::from_value(value).ok()
}

pub fn paged_content_width() -> f64 {
    js_paged_content_width()
}

pub fn has_selection() -> bool {
    js_has_selection()
}

pub fn focus_by_id(id: &str) {
    js_focus_by_id(id)
}

pub fn blur_active() {
    js_blur_active()
}

pub fn focus_if_outside(container_id: &str, id: &str) {
    js_focus_if_outside(container_id, id)
}

pub fn center_element(id: &str) {
    js_center_element(id)
}

pub async fn copy_text(text: &str) -> bool {
    JsFuture::from(js_copy_text(text))
        .await
        .ok()
        .and_then(|v| v.as_bool())
        .unwrap_or(false)
}

pub fn make_blob_url(bytes: &[u8], mime: &str) -> String {
    js_make_blob_url(bytes, mime)
}

pub fn revoke_blob_url(url: &str) {
    js_revoke_blob_url(url)
}

pub fn near_bottom(distance: f64) -> bool {
    js_near_bottom(distance)
}

pub fn near_top(distance: f64) -> bool {
    js_near_top(distance)
}

pub fn is_at_bottom() -> bool {
    js_is_at_bottom()
}

pub fn document_height() -> f64 {
    js_document_height()
}

fn error_from_js(value: JsValue) -> ReaderError {
    if let Ok(error) = serde_wasm_bindgen::from_value::<ReaderError>(value.clone()) {
        return error;
    }
    let detail = if let Some(text) = value.as_string() {
        text
    } else {
        js_sys::JSON::stringify(&value)
            .ok()
            .and_then(|value| value.as_string())
            .unwrap_or_else(|| "未知的前端桥错误".to_string())
    };
    ReaderError::internal("ui", detail)
}

fn json_to_js(value: &Value) -> Result<JsValue, ReaderError> {
    // serde_wasm_bindgen serializes JSON objects as JavaScript `Map` by
    // default, which Tauri's command argument deserializer does not accept.
    // Convert through JSON so every IPC argument is a plain object/array.
    let text = serde_json::to_string(value)
        .map_err(|error| ReaderError::internal("ui", error.to_string()))?;
    js_sys::JSON::parse(&text)
        .map_err(|error| ReaderError::internal("ui", format!("IPC arguments: {error:?}")))
}

fn args_to_js(args: Value) -> Result<JsValue, ReaderError> {
    if args.is_null() {
        return Ok(JsValue::UNDEFINED);
    }
    json_to_js(&args)
}

pub async fn invoke_unit(cmd: &str, args: Value) -> Result<(), ReaderError> {
    let js_args = args_to_js(args)?;
    JsFuture::from(invoke_raw(cmd, js_args))
        .await
        .map(|_| ())
        .map_err(error_from_js)
}

pub async fn invoke<T: DeserializeOwned>(cmd: &str, args: Value) -> Result<T, ReaderError> {
    let js_args = args_to_js(args)?;
    let value = JsFuture::from(invoke_raw(cmd, js_args))
        .await
        .map_err(error_from_js)?;
    serde_wasm_bindgen::from_value(value)
        .map_err(|error| ReaderError::internal("ui", format!("{cmd}: {error}")))
}

fn bytes_from_js(value: JsValue) -> Result<Vec<u8>, ReaderError> {
    if value.is_null() || value.is_undefined() {
        return Ok(Vec::new());
    }
    if let Ok(buffer) = value.clone().dyn_into::<ArrayBuffer>() {
        return Ok(Uint8Array::new(&buffer).to_vec());
    }
    if let Ok(array) = value.clone().dyn_into::<Uint8Array>() {
        return Ok(array.to_vec());
    }
    if let Ok(array) = value.clone().dyn_into::<Array>() {
        let typed = Uint8Array::new(&array);
        return Ok(typed.to_vec());
    }
    serde_wasm_bindgen::from_value::<Vec<u8>>(value)
        .map_err(|error| ReaderError::internal("ui", format!("binary response: {error}")))
}

pub async fn invoke_bytes(cmd: &str, args: Value) -> Result<Vec<u8>, ReaderError> {
    let js_args = args_to_js(args)?;
    let value = JsFuture::from(invoke_raw(cmd, js_args))
        .await
        .map_err(error_from_js)?;
    bytes_from_js(value)
}

thread_local! {
    static BACK_CLOSURE: RefCell<Option<Closure<dyn FnMut() -> bool>>> = const { RefCell::new(None) };
}

/// Installs the single UI back handler consumed by MainActivity.kt.
pub fn set_back_handler(handler: impl FnMut() -> bool + 'static) {
    let closure = Closure::wrap(Box::new(handler) as Box<dyn FnMut() -> bool>);
    js_set_back_handler(closure.as_ref().unchecked_ref());
    BACK_CLOSURE.with(|slot| {
        *slot.borrow_mut() = Some(closure);
    });
}

// ---------------------------------------------------------------------------
// Command helpers (camelCase arguments match Tauri command parameters)
// ---------------------------------------------------------------------------

pub async fn list_books(
    query: Option<String>,
    cursor: Option<String>,
    limit: Option<u32>,
) -> Result<BooksPage, ReaderError> {
    invoke(
        "list_books",
        json!({ "query": query, "cursor": cursor, "limit": limit }),
    )
    .await
}

pub async fn start_import() -> Result<ImportSnapshot, ReaderError> {
    invoke("start_import", json!({})).await
}

pub async fn get_import(job_id: &str) -> Result<ImportSnapshot, ReaderError> {
    invoke("get_import", json!({ "jobId": job_id })).await
}

pub async fn cancel_import(job_id: &str) -> Result<ImportSnapshot, ReaderError> {
    invoke("cancel_import", json!({ "jobId": job_id })).await
}

pub async fn preview_text(
    job_id: &str,
    format: BookFormat,
    encoding: &str,
) -> Result<TextPreview, ReaderError> {
    invoke(
        "preview_text",
        json!({ "jobId": job_id, "format": format, "encoding": encoding }),
    )
    .await
}

pub async fn confirm_text(
    job_id: &str,
    format: BookFormat,
    encoding: &str,
) -> Result<ImportSnapshot, ReaderError> {
    invoke(
        "confirm_text",
        json!({ "jobId": job_id, "format": format, "encoding": encoding }),
    )
    .await
}

pub async fn redecode_book(book_id: &str) -> Result<ImportSnapshot, ReaderError> {
    invoke("redecode_book", json!({ "bookId": book_id })).await
}

pub async fn get_cover(book_id: &str) -> Result<Vec<u8>, ReaderError> {
    invoke_bytes("get_cover", json!({ "bookId": book_id })).await
}

pub async fn open_book(book_id: &str) -> Result<OpenBookResponse, ReaderError> {
    invoke("open_book", json!({ "bookId": book_id })).await
}

pub async fn confirm_open(session_id: &str) -> Result<(), ReaderError> {
    invoke_unit("confirm_open", json!({ "sessionId": session_id })).await
}

pub async fn get_toc(
    session_id: &str,
    cursor: Option<String>,
    limit: Option<u32>,
) -> Result<TocPage, ReaderError> {
    invoke(
        "get_toc",
        json!({ "sessionId": session_id, "cursor": cursor, "limit": limit }),
    )
    .await
}

pub async fn resolve_target(
    session_id: &str,
    target_id: &str,
) -> Result<ResolvedTarget, ReaderError> {
    invoke(
        "resolve_target",
        json!({ "sessionId": session_id, "targetId": target_id }),
    )
    .await
}

pub async fn get_chunk(session_id: &str, chunk_no: u32) -> Result<Chunk, ReaderError> {
    invoke(
        "get_chunk",
        json!({ "sessionId": session_id, "chunkNo": chunk_no }),
    )
    .await
}

pub async fn get_image(
    session_id: &str,
    resource_id: &str,
    size_class: &str,
) -> Result<Vec<u8>, ReaderError> {
    invoke_bytes(
        "get_image",
        json!({ "sessionId": session_id, "resourceId": resource_id, "sizeClass": size_class }),
    )
    .await
}

pub async fn bind_image(
    session_id: &str,
    resource_id: &str,
) -> Result<Option<ImageBinding>, ReaderError> {
    invoke(
        "bind_image",
        json!({ "sessionId": session_id, "resourceId": resource_id }),
    )
    .await
}

pub async fn save_position(
    session_id: &str,
    sequence: u64,
    locator: &Locator,
) -> Result<SavePositionResult, ReaderError> {
    invoke(
        "save_position",
        json!({ "sessionId": session_id, "sequence": sequence, "locator": locator }),
    )
    .await
}

pub async fn close_book(
    session_id: &str,
    final_position: Option<&Locator>,
) -> Result<(), ReaderError> {
    invoke_unit(
        "close_book",
        json!({ "sessionId": session_id, "finalPosition": final_position }),
    )
    .await
}

pub async fn get_settings() -> Result<ReaderPreferences, ReaderError> {
    invoke("get_settings", json!({})).await
}

pub async fn save_settings(
    preferences: &ReaderPreferences,
) -> Result<ReaderPreferences, ReaderError> {
    invoke("save_settings", json!({ "preferences": preferences })).await
}

pub async fn remove_book(book_id: &str) -> Result<(), ReaderError> {
    invoke_unit("remove_book", json!({ "bookId": book_id })).await
}

pub fn resolved_job_json(args: Value) -> Value {
    args
}
