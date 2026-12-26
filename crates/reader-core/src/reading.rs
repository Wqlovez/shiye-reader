use crate::{new_session_id, Core, Session};
use image::{DynamicImage, ImageFormat};
use reader_formats as formats;
use reader_model::*;
use reader_store::{now_ms, update_resource_meta, IndexReader, LibraryDb};
use std::collections::HashSet;
use std::fs;
use std::io::Cursor;
use std::path::Path;
use std::sync::atomic::AtomicBool;
use uuid::Uuid;

const PREFS_KEY: &str = "reader.v1";
const IMAGE_MAX_BYTES: usize = 16 * 1024 * 1024;

fn invalid_input(phase: &str, detail: impl Into<String>) -> ReaderError {
    ReaderError::new(ErrorCode::InvalidInput, phase).with_detail(detail.into())
}

fn decode_cursor(cursor: Option<&str>) -> ReaderResult<usize> {
    match cursor {
        None | Some("") => Ok(0),
        Some(value) => value
            .strip_prefix("o:")
            .and_then(|number| number.parse::<usize>().ok())
            .ok_or_else(|| invalid_input("list", "cursor is invalid")),
    }
}

fn encode_cursor(offset: usize) -> String {
    format!("o:{offset}")
}

fn stale_session() -> ReaderError {
    ReaderError::new(ErrorCode::StaleSession, "reading")
}

impl Core {
    // ------------------------------------------------------------------
    // Library
    // ------------------------------------------------------------------

    pub fn list_books(
        &self,
        query: Option<&str>,
        cursor: Option<&str>,
        limit: Option<u32>,
    ) -> ReaderResult<BooksPage> {
        let offset = decode_cursor(cursor)?;
        let limit = limit.unwrap_or(30).clamp(1, 100) as usize;
        let rows = self.library.lock().unwrap().list_books_with_positions()?;
        let needle = query.unwrap_or("").trim().to_lowercase();
        let filtered: Vec<_> = rows
            .into_iter()
            .filter(|row| needle.is_empty() || row.book.title.to_lowercase().contains(&needle))
            .collect();
        let total = filtered.len();
        let page_rows: Vec<_> = filtered.into_iter().skip(offset).take(limit).collect();
        let mut books = Vec::with_capacity(page_rows.len());
        for row in page_rows {
            let book = row.book;
            let mut has_progress = false;
            let mut progress = 0.0f64;
            let mut chapter_title = None;
            if let Some(position) = &row.position {
                if let Ok(locator) = serde_json::from_str::<Locator>(&position.locator_json) {
                    has_progress = true;
                    progress = locator.progress_clamped();
                    chapter_title = position.chapter_title.clone();
                }
            }
            let has_cover = self
                .paths
                .cover_path(&book.id, book.revision)
                .map(|path| path.is_file())
                .unwrap_or(false);
            books.push(BookCard {
                id: book.id,
                format: book.format,
                title: book.title,
                author: book.author,
                encoding: book.encoding,
                size_bytes: book.size_bytes,
                revision: book.revision,
                imported_at: book.imported_at,
                last_opened_at: book.last_opened_at,
                has_cover,
                has_progress,
                progress,
                chapter_title,
            });
        }
        let next_cursor = if offset + books.len() < total {
            Some(encode_cursor(offset + books.len()))
        } else {
            None
        };
        Ok(BooksPage {
            books,
            next_cursor,
            total,
        })
    }

    pub fn get_cover(&self, book_id: &str) -> ReaderResult<Option<Vec<u8>>> {
        let book = {
            let library = self.library.lock().unwrap();
            library.get_book(book_id)?
        };
        let Some(book) = book else {
            return Err(ReaderError::new(ErrorCode::NotFound, "library"));
        };
        let path = self.paths.cover_path(&book.id, book.revision)?;
        match fs::read(path) {
            Ok(bytes) => Ok(Some(bytes)),
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(None),
            Err(error) => {
                Err(ReaderError::new(ErrorCode::Io, "library").with_detail(error.to_string()))
            }
        }
    }

    /// Removes the private copy and reading state. External originals are never
    /// referenced or modified. Repeating removal for the same id is a no-op.
    pub fn remove_book(&self, book_id: &str) -> ReaderResult<()> {
        if Uuid::parse_str(book_id).is_err() {
            return Err(invalid_input("remove", "invalid book id"));
        }
        let queued_at = now_ms();
        {
            let library = self.library.lock().unwrap();
            library.remove_book(book_id, queued_at)?;
        }
        {
            let mut sessions = self.sessions.lock().unwrap();
            sessions.retain(|_, session| session.book_id != book_id);
        }
        match self.paths.remove_book_dir(book_id) {
            Ok(()) => {
                let library = self.library.lock().unwrap();
                let _ = library.clear_pending_delete(book_id);
            }
            Err(_) => {
                // The database transaction already succeeded and the cleanup
                // task is recorded; the next startup retries safely.
            }
        }
        Ok(())
    }

    // ------------------------------------------------------------------
    // Preferences
    // ------------------------------------------------------------------

    pub fn get_settings(&self) -> ReaderResult<ReaderPreferences> {
        let stored = self.library.lock().unwrap().get_setting(PREFS_KEY)?;
        let Some(raw) = stored else {
            return Ok(ReaderPreferences::default());
        };
        Ok(ReaderPreferences::from_stored_json(&raw))
    }

    pub fn save_settings(&self, preferences: ReaderPreferences) -> ReaderResult<ReaderPreferences> {
        let normalized = preferences.normalized()?;
        let raw = serde_json::to_string(&normalized)
            .map_err(|error| ReaderError::internal("settings", error.to_string()))?;
        self.library.lock().unwrap().set_setting(PREFS_KEY, &raw)?;
        Ok(normalized)
    }

    // ------------------------------------------------------------------
    // Sessions and opening books
    // ------------------------------------------------------------------

    fn get_session(&self, session_id: &str) -> ReaderResult<Session> {
        self.sessions
            .lock()
            .unwrap()
            .get(session_id)
            .cloned()
            .ok_or_else(stale_session)
    }

    fn book_record(&self, book_id: &str) -> ReaderResult<reader_store::BookRecord> {
        self.library
            .lock()
            .unwrap()
            .get_book(book_id)?
            .ok_or_else(|| ReaderError::new(ErrorCode::NotFound, "library"))
    }

    pub fn open_book(&self, book_id: &str) -> ReaderResult<OpenBookResponse> {
        let mut book = self.book_record(book_id)?;
        let mut index_path = self.paths.index_path(&book.id, book.revision)?;
        let mut warnings: Vec<String> = Vec::new();
        let mut index_reader = match IndexReader::open(&index_path) {
            Ok(reader) => Some(reader),
            Err(error) if error.code == ErrorCode::IndexCorrupt => None,
            Err(error) => return Err(error),
        };
        // An index that opens but has no usable chunks is also treated as
        // corrupt and rebuilt from the immutable private source.
        if let Some(reader) = &index_reader {
            match reader.stats() {
                Ok(stats) if stats.chunk_count > 0 && stats.total_units > 0 => {}
                _ => index_reader = None,
            }
        }
        if index_reader.is_none() {
            book = self.rebuild_index_from_source(book_id)?;
            index_path = self.paths.index_path(&book.id, book.revision)?;
            index_reader = Some(IndexReader::open(&index_path)?);
        }
        let reader = index_reader.expect("index reader was loaded or rebuilt");
        let stats = reader.stats()?;
        if stats.chunk_count == 0 || stats.total_units == 0 {
            return Err(ReaderError::new(ErrorCode::IndexCorrupt, "reading")
                .with_detail("index contains no readable content"));
        }

        let position = self.library.lock().unwrap().get_position(&book.id)?;
        let mut chapter_title = position
            .as_ref()
            .and_then(|record| record.chapter_title.clone());
        let parsed_locator = position
            .as_ref()
            .and_then(|record| serde_json::from_str::<Locator>(&record.locator_json).ok());
        let mut locator = parsed_locator;
        let mut repaired = false;

        if let Some(mut candidate) = locator.clone() {
            let mut valid = false;
            let same_revision = candidate.revision == book.revision;
            if same_revision {
                if let Some(location) = reader.containing_chunk(candidate.block_no)? {
                    if location.source_key == candidate.source_key
                        && location.occurrence == candidate.occurrence
                    {
                        let chunk = reader.get_chunk(location.chunk_no)?;
                        if let Some(block) = chunk
                            .blocks
                            .iter()
                            .find(|block| block.no == candidate.block_no)
                        {
                            let text = block.canonical_text();
                            let max_units = text.encode_utf16().count() as u32;
                            if candidate.offset_utf16 <= max_units {
                                let snapped = snap_utf16_to_grapheme(&text, candidate.offset_utf16);
                                if snapped != candidate.offset_utf16 {
                                    candidate.offset_utf16 = snapped;
                                    repaired = true;
                                }
                                let quote = grapheme_quote_at(&text, snapped, 32);
                                if candidate.quote != quote {
                                    candidate.quote = quote;
                                    repaired = true;
                                }
                                candidate.progress = candidate.progress_clamped();
                                candidate.v = 1;
                                valid = true;
                            }
                        }
                    }
                }
            }
            if !valid {
                // The index generation changed, the block disappeared, or the
                // old record is malformed. Prefer a local quote match, then
                // nearest whole-book progress, then the chapter start.
                let quote = candidate.quote.clone();
                let progress = candidate.progress_clamped();
                let found = if !quote.is_empty() {
                    reader.find_block_quote(&quote, progress)?
                } else {
                    None
                };
                if let Some(found) = found {
                    candidate = Locator {
                        v: 1,
                        revision: book.revision,
                        source_key: found.source_key,
                        occurrence: found.occurrence,
                        block_no: found.block_no,
                        offset_utf16: found.offset_utf16,
                        quote,
                        progress: found.progress,
                    };
                    repaired = true;
                    warnings.push("已定位到上次阅读位置附近".into());
                } else if let Some(chunk_no) = reader.chunk_for_progress(progress)? {
                    let chunk = reader.get_chunk(chunk_no)?;
                    if let Some(block) = chunk.blocks.first() {
                        let text = block.canonical_text();
                        let snapped = snap_utf16_to_grapheme(&text, 0);
                        candidate = Locator {
                            v: 1,
                            revision: book.revision,
                            source_key: chunk.source_key.clone(),
                            occurrence: chunk.occurrence,
                            block_no: block.no,
                            offset_utf16: snapped,
                            quote: grapheme_quote_at(&text, snapped, 32),
                            progress: if chunk.total_units > 0 {
                                (chunk.main_start as f64 / chunk.total_units as f64).clamp(0.0, 1.0)
                            } else {
                                progress
                            },
                        };
                        repaired = true;
                        warnings.push("已定位到上次阅读位置附近".into());
                    }
                }
            }
            locator = Some(candidate);
        }

        // Persist repaired positions right away; this is a normal position
        // update, not a new reading session, so it does not create sequence 0.
        if repaired {
            if let Some(candidate) = &locator {
                if candidate.revision == book.revision
                    && reader.containing_chunk(candidate.block_no)?.is_some()
                {
                    let new_chapter = match reader.containing_chunk(candidate.block_no)? {
                        Some(location) if location.is_main => reader
                            .chapter_for_block(candidate.block_no)?
                            .or_else(|| chapter_title.clone()),
                        _ => chapter_title.clone(),
                    };
                    if let Ok(json) = serde_json::to_string(candidate) {
                        let _ = self.library.lock().unwrap().upsert_position(
                            &book.id,
                            &json,
                            new_chapter.as_deref(),
                            now_ms(),
                        );
                        chapter_title = new_chapter;
                    }
                } else {
                    locator = None;
                    repaired = false;
                }
            }
        }

        let first_chunk = if let Some(candidate) = &locator {
            reader
                .containing_chunk(candidate.block_no)?
                .map(|location| location.chunk_no)
        } else {
            None
        }
        .or(reader.chunk_for_progress(0.0)?)
        .or(Some(0));
        let first_chunk = first_chunk.ok_or_else(|| {
            ReaderError::new(ErrorCode::IndexCorrupt, "reading").with_detail("no readable chunk")
        })?;
        if locator
            .as_ref()
            .and_then(|candidate| reader.containing_chunk(candidate.block_no).ok().flatten())
            .is_none()
        {
            locator = None;
        }
        let chapter_title = if chapter_title.is_none() {
            reader
                .get_chunk(first_chunk)?
                .blocks
                .first()
                .and_then(|block| reader.chapter_for_block(block.no).ok().flatten())
        } else {
            chapter_title
        };
        let last_main_progress = locator
            .as_ref()
            .map(|candidate| candidate.progress_clamped())
            .unwrap_or(0.0);
        let session_id = new_session_id();
        self.sessions.lock().unwrap().insert(
            session_id.clone(),
            Session {
                book_id: book.id.clone(),
                revision: book.revision,
                index_path,
                last_sequence: 0,
                last_main_progress,
                confirmed: false,
                last_chapter_title: chapter_title.clone(),
            },
        );
        Ok(OpenBookResponse {
            session_id,
            book_id: book.id,
            title: book.title,
            author: book.author,
            format: book.format,
            revision: book.revision,
            locator,
            first_chunk,
            total_units: stats.total_units,
            chapter_title,
            warnings,
        })
    }

    /// Marks a session's first screen as presented. Opening timestamps update
    /// only once per session; repeated calls are idempotent.
    pub fn confirm_open(&self, session_id: &str) -> ReaderResult<()> {
        let mut sessions = self.sessions.lock().unwrap();
        let session = sessions.get_mut(session_id).ok_or_else(stale_session)?;
        if session.confirmed {
            return Ok(());
        }
        let book_id = session.book_id.clone();
        self.library
            .lock()
            .unwrap()
            .set_last_opened(&book_id, now_ms())?;
        session.confirmed = true;
        Ok(())
    }

    pub fn get_chunk(&self, session_id: &str, chunk_no: u32) -> ReaderResult<Chunk> {
        let session = self.get_session(session_id)?;
        let reader = IndexReader::open(&session.index_path)?;
        let row = reader.get_chunk(chunk_no)?;
        Ok(Chunk {
            chunk_no: row.chunk_no,
            source_key: row.source_key,
            occurrence: row.occurrence,
            is_main: row.is_main,
            prev: row.prev,
            next: row.next,
            blocks: row.blocks,
            main_start: row.main_start,
            main_units: row.main_units,
            total_units: row.total_units,
        })
    }

    pub fn get_toc(
        &self,
        session_id: &str,
        cursor: Option<&str>,
        limit: Option<u32>,
    ) -> ReaderResult<TocPage> {
        let session = self.get_session(session_id)?;
        let offset = decode_cursor(cursor)?;
        let limit = limit.unwrap_or(50).clamp(1, 100);
        let reader = IndexReader::open(&session.index_path)?;
        let (rows, total) = reader.get_toc(offset as u32, limit)?;
        let entries: Vec<TocEntry> = rows
            .into_iter()
            .map(|row| TocEntry {
                ordinal: row.ordinal,
                depth: row.depth,
                title: row.title,
                target_id: row.target_id,
                block_no: row.block_no,
            })
            .collect();
        let next_cursor = if offset + entries.len() < total as usize {
            Some(encode_cursor(offset + entries.len()))
        } else {
            None
        };
        Ok(TocPage {
            entries,
            next_cursor,
            total,
        })
    }

    pub fn resolve_target(
        &self,
        session_id: &str,
        target_id: &str,
    ) -> ReaderResult<ResolvedTarget> {
        let session = self.get_session(session_id)?;
        let reader = IndexReader::open(&session.index_path)?;
        let row = reader.resolve_target(target_id)?;
        Ok(ResolvedTarget {
            target_id: row.target_id,
            block_no: row.block_no,
            offset_utf16: row.offset_utf16,
            chunk_no: row.chunk_no,
            is_main: row.is_main,
            source_key: row.source_key,
            occurrence: row.occurrence,
            fragment: row.fragment,
        })
    }

    // ------------------------------------------------------------------
    // Position persistence
    // ------------------------------------------------------------------

    pub fn save_position(
        &self,
        session_id: &str,
        sequence: u64,
        locator: &Locator,
    ) -> ReaderResult<SavePositionResult> {
        let session = self.get_session(session_id)?;
        if session.revision != locator.revision {
            return Err(stale_session().with_detail("locator revision does not match session"));
        }
        if locator.v != 1 || !locator.progress.is_finite() {
            return Err(invalid_input("save", "invalid locator"));
        }
        let reader = IndexReader::open(&session.index_path)?;
        let location = reader
            .containing_chunk(locator.block_no)?
            .ok_or_else(|| ReaderError::new(ErrorCode::InvalidTarget, "save"))?;
        if location.source_key != locator.source_key || location.occurrence != locator.occurrence {
            return Err(ReaderError::new(ErrorCode::InvalidTarget, "save")
                .with_detail("locator source does not match its block"));
        }
        let chunk = reader.get_chunk(location.chunk_no)?;
        let block = chunk
            .blocks
            .iter()
            .find(|block| block.no == locator.block_no)
            .ok_or_else(|| ReaderError::new(ErrorCode::InvalidTarget, "save"))?;
        let text = block.canonical_text();
        let max_units = text.encode_utf16().count() as u32;
        if locator.offset_utf16 > max_units {
            return Err(ReaderError::new(ErrorCode::InvalidTarget, "save")
                .with_detail("locator offset exceeds canonical block text"));
        }
        let snapped = snap_utf16_to_grapheme(&text, locator.offset_utf16);
        let quote = grapheme_quote_at(&text, snapped, 32);
        let computed_main_progress = if location.is_main && location.total_units > 0 {
            (location.main_start as f64
                + location.units_before_block as f64
                + (snapped.min(location.block_units as u32) as f64))
                / location.total_units as f64
        } else {
            session.last_main_progress
        }
        .clamp(0.0, 1.0);
        let chapter_from_index = if location.is_main {
            reader.chapter_for_block(locator.block_no)?
        } else {
            None
        };

        let mut sessions = self.sessions.lock().unwrap();
        let Some(current) = sessions.get_mut(session_id) else {
            return Err(stale_session());
        };
        if current.revision != session.revision {
            return Err(stale_session());
        }
        if sequence == 0 || sequence <= current.last_sequence {
            return Ok(SavePositionResult {
                accepted_sequence: current.last_sequence,
                accepted: false,
                progress: current.last_main_progress,
                chapter_title: current.last_chapter_title.clone(),
                updated_at: now_ms(),
            });
        }
        let main_progress = if location.is_main {
            computed_main_progress
        } else {
            current.last_main_progress
        };
        let chapter_title = chapter_from_index.or_else(|| current.last_chapter_title.clone());
        let stored_locator = Locator {
            v: 1,
            revision: session.revision,
            source_key: location.source_key.clone(),
            occurrence: location.occurrence,
            block_no: locator.block_no,
            offset_utf16: snapped,
            quote,
            progress: main_progress,
        };
        let json = serde_json::to_string(&stored_locator)
            .map_err(|error| ReaderError::internal("save", error.to_string()))?;
        let updated_at = now_ms();
        self.library.lock().unwrap().upsert_position(
            &session.book_id,
            &json,
            chapter_title.as_deref(),
            updated_at,
        )?;
        current.last_sequence = sequence;
        current.last_main_progress = main_progress;
        current.last_chapter_title = chapter_title.clone();
        Ok(SavePositionResult {
            accepted_sequence: sequence,
            accepted: true,
            progress: main_progress,
            chapter_title,
            updated_at,
        })
    }

    /// Closes a session. If a final position is supplied it is persisted first;
    /// a failed save keeps the session open so the caller can retry.
    pub fn close_book(
        &self,
        session_id: &str,
        final_position: Option<&Locator>,
    ) -> ReaderResult<()> {
        let session = self.get_session(session_id)?;
        if let Some(locator) = final_position {
            let sequence = session.last_sequence.saturating_add(1);
            self.save_position(session_id, sequence, locator)?;
        }
        self.sessions.lock().unwrap().remove(session_id);
        Ok(())
    }

    // ------------------------------------------------------------------
    // Images and missing Markdown attachments
    // ------------------------------------------------------------------

    pub fn get_image(
        &self,
        session_id: &str,
        resource_id: &str,
        size_class: &str,
    ) -> ReaderResult<(Vec<u8>, String)> {
        let session = self.get_session(session_id)?;
        let reader = IndexReader::open(&session.index_path)?;
        let Some(resource) = reader.resource(resource_id)? else {
            return Err(ReaderError::new(ErrorCode::ResourceUnavailable, "image"));
        };
        let path = match resource.kind.as_str() {
            "epub" | "inline" => {
                self.paths
                    .inline_resource_path(&session.book_id, session.revision, resource_id)?
            }
            "attachment" => {
                let asset_id = {
                    let library = self.library.lock().unwrap();
                    library.attachment_asset_id(&session.book_id, &resource.ref_key)?
                };
                let Some(asset_id) = asset_id else {
                    return Err(ReaderError::new(ErrorCode::ResourceUnavailable, "image"));
                };
                self.paths.attachment_path(&session.book_id, &asset_id)?
            }
            _ => return Err(ReaderError::new(ErrorCode::ResourceUnavailable, "image")),
        };
        let metadata = fs::metadata(&path)
            .map_err(|_| ReaderError::new(ErrorCode::ResourceUnavailable, "image"))?;
        if metadata.len() as usize > IMAGE_MAX_BYTES {
            return Err(ReaderError::new(ErrorCode::LimitExceeded, "image"));
        }
        let bytes = fs::read(&path)
            .map_err(|_| ReaderError::new(ErrorCode::ResourceUnavailable, "image"))?;
        let max_edge = match size_class {
            "thumbnail" => 320,
            "reading" => 2048,
            _ => return Err(invalid_input("image", "unknown size class")),
        };
        resize_for_read(&bytes, max_edge)
    }

    /// Validates a user-chosen image for a missing Markdown local attachment
    /// and binds it to the logical reference in the book's private storage.
    pub fn bind_image(
        &self,
        session_id: &str,
        resource_id: &str,
        staged_file: &Path,
    ) -> ReaderResult<ImageBinding> {
        let session = self.get_session(session_id)?;
        let book = self.book_record(&session.book_id)?;
        if book.format != BookFormat::Md {
            return Err(invalid_input(
                "image",
                "only Markdown local references can be bound",
            ));
        }
        let reader = IndexReader::open(&session.index_path)?;
        let Some(resource) = reader.resource(resource_id)? else {
            return Err(
                ReaderError::new(ErrorCode::InvalidInput, "image").with_detail("unknown resource")
            );
        };
        if resource.kind != "attachment" {
            return Err(invalid_input(
                "image",
                "resource is not a bindable attachment",
            ));
        }
        let metadata = fs::metadata(staged_file)
            .map_err(|_| ReaderError::new(ErrorCode::ResourceUnavailable, "image"))?;
        if metadata.len() == 0 || metadata.len() as usize > IMAGE_MAX_BYTES {
            return Err(ReaderError::new(ErrorCode::LimitExceeded, "image")
                .with_detail("图片超过 16 MiB 上限"));
        }
        let bytes = fs::read(staged_file)
            .map_err(|_| ReaderError::new(ErrorCode::ResourceUnavailable, "image"))?;
        let meta =
            formats::validate_image_bytes(&bytes, IMAGE_MAX_BYTES).map_err(|mut error| {
                error.phase = "image".into();
                error
            })?;
        let asset_id = Uuid::new_v4().to_string();
        let target = self.paths.attachment_path(&session.book_id, &asset_id)?;
        if let Some(parent) = target.parent() {
            fs::create_dir_all(parent).map_err(|error| {
                ReaderError::new(ErrorCode::Io, "image").with_detail(error.to_string())
            })?;
        }
        fs::write(&target, &bytes).map_err(|error| {
            ReaderError::new(ErrorCode::Io, "image").with_detail(error.to_string())
        })?;
        let previous = {
            let library = self.library.lock().unwrap();
            library.upsert_attachment(&session.book_id, &resource.ref_key, &asset_id, &meta.mime)?
        };
        if let Some(previous) = previous {
            if previous != asset_id {
                if let Ok(old_path) = self.paths.attachment_path(&session.book_id, &previous) {
                    let _ = fs::remove_file(old_path);
                }
            }
        }
        update_resource_meta(
            &session.index_path,
            resource_id,
            &meta.mime,
            meta.width,
            meta.height,
        )?;
        Ok(ImageBinding {
            resource_id: resource_id.to_string(),
            width: meta.width,
            height: meta.height,
            mime: meta.mime,
        })
    }

    // ------------------------------------------------------------------
    // Index repair
    // ------------------------------------------------------------------

    /// Rebuilds one revision from the private source, keeping the library
    /// record and book id stable. The old generation is removed only after the
    /// new database is validated and the library transaction succeeds.
    fn rebuild_index_from_source(&self, book_id: &str) -> ReaderResult<reader_store::BookRecord> {
        let _maintenance = self.maintenance.lock().unwrap();
        let mut book = self.book_record(book_id)?;
        let source = self.paths.source_path(book_id)?;
        if !source.is_file() {
            return Err(ReaderError::new(ErrorCode::SourceMissing, "repair")
                .with_action("relink")
                .with_detail("本地副本缺失，请重新关联原文件"));
        }
        let display_name = format!("{}.{}", book.title, book.format.as_str());
        let cancel = AtomicBool::new(false);
        let parsed = formats::parse_book(
            book.format,
            &source,
            &ParseOptions {
                encoding: book.encoding.clone(),
            },
            &cancel,
            &display_name,
        )?;
        let new_revision = book.revision.saturating_add(1);
        let book_dir = self.paths.book_dir(book_id)?;
        let temporary = book_dir.join(format!(
            "rev-{new_revision}.building-{}",
            Uuid::new_v4().simple()
        ));
        if let Err(error) = reader_store::write_revision(&temporary, &parsed) {
            let _ = reader_store::remove_dir_if_exists(&temporary);
            return Err(error);
        }
        // Validate before switching any persisted pointer.
        let built_index = temporary.join("index.db");
        if let Err(error) = IndexReader::open(&built_index).and_then(|reader| reader.stats()) {
            let _ = reader_store::remove_dir_if_exists(&temporary);
            return Err(error);
        }
        let target = self.paths.revision_dir(book_id, new_revision)?;
        if target.exists() {
            let _ = reader_store::remove_dir_if_exists(&target);
        }
        if let Err(error) = fs::rename(&temporary, &target) {
            let _ = reader_store::remove_dir_if_exists(&temporary);
            return Err(ReaderError::new(ErrorCode::Io, "repair").with_detail(error.to_string()));
        }
        let update_result = {
            let library = self.library.lock().unwrap();
            library.update_revision(
                book_id,
                new_revision,
                parsed.encoding.as_deref(),
                Some(&book.title),
                parsed.author.as_deref(),
            )
        };
        if let Err(error) = update_result {
            let _ = reader_store::remove_dir_if_exists(&target);
            return Err(error);
        }
        let old_revision = book.revision;
        book.revision = new_revision;
        if parsed.encoding.is_some() {
            book.encoding = parsed.encoding;
        }
        if let Ok(old_dir) = self.paths.revision_dir(book_id, old_revision) {
            if old_dir != target {
                let _ = reader_store::remove_dir_if_exists(&old_dir);
            }
        }
        // Remove any stale building directories left by a previous crash.
        if let Ok(entries) = fs::read_dir(&book_dir) {
            for entry in entries.flatten() {
                let name = entry.file_name().to_string_lossy().to_string();
                if name.contains(".building-") {
                    let _ = reader_store::remove_dir_if_exists(&entry.path());
                }
            }
        }
        Ok(book)
    }
}

fn resize_for_read(bytes: &[u8], max_edge: u32) -> ReaderResult<(Vec<u8>, String)> {
    if bytes.is_empty() || bytes.len() > IMAGE_MAX_BYTES {
        return Err(ReaderError::new(ErrorCode::LimitExceeded, "image"));
    }
    let kind = match image::guess_format(bytes) {
        Ok(ImageFormat::Jpeg) => ImageFormat::Jpeg,
        Ok(ImageFormat::Png) => ImageFormat::Png,
        Ok(ImageFormat::WebP) => ImageFormat::WebP,
        _ => return Err(ReaderError::new(ErrorCode::ResourceUnavailable, "image")),
    };
    let mut limits = image::Limits::default();
    limits.max_image_width = Some(8_192);
    limits.max_image_height = Some(8_192);
    limits.max_alloc = Some(96 * 1024 * 1024);
    let mut reader = image::ImageReader::with_format(Cursor::new(bytes), kind);
    reader.limits(limits);
    let image = reader.decode().map_err(|error| match error {
        image::ImageError::Limits(_) => ReaderError::new(ErrorCode::LimitExceeded, "image"),
        _ => ReaderError::new(ErrorCode::ResourceUnavailable, "image"),
    })?;
    if image.width() == 0
        || image.height() == 0
        || image.width() > 8_192
        || image.height() > 8_192
        || image.width() as u64 * image.height() as u64 > 16_000_000
    {
        return Err(ReaderError::new(ErrorCode::LimitExceeded, "image"));
    }
    let resized = if image.width() > max_edge || image.height() > max_edge {
        image.thumbnail(max_edge, max_edge)
    } else {
        image
    };
    let mut cursor = Cursor::new(Vec::new());
    if resized.color().has_alpha() {
        let rgba = resized.to_rgba8();
        DynamicImage::ImageRgba8(rgba)
            .write_to(&mut cursor, ImageFormat::Png)
            .map_err(|error| ReaderError::internal("image", error.to_string()))?;
        Ok((cursor.into_inner(), "image/png".into()))
    } else {
        let rgb = resized.to_rgb8();
        DynamicImage::ImageRgb8(rgb)
            .write_to(&mut cursor, ImageFormat::Jpeg)
            .map_err(|error| ReaderError::internal("image", error.to_string()))?;
        Ok((cursor.into_inner(), "image/jpeg".into()))
    }
}

#[allow(dead_code)]
fn _ensure_library_type_is_used(_: &LibraryDb, _: &HashSet<String>) {}
