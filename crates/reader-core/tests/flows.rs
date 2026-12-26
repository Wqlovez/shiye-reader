use reader_core::Core;
use reader_model::*;
use std::fs;
use std::path::{Path, PathBuf};
use tempfile::TempDir;

fn fixture(path: &str) -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../../tests/fixtures")
        .join(path)
}

struct Harness {
    _temp: TempDir,
    root: PathBuf,
    core: Core,
}

impl Harness {
    fn new() -> Self {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path().join("private");
        let core = Core::open(&root).unwrap();
        Self {
            _temp: temp,
            root,
            core,
        }
    }

    fn reopen(&mut self) {
        // A Core cannot be dropped in place, so replace it with a fresh open.
        let new_core = Core::open(&self.root).unwrap();
        let old = std::mem::replace(&mut self.core, new_core);
        drop(old);
    }

    /// Simulates the native picker: copy one local file into the task's
    /// preallocated staging directory, then report the picked document.
    fn stage(&self, source: &Path, display_name: &str) -> ImportSnapshot {
        let snapshot = self.core.create_import_job().unwrap();
        let staging = self.core.staging_dir_for_job(&snapshot.job_id).unwrap();
        fs::create_dir_all(&staging).unwrap();
        fs::copy(source, staging.join("source")).unwrap();
        self.core.mark_copying(&snapshot.job_id).unwrap();
        self.core
            .on_picked(
                &snapshot.job_id,
                PickedDocument {
                    cancelled: false,
                    display_name: Some(display_name.to_string()),
                    mime: None,
                    size: fs::metadata(source).ok().map(|meta| meta.len()),
                },
            )
            .unwrap();
        self.core.process_picked_import(&snapshot.job_id).unwrap();
        self.core.get_import(&snapshot.job_id).unwrap()
    }

    fn import_with_confirm(
        &self,
        source: &Path,
        display_name: &str,
        format: BookFormat,
        encoding: &str,
    ) -> ImportSnapshot {
        let snapshot = self.stage(source, display_name);
        if snapshot.phase == ImportPhase::Preview {
            let preview = self
                .core
                .preview_text_for_job(&snapshot.job_id, format, encoding)
                .unwrap();
            assert!(!preview.snippets.is_empty());
            self.core
                .confirm_text(&snapshot.job_id, format, encoding)
                .unwrap();
            self.core.get_import(&snapshot.job_id).unwrap()
        } else {
            snapshot
        }
    }

    fn import_fixture(&self, path: &str) -> ImportSnapshot {
        let snapshot = self.stage(&fixture(path), path.rsplit('/').next().unwrap());
        if snapshot.phase == ImportPhase::Preview {
            let format = snapshot.format.unwrap_or(BookFormat::Txt);
            let encoding = snapshot.encoding.clone().unwrap_or_else(|| "utf-8".into());
            self.core
                .confirm_text(&snapshot.job_id, format, &encoding)
                .unwrap();
            self.core.get_import(&snapshot.job_id).unwrap()
        } else {
            snapshot
        }
    }
}

fn ready_book(snapshot: ImportSnapshot) -> String {
    assert_eq!(snapshot.phase, ImportPhase::Ready, "{snapshot:?}");
    snapshot.book_id.expect("ready snapshot must have book id")
}

fn locator_for(target: &ResolvedTarget, revision: u32, quote: &str, progress: f64) -> Locator {
    Locator {
        v: 1,
        revision,
        source_key: target.source_key.clone(),
        occurrence: target.occurrence,
        block_no: target.block_no,
        offset_utf16: target.offset_utf16,
        quote: quote.to_string(),
        progress,
    }
}

#[test]
fn gb18030_import_continue_reading_dedupe_and_remove() {
    let mut h = Harness::new();
    let fixture_path = fixture("txt/gb18030_chapters.txt");
    let snapshot = h.stage(&fixture_path, "gb18030_chapters.txt");
    assert_eq!(snapshot.phase, ImportPhase::Preview);
    assert_eq!(snapshot.format, Some(BookFormat::Txt));
    assert!(!snapshot.encoding_candidates.is_empty());
    let encoding = snapshot.encoding.clone().unwrap();
    let preview = h
        .core
        .preview_text_for_job(&snapshot.job_id, BookFormat::Txt, &encoding)
        .unwrap();
    assert!(preview.snippets[0].text.contains("第一章"));
    h.core
        .confirm_text(&snapshot.job_id, BookFormat::Txt, &encoding)
        .unwrap();
    let snapshot = h.core.get_import(&snapshot.job_id).unwrap();
    let book_id = ready_book(snapshot.clone());
    assert_eq!(snapshot.title.as_deref(), Some("gb18030_chapters"));
    assert_eq!(
        h.core.get_import(&snapshot.job_id).unwrap().phase,
        ImportPhase::Ready
    );
    assert_eq!(
        h.core.get_import(&snapshot.job_id).unwrap().event_no,
        snapshot.event_no
    );

    let page = h.core.list_books(None, None, None).unwrap();
    assert_eq!(page.total, 1);
    assert_eq!(page.books[0].title, "gb18030_chapters");
    assert_eq!(page.books[0].format, BookFormat::Txt);
    assert!(!page.books[0].has_progress);
    assert!(!page.books[0].has_cover);

    let opened = h.core.open_book(&book_id).unwrap();
    assert!(opened.locator.is_none());
    assert_eq!(opened.first_chunk, 0);
    assert_eq!(opened.title, "gb18030_chapters");
    assert!(opened.total_units > 0);
    let session = opened.session_id.clone();
    let revision = opened.revision;
    let chunk = h.core.get_chunk(&session, opened.first_chunk).unwrap();
    assert!(chunk.blocks.len() >= 10);
    assert_eq!(chunk.prev, None);
    assert!(chunk.next.is_none());
    let toc = h.core.get_toc(&session, None, None).unwrap();
    assert_eq!(
        toc.entries
            .iter()
            .map(|entry| entry.title.as_str())
            .collect::<Vec<_>>(),
        vec!["第一章 清晨", "第二章 雨后的石桥", "第三章 归途"]
    );
    assert!(toc.next_cursor.is_none());
    let second = h
        .core
        .resolve_target(&session, &toc.entries[1].target_id)
        .unwrap();
    assert_eq!(second.fragment, "h1");
    let second_chunk = h.core.get_chunk(&session, second.chunk_no).unwrap();
    let second_block = second_chunk
        .blocks
        .iter()
        .find(|block| block.no == second.block_no)
        .unwrap();
    assert_eq!(second_block.canonical_text(), "第二章 雨后的石桥");

    let target_locator = locator_for(&second, revision, "第二章 雨后的石桥", 0.0);
    let saved = h.core.save_position(&session, 1, &target_locator).unwrap();
    assert!(saved.accepted);
    assert_eq!(saved.accepted_sequence, 1);
    assert_eq!(saved.chapter_title.as_deref(), Some("第二章 雨后的石桥"));
    assert!(saved.progress > 0.0 && saved.progress < 1.0);
    let stale = h.core.save_position(&session, 1, &target_locator).unwrap();
    assert!(!stale.accepted);
    assert_eq!(stale.accepted_sequence, 1);
    h.core.confirm_open(&session).unwrap();
    h.core.confirm_open(&session).unwrap();
    let page = h.core.list_books(None, None, None).unwrap();
    assert!(page.books[0].has_progress);
    assert_eq!(
        page.books[0].chapter_title.as_deref(),
        Some("第二章 雨后的石桥")
    );
    assert!((page.books[0].progress - saved.progress).abs() < 1e-9);
    assert!(page.books[0].last_opened_at.is_some());
    h.core.close_book(&session, None).unwrap();

    // Simulate restarting the process. The original user file is no longer
    // referenced; the private copy and SQLite state are sufficient.
    h.reopen();
    let page = h.core.list_books(None, None, None).unwrap();
    let reopened = h.core.open_book(&book_id).unwrap();
    let locator = reopened.locator.clone().unwrap();
    assert_eq!(locator.block_no, second.block_no);
    assert_eq!(locator.source_key, "main");
    assert_eq!(reopened.first_chunk, second.chunk_no);
    assert_eq!(reopened.chapter_title.as_deref(), Some("第二章 雨后的石桥"));
    assert!(reopened.warnings.is_empty());
    let reopened_session = reopened.session_id.clone();

    // Same format + same bytes deduplicates to the existing book and preserves
    // its progress. The same bytes under MD are a different book.
    let duplicate = h.stage(&fixture_path, "renamed-copy.txt");
    assert_eq!(duplicate.phase, ImportPhase::Existing);
    assert_eq!(duplicate.book_id.as_deref(), Some(book_id.as_str()));
    assert!(!h
        .core
        .paths()
        .staging_dir(&duplicate.job_id)
        .unwrap()
        .exists());
    let page = h.core.list_books(None, None, None).unwrap();
    assert_eq!(page.total, 1);
    assert_eq!(
        page.books[0].chapter_title.as_deref(),
        Some("第二章 雨后的石桥")
    );

    let as_markdown =
        h.import_with_confirm(&fixture_path, "same-bytes.md", BookFormat::Md, &encoding);
    assert_eq!(as_markdown.phase, ImportPhase::Ready);
    let md_id = ready_book(as_markdown);
    assert_ne!(md_id, book_id);
    let page = h.core.list_books(None, None, None).unwrap();
    assert_eq!(page.total, 2);
    // Search is case-insensitive and operates on the title.
    let found = h.core.list_books(Some("GB18030"), None, Some(1)).unwrap();
    assert_eq!(found.total, 1);
    assert_eq!(found.books[0].id, book_id);
    let paged = h.core.list_books(None, None, Some(1)).unwrap();
    assert_eq!(paged.books.len(), 1);
    assert!(paged.next_cursor.is_some());
    let rest = h
        .core
        .list_books(None, paged.next_cursor.as_deref(), Some(1))
        .unwrap();
    assert_eq!(rest.books.len(), 1);
    assert!(rest.next_cursor.is_none());

    h.core.remove_book(&book_id).unwrap();
    h.core.remove_book(&book_id).unwrap();
    assert!(h
        .core
        .list_books(Some("gb18030"), None, None)
        .unwrap()
        .books
        .is_empty());
    assert!(!h.core.paths().book_dir(&book_id).unwrap().exists());
    // A stale session is rejected and never resurrects the removed copy.
    assert_eq!(
        h.core
            .get_chunk(&reopened_session, reopened.first_chunk)
            .unwrap_err()
            .code,
        ErrorCode::StaleSession
    );
    assert_eq!(h.core.list_books(None, None, None).unwrap().total, 1);
}

#[test]
fn markdown_import_images_binding_and_toc_jumps() {
    let h = Harness::new();
    let snapshot = h.import_fixture("md/walking_notes.md");
    let book_id = ready_book(snapshot.clone());
    assert_eq!(snapshot.title.as_deref(), Some("行走笔记"));
    assert!(snapshot.warnings.is_empty());
    let opened = h.core.open_book(&book_id).unwrap();
    assert_eq!(opened.title, "行走笔记");
    let session = opened.session_id.clone();
    let revision = opened.revision;
    let toc = h.core.get_toc(&session, None, None).unwrap();
    assert_eq!(toc.entries.len(), 4);
    assert_eq!(toc.entries[2].title, "清单");

    // Collect all chunks in reading order.
    let mut all_blocks: Vec<Block> = Vec::new();
    let mut next = Some(opened.first_chunk);
    let mut chunk_count = 0;
    while let Some(number) = next {
        let chunk = h.core.get_chunk(&session, number).unwrap();
        all_blocks.extend(chunk.blocks.clone());
        next = chunk.next;
        chunk_count += 1;
        assert!(chunk_count < 1_000);
    }
    let code = all_blocks
        .iter()
        .find_map(|block| match &block.kind {
            BlockKind::Code { language, text } => Some((language.clone(), text.clone())),
            _ => None,
        })
        .unwrap();
    assert_eq!(code.0.as_deref(), Some("rust"));
    assert!(code.1.contains("println!(\"出发\");"));
    assert!(all_blocks
        .iter()
        .any(|block| matches!(block.kind, BlockKind::Table { .. })));
    let task_blocks: Vec<_> = all_blocks
        .iter()
        .filter_map(|block| match &block.kind {
            BlockKind::ListItem {
                checked, inlines, ..
            } => Some((*checked, inlines_text(inlines))),
            _ => None,
        })
        .collect();
    assert!(task_blocks
        .iter()
        .any(|(checked, text)| *checked == Some(true) && text == "带水"));
    assert!(task_blocks
        .iter()
        .any(|(checked, text)| *checked == Some(false) && text == "带地图"));

    // Locate the local image placeholder and bind a user-chosen file.
    let mut local_image: Option<(String, String)> = None;
    for block in &all_blocks {
        let inlines: Option<&[Inline]> = block.kind.inlines();
        if let Some(inlines) = inlines {
            for inline in inlines {
                if let Inline::Image {
                    resource_id: Some(id),
                    alt,
                    bindable: true,
                    ..
                } = inline
                {
                    local_image = Some((id.clone(), alt.clone()));
                }
            }
        }
    }
    let (resource_id, alt) = local_image.expect("local image placeholder");
    assert_eq!(alt, "路线图");
    assert_eq!(
        h.core
            .get_image(&session, &resource_id, "reading")
            .unwrap_err()
            .code,
        ErrorCode::ResourceUnavailable
    );
    let binding = h
        .core
        .bind_image(&session, &resource_id, &fixture("md/images/route.png"))
        .unwrap();
    assert_eq!(binding.width, 120);
    assert_eq!(binding.height, 120);
    assert_eq!(binding.mime, "image/png");
    let (bytes, mime) = h.core.get_image(&session, &resource_id, "reading").unwrap();
    assert!(mime == "image/png" || mime == "image/jpeg");
    assert!(bytes.len() > 100);
    let (thumb, _) = h
        .core
        .get_image(&session, &resource_id, "thumbnail")
        .unwrap();
    assert!(!thumb.is_empty());
    assert_eq!(
        h.core
            .get_image(&session, &resource_id, "bad_class")
            .unwrap_err()
            .code,
        ErrorCode::InvalidInput
    );

    // External and unresolved schemes are never returned as executable URLs.
    let external = all_blocks
        .iter()
        .find(|block| block.canonical_text().contains("img src"))
        .unwrap()
        .canonical_text();
    assert!(external.contains("onerror"));

    // Save a position inside the table (offset 0 is a legal grapheme boundary)
    // and close with an explicit final position.
    let first_target = h
        .core
        .resolve_target(&session, &toc.entries[0].target_id)
        .unwrap();
    h.core
        .save_position(
            &session,
            1,
            &locator_for(&first_target, revision, "行走笔记", 0.0),
        )
        .unwrap();
    let chapter2 = h
        .core
        .resolve_target(&session, &toc.entries[1].target_id)
        .unwrap();
    let mut final_pos = locator_for(&chapter2, revision, "清单", 0.0);
    final_pos.offset_utf16 = 0;
    h.core.close_book(&session, Some(&final_pos)).unwrap();
    assert_eq!(
        h.core.get_chunk(&session, 0).unwrap_err().code,
        ErrorCode::StaleSession
    );
    let reopened = h.core.open_book(&book_id).unwrap();
    let saved = reopened.locator.unwrap();
    assert_eq!(saved.block_no, chapter2.block_no);
    assert_eq!(reopened.first_chunk, chapter2.chunk_no);
    // Binding persists across sessions and restarts.
    let (again, _) = h
        .core
        .get_image(&reopened.session_id, &resource_id, "thumbnail")
        .unwrap();
    assert!(!again.is_empty());
    let toc_after = h.core.get_toc(&reopened.session_id, None, None).unwrap();
    let repeat = h
        .core
        .resolve_target(&reopened.session_id, &toc_after.entries[2].target_id)
        .unwrap();
    assert!(repeat.block_no > first_target.block_no);
}

#[test]
fn epub_import_progress_auxiliary_document_cover_and_recode_rejection() {
    let h = Harness::new();
    let snapshot = h.import_fixture("epub/epub3.epub");
    assert!(snapshot
        .warnings
        .iter()
        .any(|warning| warning.contains("图片")));
    let book_id = ready_book(snapshot);
    let opened = h.core.open_book(&book_id).unwrap();
    assert_eq!(opened.title, "江南日记");
    assert_eq!(opened.author.as_deref(), Some("林溪"));
    assert_eq!(opened.format, BookFormat::Epub);
    let session = opened.session_id.clone();
    let toc = h.core.get_toc(&session, None, None).unwrap();
    assert_eq!(
        toc.entries
            .iter()
            .map(|entry| entry.title.as_str())
            .collect::<Vec<_>>(),
        vec!["第一章 清晨", "第二章 雨后的石桥", "桥下的小船"]
    );
    // A target inside a nested nav entry resolves to the main document.
    let bridge = h
        .core
        .resolve_target(&session, &toc.entries[1].target_id)
        .unwrap();
    assert!(bridge.is_main);
    let bridge_locator = locator_for(&bridge, opened.revision, "第二章 雨后的石桥", 0.0);
    let first = h.core.save_position(&session, 1, &bridge_locator).unwrap();
    assert!(first.accepted);
    assert!(first.progress > 0.0 && first.progress < 1.0);

    // Walk chunks to find an auxiliary document block; saving there must keep
    // the main progress and not move the whole-book progress.
    let mut next = Some(opened.first_chunk);
    let mut aux_chunk = None;
    let mut main_chunk_count = 0;
    while let Some(number) = next {
        let chunk = h.core.get_chunk(&session, number).unwrap();
        if chunk.is_main {
            main_chunk_count += 1;
        } else if aux_chunk.is_none() {
            aux_chunk = Some(chunk.clone());
        }
        next = chunk.next;
    }
    assert!(main_chunk_count >= 2);
    let aux_chunk = aux_chunk.expect("non-linear notes document should be indexed");
    assert!(!aux_chunk.is_main);
    assert_eq!(aux_chunk.main_units, 0);
    let aux_block = &aux_chunk.blocks[0];
    let aux_locator = Locator {
        v: 1,
        revision: opened.revision,
        source_key: aux_chunk.source_key.clone(),
        occurrence: aux_chunk.occurrence,
        block_no: aux_block.no,
        offset_utf16: 0,
        quote: String::new(),
        progress: 0.0,
    };
    let aux_saved = h.core.save_position(&session, 2, &aux_locator).unwrap();
    assert!(aux_saved.accepted);
    assert!((aux_saved.progress - first.progress).abs() < 1e-9);
    assert_eq!(aux_saved.chapter_title, first.chapter_title);
    // Out-of-order / skipped sequence numbers never overwrite newer state.
    let bridge_again = locator_for(&bridge, opened.revision, "", 0.9);
    let accepted_high = h.core.save_position(&session, 5, &bridge_again).unwrap();
    assert!(accepted_high.accepted);
    let old_request = h.core.save_position(&session, 3, &aux_locator).unwrap();
    assert!(!old_request.accepted);
    assert_eq!(old_request.accepted_sequence, 5);
    // Invalid revision and invalid offsets are rejected without changing data.
    let mut wrong_revision = bridge_locator.clone();
    wrong_revision.revision += 1;
    assert_eq!(
        h.core
            .save_position(&session, 6, &wrong_revision)
            .unwrap_err()
            .code,
        ErrorCode::StaleSession
    );
    let mut bad_offset = bridge_locator.clone();
    bad_offset.block_no = 999_999;
    assert_eq!(
        h.core
            .save_position(&session, 6, &bad_offset)
            .unwrap_err()
            .code,
        ErrorCode::InvalidTarget
    );
    // Reload and confirm the highest sequence persisted.
    let reloaded = h.core.open_book(&book_id).unwrap();
    assert_eq!(reloaded.locator.as_ref().unwrap().block_no, bridge.block_no);
    assert!((reloaded.locator.as_ref().unwrap().progress - accepted_high.progress).abs() < 1e-9);
    // Cover bytes are available for the library card.
    let cover = h.core.get_cover(&book_id).unwrap().unwrap();
    assert!(cover.starts_with(&[0x89, b'P', b'N', b'G']));
    // EPUB books cannot be re-decoded.
    assert_eq!(
        h.core.start_redecode_job(&book_id).unwrap_err().code,
        ErrorCode::InvalidInput
    );
}

#[test]
fn validation_limits_cancellation_and_unknown_extensions() {
    let h = Harness::new();
    // Good formats with a missing extension: EPUB is identified by container;
    // plain text requires a preview to choose TXT or MD.
    let no_ext_epub = h.stage(&fixture("epub/epub2.epub"), "book-without-extension");
    assert_eq!(no_ext_epub.phase, ImportPhase::Ready);
    assert_eq!(no_ext_epub.format, Some(BookFormat::Epub));
    let no_ext_text = h.stage(&fixture("txt/utf8_bom.txt"), "notes-without-extension");
    assert_eq!(no_ext_text.phase, ImportPhase::Preview);
    assert_eq!(
        no_ext_text.format_choices,
        vec![BookFormat::Txt, BookFormat::Md]
    );
    assert_eq!(no_ext_text.format, None);
    let preview = h
        .core
        .preview_text_for_job(&no_ext_text.job_id, BookFormat::Md, "utf-8")
        .unwrap();
    assert!(preview.snippets[0].text.contains("BOM"));
    h.core
        .confirm_text(&no_ext_text.job_id, BookFormat::Md, "utf-8")
        .unwrap();
    let snapped = h.core.get_import(&no_ext_text.job_id).unwrap();
    assert_eq!(snapped.phase, ImportPhase::Ready);
    assert_eq!(snapped.format, Some(BookFormat::Md));

    let rejected = [
        (
            "epub/fixed_layout.epub",
            "fixed_layout.epub",
            ErrorCode::UnsupportedLayout,
        ),
        ("epub/corrupt.epub", "corrupt.epub", ErrorCode::BrokenEpub),
        (
            "epub/plain_zip.epub",
            "plain_zip.epub",
            ErrorCode::BrokenEpub,
        ),
        (
            "epub/traversal.epub",
            "traversal.epub",
            ErrorCode::BrokenEpub,
        ),
        (
            "epub/missing_chapter.epub",
            "missing_chapter.epub",
            ErrorCode::BrokenEpub,
        ),
        (
            "txt/utf8_chapters.txt",
            "book.pdf",
            ErrorCode::UnsupportedFormat,
        ),
    ];
    for (path, name, expected) in rejected {
        let snapshot = h.stage(&fixture(path), name);
        assert_eq!(snapshot.phase, ImportPhase::Failed, "{path}");
        assert_eq!(snapshot.error.as_ref().unwrap().code, expected, "{path}");
        assert!(snapshot.error.as_ref().unwrap().detail.is_some());
        assert!(!h
            .core
            .paths()
            .staging_dir(&snapshot.job_id)
            .unwrap()
            .exists());
    }
    // A whitespace-only text is empty, not silently imported.
    let blank = h.stage(&fixture("txt/whitespace_only.txt"), "blank.txt");
    assert_eq!(blank.phase, ImportPhase::Failed);
    assert_eq!(blank.error.unwrap().code, ErrorCode::EmptyContent);

    // Preview cancellation is immediate and idempotent, and frees the slot.
    let preview_job = h.stage(&fixture("txt/gb18030_chapters.txt"), "cancel-me.txt");
    assert_eq!(preview_job.phase, ImportPhase::Preview);
    let cancelled = h.core.cancel_import(&preview_job.job_id).unwrap();
    assert_eq!(cancelled.phase, ImportPhase::Cancelled);
    assert_eq!(
        h.core.cancel_import(&preview_job.job_id).unwrap().phase,
        ImportPhase::Cancelled
    );
    assert!(!h
        .core
        .paths()
        .staging_dir(&preview_job.job_id)
        .unwrap()
        .exists());
    // Picker cancellation also reaches Cancelled and clears staging.
    let picker_job = h.core.create_import_job().unwrap();
    let picked = h
        .core
        .on_picked(
            &picker_job.job_id,
            PickedDocument {
                cancelled: true,
                display_name: None,
                mime: None,
                size: None,
            },
        )
        .unwrap();
    assert_eq!(picked.phase, ImportPhase::Cancelled);

    // Only one non-terminal task is permitted; after cancellation a new one works.
    let new_job = h.core.create_import_job().unwrap();
    assert_eq!(new_job.phase, ImportPhase::Picking);
    assert_eq!(
        h.core.create_import_job().unwrap_err().code,
        ErrorCode::Busy
    );
    h.core.cancel_import(&new_job.job_id).unwrap();
    // Picking cancel waits for the native picker callback; simulate that callback.
    let after = h
        .core
        .on_picked(
            &new_job.job_id,
            PickedDocument {
                cancelled: true,
                display_name: None,
                mime: None,
                size: None,
            },
        )
        .unwrap();
    assert_eq!(after.phase, ImportPhase::Cancelled);
    let next = h.core.create_import_job().unwrap();
    assert_eq!(next.phase, ImportPhase::Picking);
    h.core.cancel_import(&next.job_id).unwrap();
    let _ = h.core.on_picked(
        &next.job_id,
        PickedDocument {
            cancelled: true,
            display_name: None,
            mime: None,
            size: None,
        },
    );
}

#[test]
fn settings_are_validated_and_round_trip() {
    let mut h = Harness::new();
    assert_eq!(h.core.get_settings().unwrap(), ReaderPreferences::default());
    let prefs = ReaderPreferences {
        theme: Theme::Night,
        font_size: 24,
        line_height: 2.0,
        margin: 32,
        font: FontFamily::Serif,
        reading_mode: ReadingMode::Paged,
    };
    let saved = h.core.save_settings(prefs.clone()).unwrap();
    assert_eq!(saved, prefs);
    h.reopen();
    assert_eq!(h.core.get_settings().unwrap(), prefs);
    for invalid in [
        ReaderPreferences {
            font_size: 13,
            ..prefs.clone()
        },
        ReaderPreferences {
            font_size: 33,
            ..prefs.clone()
        },
        ReaderPreferences {
            line_height: 1.6,
            ..prefs.clone()
        },
        ReaderPreferences {
            margin: 20,
            ..prefs.clone()
        },
    ] {
        assert_eq!(
            h.core.save_settings(invalid).unwrap_err().code,
            ErrorCode::InvalidInput
        );
    }
    // Invalid input must not have overwritten the previously saved preference.
    assert_eq!(h.core.get_settings().unwrap(), prefs);
}

#[test]
fn reading_mode_preferences_upgrade_and_round_trip() {
    // 1.0 documents do not contain readingMode. They must remain readable and
    // default to scroll without losing any typography field.
    let v10 = r#"{"theme":"night","fontSize":23,"lineHeight":1.75,"margin":24,"font":"system"}"#;
    let upgraded = ReaderPreferences::from_stored_json(v10);
    assert_eq!(upgraded.reading_mode, ReadingMode::Scroll);
    assert_eq!(upgraded.theme, Theme::Night);
    assert_eq!(upgraded.font_size, 23);

    // A corrupt mode value is repaired on its own. Theme, font and all other
    // fields stay intact instead of the whole preferences object resetting.
    let corrupt = r#"{"theme":"paper","fontSize":21,"lineHeight":2.0,"margin":32,"font":"serif","readingMode":"sideways"}"#;
    let repaired = ReaderPreferences::from_stored_json(corrupt);
    assert_eq!(repaired.reading_mode, ReadingMode::Scroll);
    assert_eq!(repaired.theme, Theme::Paper);
    assert_eq!(repaired.font_size, 21);
    assert_eq!(repaired.font, FontFamily::Serif);
    assert_eq!(repaired.margin, 32);
    assert_eq!(repaired.line_height, 2.0);

    assert_eq!(
        ReaderPreferences::from_stored_json(r#"{"readingMode":"paged"}"#).reading_mode,
        ReadingMode::Paged
    );
    assert_eq!(
        ReaderPreferences::from_stored_json(r#"{"readingMode":null}"#).reading_mode,
        ReadingMode::Scroll
    );

    let mut h = Harness::new();
    let prefs = ReaderPreferences {
        theme: Theme::Paper,
        font_size: 23,
        font: FontFamily::Serif,
        reading_mode: ReadingMode::Paged,
        ..Default::default()
    };
    let saved = h.core.save_settings(prefs.clone()).unwrap();
    assert_eq!(saved, prefs);
    h.reopen();
    assert_eq!(h.core.get_settings().unwrap(), prefs);
    let json = serde_json::to_value(&prefs).unwrap();
    assert_eq!(json["readingMode"], "paged");
}

#[test]
fn corrupt_index_is_rebuilt_and_locator_relocated_by_quote() {
    let mut h = Harness::new();
    let snapshot = h.import_fixture("txt/utf8_chapters.txt");
    let book_id = ready_book(snapshot);
    let opened = h.core.open_book(&book_id).unwrap();
    let session = opened.session_id.clone();
    let toc = h.core.get_toc(&session, None, None).unwrap();
    let third = h
        .core
        .resolve_target(&session, &toc.entries[2].target_id)
        .unwrap();
    let saved = h
        .core
        .save_position(
            &session,
            1,
            &locator_for(&third, opened.revision, "第三章 归途", 0.0),
        )
        .unwrap();
    h.core.close_book(&session, None).unwrap();
    let index_path = h
        .core
        .paths()
        .index_path(&book_id, opened.revision)
        .unwrap();
    fs::write(&index_path, b"not a sqlite database").unwrap();
    h.reopen();

    let rebuilt = h.core.open_book(&book_id).unwrap();
    assert_eq!(rebuilt.revision, opened.revision + 1);
    assert!(rebuilt
        .warnings
        .iter()
        .any(|warning| warning.contains("上次阅读位置附近")));
    let locator = rebuilt.locator.as_ref().unwrap();
    assert_eq!(locator.revision, rebuilt.revision);
    assert_eq!(locator.block_no, third.block_no);
    assert_eq!(locator.source_key, "main");
    assert_eq!(rebuilt.chapter_title.as_deref(), Some("第三章 归途"));
    assert!((locator.progress - saved.progress).abs() < 1e-9);
    // The rebuilt index is complete and rejects saves with the old revision.
    assert!(
        h.core
            .get_toc(&rebuilt.session_id, None, None)
            .unwrap()
            .entries
            .len()
            == 3
    );
    assert_eq!(
        h.core
            .save_position(
                &rebuilt.session_id,
                1,
                &locator_for(&third, opened.revision, "", 0.0)
            )
            .unwrap_err()
            .code,
        ErrorCode::StaleSession
    );
    let saved_after = h
        .core
        .save_position(
            &rebuilt.session_id,
            1,
            &locator_for(&third, rebuilt.revision, "第三章 归途", 0.0),
        )
        .unwrap();
    assert!(saved_after.accepted);
    assert_eq!(saved_after.chapter_title.as_deref(), Some("第三章 归途"));

    // Missing private source fails with SOURCE_MISSING instead of fabricating
    // a blank book or deleting the library record.
    h.core.close_book(&rebuilt.session_id, None).unwrap();
    fs::remove_file(h.core.paths().source_path(&book_id).unwrap()).unwrap();
    fs::write(
        h.core
            .paths()
            .index_path(&book_id, rebuilt.revision)
            .unwrap(),
        b"broken",
    )
    .unwrap();
    let missing = h.core.open_book(&book_id).unwrap_err();
    assert_eq!(missing.code, ErrorCode::SourceMissing);
    assert_eq!(h.core.list_books(None, None, None).unwrap().total, 1);
}

#[test]
fn startup_recovery_cleans_staging_and_quarantines_orphans() {
    let mut h = Harness::new();
    let snapshot = h.import_fixture("txt/mixed_newlines.txt");
    let book_id = ready_book(snapshot);
    let staging = h
        .core
        .paths()
        .staging_root()
        .join(uuid::Uuid::new_v4().to_string());
    fs::create_dir_all(staging.join("rev-1")).unwrap();
    fs::write(staging.join("source"), b"interrupted").unwrap();
    let orphan = h
        .core
        .paths()
        .books_root()
        .join(uuid::Uuid::new_v4().to_string());
    fs::create_dir_all(&orphan).unwrap();
    fs::write(orphan.join("source"), b"orphan").unwrap();
    h.reopen();
    assert!(!staging.exists());
    assert!(!orphan.exists());
    let quarantined: Vec<_> = fs::read_dir(h.core.paths().quarantine_root())
        .unwrap()
        .flatten()
        .collect();
    assert_eq!(quarantined.len(), 1);
    assert!(quarantined[0].path().join("source").exists());
    // The legitimate book is untouched by recovery.
    let reopened = h.core.open_book(&book_id).unwrap();
    assert_eq!(reopened.title, "mixed_newlines");
    let chunk = h
        .core
        .get_chunk(&reopened.session_id, reopened.first_chunk)
        .unwrap();
    assert!(chunk.blocks.len() >= 3);
}
