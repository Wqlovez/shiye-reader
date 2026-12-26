//! Continuous-scroll reader: chunk loading, stable anchor capture, toolbar,
//! table of contents, typography panel, more menu, image viewer and save UX.

use crate::bridge;
use crate::components::*;
use crate::state::*;
use gloo_timers::callback::Timeout;
use gloo_timers::future::TimeoutFuture;
use leptos::ev;
use leptos::prelude::*;
use leptos::task::{spawn_local_scoped_with_cancellation, tick};
use reader_model::*;
use std::collections::BTreeMap;
use wasm_bindgen::closure::Closure;
use wasm_bindgen::JsCast;
use wasm_bindgen_futures::spawn_local;

const PRUNE_THRESHOLD: usize = 9;
const PRUNE_KEEP_SIDE: u32 = 4;

#[derive(Clone, Copy)]
pub struct ReaderState {
    pub session_id: RwSignal<String>,
    pub revision: RwSignal<u32>,
    pub total_units: RwSignal<u64>,
    pub chunks: RwSignal<BTreeMap<u32, Chunk>>,
    pub current_chunk: RwSignal<u32>,
    pub current_block: RwSignal<u32>,
    pub sequence: RwSignal<u64>,
    pub main_progress: RwSignal<f64>,
    pub last_anchor: RwSignal<Option<bridge::AnchorCapture>>,
    pub loading_initial: RwSignal<bool>,
    pub fetching: RwSignal<Vec<u32>>,
    pub leave_pending: RwSignal<bool>,
    /// Serializes page turns; while true additional swipes are ignored.
    pub turning: RwSignal<bool>,
    /// Neighbour chunk confirmed to be outside the current paged scope.
    pub paged_no_next: RwSignal<Option<u32>>,
    pub paged_no_prev: RwSignal<Option<u32>>,
    /// Single worker for paged position saves; rapid turns only keep the
    /// latest anchor pending so the page can paint immediately.
    pub paged_save_pending: RwSignal<bool>,
    pub paged_save_running: RwSignal<bool>,
}

#[derive(Clone, Copy)]
struct SwipeTrack {
    pointer_id: i32,
    start_x: f64,
    start_y: f64,
    last_x: f64,
    last_y: f64,
    horizontal: bool,
    cancelled: bool,
}

impl ReaderState {
    fn new(response: &OpenBookResponse) -> Self {
        Self {
            session_id: RwSignal::new(response.session_id.clone()),
            revision: RwSignal::new(response.revision),
            total_units: RwSignal::new(response.total_units),
            chunks: RwSignal::new(BTreeMap::new()),
            current_chunk: RwSignal::new(response.first_chunk),
            current_block: RwSignal::new(
                response
                    .locator
                    .as_ref()
                    .map(|locator| locator.block_no)
                    .unwrap_or(0),
            ),
            sequence: RwSignal::new(0),
            main_progress: RwSignal::new(
                response
                    .locator
                    .as_ref()
                    .map(|locator| locator.progress_clamped())
                    .unwrap_or(0.0),
            ),
            last_anchor: RwSignal::new(None),
            loading_initial: RwSignal::new(true),
            fetching: RwSignal::new(Vec::new()),
            leave_pending: RwSignal::new(false),
            turning: RwSignal::new(false),
            paged_no_next: RwSignal::new(None),
            paged_no_prev: RwSignal::new(None),
            paged_save_pending: RwSignal::new(false),
            paged_save_running: RwSignal::new(false),
        }
    }
}

#[derive(Clone)]
struct BlockMeta {
    chunk_no: u32,
    source_key: String,
    occurrence: u32,
    is_main: bool,
    main_start: u64,
    total_units: u64,
    units_before: u64,
    block_units: u64,
    next: Option<u32>,
}

fn find_block_meta(chunks: &BTreeMap<u32, Chunk>, block_no: u32) -> Option<BlockMeta> {
    for (chunk_no, chunk) in chunks {
        let Some(first) = chunk.blocks.first() else {
            continue;
        };
        let Some(last) = chunk.blocks.last() else {
            continue;
        };
        if block_no < first.no || block_no > last.no {
            continue;
        }
        let mut before = 0u64;
        for block in &chunk.blocks {
            let units = block.units();
            if block.no == block_no {
                return Some(BlockMeta {
                    chunk_no: *chunk_no,
                    source_key: chunk.source_key.clone(),
                    occurrence: chunk.occurrence,
                    is_main: chunk.is_main,
                    main_start: chunk.main_start,
                    total_units: chunk.total_units,
                    units_before: before,
                    block_units: units,
                    next: chunk.next,
                });
            }
            before = before.saturating_add(units);
        }
    }
    None
}

fn progress_for(meta: &BlockMeta, offset_utf16: u32, end_reached: bool, main_progress: f64) -> f64 {
    if !meta.is_main {
        return main_progress;
    }
    if meta.total_units == 0 {
        return 0.0;
    }
    if end_reached && meta.next.is_none() {
        return 1.0;
    }
    let within = (offset_utf16 as u64).min(meta.block_units) as f64;
    ((meta.main_start as f64) + (meta.units_before as f64) + within) / (meta.total_units as f64)
}

fn anchor_from_current(state: ReaderState, ctx: AppCtx) -> Option<bridge::AnchorCapture> {
    if state.loading_initial.get_untracked() {
        return None;
    }
    if ctx.reader_paged.get_untracked() {
        // In paged mode the first character of the current column is the
        // anchor; scrolling APIs cannot measure CSS columns.
        state.last_anchor.get_untracked()
    } else {
        bridge::capture_anchor()
    }
}

/// Updates current chunk/block and whole-book progress from the visible DOM
/// without writing to the database.
fn update_scroll_state(state: ReaderState, ctx: AppCtx) -> Option<bridge::AnchorCapture> {
    if ctx.reader_paged.get_untracked() {
        return state.last_anchor.get_untracked();
    }
    let anchor = anchor_from_current(state, ctx)?;
    state.last_anchor.set(Some(anchor.clone()));
    ctx.reader_anchor.set(Some(anchor.clone()));
    state.current_block.set(anchor.block_no);
    let chunks = state.chunks.get_untracked();
    if let Some(meta) = find_block_meta(&chunks, anchor.block_no) {
        state.current_chunk.set(meta.chunk_no);
        let progress = progress_for(
            &meta,
            anchor.offset_utf16,
            anchor.end_reached,
            state.main_progress.get_untracked(),
        );
        if meta.is_main {
            state.main_progress.set(progress.clamp(0.0, 1.0));
        }
    }
    let _ = ctx;
    Some(anchor)
}

fn locator_from_anchor(
    state: ReaderState,
    ctx: AppCtx,
    anchor: &bridge::AnchorCapture,
) -> Option<Locator> {
    let chunks = state.chunks.get_untracked();
    let meta = find_block_meta(&chunks, anchor.block_no)?;
    let mut block_no = anchor.block_no;
    let mut offset_utf16 = anchor.offset_utf16.min(meta.block_units as u32);
    let mut quote = anchor.quote.clone();
    let mut at_very_end = false;
    if anchor.end_reached && meta.next.is_none() {
        if let Some(chunk) = chunks.get(&meta.chunk_no) {
            if let Some(last_block) = chunk.blocks.last() {
                block_no = last_block.no;
                offset_utf16 = last_block.units() as u32;
                quote.clear();
                at_very_end = true;
            }
        }
    }
    if quote.is_empty() && !at_very_end {
        if let Some(chunk) = chunks.get(&meta.chunk_no) {
            if let Some(block) = chunk.blocks.iter().find(|block| block.no == block_no) {
                quote = grapheme_quote_at(&block.canonical_text(), offset_utf16, 32);
            }
        }
    }
    let current_main = state.main_progress.get_untracked();
    let progress = if meta.is_main {
        progress_for(&meta, offset_utf16, at_very_end, current_main).clamp(0.0, 1.0)
    } else {
        current_main
    };
    let _ = ctx;
    Some(Locator {
        v: 1,
        revision: state.revision.get_untracked(),
        source_key: meta.source_key,
        occurrence: meta.occurrence,
        block_no,
        offset_utf16,
        quote,
        progress,
    })
}

async fn save_current(state: ReaderState, ctx: AppCtx) -> Result<(), ReaderError> {
    let Some(anchor) = anchor_from_current(state, ctx) else {
        return Ok(());
    };
    let Some(locator) = locator_from_anchor(state, ctx, &anchor) else {
        return Ok(());
    };
    let next_sequence = state.sequence.get_untracked().saturating_add(1);
    let session_id = state.session_id.get_untracked();
    match bridge::save_position(&session_id, next_sequence, &locator).await {
        Ok(result) => {
            if result.accepted_sequence > state.sequence.get_untracked() {
                state.sequence.set(result.accepted_sequence);
            }
            ctx.reader_save_error.set(false);
            state.leave_pending.set(false);
            Ok(())
        }
        Err(error) => {
            ctx.reader_save_error.set(true);
            Err(error)
        }
    }
}

/// Loads a single chunk as the complete current window. Used for initial open
/// and for long jumps; neighboring chunks are prefetched afterwards.
async fn load_center_chunk(state: ReaderState, center: u32) -> Result<Chunk, ReaderError> {
    let session_id = state.session_id.get_untracked();
    let chunk = bridge::get_chunk(&session_id, center).await?;
    let mut map = BTreeMap::new();
    map.insert(center, chunk.clone());
    state.chunks.set(map);
    state.current_chunk.set(center);
    state.paged_no_next.set(None);
    state.paged_no_prev.set(None);
    Ok(chunk)
}

/// A saved line near the end of a chunk may be below the maximum scroll
/// position until more text is mounted. Keep using the original locator
/// while filling the viewport, never the temporary, clamped position.
async fn restore_initial_scroll(state: ReaderState, chunk: &Chunk, locator: &Locator) -> bool {
    let mut next = chunk.next;
    loop {
        if !bridge::scroll_to_anchor(locator.block_no, locator.offset_utf16, "top") {
            return false;
        }
        let Some(no) = next else { break };
        if !bridge::is_at_bottom()
            || state
                .chunks
                .with_untracked(|map| map.len() > PRUNE_KEEP_SIDE as usize || map.contains_key(&no))
        {
            break;
        }
        let Ok(more) = bridge::get_chunk(&state.session_id.get_untracked(), no).await else {
            break;
        };
        next = more.next;
        state.chunks.update(|map| {
            map.insert(no, more);
        });
        tick().await;
    }
    true
}

fn chunk_in_scope(reference: &Chunk, candidate: &Chunk) -> bool {
    if reference.is_main {
        candidate.is_main
    } else {
        !candidate.is_main
            && candidate.source_key == reference.source_key
            && candidate.occurrence == reference.occurrence
    }
}

/// Drop chunks from another reading scope (for example EPUB end notes that
/// were prefetched while scrolling) before switching the same DOM to pages.
fn prune_chunks_to_scope(state: ReaderState, anchor_block: u32) {
    let chunks = state.chunks.get_untracked();
    let Some(meta) = find_block_meta(&chunks, anchor_block) else {
        return;
    };
    let Some(reference) = chunks.get(&meta.chunk_no).cloned() else {
        return;
    };
    state
        .chunks
        .update(|map| map.retain(|_, chunk| chunk_in_scope(&reference, chunk)));
}

fn apply_paged_anchor(state: ReaderState, ctx: AppCtx, anchor: &bridge::AnchorCapture) {
    let chunks = state.chunks.get_untracked();
    if let Some(meta) = find_block_meta(&chunks, anchor.block_no) {
        state.current_chunk.set(meta.chunk_no);
        if meta.is_main {
            let progress = progress_for(
                &meta,
                anchor.offset_utf16,
                anchor.end_reached,
                state.main_progress.get_untracked(),
            );
            state.main_progress.set(progress.clamp(0.0, 1.0));
        }
    }
    state.current_block.set(anchor.block_no);
    state.last_anchor.set(Some(anchor.clone()));
    ctx.reader_anchor.set(Some(anchor.clone()));
}

fn trim_paged_window(state: ReaderState, anchor: &bridge::AnchorCapture) {
    if state.chunks.with_untracked(|map| map.len()) <= 9 {
        return;
    }
    let chunks = state.chunks.get_untracked();
    let Some(meta) = find_block_meta(&chunks, anchor.block_no) else {
        return;
    };
    let keys: Vec<u32> = chunks.keys().copied().collect();
    let Some(position) = keys.iter().position(|key| *key == meta.chunk_no) else {
        return;
    };
    let start = position.saturating_sub(4);
    let end = (position + 5).min(keys.len());
    let keep: std::collections::HashSet<u32> = keys[start..end].iter().copied().collect();
    state
        .chunks
        .update(|map| map.retain(|key, _| keep.contains(key)));
    state.paged_no_next.set(None);
    state.paged_no_prev.set(None);
}

/// Debounced, serial position saves for paged turns. The page switch and
/// toolbar/anchor update no longer wait for disk IPC; if several turns happen
/// while a save is in flight, the worker reads the newest stable anchor once
/// more. This also prevents two turn handlers from submitting the same
/// sequence number in parallel.
fn queue_paged_save(state: ReaderState, ctx: AppCtx) {
    state.paged_save_pending.set(true);
    if state.paged_save_running.get_untracked() {
        return;
    }
    state.paged_save_running.set(true);
    spawn_local(async move {
        while state.paged_save_pending.get_untracked() {
            state.paged_save_pending.set(false);
            let _ = save_current(state, ctx).await;
        }
        state.paged_save_running.set(false);
        if state.paged_save_pending.get_untracked() {
            queue_paged_save(state, ctx);
        }
    });
}

/// Fill the current page before it looks like the end of the book. When the
/// reader is within two pages of the last loaded column, fetch the next
/// in-scope chunk in the background. Appending columns does not move the
/// current page, but the formerly blank tail of the last page becomes the
/// next chapter heading / opening paragraph (instead of staying empty until
/// a further page turn loads the next chunk and then "fills in" on the way
/// back). EPUB notes remain a separate scope and are never appended.
fn prefetch_paged_next(state: ReaderState, ctx: AppCtx) {
    if !ctx.reader_paged.get_untracked()
        || state.loading_initial.get_untracked()
        || ctx.screen.get_untracked() != Screen::Reader
    {
        return;
    }
    let Some(info) = bridge::paged_state() else {
        return;
    };
    if info.page_index + 2 < info.page_count {
        return;
    }
    let chunks = state.chunks.get_untracked();
    let Some((_, last)) = chunks.iter().next_back() else {
        return;
    };
    let Some(next_no) = last.next else {
        return;
    };
    if chunks.contains_key(&next_no)
        || state.paged_no_next.get_untracked() == Some(next_no)
        || state.fetching.get_untracked().contains(&next_no)
    {
        return;
    }
    let reference = last.clone();
    state.fetching.update(|items| items.push(next_no));
    spawn_local(async move {
        let session_id = state.session_id.get_untracked();
        let result = bridge::get_chunk(&session_id, next_no).await;
        if state.fetching.is_disposed() {
            return;
        }
        state
            .fetching
            .update(|items| items.retain(|value| *value != next_no));
        let Ok(next_chunk) = result else {
            return;
        };
        if !chunk_in_scope(&reference, &next_chunk) {
            if state
                .chunks
                .with_untracked(|map| map.contains_key(&reference.chunk_no))
            {
                state.paged_no_next.set(Some(next_no));
            }
            return;
        }
        if !ctx.reader_paged.get_untracked()
            || !state
                .chunks
                .with_untracked(|map| map.contains_key(&reference.chunk_no))
            || state
                .chunks
                .with_untracked(|map| map.contains_key(&next_no))
        {
            return;
        }
        state.chunks.update(|map| {
            map.insert(next_no, next_chunk);
        });
    });
}

/// Flip exactly one measured page. Missing content on either boundary is
/// loaded only within the current reading scope (main text or one note
/// document), so the last page never falls through into EPUB end notes.
async fn turn_paged_page(state: ReaderState, ctx: AppCtx, direction: i32) {
    if direction == 0
        || state.turning.get_untracked()
        || state.loading_initial.get_untracked()
        || ctx.reader_panel.get_untracked().is_some()
        || ctx.reader_viewer.get_untracked().is_some()
    {
        return;
    }
    state.turning.set(true);
    let session_id = state.session_id.get_untracked();
    let mut anchor = match state.last_anchor.get_untracked() {
        Some(anchor) => anchor,
        None => {
            state.turning.set(false);
            return;
        }
    };
    loop {
        let info = bridge::paged_state().unwrap_or(bridge::PagedStateInfo {
            page_index: 0,
            page_count: 1,
        });
        if direction > 0 && info.page_index.saturating_add(1) >= info.page_count {
            let last = state
                .chunks
                .get_untracked()
                .iter()
                .next_back()
                .map(|(_, chunk)| chunk.clone());
            let Some(last_chunk) = last else {
                break;
            };
            if let Some(next_no) = last_chunk.next {
                if state.paged_no_next.get_untracked() != Some(next_no) {
                    match bridge::get_chunk(&session_id, next_no).await {
                        Ok(next_chunk) => {
                            if chunk_in_scope(&last_chunk, &next_chunk) {
                                state.chunks.update(|map| {
                                    map.insert(next_no, next_chunk);
                                });
                                TimeoutFuture::new(0).await;
                                continue;
                            }
                            state.paged_no_next.set(Some(next_no));
                        }
                        Err(error) => {
                            show_toast(ctx, error_message(&error));
                            state.turning.set(false);
                            return;
                        }
                    }
                }
            }
            if last_chunk.is_main {
                // A deliberate attempt past the last main page confirms the
                // end of the book. Save the real last text position (never a
                // bare progress=1 flag), skipping trailing empty blocks.
                let last_position = last_chunk.blocks.iter().rev().find_map(|block| {
                    let units = block.canonical_text().encode_utf16().count() as u32;
                    if units > 0 {
                        Some((block.no, units))
                    } else {
                        None
                    }
                });
                if let Some((block_no, units)) = last_position {
                    let end_anchor = bridge::AnchorCapture {
                        block_no,
                        offset_utf16: units,
                        quote: String::new(),
                        end_reached: true,
                    };
                    apply_paged_anchor(state, ctx, &end_anchor);
                    queue_paged_save(state, ctx);
                }
            }
            show_toast(ctx, "已到正文末尾");
            break;
        }
        if direction < 0 && info.page_index == 0 {
            let first = state
                .chunks
                .get_untracked()
                .iter()
                .next()
                .map(|(_, chunk)| chunk.clone());
            let Some(first_chunk) = first else {
                break;
            };
            let mut loaded_previous = false;
            if let Some(prev_no) = first_chunk.prev {
                if state.paged_no_prev.get_untracked() != Some(prev_no) {
                    match bridge::get_chunk(&session_id, prev_no).await {
                        Ok(prev_chunk) => {
                            if chunk_in_scope(&first_chunk, &prev_chunk) {
                                state.chunks.update(|map| {
                                    map.insert(prev_no, prev_chunk);
                                });
                                TimeoutFuture::new(0).await;
                                if let Some(restored) =
                                    bridge::paged_restore(anchor.block_no, anchor.offset_utf16)
                                {
                                    anchor = restored;
                                }
                                loaded_previous = true;
                            } else {
                                state.paged_no_prev.set(Some(prev_no));
                            }
                        }
                        Err(error) => {
                            show_toast(ctx, error_message(&error));
                            state.turning.set(false);
                            return;
                        }
                    }
                }
            }
            if loaded_previous {
                continue;
            }
            show_toast(ctx, "已是第一页");
            break;
        }
        let Some(result) = bridge::paged_go(direction, true).await else {
            show_toast(ctx, "暂时无法翻页，已保留阅读位置");
            break;
        };
        if result.moved {
            if let Some(next_anchor) = result.anchor {
                anchor = next_anchor;
                apply_paged_anchor(state, ctx, &anchor);
                if state.chunks.with_untracked(|map| map.len()) > 9 {
                    trim_paged_window(state, &anchor);
                    TimeoutFuture::new(0).await;
                    if let Some(restored) =
                        bridge::paged_restore(anchor.block_no, anchor.offset_utf16)
                    {
                        anchor = restored;
                        apply_paged_anchor(state, ctx, &anchor);
                    }
                }
                queue_paged_save(state, ctx);
            }
            break;
        }
        show_toast(
            ctx,
            if result.boundary.as_deref() == Some("start") {
                "已是第一页"
            } else {
                "已到正文末尾"
            },
        );
        break;
    }
    state.turning.set(false);
}

fn prefetch_neighbors(state: ReaderState, ctx: AppCtx, chunk: &Chunk) {
    let anchor_chunk = chunk.chunk_no;
    if let Some(prev) = chunk.prev {
        spawn_fetch_chunk(state, ctx, prev, anchor_chunk, true);
    }
    if let Some(next) = chunk.next {
        spawn_fetch_chunk(state, ctx, next, anchor_chunk, false);
    }
}

fn spawn_fetch_chunk(
    state: ReaderState,
    ctx: AppCtx,
    chunk_no: u32,
    anchor_chunk_no: u32,
    prepend: bool,
) {
    if state
        .chunks
        .with_untracked(|map| map.contains_key(&chunk_no))
        || state
            .fetching
            .with_untracked(|items| items.contains(&chunk_no))
    {
        return;
    }
    state.fetching.update(|items| items.push(chunk_no));
    spawn_local(async move {
        let session_id = state.session_id.get_untracked();
        let result = bridge::get_chunk(&session_id, chunk_no).await;
        if state.fetching.is_disposed() {
            return;
        }
        state
            .fetching
            .update(|items| items.retain(|value| *value != chunk_no));
        let Ok(chunk) = result else {
            return;
        };
        let still_same_window = state
            .chunks
            .with_untracked(|map| map.contains_key(&anchor_chunk_no));
        if !still_same_window || ctx.reader_paged.get_untracked() {
            return;
        }
        // Capture the currently visible sentence right before inserting the
        // older chunk. A fetch can overlap a link/TOC jump, so the anchor from
        // before the request may already belong to the previous page.
        let anchor = if prepend {
            bridge::capture_anchor().or_else(|| state.last_anchor.get_untracked())
        } else {
            None
        };
        state.chunks.update(|map| {
            map.insert(chunk_no, chunk);
        });
        if prepend {
            if let Some(anchor) = anchor {
                // Compensate in the same paint as the prepended content.
                tick().await;
                bridge::scroll_to_anchor(anchor.block_no, anchor.offset_utf16, "top");
            }
        }
    });
}

fn maybe_load_adjacent(state: ReaderState, ctx: AppCtx) {
    if state.fetching.with(|items| !items.is_empty()) {
        return;
    }
    let chunks = state.chunks.get_untracked();
    if bridge::near_bottom(1300.0) {
        if let Some((_, last)) = chunks.iter().next_back() {
            if let Some(next) = last.next {
                spawn_fetch_chunk(state, ctx, next, last.chunk_no, false);
            }
        }
    }
    if bridge::near_top(1000.0) {
        if let Some((_, first)) = chunks.iter().next() {
            if let Some(prev) = first.prev {
                spawn_fetch_chunk(state, ctx, prev, first.chunk_no, true);
            }
        }
    }
}

fn prune_if_needed(state: ReaderState, anchor: Option<bridge::AnchorCapture>) {
    let chunks = state.chunks.get_untracked();
    if chunks.len() <= PRUNE_THRESHOLD {
        return;
    }
    let Some(min_no) = chunks.keys().next().copied() else {
        return;
    };
    let Some(max_no) = chunks.keys().next_back().copied() else {
        return;
    };
    let current = state.current_chunk.get_untracked();
    let remove_no = if current.saturating_sub(min_no) > PRUNE_KEEP_SIDE {
        Some(min_no)
    } else if max_no.saturating_sub(current) > PRUNE_KEEP_SIDE {
        Some(max_no)
    } else {
        None
    };
    let Some(remove_no) = remove_no else {
        return;
    };
    let removed_before = remove_no < current;
    state.chunks.update(|map| {
        map.remove(&remove_no);
    });
    if removed_before {
        if let Some(anchor) = anchor {
            spawn_local(async move {
                TimeoutFuture::new(36).await;
                bridge::scroll_to_anchor(anchor.block_no, anchor.offset_utf16, "top");
            });
        }
    }
}

async fn perform_jump(state: ReaderState, ctx: AppCtx, request: JumpRequest) {
    let session_id = state.session_id.get_untracked();
    let resolved = match bridge::resolve_target(&session_id, &request.target_id).await {
        Ok(value) => value,
        Err(error) => {
            show_toast(
                ctx,
                if error.code == ErrorCode::InvalidTarget {
                    "跳转目标不存在".to_string()
                } else {
                    error_message(&error)
                },
            );
            return;
        }
    };
    if request.record_return {
        if let Some(anchor) = anchor_from_current(state, ctx) {
            if let Some(locator) = locator_from_anchor(state, ctx, &anchor) {
                let chunk_no = state.current_chunk.get_untracked();
                ctx.reader_return_point
                    .set(Some(ReturnPoint { chunk_no, locator }));
            }
        }
    }
    match load_center_chunk(state, resolved.chunk_no).await {
        Ok(chunk) => {
            if ctx.reader_paged.get_untracked() {
                TimeoutFuture::new(48).await;
                match bridge::paged_restore(resolved.block_no, resolved.offset_utf16) {
                    Some(anchor) => apply_paged_anchor(state, ctx, &anchor),
                    None => show_toast(ctx, "暂时无法分页，已保留阅读位置"),
                }
            } else {
                TimeoutFuture::new(48).await;
                let mut ok =
                    bridge::scroll_after_paint(resolved.block_no, resolved.offset_utf16, "top")
                        .await;
                if !ok {
                    TimeoutFuture::new(85).await;
                    ok = bridge::scroll_to_anchor(resolved.block_no, resolved.offset_utf16, "top");
                }
                if !ok {
                    show_toast(ctx, "正文还在排版，请再点一次试试");
                }
                TimeoutFuture::new(35).await;
                update_scroll_state(state, ctx);
                prefetch_neighbors(state, ctx, &chunk);
            }
        }
        Err(error) => show_toast(ctx, error_message(&error)),
    }
}

async fn perform_return(state: ReaderState, ctx: AppCtx) {
    let Some(return_point) = ctx.reader_return_point.get_untracked() else {
        return;
    };
    if !state
        .chunks
        .with_untracked(|map| map.contains_key(&return_point.chunk_no))
    {
        match load_center_chunk(state, return_point.chunk_no).await {
            Ok(_) => {}
            Err(error) => {
                show_toast(ctx, error_message(&error));
                return;
            }
        }
    }
    TimeoutFuture::new(52).await;
    if ctx.reader_paged.get_untracked() {
        match bridge::paged_restore(
            return_point.locator.block_no,
            return_point.locator.offset_utf16,
        ) {
            Some(anchor) => {
                ctx.reader_return_point.set(None);
                apply_paged_anchor(state, ctx, &anchor);
            }
            None => show_toast(ctx, "暂时无法分页，已保留阅读位置"),
        }
        return;
    }
    let ok = bridge::scroll_after_paint(
        return_point.locator.block_no,
        return_point.locator.offset_utf16,
        "top",
    )
    .await;
    if ok {
        ctx.reader_return_point.set(None);
        TimeoutFuture::new(30).await;
        update_scroll_state(state, ctx);
        if let Some(chunk) = state
            .chunks
            .with_untracked(|map| map.get(&return_point.chunk_no).cloned())
        {
            prefetch_neighbors(state, ctx, &chunk);
        }
    }
}

async fn leave_reader(state: ReaderState, ctx: AppCtx) {
    if ctx.reader_leaving.get_untracked() {
        return;
    }
    ctx.reader_leaving.set(true);
    let locator =
        anchor_from_current(state, ctx).and_then(|anchor| locator_from_anchor(state, ctx, &anchor));
    let session_id = state.session_id.get_untracked();
    let result = bridge::close_book(&session_id, locator.as_ref()).await;
    ctx.reader_leaving.set(false);
    match result {
        Ok(()) => {
            ctx.reader_open.set(None);
            reset_reader_ui(ctx);
            ctx.screen.set(Screen::Library);
            refresh_library(ctx);
            spawn_local(async move {
                TimeoutFuture::new(42).await;
                if ctx.screen.get_untracked() == Screen::Library {
                    bridge::scroll_to_top();
                }
            });
        }
        Err(error) => match error.code {
            ErrorCode::SaveFailed | ErrorCode::NoSpace | ErrorCode::Io => {
                state.leave_pending.set(true);
                ctx.reader_save_error.set(true);
            }
            ErrorCode::StaleSession => {
                ctx.reader_open.set(None);
                reset_reader_ui(ctx);
                ctx.screen.set(Screen::Library);
                refresh_library(ctx);
            }
            _ => open_error_dialog(ctx, error_title(&error, false), error, "reader-back-button"),
        },
    }
}

// ---------------------------------------------------------------------------
// Reader panels
// ---------------------------------------------------------------------------

#[component]
fn TocPanel(
    state: ReaderState,
    toc_entries: RwSignal<Vec<TocEntry>>,
    toc_full: RwSignal<bool>,
) -> impl IntoView {
    let ctx = expect_context::<AppCtx>();
    let entries = toc_entries.get();
    let is_empty = entries.is_empty();
    let current_block = state.current_block.get();
    let current_index = entries
        .iter()
        .enumerate()
        .filter(|(_, entry)| entry.block_no <= current_block)
        .map(|(index, _)| index)
        .last();
    Effect::new(move |_| {
        spawn_local(async move {
            TimeoutFuture::new(90).await;
            let _ = bridge::center_element("toc-current");
        });
    });
    let close = move |_| close_reader_panel(ctx);
    let toggle_full = move |_| toc_full.update(|value| *value = !*value);
    let entry_views = entries
        .into_iter()
        .enumerate()
        .map(|(index, entry)| {
            let active = current_index == Some(index);
            let target_id = entry.target_id.clone();
            let title = entry.title.clone();
            let depth = entry.depth.min(12) as usize;
            view! {
                <button
                    type="button"
                    id=if active { "toc-current" } else { "" }
                    class=if active { "toc-item active" } else { "toc-item" }
                    style=format!("padding-left: {}px;", 14 + depth * 17)
                    aria-current=if active { "location" } else { "false" }
                    on:click=move |_| {
                        ctx.reader_tools.set(false);
                        close_reader_panel(ctx);
                        ctx.reader_jump.set(Some(JumpRequest {
                            id: next_id(ctx),
                            target_id: target_id.clone(),
                            record_return: false,
                        }));
                    }
                >
                    <span class="toc-item-title">{title}</span>
                    {active.then(|| view! { <span class="toc-current-tag">"当前"</span> })}
                </button>
            }
        })
        .collect_view();
    view! {
        <div class="overlay sheet-overlay">
            <div class="sheet-backdrop" on:click=close></div>
            <section
                class=move || if toc_full.get() { "sheet toc-sheet full" } else { "sheet toc-sheet" }
                role="dialog"
                aria-modal="true"
                aria-labelledby="sheet-title"
            >
                <div class="sheet-grabber" aria-hidden="true"></div>
                <header class="sheet-header">
                    <div>
                        <h2 id="sheet-title">"目录"</h2>
                        <p class="sheet-subtitle">"点按章节跳转，当前章节会高亮。"</p>
                    </div>
                    <div class="sheet-header-actions">
                        <button
                            type="button"
                            class="text-button sheet-expand"
                            aria-label=move || if toc_full.get() { "收起目录到半屏" } else { "展开目录到全屏" }
                            on:click=toggle_full
                        >
                            <span>{move || if toc_full.get() { "收起" } else { "全屏" }}</span>
                        </button>
                        <button
                            id="sheet-close-button"
                            type="button"
                            class="icon-btn"
                            aria-label="关闭目录"
                            on:click=close
                        >
                            <Icon name="close" size=22 />
                        </button>
                    </div>
                </header>
                <div class="sheet-body toc-body">
                    {if is_empty {
                        view! { <p class="toc-empty">"这本书没有可用的目录。"</p> }.into_any()
                    } else {
                        view! { <div class="toc-list" role="navigation" aria-label="书籍目录">{entry_views}</div> }.into_any()
                    }}
                </div>
            </section>
        </div>
    }
}

#[component]
fn LayoutPanel(eligible: bool) -> impl IntoView {
    let ctx = expect_context::<AppCtx>();
    let prefs = ctx.prefs.get();
    let close = move |_| close_reader_panel(ctx);
    let theme_options = [
        (Theme::System, "跟随", "swatch-system"),
        (Theme::Day, "日间", "swatch-day"),
        (Theme::Paper, "纸色", "swatch-paper"),
        (Theme::Night, "夜间", "swatch-night"),
    ];
    let theme_buttons = theme_options
        .iter()
        .map(|(theme, label, class)| {
            let value = *theme;
            let selected = prefs.theme == value;
            view! {
                <button
                    type="button"
                    class="theme-option"
                    aria-pressed=selected.to_string()
                    on:click=move |_| {
                        let mut next = ctx.prefs.get_untracked();
                        next.theme = value;
                        change_preferences(ctx, next);
                    }
                >
                    <span class=format!("theme-swatch {class}") aria-hidden="true">
                        {selected.then(|| view! { <span class="swatch-selected"><Icon name="check" size=14 /></span> })}
                    </span>
                    <span class="theme-option-label">{*label}</span>
                </button>
            }
        })
        .collect_view();
    let minus_font = move |_: web_sys::MouseEvent| {
        let mut next = ctx.prefs.get_untracked();
        if next.font_size > 14 {
            next.font_size -= 1;
            change_preferences(ctx, next);
        }
    };
    let plus_font = move |_: web_sys::MouseEvent| {
        let mut next = ctx.prefs.get_untracked();
        if next.font_size < 32 {
            next.font_size += 1;
            change_preferences(ctx, next);
        }
    };
    let line_options = [(1.5f64, "1.5"), (1.75, "1.75"), (2.0, "2.0")];
    let line_buttons = line_options
        .iter()
        .map(|(value, label)| {
            let line_height = *value;
            let selected = (prefs.line_height - line_height).abs() < 0.01;
            view! {
                <button
                    type="button"
                    aria-pressed=selected.to_string()
                    on:click=move |_| {
                        let mut next = ctx.prefs.get_untracked();
                        next.line_height = line_height;
                        change_preferences(ctx, next);
                    }
                >
                    {*label}
                </button>
            }
        })
        .collect_view();
    let margin_options = [(16u16, "16", "窄"), (24, "24", "适中"), (32, "32", "宽")];
    let margin_buttons = margin_options
        .iter()
        .map(|(value, label, hint)| {
            let margin = *value;
            let selected = prefs.margin == margin;
            view! {
                <button
                    type="button"
                    aria-pressed=selected.to_string()
                    aria-label=format!("边距 {label} 像素，{hint}")
                    on:click=move |_| {
                        let mut next = ctx.prefs.get_untracked();
                        next.margin = margin;
                        change_preferences(ctx, next);
                    }
                >
                    {*label}
                </button>
            }
        })
        .collect_view();
    let font_system = prefs.font == FontFamily::System;
    let font_serif = prefs.font == FontFamily::Serif;
    let set_serif = move |_| {
        let mut next = ctx.prefs.get_untracked();
        next.font = FontFamily::Serif;
        change_preferences(ctx, next);
    };
    let set_system = move |_| {
        let mut next = ctx.prefs.get_untracked();
        next.font = FontFamily::System;
        change_preferences(ctx, next);
    };
    let set_scroll = move |_| {
        let mut next = ctx.prefs.get_untracked();
        if next.reading_mode != ReadingMode::Scroll {
            next.reading_mode = ReadingMode::Scroll;
            change_preferences(ctx, next);
        }
    };
    let set_paged = move |_| {
        let mut next = ctx.prefs.get_untracked();
        if next.reading_mode != ReadingMode::Paged {
            next.reading_mode = ReadingMode::Paged;
            change_preferences(ctx, next);
        }
    };
    let reset = move |_| {
        let mut defaults = ReaderPreferences::default();
        if !eligible {
            // Markdown is always scrolled; resetting its typography must not
            // erase the shared EPUB/TXT reading-mode choice.
            defaults.reading_mode = ctx.prefs.get_untracked().reading_mode;
        }
        change_preferences(ctx, defaults);
    };
    view! {
        <div class="overlay sheet-overlay">
            <div class="sheet-backdrop" on:click=close></div>
            <section class="sheet layout-sheet" role="dialog" aria-modal="true" aria-labelledby="sheet-title">
                <div class="sheet-grabber" aria-hidden="true"></div>
                <header class="sheet-header">
                    <div>
                        <h2 id="sheet-title">"排版"</h2>
                        <p class="sheet-subtitle">"改动会立即应用，并保存为全局偏好。"</p>
                    </div>
                    <button id="sheet-close-button" type="button" class="icon-btn" aria-label="关闭排版" on:click=close>
                        <Icon name="close" size=22 />
                    </button>
                </header>
                <div class="sheet-body layout-body">
                    <LayoutPreview />
                    {if eligible {
                        view! {
                            <div class="panel-row mode-row">
                                <h3 class="panel-label">"阅读方式"</h3>
                                <div class="segmented mode-options" role="group" aria-label="阅读方式">
                                    <button
                                        type="button"
                                        id="reading-mode-scroll"
                                        aria-pressed=move || (ctx.prefs.get().reading_mode == ReadingMode::Scroll).to_string()
                                        on:click=set_scroll
                                    >"连续滚动"</button>
                                    <button
                                        type="button"
                                        id="reading-mode-paged"
                                        aria-pressed=move || (ctx.prefs.get().reading_mode == ReadingMode::Paged).to_string()
                                        on:click=set_paged
                                    >"左右翻页"</button>
                                </div>
                                <p class="panel-hint mode-hint">"左滑下一页，右滑上一页。适用于 EPUB 和 TXT。"</p>
                            </div>
                        }.into_any()
                    } else {
                        ().into_any()
                    }}
                    <div class="panel-row">
                        <h3 class="panel-label">"主题"</h3>
                        <div class="theme-options" role="group" aria-label="阅读主题">{theme_buttons}</div>
                    </div>
                    <div class="panel-row">
                        <div class="panel-label-row">
                            <h3 class="panel-label">"字号"</h3>
                            <span class="panel-hint">"14 – 32"</span>
                        </div>
                        <div class="stepper" role="group" aria-label="字号">
                            <button type="button" class="step-btn" aria-label="减小字号" disabled={prefs.font_size <= 14} on:click=minus_font>"−"</button>
                            <span class="step-value" aria-live="polite">{format!("{} px", prefs.font_size)}</span>
                            <button type="button" class="step-btn" aria-label="增大字号" disabled={prefs.font_size >= 32} on:click=plus_font>"＋"</button>
                        </div>
                    </div>
                    <div class="panel-row">
                        <h3 class="panel-label">"行距"</h3>
                        <div class="segmented" role="group" aria-label="行距">{line_buttons}</div>
                    </div>
                    <div class="panel-row">
                        <div class="panel-label-row">
                            <h3 class="panel-label">"左右边距"</h3>
                            <span class="panel-hint">"px"</span>
                        </div>
                        <div class="segmented" role="group" aria-label="左右边距">{margin_buttons}</div>
                    </div>
                    <div class="panel-row">
                        <h3 class="panel-label">"字体"</h3>
                        <div class="segmented" role="group" aria-label="字体">
                            <button type="button" class="font-system" aria-pressed=font_system.to_string() on:click=set_system>"系统无衬线"</button>
                            <button type="button" class="font-serif" aria-pressed=font_serif.to_string() on:click=set_serif>"衬线宋体"</button>
                        </div>
                    </div>
                    <div class="layout-footer">
                        <button type="button" class="btn btn-secondary" on:click=reset>"恢复默认"</button>
                        <button type="button" class="btn btn-primary" on:click=close>"完成"</button>
                    </div>
                </div>
            </section>
        </div>
    }
}

#[derive(Clone, Copy)]
struct ReaderPreviewCtx {
    sample: RwSignal<String>,
}

#[component]
fn LayoutPreview() -> impl IntoView {
    let preview_ctx = expect_context::<ReaderPreviewCtx>();
    view! {
        <div class="layout-preview" aria-label="真实正文预览">
            <div class="layout-preview-head"><span>"预览"</span><span class="preview-live-dot" aria-hidden="true"></span></div>
            <div class="layout-preview-paper">
                <p class="layout-preview-text">{move || preview_ctx.sample.get()}</p>
            </div>
        </div>
    }
}

#[component]
fn MorePanel(state: ReaderState) -> impl IntoView {
    let ctx = expect_context::<AppCtx>();
    let Some(open) = ctx.reader_open.get() else {
        return ().into_any();
    };
    let close = move |_| close_reader_panel(ctx);
    let format = open.format;
    let book_id = open.book_id.clone();
    let encoding_text = open.format.label().to_string();
    let encoding_row = open
        .format
        .eq(&BookFormat::Epub)
        .then_some("图片与样式来自 EPUB 内部资源")
        .map(|value| value.to_string());
    let can_redecode = matches!(format, BookFormat::Md | BookFormat::Txt);
    let redecode_book_id = book_id.clone();
    let redecode_click = move |_| {
        let book_id = redecode_book_id.clone();
        ctx.reader_panel.set(None);
        ctx.focus_return_id.set(String::new());
        spawn_local(async move {
            // Persist the latest anchor before a re-decode bumps the revision.
            let _ = save_current(state, ctx).await;
            start_import_flow(ctx, Some(book_id));
        });
    };
    let return_click = move |_| {
        ctx.reader_panel.set(None);
        ctx.focus_return_id.set(String::new());
        spawn_local(async move {
            leave_reader(state, ctx).await;
        });
    };
    view! {
        <div class="overlay sheet-overlay">
            <div class="sheet-backdrop" on:click=close></div>
            <section class="sheet more-sheet" role="dialog" aria-modal="true" aria-labelledby="sheet-title">
                <div class="sheet-grabber" aria-hidden="true"></div>
                <header class="sheet-header">
                    <div>
                        <h2 id="sheet-title">"更多"</h2>
                        <p class="sheet-subtitle">{open.title.clone()}</p>
                    </div>
                    <button id="sheet-close-button" type="button" class="icon-btn" aria-label="关闭更多菜单" on:click=close>
                        <Icon name="close" size=22 />
                    </button>
                </header>
                <div class="sheet-body more-body">
                    <div class="more-meta">
                        <span class="more-meta-format">{encoding_text}</span>
                        {encoding_row.map(|text| view! { <span class="more-meta-note">{text}</span> })}
                    </div>
                    {can_redecode.then(|| view! {
                        <button type="button" id="more-change-encoding" class="more-action" on:click=redecode_click>
                            <span class="more-action-icon"><Icon name="info" size=21 /></span>
                            <span class="more-action-main">
                                <span class="more-action-title">"更改编码"</span>
                                <span class="more-action-desc">"正文出现乱码时，重新确认文字编码。原来的版本会在确认前保留。"</span>
                            </span>
                        </button>
                    })}
                    <button type="button" id="more-return-library" class="more-action" on:click=return_click>
                        <span class="more-action-icon"><Icon name="return" size=21 /></span>
                        <span class="more-action-main">
                            <span class="more-action-title">"返回书架"</span>
                            <span class="more-action-desc">"保存当前位置并回到书架。"</span>
                        </span>
                    </button>
                    <p class="menu-footnote">"书籍、索引和阅读进度只保存在这台手机上。不要清理应用数据，除非你愿意丢失本机记录。"</p>
                </div>
            </section>
        </div>
    }
    .into_any()
}

// ---------------------------------------------------------------------------
// Reader root
// ---------------------------------------------------------------------------

#[component]
pub fn ReaderView(response: OpenBookResponse) -> impl IntoView {
    let ctx = expect_context::<AppCtx>();
    let state = ReaderState::new(&response);
    let title = response.title.clone();
    let can_page = matches!(response.format, BookFormat::Epub | BookFormat::Txt);
    let first_chunk = response.first_chunk;
    let initial_locator = response.locator.clone();
    // Resuming a saved position already places the reader at the top of the
    // viewport; the floating start hint would cover the first restored line.
    let boot_pill = RwSignal::new(initial_locator.is_none());
    let load_error = RwSignal::new(Option::<ReaderError>::None);
    let reload_tick = RwSignal::new(0u32);
    let toc_entries = RwSignal::new(Vec::<TocEntry>::new());
    let toc_loaded = RwSignal::new(false);
    let toc_loading = RwSignal::new(false);
    let toc_full = RwSignal::new(false);
    let preview_ctx = ReaderPreviewCtx {
        sample: RwSignal::new("清晨的雨停下了。窗外的青石路还留着水光。".to_string()),
    };
    provide_context(preview_ctx);

    // Initial/reload chunk load and first-screen restoration.
    Effect::new(move |_| {
        let _ = reload_tick.get();
        state.loading_initial.set(true);
        load_error.set(None);
        let locator = initial_locator.clone();
        spawn_local_scoped_with_cancellation(async move {
            match load_center_chunk(state, first_chunk).await {
                Ok(chunk) => {
                    // Let <For> mount the blocks while the reader is still
                    // hidden and scroll/save handlers are gated. Measuring the
                    // DOM forces layout without painting the chunk start.
                    tick().await;
                    if ctx.reader_paged.get_untracked() {
                        let (target_block, target_offset) = locator
                            .as_ref()
                            .map(|locator| (locator.block_no, locator.offset_utf16))
                            .unwrap_or_else(|| {
                                (chunk.blocks.first().map(|block| block.no).unwrap_or(0), 0)
                            });
                        match bridge::paged_restore(target_block, target_offset) {
                            Some(anchor) => apply_paged_anchor(state, ctx, &anchor),
                            None => show_toast(ctx, "暂时无法分页，已保留阅读位置"),
                        }
                    } else if let Some(locator) = &locator {
                        if !restore_initial_scroll(state, &chunk, locator).await {
                            bridge::scroll_to_top();
                            show_toast(ctx, "未找到上次阅读位置，已回到本节开头");
                        }
                    } else {
                        bridge::scroll_to_top();
                    }
                    state.loading_initial.set(false);
                    if !ctx.reader_paged.get_untracked() {
                        update_scroll_state(state, ctx);
                    }
                    let _ = bridge::confirm_open(&state.session_id.get_untracked()).await;
                    if !ctx.reader_paged.get_untracked() {
                        prefetch_neighbors(state, ctx, &chunk);
                    }
                    if locator.is_none() {
                        TimeoutFuture::new(2700).await;
                        boot_pill.set(false);
                    }
                }
                Err(error) => {
                    load_error.set(Some(error));
                }
            }
        });
    });

    // Keep the preview sample tied to the actual visible paragraph.
    Effect::new(move |_| {
        let block_no = state.current_block.get();
        let chunks = state.chunks.get();
        for chunk in chunks.values() {
            if let Some(block) = chunk.blocks.iter().find(|block| block.no == block_no) {
                let text = block.canonical_text();
                let sample: String = text.chars().take(120).collect();
                if !sample.trim().is_empty() {
                    preview_ctx.sample.set(sample);
                    break;
                }
            }
        }
    });

    // A reflow (font size, margin, rotation, reading mode) resolves the
    // frozen anchor outside this component and publishes it here. Fold that
    // single source of truth back into the local reader state.
    Effect::new(move |_| {
        let Some(anchor) = ctx.reader_anchor.get() else {
            return;
        };
        if ctx.screen.get_untracked() != Screen::Reader {
            return;
        }
        let chunks = state.chunks.get_untracked();
        if let Some(meta) = find_block_meta(&chunks, anchor.block_no) {
            state.current_chunk.set(meta.chunk_no);
            if meta.is_main {
                let progress = progress_for(
                    &meta,
                    anchor.offset_utf16,
                    anchor.end_reached,
                    state.main_progress.get_untracked(),
                );
                state.main_progress.set(progress.clamp(0.0, 1.0));
            }
        }
        state.current_block.set(anchor.block_no);
        state.last_anchor.set(Some(anchor));
    });

    // Once the paged reader approaches the end of the loaded columns, fill the
    // page with the next chapter before the reader turns into it. The append
    // does not move the current page; it just lets the last page finish its
    // normal column flow instead of showing a blank tail until the next click.
    Effect::new(move |_| {
        let _ = ctx.reader_anchor.get();
        if !ctx.reader_paged.get() {
            return;
        }
        prefetch_paged_next(state, ctx);
    });

    // Scrolling prefetches physical neighbours, which can include EPUB end
    // notes after the last main chunk. Once the same DOM is paged, hide those
    // chunks from the columns and re-measure the page containing the anchor.
    Effect::new(move |_| {
        if !ctx.reader_paged.get() {
            return;
        }
        let Some(anchor) = ctx.reader_anchor.get() else {
            return;
        };
        let chunks = state.chunks.get_untracked();
        let Some(meta) = find_block_meta(&chunks, anchor.block_no) else {
            return;
        };
        let Some(reference) = chunks.get(&meta.chunk_no) else {
            return;
        };
        if chunks
            .values()
            .all(|chunk| chunk_in_scope(reference, chunk))
        {
            return;
        }
        prune_chunks_to_scope(state, anchor.block_no);
        spawn_local(async move {
            TimeoutFuture::new(52).await;
            if !ctx.reader_paged.get_untracked() {
                return;
            }
            if let Some(restored) = bridge::paged_restore(anchor.block_no, anchor.offset_utf16) {
                apply_paged_anchor(state, ctx, &restored);
            }
        });
    });

    // Consume jump requests emitted by inline links, footnotes and the TOC.
    Effect::new(move |_| {
        if let Some(request) = ctx.reader_jump.get() {
            ctx.reader_jump.set(None);
            spawn_local(async move {
                perform_jump(state, ctx, request).await;
            });
        }
    });

    // Hardware/system back in ReaderView (the App handler decides panels vs.
    // leaving, then bumps this counter).
    let seen_leave = RwSignal::new(ctx.reader_leave_request.get_untracked());
    Effect::new(move |_| {
        let current = ctx.reader_leave_request.get();
        if current != seen_leave.get_untracked() {
            seen_leave.set(current);
            spawn_local(async move {
                leave_reader(state, ctx).await;
            });
        }
    });

    // Load the complete TOC lazily when the drawer is first opened.
    Effect::new(move |_| {
        if ctx.reader_panel.get() == Some(ReaderPanel::Toc)
            && !toc_loaded.get_untracked()
            && !toc_loading.get_untracked()
        {
            toc_loading.set(true);
            let session_id = state.session_id.get_untracked();
            spawn_local(async move {
                let mut entries = Vec::new();
                let mut cursor: Option<String> = None;
                loop {
                    match bridge::get_toc(&session_id, cursor.clone(), Some(100)).await {
                        Ok(page) => {
                            entries.extend(page.entries);
                            cursor = page.next_cursor;
                            if cursor.is_none() || entries.len() >= 3000 {
                                break;
                            }
                        }
                        Err(_) => break,
                    }
                }
                toc_entries.set(entries);
                toc_loading.set(false);
                toc_loaded.set(true);
            });
        }
    });

    // Focus the retry action when the save-error overlay appears.
    Effect::new(move |_| {
        if ctx.reader_save_error.get() {
            focus_later("save-error-retry", 70);
        }
    });

    // Drop the pending save with this reader, even when the browser keeps
    // the old scroll listener alive until its next garbage collection.
    let timer = StoredValue::new_local(None::<Timeout>);
    let last_save_ms = StoredValue::new(bridge::now_ms());

    // Scroll listener: progress readout, windowing, pull-adjacent chunks and
    // debounced/throttled position persistence.
    let scroll_handle = window_event_listener(ev::scroll, move |_| {
        if state.loading_initial.get_untracked()
            || ctx.screen.get_untracked() != Screen::Reader
            || ctx.reader_panel.get_untracked().is_some()
            || ctx.reader_viewer.get_untracked().is_some()
            || ctx.reader_paged.get_untracked()
        {
            return;
        }
        let anchor = update_scroll_state(state, ctx);
        maybe_load_adjacent(state, ctx);
        prune_if_needed(state, anchor.clone());
        let now = bridge::now_ms();
        let elapsed = now - last_save_ms.get_value();
        if elapsed >= 3000.0 {
            last_save_ms.set_value(now);
            timer.set_value(None);
            spawn_local(async move {
                let _ = save_current(state, ctx).await;
            });
        } else {
            timer.set_value(Some(Timeout::new(520, move || {
                last_save_ms.set_value(bridge::now_ms());
                spawn_local(async move {
                    let _ = save_current(state, ctx).await;
                });
            })));
        }
    });
    on_cleanup(move || scroll_handle.remove());

    // Rotation/resize reflow: return to the previously visible sentence.
    let resize_handle = window_event_listener(ev::resize, move |_| {
        let anchor = state.last_anchor.get_untracked();
        if let Some(anchor) = anchor {
            spawn_local(async move {
                if ctx.reader_paged.get_untracked() {
                    TimeoutFuture::new(120).await;
                    if let Some(next) = bridge::paged_restore(anchor.block_no, anchor.offset_utf16)
                    {
                        apply_paged_anchor(state, ctx, &next);
                        let _ = save_current(state, ctx).await;
                    }
                } else {
                    TimeoutFuture::new(85).await;
                    bridge::scroll_to_anchor(anchor.block_no, anchor.offset_utf16, "top");
                }
            });
        }
    });
    on_cleanup(move || resize_handle.remove());

    // Backgrounding the app commits the latest anchor immediately.
    if let Some(document) = web_sys::window().and_then(|window| window.document()) {
        let doc_for_callback = document.clone();
        let vis_callback = Closure::<dyn FnMut()>::new(move || {
            if doc_for_callback.hidden()
                && ctx.screen.get_untracked() == Screen::Reader
                && ctx.reader_open.get_untracked().map(|open| open.session_id)
                    == state.session_id.try_get_untracked()
            {
                spawn_local(async move {
                    let _ = save_current(state, ctx).await;
                });
            }
        });
        let _ = document.add_event_listener_with_callback(
            "visibilitychange",
            vis_callback.as_ref().unchecked_ref(),
        );
        // The callback is intentionally kept for the app lifetime. It checks
        // the active session id and screen before saving, so stale callbacks
        // from previous reading sessions are harmless and never write.
        vis_callback.forget();
    }

    let suppress_click = RwSignal::new(false);
    let reader_click = move |_| {
        if suppress_click.get_untracked() {
            suppress_click.set(false);
            return;
        }
        if ctx.reader_viewer.get_untracked().is_some() || bridge::has_selection() {
            return;
        }
        boot_pill.set(false);
        ctx.reader_tools.update(|visible| *visible = !*visible);
    };
    let back_click = move |_| {
        ctx.reader_tools.set(false);
        ctx.reader_panel.set(None);
        spawn_local(async move {
            leave_reader(state, ctx).await;
        });
    };
    let more_click = move |_| {
        boot_pill.set(false);
        open_reader_panel(ctx, ReaderPanel::More, "reader-more-button");
    };
    let toc_click = move |_| {
        boot_pill.set(false);
        toc_full.set(false);
        open_reader_panel(ctx, ReaderPanel::Toc, "reader-toc-button");
    };
    let layout_click = move |_| {
        boot_pill.set(false);
        open_reader_panel(ctx, ReaderPanel::Layout, "reader-layout-button");
    };
    let a11y_menu_click = move |_| {
        boot_pill.set(false);
        ctx.reader_tools.set(true);
    };
    let boot_pill_click = move |_| boot_pill.set(false);
    let retry_load = move |_| reload_tick.update(|value| *value = value.wrapping_add(1));
    let leave_from_error = move |_| {
        spawn_local(async move {
            leave_reader(state, ctx).await;
        });
    };
    let retry_save_click = move |_| {
        if state.leave_pending.get_untracked() {
            spawn_local(async move {
                leave_reader(state, ctx).await;
            });
        } else {
            spawn_local(async move {
                let _ = save_current(state, ctx).await;
            });
        }
    };
    let dismiss_save_overlay = move |_| {
        ctx.reader_save_error.set(false);
        state.leave_pending.set(false);
    };

    let prev_page_click = move |_: web_sys::MouseEvent| {
        spawn_local(async move {
            turn_paged_page(state, ctx, -1).await;
        });
    };
    let next_page_click = move |_: web_sys::MouseEvent| {
        spawn_local(async move {
            turn_paged_page(state, ctx, 1).await;
        });
    };

    // Pointer gestures are bound to the body scroll container only. Native
    // controls, links, wide tables, scrollable code blocks and the 24 CSS px
    // system-back edges keep their own behaviour. Only a confirmed horizontal
    // drag flips one page; a short drag is consumed so it cannot flash tools.
    let swipe_track = RwSignal::new(Option::<SwipeTrack>::None);
    let pointer_down = move |ev: web_sys::PointerEvent| {
        if !ctx.reader_paged.get_untracked()
            || state.loading_initial.get_untracked()
            || ctx.reader_panel.get_untracked().is_some()
            || ctx.reader_viewer.get_untracked().is_some()
        {
            return;
        }
        if ev.button() != 0 || bridge::has_selection() {
            return;
        }
        if swipe_track.with_untracked(Option::is_some) {
            // A second finger cancels the gesture rather than becoming a new
            // swipe.
            swipe_track.update(|track| {
                if let Some(current) = track.as_mut() {
                    current.cancelled = true;
                }
            });
            return;
        }
        let Some(target) = ev
            .target()
            .and_then(|target| target.dyn_into::<web_sys::Element>().ok())
        else {
            return;
        };
        let blocked = target
            .closest(
                "a, button, input, textarea, select, label, [role='button'], \
                 .table-scroll, .code-block, .image-button, .inline-link, \
                 .footnote-ref, .reader-topbar, .reader-bottombar, .sheet, \
                 .modal-layer, .return-pill, .boot-hint",
            )
            .ok()
            .flatten()
            .is_some();
        if blocked {
            return;
        }
        let start_x = ev.client_x() as f64;
        let start_y = ev.client_y() as f64;
        let window_width = web_sys::window()
            .and_then(|window| window.inner_width().ok())
            .and_then(|width| width.as_f64())
            .unwrap_or(390.0);
        if start_x < 24.0 || start_x > window_width - 24.0 {
            return;
        }
        swipe_track.set(Some(SwipeTrack {
            pointer_id: ev.pointer_id(),
            start_x,
            start_y,
            last_x: start_x,
            last_y: start_y,
            horizontal: false,
            cancelled: false,
        }));
    };
    let pointer_move = move |ev: web_sys::PointerEvent| {
        if !ctx.reader_paged.get_untracked() {
            swipe_track.set(None);
            return;
        }
        swipe_track.update(|track| {
            let Some(current) = track.as_mut() else {
                return;
            };
            if current.pointer_id != ev.pointer_id() || current.cancelled {
                return;
            }
            current.last_x = ev.client_x() as f64;
            current.last_y = ev.client_y() as f64;
            let dx = current.last_x - current.start_x;
            let dy = current.last_y - current.start_y;
            if current.horizontal {
                return;
            }
            if dx.abs() > 10.0 && dx.abs() >= dy.abs() * 1.5 {
                current.horizontal = true;
            } else if dy.abs() > 10.0 && dy.abs() > dx.abs() * 1.15 {
                // Vertical drags never turn a page in paged mode.
                current.cancelled = true;
            }
        });
    };
    let pointer_up = move |ev: web_sys::PointerEvent| {
        let Some(current) = swipe_track.get_untracked() else {
            return;
        };
        if current.pointer_id != ev.pointer_id() {
            return;
        }
        swipe_track.set(None);
        if current.cancelled || !ctx.reader_paged.get_untracked() {
            return;
        }
        let dx = current.last_x - current.start_x;
        let dy = current.last_y - current.start_y;
        if dx.abs() <= 10.0 || dx.abs() < dy.abs() * 1.5 {
            return;
        }
        suppress_click.set(true);
        let width = bridge::paged_content_width() as f64;
        if width <= 0.0 || dx.abs() < width * 0.18 || state.turning.get_untracked() {
            return;
        }
        let direction = if dx < 0.0 { 1 } else { -1 };
        spawn_local(async move {
            turn_paged_page(state, ctx, direction).await;
        });
    };
    let pointer_cancel = move |ev: web_sys::PointerEvent| {
        if swipe_track.with_untracked(|track| {
            track
                .as_ref()
                .map(|current| current.pointer_id == ev.pointer_id())
                .unwrap_or(false)
        }) {
            swipe_track.set(None);
        }
    };

    let has_boot_pill =
        move || !state.loading_initial.get() && boot_pill.get() && !ctx.reader_tools.get();
    let current_percent_text = move || {
        let progress = state.main_progress.get().clamp(0.0, 1.0);
        if progress >= 1.0 - 1e-9 {
            "100%".to_string()
        } else {
            format!("{}%", ((progress * 100.0).floor() as u32).min(99))
        }
    };
    let chapter_hint = response
        .chapter_title
        .clone()
        .unwrap_or_else(|| "继续上次阅读".to_string());
    let show_panel = move || match ctx.reader_panel.get() {
        Some(ReaderPanel::Toc) => {
            if !toc_loaded.get() {
                view! {
                    <div class="overlay sheet-overlay">
                        <div class="sheet-backdrop" on:click=move |_| close_reader_panel(ctx)></div>
                        <section class="sheet toc-sheet" role="dialog" aria-modal="true" aria-label="目录">
                            <div class="sheet-grabber" aria-hidden="true"></div>
                            <header class="sheet-header">
                                <h2>"目录"</h2>
                                <button id="sheet-close-button" type="button" class="icon-btn" aria-label="关闭目录" on:click=move |_| close_reader_panel(ctx)>
                                    <Icon name="close" size=22 />
                                </button>
                            </header>
                            <div class="sheet-body">
                                <div class="toc-loading" role="status">
                                    <Spinner label="正在读取目录" />
                                    <span>"正在读取目录…"</span>
                                </div>
                            </div>
                        </section>
                    </div>
                }.into_any()
            } else {
                view! {
                    <TocPanel state=state toc_entries=toc_entries toc_full=toc_full />
                }
                .into_any()
            }
        }
        Some(ReaderPanel::Layout) => {
            // Reading prefs here re-renders the panel with fresh selected states.
            let _preferences = ctx.prefs.get();
            view! { <LayoutPanel eligible=can_page /> }.into_any()
        }
        Some(ReaderPanel::More) => view! { <MorePanel state=state /> }.into_any(),
        None => ().into_any(),
    };

    view! {
        <div id="reader-view" class=move || if ctx.reader_paged.get() { "reader-view is-paged" } else { "reader-view" }>
            <button type="button" class="sr-only reader-menu-a11y" on:click=a11y_menu_click>"阅读菜单"</button>
            {move || {
                if let Some(error) = load_error.get() {
                    return view! {
                        <div class="center-state reader-load-error" role="alert">
                            <div class="state-icon"><Icon name="info" size=26 /></div>
                            <h1 class="state-title">{error_title(&error, false)}</h1>
                            <p class="state-copy">{error_message(&error)}</p>
                            {error.detail.clone().map(|detail| view! { <p class="error-detail">{detail}</p> })}
                            <div class="error-actions">
                                <button type="button" class="btn btn-primary" on:click=retry_load>"重试"</button>
                                <button type="button" class="btn btn-secondary" on:click=leave_from_error>"返回书架"</button>
                            </div>
                        </div>
                    }.into_any();
                }
                let hint_for_view = chapter_hint.clone();
                let title_for_view = title.clone();
                view! {
                    {move || state.loading_initial.get().then(|| view! {
                        <div class="center-state reader-booting" role="status">
                            <div class="boot-mark"><Icon name="book" size=28 /></div>
                            <Spinner label="正在翻开书籍" />
                            <p class="state-copy">"正在翻开这本书…"</p>
                        </div>
                    })}
                    <div
                        id="reader-scroll"
                        class="reader-scroll"
                        class:is-restoring=move || state.loading_initial.get()
                        on:click=reader_click
                        on:pointerdown=pointer_down
                        on:pointermove=pointer_move
                        on:pointerup=pointer_up
                        on:pointercancel=pointer_cancel
                    >
                        <article id="reader-content" class="prose" aria-label=format!("《{}》正文", title_for_view)>
                            <For
                                each={move || state.chunks.get().into_iter().collect::<Vec<_>>()}
                                key={|(chunk_no, _)| *chunk_no}
                                children={move |(_, chunk)| view! {
                                    <section class="chunk" data-chunk=chunk.chunk_no aria-label=if chunk.is_main { "正文" } else { "附注" }>
                                        {chunk.blocks.into_iter().map(|block| view! { <BlockView block=block /> }).collect_view()}
                                    </section>
                                }}
                            />
                        </article>
                        <div id="paged-right-margin" aria-hidden="true"></div>
                    </div>
                    {move || has_boot_pill().then(|| view! {
                        <button type="button" class="boot-hint" aria-label="关闭阅读提示" on:click=boot_pill_click>
                            <span class="boot-hint-percent">{current_percent_text()}</span>
                            <span class="boot-hint-dot" aria-hidden="true">"·"</span>
                            <span class="boot-hint-chapter">{hint_for_view.clone()}</span>
                        </button>
                    })}
                    {move || ctx.reader_tools.get().then(|| view! {
                        <header class="reader-topbar" role="toolbar" aria-label="阅读工具栏">
                            <button id="reader-back-button" type="button" class="icon-btn" aria-label="返回书架" on:click=back_click>
                                <Icon name="back" size=24 />
                            </button>
                            <div class="reader-title" title=title_for_view.clone()>{title_for_view.clone()}</div>
                            <button id="reader-more-button" type="button" class="icon-btn reader-more-button" aria-label="更多" aria-haspopup="dialog" on:click=more_click>
                                <Icon name="more" size=24 />
                            </button>
                        </header>
                        <footer class=move || if ctx.reader_paged.get() { "reader-bottombar is-paged" } else { "reader-bottombar" } role="toolbar" aria-label="阅读导航">
                            <div class="bar-group bar-left">
                                <button id="reader-toc-button" type="button" class="bar-btn" aria-label="打开目录" aria-haspopup="dialog" on:click=toc_click>
                                    <Icon name="toc" size=22 />
                                    <span>"目录"</span>
                                </button>
                                {move || ctx.reader_paged.get().then(|| view! {
                                    <button id="reader-prev-page" type="button" class="bar-btn page-turn-btn" aria-label="上一页" on:click=prev_page_click>
                                        <span class="page-arrow" aria-hidden="true">"‹"</span>
                                        <span>"上一页"</span>
                                    </button>
                                })}
                            </div>
                            <span class="reader-progress-center" aria-label=format!("阅读进度 {}", current_percent_text())>
                                {current_percent_text()}
                            </span>
                            <div class="bar-group bar-right">
                                {move || ctx.reader_paged.get().then(|| view! {
                                    <button id="reader-next-page" type="button" class="bar-btn page-turn-btn" aria-label="下一页" on:click=next_page_click>
                                        <span class="page-arrow" aria-hidden="true">"›"</span>
                                        <span>"下一页"</span>
                                    </button>
                                })}
                                <button id="reader-layout-button" type="button" class="bar-btn" aria-label="排版设置" aria-haspopup="dialog" on:click=layout_click>
                                    <span class="aa-mark" aria-hidden="true">"Aa"</span>
                                    <span>"排版"</span>
                                </button>
                            </div>
                        </footer>
                    })}
                    {move || ctx.reader_return_point.get().is_some().then(|| view! {
                        <button
                            type="button"
                            class=move || if ctx.reader_tools.get() { "return-pill with-tools" } else { "return-pill" }
                            aria-label="回到刚才的阅读位置"
                            on:click=move |ev| {
                                ev.stop_propagation();
                                spawn_local(async move {
                                    perform_return(state, ctx).await;
                                });
                            }
                        >
                            <Icon name="return" size=18 />
                            <span>"回到刚才"</span>
                        </button>
                    })}
                    {move || ctx.reader_viewer.get().map(|viewer| {
                        let image_alt = viewer.alt.clone();
                        let caption = viewer.alt.clone();
                        view! {
                        <div class="image-viewer" role="dialog" aria-modal="true" aria-label="图片预览">
                            <div class="image-viewer-backdrop" on:click=move |_| ctx.reader_viewer.set(None)></div>
                            <div class="image-viewer-stage">
                                <img src=viewer.url alt=image_alt draggable="false" />
                            </div>
                            <div class="image-viewer-caption">{caption}</div>
                            <button
                                id="image-viewer-close"
                                type="button"
                                class="image-viewer-close icon-btn"
                                aria-label="关闭大图"
                                on:click=move |_| ctx.reader_viewer.set(None)
                            >
                                <Icon name="close" size=24 />
                            </button>
                        </div>
                    }})}
                }.into_any()
            }}
            {show_panel}
            {move || ctx.reader_save_error.get().then(|| view! {
                <div class="modal-layer save-error-layer" role="presentation">
                    <div class="modal-backdrop"></div>
                    <div class="modal-wrap">
                        <section class="modal-card error-dialog" role="alertdialog" aria-modal="true" aria-labelledby="save-error-title" aria-describedby="save-error-copy">
                            <div class="modal-icon error-icon" aria-hidden="true"><Icon name="info" size=28 /></div>
                            <p class="modal-eyebrow">"位置仍保留在当前页面"</p>
                            <h2 class="modal-title" id="save-error-title">"阅读进度尚未保存"</h2>
                            <p class="modal-copy" id="save-error-copy">"可能是手机存储空间不足，或本地数据暂时不可写。当前位置没有丢失，可以立即重试。"</p>
                            <p class="error-context">"清理一些空间后再点「重试」；退出前我们还会再尝试保存一次。"</p>
                            <div class="modal-actions">
                                <button type="button" class="btn btn-secondary" on:click=dismiss_save_overlay>"暂时留在本页"</button>
                                <button type="button" id="save-error-retry" class="btn btn-primary" on:click=retry_save_click>"重试"</button>
                            </div>
                        </section>
                    </div>
                </div>
            })}
        </div>
    }
}
