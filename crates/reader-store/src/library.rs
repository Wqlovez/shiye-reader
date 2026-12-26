use crate::paths::LibraryPaths;
use reader_model::{BookFormat, ErrorCode, ReaderError, ReaderResult};
use rusqlite::{params, Connection, OptionalExtension};
use std::path::Path;
use std::str::FromStr;
use std::time::Duration;

const LIBRARY_SCHEMA: &str = r#"
CREATE TABLE books (
    id TEXT PRIMARY KEY NOT NULL,
    format TEXT NOT NULL CHECK (format IN ('md','txt','epub')),
    sha256 TEXT NOT NULL CHECK (length(sha256) = 64),
    title TEXT NOT NULL,
    author TEXT,
    encoding TEXT,
    size_bytes INTEGER NOT NULL CHECK (size_bytes > 0),
    revision INTEGER NOT NULL CHECK (revision > 0),
    imported_at INTEGER NOT NULL,
    last_opened_at INTEGER,
    UNIQUE (format, sha256)
);
CREATE INDEX books_recent ON books(last_opened_at DESC, imported_at DESC, id);

CREATE TABLE positions (
    book_id TEXT PRIMARY KEY NOT NULL REFERENCES books(id) ON DELETE CASCADE,
    locator_json TEXT NOT NULL,
    chapter_title TEXT,
    updated_at INTEGER NOT NULL
);
CREATE TABLE settings (
    key TEXT PRIMARY KEY NOT NULL,
    value_json TEXT NOT NULL
);
CREATE TABLE attachments (
    book_id TEXT NOT NULL REFERENCES books(id) ON DELETE CASCADE,
    ref_key TEXT NOT NULL,
    asset_id TEXT NOT NULL UNIQUE,
    mime TEXT NOT NULL,
    PRIMARY KEY (book_id, ref_key)
);
CREATE TABLE pending_deletes (
    book_id TEXT PRIMARY KEY NOT NULL,
    queued_at INTEGER NOT NULL
);
PRAGMA user_version = 1;
"#;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BookRecord {
    pub id: String,
    pub format: BookFormat,
    pub sha256: String,
    pub title: String,
    pub author: Option<String>,
    pub encoding: Option<String>,
    pub size_bytes: u64,
    pub revision: u32,
    pub imported_at: i64,
    pub last_opened_at: Option<i64>,
}

#[derive(Debug, Clone)]
pub struct PositionRecord {
    pub locator_json: String,
    pub chapter_title: Option<String>,
    pub updated_at: i64,
}

#[derive(Debug, Clone)]
pub struct BookWithPosition {
    pub book: BookRecord,
    pub position: Option<PositionRecord>,
}

#[derive(Debug, Clone)]
pub struct AttachmentRecord {
    pub book_id: String,
    pub ref_key: String,
    pub asset_id: String,
    pub mime: String,
}

pub struct LibraryDb {
    conn: Connection,
}

fn db_error(phase: &str, error: impl std::fmt::Display) -> ReaderError {
    ReaderError::new(ErrorCode::Io, phase).with_detail(error.to_string())
}

impl LibraryDb {
    pub fn open(paths: &LibraryPaths) -> ReaderResult<Self> {
        let path = paths.library_db();
        let conn = Connection::open(&path).map_err(|error| db_error("storage", error))?;
        conn.busy_timeout(Duration::from_secs(5))
            .map_err(|error| db_error("storage", error))?;
        let foreign: i64 = conn
            .query_row("PRAGMA foreign_keys", [], |row| row.get(0))
            .unwrap_or(0);
        let _ = foreign;
        conn.execute_batch("PRAGMA foreign_keys = ON; PRAGMA journal_mode = WAL;")
            .map_err(|error| db_error("storage", error))?;
        let version: i64 = conn
            .query_row("PRAGMA user_version", [], |row| row.get(0))
            .map_err(|error| db_error("storage", error))?;
        match version {
            0 => {
                // Back up only when an unexpected pre-versioned library already
                // contains user tables. A brand-new database needs no snapshot.
                let table_count: i64 = conn
                    .query_row(
                        "SELECT COUNT(*) FROM sqlite_master WHERE type='table' AND name NOT LIKE 'sqlite_%'",
                        [],
                        |row| row.get(0),
                    )
                    .map_err(|error| db_error("storage", error))?;
                if table_count > 0 {
                    let backup = path.with_file_name(format!("library.pre-v1-{}.db", now_ms()));
                    backup_database(&conn, &backup)?;
                }
                let tx = conn
                    .unchecked_transaction()
                    .map_err(|error| db_error("migration", error))?;
                tx.execute_batch(LIBRARY_SCHEMA)
                    .map_err(|error| db_error("migration", error))?;
                tx.commit().map_err(|error| db_error("migration", error))?;
            }
            1 => {}
            _ => {
                return Err(ReaderError::new(ErrorCode::InvalidInput, "migration")
                    .with_detail("library schema version is newer than this app"))
            }
        }
        Ok(Self { conn })
    }

    pub fn connection(&self) -> &Connection {
        &self.conn
    }

    pub fn get_book(&self, id: &str) -> ReaderResult<Option<BookRecord>> {
        self.conn
            .query_row(
                "SELECT id, format, sha256, title, author, encoding, size_bytes, revision, imported_at, last_opened_at FROM books WHERE id = ?1",
                params![id],
                row_to_book,
            )
            .optional()
            .map_err(|error| db_error("storage", error))
    }

    pub fn get_book_by_hash(
        &self,
        format: BookFormat,
        sha256: &str,
    ) -> ReaderResult<Option<BookRecord>> {
        self.conn
            .query_row(
                "SELECT id, format, sha256, title, author, encoding, size_bytes, revision, imported_at, last_opened_at FROM books WHERE format = ?1 AND sha256 = ?2",
                params![format.as_str(), sha256],
                row_to_book,
            )
            .optional()
            .map_err(|error| db_error("storage", error))
    }

    pub fn list_books_with_positions(&self) -> ReaderResult<Vec<BookWithPosition>> {
        let mut stmt = self
            .conn
            .prepare(
                "SELECT b.id, b.format, b.sha256, b.title, b.author, b.encoding, b.size_bytes, b.revision, b.imported_at, b.last_opened_at, p.locator_json, p.chapter_title, p.updated_at \
                 FROM books b LEFT JOIN positions p ON p.book_id = b.id \
                 ORDER BY COALESCE(b.last_opened_at, -1) DESC, b.imported_at DESC, b.id ASC",
            )
            .map_err(|error| db_error("storage", error))?;
        let rows = stmt
            .query_map([], |row| {
                let book = row_to_book(row)?;
                let locator_json: Option<String> = row.get(10)?;
                let chapter_title: Option<String> = row.get(11)?;
                let updated_at: Option<i64> = row.get(12)?;
                Ok(BookWithPosition {
                    book,
                    position: locator_json.map(|locator_json| PositionRecord {
                        locator_json,
                        chapter_title,
                        updated_at: updated_at.unwrap_or(0),
                    }),
                })
            })
            .map_err(|error| db_error("storage", error))?;
        let mut out = Vec::new();
        for row in rows {
            out.push(row.map_err(|error| db_error("storage", error))?);
        }
        Ok(out)
    }

    pub fn list_book_ids(&self) -> ReaderResult<Vec<String>> {
        let mut stmt = self
            .conn
            .prepare("SELECT id FROM books")
            .map_err(|error| db_error("storage", error))?;
        let rows = stmt
            .query_map([], |row| row.get::<_, String>(0))
            .map_err(|error| db_error("storage", error))?;
        let mut out = Vec::new();
        for row in rows {
            out.push(row.map_err(|error| db_error("storage", error))?);
        }
        Ok(out)
    }

    pub fn insert_book(&self, book: &BookRecord) -> ReaderResult<()> {
        self.conn
            .execute(
                "INSERT INTO books (id, format, sha256, title, author, encoding, size_bytes, revision, imported_at, last_opened_at) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10)",
                params![
                    book.id,
                    book.format.as_str(),
                    book.sha256,
                    book.title,
                    book.author,
                    book.encoding,
                    book.size_bytes as i64,
                    book.revision as i64,
                    book.imported_at,
                    book.last_opened_at
                ],
            )
            .map_err(|error| {
                let mut err = db_error("commit", error);
                if err.detail.as_deref().map(|value| value.contains("UNIQUE")).unwrap_or(false) {
                    err.code = ErrorCode::Busy;
                }
                err
            })?;
        Ok(())
    }

    pub fn update_revision(
        &self,
        book_id: &str,
        revision: u32,
        encoding: Option<&str>,
        title: Option<&str>,
        author: Option<&str>,
    ) -> ReaderResult<()> {
        self.conn
            .execute(
                "UPDATE books SET revision = ?2, encoding = COALESCE(?3, encoding), title = COALESCE(?4, title), author = COALESCE(?5, author) WHERE id = ?1",
                params![book_id, revision as i64, encoding, title, author],
            )
            .map_err(|error| db_error("storage", error))?;
        Ok(())
    }

    pub fn set_last_opened(&self, book_id: &str, at: i64) -> ReaderResult<()> {
        self.conn
            .execute(
                "UPDATE books SET last_opened_at = ?2 WHERE id = ?1",
                params![book_id, at],
            )
            .map_err(|error| db_error("storage", error))?;
        Ok(())
    }

    pub fn get_position(&self, book_id: &str) -> ReaderResult<Option<PositionRecord>> {
        self.conn
            .query_row(
                "SELECT locator_json, chapter_title, updated_at FROM positions WHERE book_id = ?1",
                params![book_id],
                |row| {
                    Ok(PositionRecord {
                        locator_json: row.get(0)?,
                        chapter_title: row.get(1)?,
                        updated_at: row.get(2)?,
                    })
                },
            )
            .optional()
            .map_err(|error| db_error("storage", error))
    }

    pub fn upsert_position(
        &self,
        book_id: &str,
        locator_json: &str,
        chapter_title: Option<&str>,
        updated_at: i64,
    ) -> ReaderResult<()> {
        self.conn
            .execute(
                "INSERT INTO positions (book_id, locator_json, chapter_title, updated_at) VALUES (?1, ?2, ?3, ?4) \
                 ON CONFLICT(book_id) DO UPDATE SET locator_json = excluded.locator_json, chapter_title = excluded.chapter_title, updated_at = excluded.updated_at",
                params![book_id, locator_json, chapter_title, updated_at],
            )
            .map_err(|error| {
                let mut err = db_error("save", error);
                err.code = ErrorCode::SaveFailed;
                err.retryable = true;
                err
            })?;
        Ok(())
    }

    /// Deletes the library record, cascading positions and attachment rows,
    /// and records a cleanup task in the same transaction.
    pub fn remove_book(&self, book_id: &str, queued_at: i64) -> ReaderResult<bool> {
        let tx = self
            .conn
            .unchecked_transaction()
            .map_err(|error| db_error("storage", error))?;
        let existed = tx
            .execute("DELETE FROM books WHERE id = ?1", params![book_id])
            .map_err(|error| db_error("storage", error))?
            > 0;
        tx.execute(
            "INSERT OR IGNORE INTO pending_deletes (book_id, queued_at) VALUES (?1, ?2)",
            params![book_id, queued_at],
        )
        .map_err(|error| db_error("storage", error))?;
        tx.commit().map_err(|error| db_error("storage", error))?;
        Ok(existed)
    }

    pub fn pending_deletes(&self) -> ReaderResult<Vec<String>> {
        let mut stmt = self
            .conn
            .prepare("SELECT book_id FROM pending_deletes ORDER BY queued_at ASC")
            .map_err(|error| db_error("storage", error))?;
        let rows = stmt
            .query_map([], |row| row.get::<_, String>(0))
            .map_err(|error| db_error("storage", error))?;
        let mut out = Vec::new();
        for row in rows {
            out.push(row.map_err(|error| db_error("storage", error))?);
        }
        Ok(out)
    }

    pub fn clear_pending_delete(&self, book_id: &str) -> ReaderResult<()> {
        self.conn
            .execute(
                "DELETE FROM pending_deletes WHERE book_id = ?1",
                params![book_id],
            )
            .map_err(|error| db_error("storage", error))?;
        Ok(())
    }

    pub fn get_setting(&self, key: &str) -> ReaderResult<Option<String>> {
        self.conn
            .query_row(
                "SELECT value_json FROM settings WHERE key = ?1",
                params![key],
                |row| row.get(0),
            )
            .optional()
            .map_err(|error| db_error("storage", error))
    }

    pub fn set_setting(&self, key: &str, value_json: &str) -> ReaderResult<()> {
        self.conn
            .execute(
                "INSERT INTO settings (key, value_json) VALUES (?1, ?2) \
                 ON CONFLICT(key) DO UPDATE SET value_json = excluded.value_json",
                params![key, value_json],
            )
            .map_err(|error| db_error("storage", error))?;
        Ok(())
    }

    pub fn attachment_asset_id(
        &self,
        book_id: &str,
        ref_key: &str,
    ) -> ReaderResult<Option<String>> {
        self.conn
            .query_row(
                "SELECT asset_id FROM attachments WHERE book_id = ?1 AND ref_key = ?2",
                params![book_id, ref_key],
                |row| row.get(0),
            )
            .optional()
            .map_err(|error| db_error("storage", error))
    }

    pub fn attachments(&self, book_id: &str) -> ReaderResult<Vec<AttachmentRecord>> {
        let mut stmt = self
            .conn
            .prepare("SELECT book_id, ref_key, asset_id, mime FROM attachments WHERE book_id = ?1")
            .map_err(|error| db_error("storage", error))?;
        let rows = stmt
            .query_map(params![book_id], |row| {
                Ok(AttachmentRecord {
                    book_id: row.get(0)?,
                    ref_key: row.get(1)?,
                    asset_id: row.get(2)?,
                    mime: row.get(3)?,
                })
            })
            .map_err(|error| db_error("storage", error))?;
        let mut out = Vec::new();
        for row in rows {
            out.push(row.map_err(|error| db_error("storage", error))?);
        }
        Ok(out)
    }

    pub fn upsert_attachment(
        &self,
        book_id: &str,
        ref_key: &str,
        asset_id: &str,
        mime: &str,
    ) -> ReaderResult<Option<String>> {
        let tx = self
            .conn
            .unchecked_transaction()
            .map_err(|error| db_error("storage", error))?;
        let previous: Option<String> = tx
            .query_row(
                "SELECT asset_id FROM attachments WHERE book_id = ?1 AND ref_key = ?2",
                params![book_id, ref_key],
                |row| row.get(0),
            )
            .optional()
            .map_err(|error| db_error("storage", error))?;
        tx.execute(
            "INSERT INTO attachments (book_id, ref_key, asset_id, mime) VALUES (?1, ?2, ?3, ?4) \
             ON CONFLICT(book_id, ref_key) DO UPDATE SET asset_id = excluded.asset_id, mime = excluded.mime",
            params![book_id, ref_key, asset_id, mime],
        )
        .map_err(|error| db_error("storage", error))?;
        tx.commit().map_err(|error| db_error("storage", error))?;
        Ok(previous)
    }
}

fn row_to_book(row: &rusqlite::Row<'_>) -> rusqlite::Result<BookRecord> {
    let format: String = row.get(1)?;
    let format = BookFormat::from_str(&format).map_err(|_| {
        rusqlite::Error::FromSqlConversionFailure(
            1,
            rusqlite::types::Type::Text,
            Box::new(std::io::Error::new(
                std::io::ErrorKind::InvalidData,
                "unknown format",
            )),
        )
    })?;
    Ok(BookRecord {
        id: row.get(0)?,
        format,
        sha256: row.get(2)?,
        title: row.get(3)?,
        author: row.get(4)?,
        encoding: row.get(5)?,
        size_bytes: row.get::<_, i64>(6)? as u64,
        revision: row.get::<_, i64>(7)? as u32,
        imported_at: row.get(8)?,
        last_opened_at: row.get(9)?,
    })
}

pub fn now_ms() -> i64 {
    use std::time::{SystemTime, UNIX_EPOCH};
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|duration| duration.as_millis() as i64)
        .unwrap_or(0)
}

/// SQLite online backup API; used before potential migrations.
pub fn backup_database(conn: &Connection, destination: &Path) -> ReaderResult<()> {
    let mut destination_conn =
        Connection::open(destination).map_err(|error| db_error("migration", error))?;
    let backup = rusqlite::backup::Backup::new(conn, &mut destination_conn)
        .map_err(|error| db_error("migration", error))?;
    backup
        .run_to_completion(64, Duration::from_millis(2), None)
        .map_err(|error| db_error("migration", error))?;
    Ok(())
}
