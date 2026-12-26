use crate::{Core, ImportJob, JobKind};
use reader_formats as formats;
use reader_model::*;
use reader_store::{now_ms, BookRecord};
use sha2::{Digest, Sha256};
use std::fs::{self, File};
use std::io::Read;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};

fn initial_snapshot(job_id: &str, phase: ImportPhase) -> ImportSnapshot {
    ImportSnapshot {
        job_id: job_id.to_string(),
        event_no: 1,
        phase,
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
}

fn update(job: &ImportJob, mutate: impl FnOnce(&mut ImportSnapshot)) {
    let mut snapshot = job.snapshot.lock().unwrap();
    mutate(&mut snapshot);
    snapshot.event_no = snapshot.event_no.saturating_add(1);
}

fn is_cancelled(job: &ImportJob) -> bool {
    job.cancel.load(Ordering::Relaxed)
}

fn job_error(code: ErrorCode, phase: &str, detail: impl Into<String>) -> ReaderError {
    ReaderError::new(code, phase).with_detail(detail)
}

impl Core {
    fn register_job(
        &self,
        kind: JobKind,
        phase: ImportPhase,
        initialise: impl FnOnce(&mut ImportSnapshot),
    ) -> ReaderResult<ImportSnapshot> {
        let mut active = self.active_job.lock().unwrap();
        if let Some(current) = active.as_ref() {
            let jobs = self.jobs.lock().unwrap();
            if let Some(job) = jobs.get(current) {
                if !job.snapshot.lock().unwrap().phase.is_terminal() {
                    return Err(ReaderError::new(ErrorCode::Busy, "import"));
                }
            }
        }
        let job_id = uuid::Uuid::new_v4().to_string();
        let mut snapshot = initial_snapshot(&job_id, phase);
        initialise(&mut snapshot);
        let job = Arc::new(ImportJob {
            snapshot: Mutex::new(snapshot.clone()),
            cancel: Arc::new(AtomicBool::new(false)),
            kind,
            hash: Mutex::new(None),
            display_name: Mutex::new(None),
        });
        self.jobs.lock().unwrap().insert(job_id.clone(), job);
        *active = Some(job_id);
        Ok(snapshot)
    }

    fn clear_active(&self, job_id: &str) {
        let mut active = self.active_job.lock().unwrap();
        if active.as_deref() == Some(job_id) {
            *active = None;
        }
    }

    fn staging_dir(&self, job_id: &str) -> ReaderResult<PathBuf> {
        self.paths.staging_dir(job_id)
    }

    fn cleanup_staging(&self, job_id: &str) {
        let _ = self.paths.remove_staging_dir(job_id);
    }

    fn finish_cancelled(&self, job_id: &str, job: &ImportJob) {
        update(job, |snapshot| {
            snapshot.phase = ImportPhase::Cancelled;
            snapshot.error = None;
            snapshot.book_id = None;
            snapshot.completed = 0;
            snapshot.total = None;
        });
        self.clear_active(job_id);
        self.cleanup_staging(job_id);
    }

    fn fail_job(&self, job_id: &str, job: &ImportJob, error: ReaderError) {
        if error.code == ErrorCode::Cancelled {
            self.finish_cancelled(job_id, job);
            return;
        }
        update(job, |snapshot| {
            snapshot.phase = ImportPhase::Failed;
            snapshot.error = Some(error);
            snapshot.book_id = None;
            snapshot.total = None;
            snapshot.completed = 0;
        });
        self.clear_active(job_id);
        self.cleanup_staging(job_id);
    }

    fn finish_existing(&self, job_id: &str, job: &ImportJob, existing: &BookRecord) {
        update(job, |snapshot| {
            snapshot.phase = ImportPhase::Existing;
            snapshot.book_id = Some(existing.id.clone());
            snapshot.title = Some(existing.title.clone());
            snapshot.error = None;
            snapshot.total = None;
            snapshot.completed = 0;
            snapshot.unit = "steps".into();
        });
        self.clear_active(job_id);
        self.cleanup_staging(job_id);
    }

    fn finish_ready(
        &self,
        job_id: &str,
        job: &ImportJob,
        book_id: &str,
        title: &str,
        warnings: Vec<String>,
        encoding: Option<String>,
    ) {
        update(job, |snapshot| {
            snapshot.phase = ImportPhase::Ready;
            snapshot.book_id = Some(book_id.to_string());
            snapshot.title = Some(title.to_string());
            snapshot.encoding = encoding;
            snapshot.encoding_candidates = Vec::new();
            snapshot.warnings = warnings;
            snapshot.error = None;
            snapshot.unit = "steps".into();
            snapshot.total = Some(3);
            snapshot.completed = 3;
        });
        self.clear_active(job_id);
        self.cleanup_staging(job_id);
    }

    fn get_job(&self, job_id: &str) -> ReaderResult<Arc<ImportJob>> {
        self.jobs
            .lock()
            .unwrap()
            .get(job_id)
            .cloned()
            .ok_or_else(|| {
                ReaderError::new(ErrorCode::NotFound, "import").with_detail("job not found")
            })
    }

    /// Called by the host when the native picker itself fails (permission
    /// revoked, provider unavailable, or copy failure before a document
    /// exists). The task reaches the normal `failed` terminal state.
    pub fn fail_import_job(&self, job_id: &str, error: ReaderError) -> ReaderResult<()> {
        let job = self.get_job(job_id)?;
        let snapshot = job.snapshot.lock().unwrap().clone();
        if snapshot.phase.is_terminal() {
            return Ok(());
        }
        self.fail_job(job_id, &job, error);
        Ok(())
    }

    fn get_book_record(&self, book_id: &str) -> ReaderResult<BookRecord> {
        let library = self.library.lock().unwrap();
        library.get_book(book_id)?.ok_or_else(|| {
            ReaderError::new(ErrorCode::NotFound, "library").with_detail("book not found")
        })
    }

    fn job_source_path(&self, job_id: &str, job: &ImportJob) -> ReaderResult<PathBuf> {
        match &job.kind {
            JobKind::Import => Ok(self.staging_dir(job_id)?.join("source")),
            JobKind::Redecode { book_id } => self.paths.source_path(book_id),
        }
    }

    /// Starts a new import task in the `picking` phase. The host is
    /// responsible for launching the native document picker with the job's
    /// preallocated staging directory.
    pub fn create_import_job(&self) -> ReaderResult<ImportSnapshot> {
        self.register_job(JobKind::Import, ImportPhase::Picking, |_| {})
    }

    pub fn staging_dir_for_job(&self, job_id: &str) -> ReaderResult<PathBuf> {
        let _ = self.get_job(job_id)?;
        self.staging_dir(job_id)
    }

    pub fn get_import(&self, job_id: &str) -> ReaderResult<ImportSnapshot> {
        let job = self.get_job(job_id)?;
        let snapshot = job.snapshot.lock().unwrap().clone();
        Ok(snapshot)
    }

    /// Marks the native picker/copy stage. Called before the Android chooser
    /// is opened so a foreground resume shows the accurate phase.
    pub fn mark_copying(&self, job_id: &str) -> ReaderResult<ImportSnapshot> {
        let job = self.get_job(job_id)?;
        if is_cancelled(&job) {
            self.finish_cancelled(job_id, &job);
        } else {
            update(&job, |snapshot| {
                if snapshot.phase == ImportPhase::Picking {
                    snapshot.phase = ImportPhase::Copying;
                    snapshot.total = None;
                    snapshot.completed = 0;
                }
            });
        }
        self.get_import(job_id)
    }

    /// Called by the host after the native picker resolves. The picker writes
    /// into the job's private staging directory; the frontend never supplies a
    /// target path.
    pub fn on_picked(&self, job_id: &str, picked: PickedDocument) -> ReaderResult<ImportSnapshot> {
        let job = self.get_job(job_id)?;
        if !matches!(job.kind, JobKind::Import) {
            return Err(job_error(
                ErrorCode::InvalidInput,
                "import",
                "job is not an import",
            ));
        }
        if is_cancelled(&job) || picked.cancelled {
            self.finish_cancelled(job_id, &job);
            return self.get_import(job_id);
        }
        let source = self.staging_dir(job_id)?.join("source");
        let metadata = match fs::metadata(&source) {
            Ok(metadata) if metadata.len() > 0 => metadata,
            Ok(_) => {
                self.fail_job(
                    job_id,
                    &job,
                    job_error(ErrorCode::EmptyContent, "copy", "选择器返回了空文件"),
                );
                return self.get_import(job_id);
            }
            Err(_) => {
                self.fail_job(
                    job_id,
                    &job,
                    ReaderError::new(ErrorCode::SourceUnavailable, "copy")
                        .with_detail("临时副本没有生成，请重试或重新选择文件"),
                );
                return self.get_import(job_id);
            }
        };
        let display = display_file_name(picked.display_name.as_deref().unwrap_or("未命名文件"));
        *job.display_name.lock().unwrap() = Some(display.clone());
        update(&job, |snapshot| {
            snapshot.phase = ImportPhase::Checking;
            snapshot.display_name = Some(display);
            snapshot.total = Some(metadata.len());
            snapshot.completed = 0;
            snapshot.unit = "bytes".into();
            snapshot.error = None;
            snapshot.book_id = None;
        });
        Ok(self.get_import(job_id)?)
    }

    /// Runs format/hash/dedup/encoding checks and either reaches `existing`,
    /// moves to `preview`, or directly starts indexing. Blocking; the host
    /// should call it from a blocking worker thread.
    pub fn process_picked_import(&self, job_id: &str) -> ReaderResult<()> {
        let job = self.get_job(job_id)?;
        if !matches!(job.kind, JobKind::Import) {
            return Err(job_error(
                ErrorCode::InvalidInput,
                "import",
                "job is not an import",
            ));
        }
        let snapshot = job.snapshot.lock().unwrap().clone();
        if snapshot.phase.is_terminal() || snapshot.phase == ImportPhase::Preview {
            return Ok(());
        }
        if snapshot.phase != ImportPhase::Checking {
            return Err(job_error(
                ErrorCode::InvalidInput,
                "import",
                "job is not ready for checking",
            ));
        }
        let source = self.staging_dir(job_id)?.join("source");
        let display = job
            .display_name
            .lock()
            .unwrap()
            .clone()
            .unwrap_or_else(|| "未命名文件".into());
        if is_cancelled(&job) {
            self.finish_cancelled(job_id, &job);
            return Ok(());
        }
        let sha = match sha256_file(&source, &job.cancel) {
            Ok(hash) => hash,
            Err(error) => {
                self.fail_job(job_id, &job, error);
                return Ok(());
            }
        };
        *job.hash.lock().unwrap() = Some(sha.clone());
        let size = fs::metadata(&source).map(|meta| meta.len()).unwrap_or(0);
        if size == 0 {
            self.fail_job(
                job_id,
                &job,
                ReaderError::new(ErrorCode::EmptyContent, "import"),
            );
            return Ok(());
        }
        if size > BookFormat::Epub.max_source_bytes() {
            self.fail_job(
                job_id,
                &job,
                ReaderError::new(ErrorCode::LimitExceeded, "import")
                    .with_detail("文件超过 200 MiB 上限"),
            );
            return Ok(());
        }

        let extension_format = BookFormat::from_file_name(&display);
        match extension_format {
            Some(BookFormat::Epub) => {
                if size > BookFormat::Epub.max_source_bytes() {
                    self.fail_job(
                        job_id,
                        &job,
                        ReaderError::new(ErrorCode::LimitExceeded, "import")
                            .with_detail("EPUB 超过 200 MiB 上限"),
                    );
                    return Ok(());
                }
                if let Some(existing) = self
                    .library
                    .lock()
                    .unwrap()
                    .get_book_by_hash(BookFormat::Epub, &sha)?
                {
                    self.finish_existing(job_id, &job, &existing);
                    return Ok(());
                }
                update(&job, |snapshot| {
                    snapshot.format = Some(BookFormat::Epub);
                    snapshot.encoding = None;
                    snapshot.encoding_candidates.clear();
                    snapshot.format_choices = vec![BookFormat::Epub];
                });
                self.begin_index_import(job_id, &job, BookFormat::Epub, None, &sha);
                Ok(())
            }
            Some(format) => {
                if size > format.max_source_bytes() {
                    self.fail_job(
                        job_id,
                        &job,
                        ReaderError::new(ErrorCode::LimitExceeded, "import")
                            .with_detail(format!("{} 文件超过大小上限", format.label())),
                    );
                    return Ok(());
                }
                let detection = match formats::detect_text(&source) {
                    Ok(detection) => detection,
                    Err(error) => {
                        self.fail_job(job_id, &job, error);
                        return Ok(());
                    }
                };
                if detection.looks_binary {
                    self.fail_job(
                        job_id,
                        &job,
                        ReaderError::new(ErrorCode::UnsupportedFormat, "import").with_detail(
                            "文件看起来不是可阅读的文本，请选择有内容的 MD、TXT 或 EPUB 文件",
                        ),
                    );
                    return Ok(());
                }
                if let Some(existing) = self
                    .library
                    .lock()
                    .unwrap()
                    .get_book_by_hash(format, &sha)?
                {
                    self.finish_existing(job_id, &job, &existing);
                    return Ok(());
                }
                let suggested = detection.encoding.unwrap_or_else(|| "utf-8".into());
                let candidates = with_candidate(detection.candidates, &suggested);
                if detection.confident {
                    update(&job, |snapshot| {
                        snapshot.format = Some(format);
                        snapshot.encoding = Some(suggested.clone());
                        snapshot.encoding_candidates = candidates.clone();
                        snapshot.format_choices = vec![format];
                    });
                    self.begin_index_import(job_id, &job, format, Some(&suggested), &sha);
                } else {
                    update(&job, |snapshot| {
                        snapshot.phase = ImportPhase::Preview;
                        snapshot.format = Some(format);
                        snapshot.encoding = Some(suggested.clone());
                        snapshot.encoding_candidates = candidates.clone();
                        snapshot.format_choices = vec![format];
                        snapshot.unit = "bytes".into();
                        snapshot.total = None;
                        snapshot.completed = 0;
                    });
                }
                Ok(())
            }
            None => {
                // A known-but-unsupported extension (for example .pdf or
                // .docx) must be rejected rather than offered as a book. Only
                // a file that genuinely has no usable extension gets the
                // sniff-and-preview fallback.
                let has_extension = Path::new(&display)
                    .extension()
                    .and_then(|value| value.to_str())
                    .map(|value| !value.is_empty())
                    .unwrap_or(false);
                if has_extension {
                    self.fail_job(
                        job_id,
                        &job,
                        ReaderError::new(ErrorCode::UnsupportedFormat, "import")
                            .with_detail("只支持 MD、TXT 和 EPUB 文件"),
                    );
                    return Ok(());
                }
                if formats::has_epub_mimetype(&source) {
                    if let Some(existing) = self
                        .library
                        .lock()
                        .unwrap()
                        .get_book_by_hash(BookFormat::Epub, &sha)?
                    {
                        self.finish_existing(job_id, &job, &existing);
                        return Ok(());
                    }
                    update(&job, |snapshot| {
                        snapshot.format = Some(BookFormat::Epub);
                        snapshot.format_choices = vec![BookFormat::Epub];
                        snapshot.encoding = None;
                        snapshot.encoding_candidates.clear();
                    });
                    self.begin_index_import(job_id, &job, BookFormat::Epub, None, &sha);
                    return Ok(());
                }
                let detection = match formats::detect_text(&source) {
                    Ok(detection) => detection,
                    Err(error) => {
                        self.fail_job(job_id, &job, error);
                        return Ok(());
                    }
                };
                if detection.looks_binary {
                    self.fail_job(
                        job_id,
                        &job,
                        ReaderError::new(ErrorCode::UnsupportedFormat, "import")
                            .with_detail("无法识别文件格式，请选择有内容的 MD、TXT 或 EPUB 文件"),
                    );
                    return Ok(());
                }
                let suggested = detection.encoding.unwrap_or_else(|| "utf-8".into());
                let candidates = with_candidate(detection.candidates, &suggested);
                update(&job, |snapshot| {
                    snapshot.phase = ImportPhase::Preview;
                    snapshot.format = None;
                    snapshot.encoding = Some(suggested);
                    snapshot.encoding_candidates = candidates;
                    snapshot.format_choices = vec![BookFormat::Txt, BookFormat::Md];
                    snapshot.unit = "bytes".into();
                    snapshot.total = None;
                    snapshot.completed = 0;
                });
                Ok(())
            }
        }
    }

    /// Returns decoded preview samples for the current task. The selected
    /// encoding/format is remembered for a later `confirm_text`.
    pub fn preview_text_for_job(
        &self,
        job_id: &str,
        format: BookFormat,
        encoding: &str,
    ) -> ReaderResult<TextPreview> {
        let job = self.get_job(job_id)?;
        let snapshot = job.snapshot.lock().unwrap().clone();
        if snapshot.phase != ImportPhase::Preview {
            return Err(job_error(
                ErrorCode::InvalidInput,
                "preview",
                "job is not awaiting text preview",
            ));
        }
        let allowed_format = match &job.kind {
            JobKind::Import => {
                snapshot.format_choices.contains(&format) || snapshot.format == Some(format)
            }
            JobKind::Redecode { book_id } => {
                let book = self.get_book_record(book_id)?;
                book.format == format && snapshot.format == Some(format)
            }
        };
        if !allowed_format {
            return Err(job_error(
                ErrorCode::InvalidInput,
                "preview",
                "所选格式与文件不匹配",
            ));
        }
        let canonical = formats::canonical_encoding_label(encoding)
            .ok_or_else(|| job_error(ErrorCode::InvalidInput, "preview", "不支持的编码"))?;
        let source = self.job_source_path(job_id, &job)?;
        let candidates = with_candidate(snapshot.encoding_candidates.clone(), &canonical);
        let mut preview =
            formats::preview_text(&source, &canonical, snapshot.format_choices.clone())?;
        preview.candidates = candidates.clone();
        update(&job, |snapshot| {
            snapshot.format = Some(format);
            snapshot.encoding = Some(canonical.clone());
            snapshot.encoding_candidates = candidates;
        });
        Ok(preview)
    }

    /// Continues a paused import/redecode task with the user's chosen format
    /// and encoding. Errors are recorded in the task snapshot for polling.
    pub fn confirm_text(
        &self,
        job_id: &str,
        format: BookFormat,
        encoding: &str,
    ) -> ReaderResult<()> {
        let job = self.get_job(job_id)?;
        let snapshot = job.snapshot.lock().unwrap().clone();
        if snapshot.phase != ImportPhase::Preview {
            return Err(job_error(
                ErrorCode::InvalidInput,
                "import",
                "job is not awaiting confirmation",
            ));
        }
        let allowed_format =
            snapshot.format_choices.contains(&format) || snapshot.format == Some(format);
        if !allowed_format {
            return Err(job_error(
                ErrorCode::InvalidInput,
                "import",
                "所选格式与文件不匹配",
            ));
        }
        let canonical = formats::canonical_encoding_label(encoding)
            .ok_or_else(|| job_error(ErrorCode::InvalidInput, "import", "不支持的编码"))?;
        update(&job, |snapshot| {
            snapshot.format = Some(format);
            snapshot.encoding = Some(canonical.clone());
        });
        match &job.kind {
            JobKind::Import => {
                let sha = match job.hash.lock().unwrap().clone() {
                    Some(hash) => hash,
                    None => {
                        let source = self.staging_dir(job_id)?.join("source");
                        match sha256_file(&source, &job.cancel) {
                            Ok(hash) => hash,
                            Err(error) => {
                                self.fail_job(job_id, &job, error);
                                return Ok(());
                            }
                        }
                    }
                };
                self.begin_index_import(job_id, &job, format, Some(&canonical), &sha);
            }
            JobKind::Redecode { book_id } => {
                let book_id = book_id.clone();
                self.begin_redecode_commit(job_id, &job, &book_id, format, &canonical);
            }
        }
        Ok(())
    }

    fn begin_index_import(
        &self,
        job_id: &str,
        job: &ImportJob,
        format: BookFormat,
        encoding: Option<&str>,
        sha: &str,
    ) {
        let _maintenance = self.maintenance.lock().unwrap();
        if is_cancelled(job) {
            self.finish_cancelled(job_id, job);
            return;
        }
        match self.library.lock().unwrap().get_book_by_hash(format, sha) {
            Ok(Some(existing)) => {
                self.finish_existing(job_id, job, &existing);
                return;
            }
            Ok(None) => {}
            Err(error) => {
                self.fail_job(job_id, job, error);
                return;
            }
        }
        let source = match self.staging_dir(job_id) {
            Ok(dir) => dir.join("source"),
            Err(error) => {
                self.fail_job(job_id, job, error);
                return;
            }
        };
        let display = job
            .display_name
            .lock()
            .unwrap()
            .clone()
            .unwrap_or_else(|| "未命名文件".into());
        update(job, |snapshot| {
            snapshot.phase = ImportPhase::Indexing;
            snapshot.format = Some(format);
            snapshot.encoding = encoding.map(str::to_string);
            snapshot.unit = "steps".into();
            snapshot.total = Some(3);
            snapshot.completed = 0;
            snapshot.error = None;
        });
        let parsed = match formats::parse_book(
            format,
            &source,
            &ParseOptions {
                encoding: encoding.map(str::to_string),
            },
            &job.cancel,
            &display,
        ) {
            Ok(parsed) => parsed,
            Err(error) => {
                self.fail_job(job_id, job, error);
                return;
            }
        };
        if is_cancelled(job) {
            self.finish_cancelled(job_id, job);
            return;
        }
        update(job, |snapshot| {
            snapshot.completed = 1;
            snapshot.title = Some(parsed.title.clone());
            snapshot.warnings = parsed.warnings.clone();
        });

        let staging = match self.staging_dir(job_id) {
            Ok(dir) => dir,
            Err(error) => {
                self.fail_job(job_id, job, error);
                return;
            }
        };
        let revision_dir = staging.join("rev-1");
        let stats = match reader_store::write_revision(&revision_dir, &parsed) {
            Ok(stats) => stats,
            Err(error) => {
                self.fail_job(job_id, job, error);
                return;
            }
        };
        if is_cancelled(job) {
            self.finish_cancelled(job_id, job);
            return;
        }
        // Commit starts here: cancellation is briefly disabled and the task
        // either completes atomically or leaves no half-book.
        update(job, |snapshot| {
            snapshot.phase = ImportPhase::Committing;
            snapshot.completed = 2;
        });
        let book_id = uuid::Uuid::new_v4().to_string();
        let book_dir = match self.paths.book_dir(&book_id) {
            Ok(dir) => dir,
            Err(error) => {
                self.fail_job(job_id, job, error);
                return;
            }
        };
        if let Err(error) = fs::rename(&staging, &book_dir) {
            self.fail_job(
                job_id,
                job,
                ReaderError::new(ErrorCode::Io, "commit")
                    .with_detail(format!("rename staging: {error}")),
            );
            return;
        }
        let now = now_ms();
        let record = BookRecord {
            id: book_id.clone(),
            format,
            sha256: sha.to_string(),
            title: parsed.title.clone(),
            author: parsed.author.clone(),
            encoding: parsed.encoding.clone(),
            size_bytes: fs::metadata(book_dir.join("source"))
                .map(|meta| meta.len())
                .unwrap_or(0),
            revision: 1,
            imported_at: now,
            last_opened_at: None,
        };
        let insert_result = self.library.lock().unwrap().insert_book(&record);
        if let Err(error) = insert_result {
            let _ = self.paths.remove_book_dir(&book_id);
            self.fail_job(job_id, job, error);
            return;
        }
        let _ = stats;
        self.finish_ready(
            job_id,
            job,
            &book_id,
            &parsed.title,
            parsed.warnings.clone(),
            parsed.encoding.clone(),
        );
    }

    fn begin_redecode_commit(
        &self,
        job_id: &str,
        job: &ImportJob,
        book_id: &str,
        format: BookFormat,
        encoding: &str,
    ) {
        let _maintenance = self.maintenance.lock().unwrap();
        if is_cancelled(job) {
            self.finish_cancelled(job_id, job);
            return;
        }
        let book = match self.get_book_record(book_id) {
            Ok(book) => book,
            Err(error) => {
                self.fail_job(job_id, job, error);
                return;
            }
        };
        if book.format != format || !matches!(format, BookFormat::Md | BookFormat::Txt) {
            self.fail_job(
                job_id,
                job,
                job_error(
                    ErrorCode::InvalidInput,
                    "redecode",
                    "仅 MD / TXT 支持更改编码",
                ),
            );
            return;
        }
        let source = match self.paths.source_path(book_id) {
            Ok(path) => path,
            Err(error) => {
                self.fail_job(job_id, job, error);
                return;
            }
        };
        if !source.is_file() {
            self.fail_job(
                job_id,
                job,
                ReaderError::new(ErrorCode::SourceMissing, "redecode")
                    .with_detail("本地副本缺失，无法重新解码"),
            );
            return;
        }
        update(job, |snapshot| {
            snapshot.phase = ImportPhase::Indexing;
            snapshot.format = Some(format);
            snapshot.encoding = Some(encoding.to_string());
            snapshot.unit = "steps".into();
            snapshot.total = Some(3);
            snapshot.completed = 0;
            snapshot.error = None;
        });
        let parsed = match formats::parse_book(
            format,
            &source,
            &ParseOptions {
                encoding: Some(encoding.to_string()),
            },
            &job.cancel,
            &book.title,
        ) {
            Ok(parsed) => parsed,
            Err(error) => {
                self.fail_job(job_id, job, error);
                return;
            }
        };
        if is_cancelled(job) {
            self.finish_cancelled(job_id, job);
            return;
        }
        update(job, |snapshot| {
            snapshot.completed = 1;
            snapshot.title = Some(parsed.title.clone());
            snapshot.warnings = parsed.warnings.clone();
        });
        let new_revision = book.revision.saturating_add(1);
        let staging_rev = match self.staging_dir(job_id) {
            Ok(dir) => dir.join(format!("rev-{new_revision}")),
            Err(error) => {
                self.fail_job(job_id, job, error);
                return;
            }
        };
        if let Err(error) = reader_store::write_revision(&staging_rev, &parsed) {
            self.fail_job(job_id, job, error);
            return;
        }
        if is_cancelled(job) {
            self.finish_cancelled(job_id, job);
            return;
        }
        update(job, |snapshot| {
            snapshot.phase = ImportPhase::Committing;
            snapshot.completed = 2;
        });
        let target_rev = match self.paths.revision_dir(book_id, new_revision) {
            Ok(dir) => dir,
            Err(error) => {
                self.fail_job(job_id, job, error);
                return;
            }
        };
        if target_rev.exists() {
            let _ = reader_store::remove_dir_if_exists(&target_rev);
        }
        if let Err(error) = fs::rename(&staging_rev, &target_rev) {
            self.fail_job(
                job_id,
                job,
                ReaderError::new(ErrorCode::Io, "redecode")
                    .with_detail(format!("activate revision: {error}")),
            );
            return;
        }
        let update_result = {
            let library = self.library.lock().unwrap();
            library.update_revision(
                book_id,
                new_revision,
                parsed.encoding.as_deref(),
                Some(&parsed.title),
                parsed.author.as_deref(),
            )
        };
        if let Err(error) = update_result {
            let _ = reader_store::remove_dir_if_exists(&target_rev);
            self.fail_job(job_id, job, error);
            return;
        }
        if let Ok(old_rev) = self.paths.revision_dir(book_id, book.revision) {
            if old_rev != target_rev {
                let _ = reader_store::remove_dir_if_exists(&old_rev);
            }
        }
        // Any open session for the book is now stale; its next save returns
        // STALE_SESSION and the host reopens at the migrated position.
        {
            let mut sessions = self.sessions.lock().unwrap();
            sessions.retain(|_, session| session.book_id != book_id);
        }
        self.finish_ready(
            job_id,
            job,
            book_id,
            &parsed.title,
            parsed.warnings.clone(),
            parsed.encoding.clone(),
        );
    }

    /// Starts a re-decode task for an existing MD/TXT book, stopping at the
    /// preview phase. The old revision stays readable until confirmation.
    pub fn start_redecode_job(&self, book_id: &str) -> ReaderResult<ImportSnapshot> {
        let book = self.get_book_record(book_id)?;
        if !matches!(book.format, BookFormat::Md | BookFormat::Txt) {
            return Err(job_error(
                ErrorCode::InvalidInput,
                "redecode",
                "仅 MD / TXT 支持更改编码",
            ));
        }
        let snapshot = self.register_job(
            JobKind::Redecode {
                book_id: book_id.to_string(),
            },
            ImportPhase::Checking,
            |snapshot| {
                snapshot.format = Some(book.format);
                snapshot.encoding = book.encoding.clone();
                snapshot.format_choices = vec![book.format];
                snapshot.display_name = Some(book.title.clone());
                snapshot.title = Some(book.title.clone());
            },
        )?;
        let job_id = snapshot.job_id.clone();
        let job = self.get_job(&job_id)?;
        self.prepare_redecode_job(&job_id, &job);
        self.get_import(&job_id)
    }

    fn prepare_redecode_job(&self, job_id: &str, job: &ImportJob) {
        let JobKind::Redecode { book_id } = &job.kind else {
            return;
        };
        let book = match self.get_book_record(book_id) {
            Ok(book) => book,
            Err(error) => {
                self.fail_job(job_id, job, error);
                return;
            }
        };
        let source = match self.paths.source_path(book_id) {
            Ok(path) => path,
            Err(error) => {
                self.fail_job(job_id, job, error);
                return;
            }
        };
        if !source.is_file() {
            self.fail_job(
                job_id,
                job,
                ReaderError::new(ErrorCode::SourceMissing, "redecode")
                    .with_detail("本地副本缺失，无法重新解码"),
            );
            return;
        }
        let detection = formats::detect_text(&source).unwrap_or_else(|_| formats::TextDetection {
            encoding: Some("utf-8".into()),
            confident: false,
            candidates: vec!["utf-8".into(), "gb18030".into(), "big5".into()],
            looks_binary: false,
        });
        let suggested = book
            .encoding
            .clone()
            .filter(|value| formats::canonical_encoding_label(value).is_some())
            .or(detection.encoding)
            .unwrap_or_else(|| "utf-8".into());
        let candidates = with_candidate(detection.candidates, &suggested);
        update(job, |snapshot| {
            snapshot.phase = ImportPhase::Preview;
            snapshot.format = Some(book.format);
            snapshot.encoding = Some(suggested);
            snapshot.encoding_candidates = candidates;
            snapshot.format_choices = vec![book.format];
            snapshot.unit = "bytes".into();
            snapshot.total = None;
            snapshot.completed = 0;
            snapshot.display_name = Some(book.title.clone());
            snapshot.title = Some(book.title.clone());
        });
    }

    /// Requests cancellation. Once a task is committing, its actual terminal
    /// state is returned unchanged. Repeating cancellation is idempotent.
    pub fn cancel_import(&self, job_id: &str) -> ReaderResult<ImportSnapshot> {
        let job = self.get_job(job_id)?;
        let snapshot = job.snapshot.lock().unwrap().clone();
        if snapshot.phase.is_terminal() || snapshot.phase == ImportPhase::Committing {
            return Ok(snapshot);
        }
        job.cancel.store(true, Ordering::Relaxed);
        if snapshot.phase == ImportPhase::Preview {
            self.finish_cancelled(job_id, &job);
            return self.get_import(job_id);
        }
        // Picking/Copying needs the native picker to be cancelled by the host
        // as well; Checking/Indexing workers observe the flag themselves.
        Ok(snapshot)
    }

    /// Safe helper for tests: wait for any running worker when the caller
    /// cannot poll asynchronously.
    pub fn wait_import(&self, job_id: &str, timeout_ms: u64) -> ReaderResult<ImportSnapshot> {
        self.wait_for_job_terminal(job_id, std::time::Duration::from_millis(timeout_ms))
    }
}

fn with_candidate(mut candidates: Vec<String>, canonical: &str) -> Vec<String> {
    if candidates.iter().any(|item| item == canonical) {
        return candidates;
    }
    candidates.insert(0, canonical.to_string());
    candidates
}

fn sha256_file(path: &Path, cancel: &AtomicBool) -> ReaderResult<String> {
    let mut file = File::open(path).map_err(|error| {
        ReaderError::new(ErrorCode::SourceUnavailable, "hash").with_detail(error.to_string())
    })?;
    let mut hasher = Sha256::new();
    let mut buffer = [0u8; 64 * 1024];
    loop {
        if cancel.load(Ordering::Relaxed) {
            return Err(ReaderError::new(ErrorCode::Cancelled, "hash"));
        }
        let read = file.read(&mut buffer).map_err(|error| {
            ReaderError::new(ErrorCode::SourceUnavailable, "hash").with_detail(error.to_string())
        })?;
        if read == 0 {
            break;
        }
        hasher.update(&buffer[..read]);
    }
    Ok(hex::encode(hasher.finalize()))
}
