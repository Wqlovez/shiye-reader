//! Application services shared by every host (Tauri, tests, future iOS).
//! This crate owns import task state, reading sessions, persistence and
//! recovery; it has no dependency on Tauri, a DOM or a platform picker.

mod import;
mod reading;

use reader_model::*;
use reader_store::*;
use std::collections::{HashMap, HashSet};
use std::fs;
use std::path::PathBuf;
use std::sync::atomic::AtomicBool;
use std::sync::{Arc, Mutex};
use std::time::Duration;
use uuid::Uuid;

pub(crate) struct ImportJob {
    pub(crate) snapshot: Mutex<ImportSnapshot>,
    pub(crate) cancel: Arc<AtomicBool>,
    pub(crate) kind: JobKind,
    pub(crate) hash: Mutex<Option<String>>,
    pub(crate) display_name: Mutex<Option<String>>,
}

pub(crate) enum JobKind {
    Import,
    Redecode { book_id: String },
}

#[derive(Clone)]
pub(crate) struct Session {
    pub(crate) book_id: String,
    pub(crate) revision: u32,
    pub(crate) index_path: PathBuf,
    pub(crate) last_sequence: u64,
    pub(crate) last_main_progress: f64,
    pub(crate) confirmed: bool,
    pub(crate) last_chapter_title: Option<String>,
}

/// The single application service instance owned by the host.
pub struct Core {
    pub(crate) paths: LibraryPaths,
    pub(crate) library: Mutex<LibraryDb>,
    pub(crate) jobs: Mutex<HashMap<String, Arc<ImportJob>>>,
    pub(crate) active_job: Mutex<Option<String>>,
    pub(crate) sessions: Mutex<HashMap<String, Session>>,
    /// Serializes index commit/rebuild operations across imports and opens.
    pub(crate) maintenance: Mutex<()>,
}

impl Core {
    /// Opens the private library, runs crash recovery and starts with a clean
    /// queue. No user file outside the private root is touched.
    pub fn open(root: impl AsRef<std::path::Path>) -> ReaderResult<Self> {
        let paths = LibraryPaths::new(root)?;
        let library = LibraryDb::open(&paths)?;
        let core = Self {
            paths,
            library: Mutex::new(library),
            jobs: Mutex::new(HashMap::new()),
            active_job: Mutex::new(None),
            sessions: Mutex::new(HashMap::new()),
            maintenance: Mutex::new(()),
        };
        core.recover_storage()?;
        Ok(core)
    }

    pub fn paths(&self) -> &LibraryPaths {
        &self.paths
    }

    /// Cleans unfinished staging jobs, completes queued private deletions and
    /// quarantines book directories that are not registered in the library.
    /// It never deletes an unknown book directory during recovery.
    fn recover_storage(&self) -> ReaderResult<()> {
        // 1. Finish private-copy deletions that were interrupted.
        let pending = {
            let library = self.library.lock().unwrap();
            library.pending_deletes()?
        };
        for book_id in pending {
            if Uuid::parse_str(&book_id).is_err() {
                let library = self.library.lock().unwrap();
                let _ = library.clear_pending_delete(&book_id);
                continue;
            }
            if self.paths.remove_book_dir(&book_id).is_ok() {
                let library = self.library.lock().unwrap();
                library.clear_pending_delete(&book_id)?;
            }
        }

        // 2. Startup has no active import task, so every staging directory is
        //    an interrupted task and may be removed as a unit.
        if let Ok(entries) = fs::read_dir(self.paths.staging_root()) {
            for entry in entries.flatten() {
                let name = entry.file_name().to_string_lossy().to_string();
                if Uuid::parse_str(&name).is_ok() {
                    let _ = self.paths.remove_staging_dir(&name);
                }
            }
        }

        // 3. An unregistered book directory is quarantined for later review.
        let known: HashSet<String> = {
            let library = self.library.lock().unwrap();
            library.list_book_ids()?.into_iter().collect()
        };
        if let Ok(entries) = fs::read_dir(self.paths.books_root()) {
            for entry in entries.flatten() {
                let name = entry.file_name().to_string_lossy().to_string();
                if known.contains(&name) {
                    continue;
                }
                let Ok(file_type) = entry.file_type() else {
                    continue;
                };
                if !file_type.is_dir() || file_type.is_symlink() {
                    continue;
                }
                let destination = self
                    .paths
                    .quarantine_root()
                    .join(format!("{name}-{}", now_ms()));
                let _ = fs::rename(entry.path(), destination);
            }
        }
        Ok(())
    }

    /// Used by tests and diagnostics: wait for a background worker to finish.
    pub fn wait_for_job_terminal(
        &self,
        job_id: &str,
        timeout: Duration,
    ) -> ReaderResult<ImportSnapshot> {
        let started = std::time::Instant::now();
        loop {
            let snapshot = self.get_import(job_id)?;
            if snapshot.phase.is_terminal() || started.elapsed() >= timeout {
                return Ok(snapshot);
            }
            std::thread::sleep(Duration::from_millis(20));
        }
    }
}

pub(crate) fn new_session_id() -> String {
    Uuid::new_v4().to_string()
}
