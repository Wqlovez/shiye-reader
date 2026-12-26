use crate::paths::valid_resource_id;
use reader_model::*;
use rusqlite::{params, Connection, OpenFlags, OptionalExtension};
use std::collections::HashMap;
use std::fs;
use std::path::Path;
use std::time::Duration;

const INDEX_SCHEMA: &str = r#"
CREATE TABLE sources (
    source_id INTEGER PRIMARY KEY,
    source_key TEXT NOT NULL,
    occurrence INTEGER NOT NULL CHECK (occurrence >= 0),
    is_main INTEGER NOT NULL CHECK (is_main IN (0,1)),
    UNIQUE (source_key, occurrence)
);
CREATE TABLE chunks (
    chunk_no INTEGER PRIMARY KEY,
    source_id INTEGER NOT NULL REFERENCES sources(source_id),
    first_block INTEGER NOT NULL UNIQUE,
    last_block INTEGER NOT NULL CHECK (last_block >= first_block),
    main_start INTEGER NOT NULL CHECK (main_start >= 0),
    main_units INTEGER NOT NULL CHECK (main_units >= 0),
    blocks_json TEXT NOT NULL
);
CREATE INDEX chunks_by_progress ON chunks(main_start) WHERE main_units > 0;
CREATE TABLE targets (
    source_id INTEGER NOT NULL REFERENCES sources(source_id),
    fragment TEXT NOT NULL,
    block_no INTEGER NOT NULL,
    offset_utf16 INTEGER NOT NULL CHECK (offset_utf16 >= 0),
    PRIMARY KEY (source_id, fragment)
);
CREATE TABLE toc (
    ordinal INTEGER PRIMARY KEY,
    depth INTEGER NOT NULL CHECK (depth >= 0),
    title TEXT NOT NULL,
    source_id INTEGER NOT NULL,
    fragment TEXT NOT NULL,
    FOREIGN KEY (source_id, fragment) REFERENCES targets(source_id, fragment)
);
CREATE TABLE resources (
    resource_id TEXT PRIMARY KEY NOT NULL,
    kind TEXT NOT NULL CHECK (kind IN ('epub','inline','attachment')),
    ref_key TEXT NOT NULL,
    mime TEXT,
    width INTEGER,
    height INTEGER,
    UNIQUE (kind, ref_key)
);
PRAGMA user_version = 1;
"#;

pub const CHUNK_TARGET_BYTES: usize = 32_000;
pub const CHUNK_HARD_LIMIT_BYTES: usize = 128 * 1024;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct IndexStats {
    pub total_units: u64,
    pub main_units: u64,
    pub chunk_count: u32,
    pub block_count: u32,
    pub source_count: u32,
    pub toc_count: u32,
}

#[derive(Debug, Clone)]
struct ChunkPlan {
    chunk_no: u32,
    source_id: u32,
    first_block: u32,
    last_block: u32,
    main_start: u64,
    main_units: u64,
    blocks_json: String,
}

fn index_error(phase: &str, detail: impl Into<String>) -> ReaderError {
    ReaderError::new(ErrorCode::Internal, phase).with_detail(detail.into())
}

fn read_error(error: impl std::fmt::Display) -> ReaderError {
    ReaderError::new(ErrorCode::IndexCorrupt, "index").with_detail(error.to_string())
}

fn plan_chunks(sources: &[ParsedSource]) -> ReaderResult<(Vec<ChunkPlan>, IndexStats)> {
    let mut plans: Vec<ChunkPlan> = Vec::new();
    let mut main_total: u64 = 0;
    let mut block_count: u64 = 0;
    for (source_index, source) in sources.iter().enumerate() {
        let source_id = (source_index + 1) as u32;
        block_count += source.blocks.len() as u64;
        let mut current: Vec<Block> = Vec::new();
        let mut current_json = String::new();
        let mut current_main_units: u64 = 0;
        for block in &source.blocks {
            let mut candidate = current.clone();
            candidate.push(block.clone());
            let candidate_json = serde_json::to_string(&candidate)
                .map_err(|error| index_error("index", format!("serialize blocks: {error}")))?;
            if candidate_json.len() > CHUNK_HARD_LIMIT_BYTES {
                if current.is_empty() {
                    return Err(ReaderError::new(ErrorCode::LimitExceeded, "index")
                        .with_detail("单个正文块超过可处理范围"));
                }
            }
            if !current.is_empty() && candidate_json.len() > CHUNK_TARGET_BYTES {
                let first_block = current.first().map(|block| block.no).unwrap_or(0);
                let last_block = current.last().map(|block| block.no).unwrap_or(first_block);
                let main_units = if source.is_main {
                    current_main_units
                } else {
                    0
                };
                plans.push(ChunkPlan {
                    chunk_no: plans.len() as u32,
                    source_id,
                    first_block,
                    last_block,
                    main_start: main_total,
                    main_units,
                    blocks_json: current_json,
                });
                if source.is_main {
                    main_total = main_total.saturating_add(main_units);
                }
                current.clear();
                current_main_units = 0;
            }
            let unit = block.units();
            current_main_units = current_main_units.saturating_add(unit);
            current.push(block.clone());
            current_json = if current.len() == 1 {
                serde_json::to_string(&current)
                    .map_err(|error| index_error("index", error.to_string()))?
            } else {
                candidate_json
            };
            if current_json.len() > CHUNK_HARD_LIMIT_BYTES {
                return Err(ReaderError::new(ErrorCode::LimitExceeded, "index")
                    .with_detail("单个正文块超过可处理范围"));
            }
        }
        if !current.is_empty() {
            let first_block = current.first().map(|block| block.no).unwrap_or(0);
            let last_block = current.last().map(|block| block.no).unwrap_or(first_block);
            let main_units = if source.is_main {
                current_main_units
            } else {
                0
            };
            plans.push(ChunkPlan {
                chunk_no: plans.len() as u32,
                source_id,
                first_block,
                last_block,
                main_start: main_total,
                main_units,
                blocks_json: current_json,
            });
            if source.is_main {
                main_total = main_total.saturating_add(main_units);
            }
        }
    }
    let stats = IndexStats {
        total_units: main_total,
        main_units: main_total,
        chunk_count: plans.len() as u32,
        block_count: block_count as u32,
        source_count: sources.len() as u32,
        toc_count: 0,
    };
    Ok((plans, stats))
}

/// Writes one complete revision: index database, validated inline resource
/// files and the optional cover. The target directory must not yet be live.
pub fn write_revision(revision_dir: &Path, parsed: &ParsedBook) -> ReaderResult<IndexStats> {
    parsed.validate()?;
    if revision_dir.exists() {
        crate::paths::remove_dir_if_exists(revision_dir).map_err(|error| {
            ReaderError::new(ErrorCode::Io, "index").with_detail(error.to_string())
        })?;
    }
    fs::create_dir_all(revision_dir)
        .map_err(|error| ReaderError::new(ErrorCode::Io, "index").with_detail(error.to_string()))?;
    let inline_dir = revision_dir.join("inline");
    for resource in &parsed.resources {
        if !valid_resource_id(&resource.resource_id) {
            return Err(index_error("index", "invalid resource id"));
        }
        if let Some(data) = &resource.data {
            fs::create_dir_all(&inline_dir).map_err(|error| {
                ReaderError::new(ErrorCode::Io, "index").with_detail(error.to_string())
            })?;
            fs::write(
                inline_dir.join(format!("{}.bin", resource.resource_id)),
                data,
            )
            .map_err(|error| {
                ReaderError::new(ErrorCode::Io, "index").with_detail(error.to_string())
            })?;
        }
    }
    if let Some(cover) = &parsed.cover {
        fs::write(revision_dir.join("cover.bin"), &cover.data).map_err(|error| {
            ReaderError::new(ErrorCode::Io, "index").with_detail(error.to_string())
        })?;
        fs::write(revision_dir.join("cover.mime"), &cover.mime).map_err(|error| {
            ReaderError::new(ErrorCode::Io, "index").with_detail(error.to_string())
        })?;
    }

    let (plans, mut stats) = plan_chunks(&parsed.sources)?;
    if plans.is_empty() {
        return Err(
            ReaderError::new(ErrorCode::EmptyContent, "index").with_detail("没有可索引的正文")
        );
    }
    if stats.total_units == 0 {
        return Err(ReaderError::new(ErrorCode::EmptyContent, "index").with_detail("没有主文内容"));
    }

    let index_path = revision_dir.join("index.db");
    if index_path.exists() {
        let _ = fs::remove_file(&index_path);
    }
    let mut conn =
        Connection::open(&index_path).map_err(|error| index_error("index", error.to_string()))?;
    conn.busy_timeout(Duration::from_secs(5))
        .map_err(|error| index_error("index", error.to_string()))?;
    conn.execute_batch("PRAGMA foreign_keys = ON; PRAGMA journal_mode = DELETE;")
        .map_err(|error| index_error("index", error.to_string()))?;
    let tx = conn
        .transaction()
        .map_err(|error| index_error("index", error.to_string()))?;
    tx.execute_batch(INDEX_SCHEMA)
        .map_err(|error| index_error("index", error.to_string()))?;

    let mut source_ids: HashMap<(String, u32), u32> = HashMap::new();
    for (index, source) in parsed.sources.iter().enumerate() {
        let source_id = (index + 1) as u32;
        source_ids.insert((source.source_key.clone(), source.occurrence), source_id);
        tx.execute(
            "INSERT INTO sources (source_id, source_key, occurrence, is_main) VALUES (?1, ?2, ?3, ?4)",
            params![source_id, source.source_key, source.occurrence, if source.is_main { 1 } else { 0 }],
        )
        .map_err(|error| index_error("index", error.to_string()))?;
    }
    for plan in &plans {
        tx.execute(
            "INSERT INTO chunks (chunk_no, source_id, first_block, last_block, main_start, main_units, blocks_json) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)",
            params![
                plan.chunk_no,
                plan.source_id,
                plan.first_block,
                plan.last_block,
                plan.main_start as i64,
                plan.main_units as i64,
                plan.blocks_json
            ],
        )
        .map_err(|error| index_error("index", error.to_string()))?;
    }
    for target in &parsed.targets {
        let source_id = *source_ids
            .get(&(target.source_key.clone(), target.occurrence))
            .ok_or_else(|| index_error("index", "target source missing"))?;
        tx.execute(
            "INSERT INTO targets (source_id, fragment, block_no, offset_utf16) VALUES (?1, ?2, ?3, ?4)",
            params![source_id, target.fragment, target.block_no, target.offset_utf16],
        )
        .map_err(|error| index_error("index", error.to_string()))?;
    }
    for (ordinal, entry) in parsed.toc.iter().enumerate() {
        let source_id = *source_ids
            .get(&(entry.source_key.clone(), entry.occurrence))
            .ok_or_else(|| index_error("index", "toc source missing"))?;
        let exists: Option<i64> = tx
            .query_row(
                "SELECT 1 FROM targets WHERE source_id = ?1 AND fragment = ?2",
                params![source_id, entry.fragment],
                |row| row.get(0),
            )
            .optional()
            .map_err(|error| index_error("index", error.to_string()))?;
        if exists.is_none() {
            return Err(index_error("index", "toc target missing"));
        }
        tx.execute(
            "INSERT INTO toc (ordinal, depth, title, source_id, fragment) VALUES (?1, ?2, ?3, ?4, ?5)",
            params![ordinal as i64, entry.depth, entry.title, source_id, entry.fragment],
        )
        .map_err(|error| index_error("index", error.to_string()))?;
    }
    for resource in &parsed.resources {
        tx.execute(
            "INSERT INTO resources (resource_id, kind, ref_key, mime, width, height) VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
            params![
                resource.resource_id,
                resource.kind.as_db_str(),
                resource.ref_key,
                resource.mime,
                resource.width,
                resource.height
            ],
        )
        .map_err(|error| index_error("index", error.to_string()))?;
    }
    tx.commit()
        .map_err(|error| index_error("index", error.to_string()))?;
    conn.execute_batch("PRAGMA optimize;")
        .map_err(|error| index_error("index", error.to_string()))?;
    conn.close()
        .map_err(|(_, error)| index_error("index", error.to_string()))?;
    stats.toc_count = parsed.toc.len() as u32;
    Ok(stats)
}

#[derive(Debug, Clone)]
pub struct ChunkRow {
    pub chunk_no: u32,
    pub source_key: String,
    pub occurrence: u32,
    pub is_main: bool,
    pub prev: Option<u32>,
    pub next: Option<u32>,
    pub blocks: Vec<Block>,
    pub main_start: u64,
    pub main_units: u64,
    pub total_units: u64,
}

#[derive(Debug, Clone)]
pub struct TocRow {
    pub ordinal: u32,
    pub depth: u32,
    pub title: String,
    pub target_id: String,
    pub block_no: u32,
}

#[derive(Debug, Clone)]
pub struct ResolvedRow {
    pub target_id: String,
    pub block_no: u32,
    pub offset_utf16: u32,
    pub chunk_no: u32,
    pub is_main: bool,
    pub source_key: String,
    pub occurrence: u32,
    pub fragment: String,
}

#[derive(Debug, Clone)]
pub struct BlockLocation {
    pub block_no: u32,
    pub chunk_no: u32,
    pub source_key: String,
    pub occurrence: u32,
    pub is_main: bool,
    pub main_start: u64,
    pub main_units: u64,
    pub total_units: u64,
    pub units_before_block: u64,
    pub block_units: u64,
}

#[derive(Debug, Clone)]
pub struct FoundBlock {
    pub block_no: u32,
    pub offset_utf16: u32,
    pub chunk_no: u32,
    pub progress: f64,
    pub is_main: bool,
    pub source_key: String,
    pub occurrence: u32,
}

#[derive(Debug, Clone)]
pub struct ResourceRow {
    pub resource_id: String,
    pub kind: String,
    pub ref_key: String,
    pub mime: Option<String>,
    pub width: Option<u32>,
    pub height: Option<u32>,
}

pub struct IndexReader {
    conn: Connection,
}

impl IndexReader {
    pub fn open(path: &Path) -> ReaderResult<Self> {
        if !path.is_file() {
            return Err(ReaderError::new(ErrorCode::IndexCorrupt, "index")
                .with_detail("index database is missing"));
        }
        let conn = Connection::open_with_flags(
            path,
            OpenFlags::SQLITE_OPEN_READ_ONLY | OpenFlags::SQLITE_OPEN_NO_MUTEX,
        )
        .map_err(read_error)?;
        conn.busy_timeout(Duration::from_secs(2)).ok();
        let version: i64 = conn
            .query_row("PRAGMA user_version", [], |row| row.get(0))
            .map_err(read_error)?;
        if version != 1 {
            return Err(ReaderError::new(ErrorCode::IndexCorrupt, "index")
                .with_detail("unsupported index revision"));
        }
        let _: i64 = conn
            .query_row("SELECT COUNT(*) FROM chunks", [], |row| row.get(0))
            .map_err(read_error)?;
        Ok(Self { conn })
    }

    pub fn stats(&self) -> ReaderResult<IndexStats> {
        let main_units: i64 = self
            .conn
            .query_row(
                "SELECT COALESCE(SUM(main_units), 0) FROM chunks",
                [],
                |row| row.get(0),
            )
            .map_err(read_error)?;
        let chunk_count: i64 = self
            .conn
            .query_row("SELECT COUNT(*) FROM chunks", [], |row| row.get(0))
            .map_err(read_error)?;
        let block_count: i64 = self
            .conn
            .query_row(
                "SELECT COALESCE(MAX(last_block) + 1, 0) FROM chunks",
                [],
                |row| row.get(0),
            )
            .map_err(read_error)?;
        let source_count: i64 = self
            .conn
            .query_row("SELECT COUNT(*) FROM sources", [], |row| row.get(0))
            .map_err(read_error)?;
        let toc_count: i64 = self
            .conn
            .query_row("SELECT COUNT(*) FROM toc", [], |row| row.get(0))
            .map_err(read_error)?;
        Ok(IndexStats {
            total_units: main_units as u64,
            main_units: main_units as u64,
            chunk_count: chunk_count as u32,
            block_count: block_count as u32,
            source_count: source_count as u32,
            toc_count: toc_count as u32,
        })
    }

    pub fn total_units(&self) -> ReaderResult<u64> {
        let value: i64 = self
            .conn
            .query_row(
                "SELECT COALESCE(SUM(main_units), 0) FROM chunks",
                [],
                |row| row.get(0),
            )
            .map_err(read_error)?;
        Ok(value as u64)
    }

    pub fn get_chunk(&self, chunk_no: u32) -> ReaderResult<ChunkRow> {
        let total_units = self.total_units()?;
        let count: i64 = self
            .conn
            .query_row("SELECT COUNT(*) FROM chunks", [], |row| row.get(0))
            .map_err(read_error)?;
        if chunk_no as i64 >= count {
            return Err(ReaderError::new(ErrorCode::InvalidInput, "index")
                .with_detail("chunk number is out of range"));
        }
        let row = self
            .conn
            .query_row(
                "SELECT c.chunk_no, c.source_id, s.source_key, s.occurrence, s.is_main, c.first_block, c.last_block, c.main_start, c.main_units, c.blocks_json \
                 FROM chunks c JOIN sources s ON s.source_id = c.source_id WHERE c.chunk_no = ?1",
                params![chunk_no],
                |row| {
                    Ok((
                        row.get::<_, u32>(0)?,
                        row.get::<_, u32>(1)?,
                        row.get::<_, String>(2)?,
                        row.get::<_, u32>(3)?,
                        row.get::<_, i64>(4)? != 0,
                        row.get::<_, u32>(5)?,
                        row.get::<_, u32>(6)?,
                        row.get::<_, i64>(7)? as u64,
                        row.get::<_, i64>(8)? as u64,
                        row.get::<_, String>(9)?,
                    ))
                },
            )
            .optional()
            .map_err(read_error)?
            .ok_or_else(|| ReaderError::new(ErrorCode::InvalidInput, "index").with_detail("chunk not found"))?;
        let (
            chunk_no,
            _source_id,
            source_key,
            occurrence,
            is_main,
            first_block,
            last_block,
            main_start,
            main_units,
            blocks_json,
        ) = row;
        let blocks: Vec<Block> = serde_json::from_str(&blocks_json).map_err(read_error)?;
        if blocks.len() != (last_block - first_block + 1) as usize {
            return Err(ReaderError::new(ErrorCode::IndexCorrupt, "index")
                .with_detail("chunk block count mismatch"));
        }
        for (offset, block) in blocks.iter().enumerate() {
            if block.no != first_block + offset as u32 {
                return Err(ReaderError::new(ErrorCode::IndexCorrupt, "index")
                    .with_detail("chunk block number mismatch"));
            }
        }
        Ok(ChunkRow {
            chunk_no,
            source_key,
            occurrence,
            is_main,
            prev: if chunk_no > 0 {
                Some(chunk_no - 1)
            } else {
                None
            },
            next: if (chunk_no as i64) + 1 < count {
                Some(chunk_no + 1)
            } else {
                None
            },
            blocks,
            main_start,
            main_units,
            total_units,
        })
    }

    pub fn get_toc(&self, offset: u32, limit: u32) -> ReaderResult<(Vec<TocRow>, u32)> {
        let total: i64 = self
            .conn
            .query_row("SELECT COUNT(*) FROM toc", [], |row| row.get(0))
            .map_err(read_error)?;
        let mut stmt = self
            .conn
            .prepare(
                "SELECT t.ordinal, t.depth, t.title, t.source_id, t.fragment, tg.block_no \
                 FROM toc t JOIN targets tg ON tg.source_id = t.source_id AND tg.fragment = t.fragment \
                 ORDER BY t.ordinal ASC LIMIT ?1 OFFSET ?2",
            )
            .map_err(read_error)?;
        let rows = stmt
            .query_map(params![limit as i64, offset as i64], |row| {
                let ordinal: i64 = row.get(0)?;
                let depth: u32 = row.get(1)?;
                let title: String = row.get(2)?;
                let source_id: i64 = row.get(3)?;
                let fragment: String = row.get(4)?;
                let block_no: u32 = row.get(5)?;
                Ok(TocRow {
                    ordinal: ordinal as u32,
                    depth,
                    title,
                    target_id: format!("{source_id}:{fragment}"),
                    block_no,
                })
            })
            .map_err(read_error)?;
        let mut entries = Vec::new();
        for row in rows {
            entries.push(row.map_err(read_error)?);
        }
        Ok((entries, total as u32))
    }

    pub fn resolve_target(&self, target_id: &str) -> ReaderResult<ResolvedRow> {
        let Some((source_id, fragment)) = target_id.split_once(':') else {
            return Err(ReaderError::new(ErrorCode::InvalidTarget, "index"));
        };
        let source_id: i64 = source_id
            .parse()
            .map_err(|_| ReaderError::new(ErrorCode::InvalidTarget, "index"))?;
        let row = self
            .conn
            .query_row(
                "SELECT t.block_no, t.offset_utf16, s.is_main, s.source_key, s.occurrence \
                 FROM targets t JOIN sources s ON s.source_id = t.source_id \
                 WHERE t.source_id = ?1 AND t.fragment = ?2",
                params![source_id, fragment],
                |row| {
                    Ok((
                        row.get::<_, u32>(0)?,
                        row.get::<_, u32>(1)?,
                        row.get::<_, i64>(2)? != 0,
                        row.get::<_, String>(3)?,
                        row.get::<_, u32>(4)?,
                    ))
                },
            )
            .optional()
            .map_err(read_error)?;
        let Some((block_no, offset_utf16, is_main, source_key, occurrence)) = row else {
            return Err(ReaderError::new(ErrorCode::InvalidTarget, "index"));
        };
        let location = self
            .containing_chunk(block_no)?
            .ok_or_else(|| ReaderError::new(ErrorCode::InvalidTarget, "index"))?;
        Ok(ResolvedRow {
            target_id: target_id.to_string(),
            block_no,
            offset_utf16,
            chunk_no: location.chunk_no,
            is_main,
            source_key,
            occurrence,
            fragment: fragment.to_string(),
        })
    }

    pub fn containing_chunk(&self, block_no: u32) -> ReaderResult<Option<BlockLocation>> {
        let total_units = self.total_units()?;
        let row = self
            .conn
            .query_row(
                "SELECT c.chunk_no, c.first_block, c.last_block, c.main_start, c.main_units, c.blocks_json, s.is_main, s.source_key, s.occurrence \
                 FROM chunks c JOIN sources s ON s.source_id = c.source_id \
                 WHERE c.first_block <= ?1 ORDER BY c.first_block DESC LIMIT 1",
                params![block_no],
                |row| {
                    Ok((
                        row.get::<_, u32>(0)?,
                        row.get::<_, u32>(1)?,
                        row.get::<_, u32>(2)?,
                        row.get::<_, i64>(3)? as u64,
                        row.get::<_, i64>(4)? as u64,
                        row.get::<_, String>(5)?,
                        row.get::<_, i64>(6)? != 0,
                        row.get::<_, String>(7)?,
                        row.get::<_, u32>(8)?,
                    ))
                },
            )
            .optional()
            .map_err(read_error)?;
        let Some((
            chunk_no,
            first_block,
            last_block,
            main_start,
            main_units,
            blocks_json,
            is_main,
            source_key,
            occurrence,
        )) = row
        else {
            return Ok(None);
        };
        if block_no > last_block {
            return Ok(None);
        }
        let blocks: Vec<Block> = serde_json::from_str(&blocks_json).map_err(read_error)?;
        let mut units_before = 0u64;
        let mut block_units = 0u64;
        for block in &blocks {
            if block.no == block_no {
                block_units = block.units();
                break;
            }
            units_before = units_before.saturating_add(block.units());
        }
        if block_units == 0 {
            return Ok(None);
        }
        Ok(Some(BlockLocation {
            block_no,
            chunk_no,
            source_key,
            occurrence,
            is_main,
            main_start,
            main_units,
            total_units,
            units_before_block: units_before,
            block_units,
        }))
    }

    /// Relocates a quote from an older index generation. All occurrences are
    /// considered; the one whose progress is nearest to the old location wins.
    pub fn find_block_quote(
        &self,
        quote: &str,
        approx_progress: f64,
    ) -> ReaderResult<Option<FoundBlock>> {
        if quote.is_empty() {
            return Ok(None);
        }
        let total_units = self.total_units()?;
        let mut stmt = self
            .conn
            .prepare(
                "SELECT c.chunk_no, c.main_start, c.main_units, c.blocks_json, s.is_main \
                 FROM chunks c JOIN sources s ON s.source_id = c.source_id ORDER BY c.chunk_no ASC",
            )
            .map_err(read_error)?;
        let rows = stmt
            .query_map([], |row| {
                Ok((
                    row.get::<_, u32>(0)?,
                    row.get::<_, i64>(1)? as u64,
                    row.get::<_, i64>(2)? as u64,
                    row.get::<_, String>(3)?,
                    row.get::<_, i64>(4)? != 0,
                ))
            })
            .map_err(read_error)?;
        let mut raw = Vec::new();
        for row in rows {
            raw.push(row.map_err(read_error)?);
        }
        drop(stmt);
        let mut best: Option<(f64, FoundBlock)> = None;
        let mut sources: HashMap<u32, (String, u32)> = HashMap::new();
        {
            let mut stmt = self
                .conn
                .prepare("SELECT source_id, source_key, occurrence FROM sources")
                .map_err(read_error)?;
            let rows = stmt
                .query_map([], |row| {
                    Ok((
                        row.get::<_, u32>(0)?,
                        row.get::<_, String>(1)?,
                        row.get::<_, u32>(2)?,
                    ))
                })
                .map_err(read_error)?;
            for row in rows {
                let (id, key, occurrence) = row.map_err(read_error)?;
                sources.insert(id, (key, occurrence));
            }
        }
        for pass_main in [true, false] {
            for (chunk_no, main_start, main_units, blocks_json, is_main) in &raw {
                if *is_main != pass_main {
                    continue;
                }
                let _ = main_units;
                let _ = is_main;
                let blocks: Vec<Block> = serde_json::from_str(blocks_json).map_err(read_error)?;
                let mut units_before = 0u64;
                for block in &blocks {
                    let text = block.canonical_text();
                    let mut search_from = 0usize;
                    while let Some(relative) = text[search_from..].find(quote) {
                        let byte_offset = search_from + relative;
                        let offset_utf16 = text[..byte_offset].encode_utf16().count() as u32;
                        let units_before_in_block =
                            text[..byte_offset].encode_utf16().count() as u64;
                        let progress = if pass_main && total_units > 0 {
                            (*main_start as f64
                                + units_before as f64
                                + units_before_in_block as f64)
                                / total_units as f64
                        } else {
                            approx_progress
                        };
                        let distance = (progress - approx_progress).abs();
                        let candidate = FoundBlock {
                            block_no: block.no,
                            offset_utf16,
                            chunk_no: *chunk_no,
                            progress: progress.clamp(0.0, 1.0),
                            is_main: *is_main,
                            source_key: String::new(),
                            occurrence: 0,
                        };
                        if best
                            .as_ref()
                            .map(|(best_distance, _)| distance < *best_distance)
                            .unwrap_or(true)
                        {
                            best = Some((distance, candidate));
                        }
                        let next = byte_offset + quote.len().max(1);
                        if next > text.len() {
                            break;
                        }
                        search_from = next;
                        if search_from >= text.len() {
                            break;
                        }
                    }
                    units_before = units_before.saturating_add(block.units());
                }
            }
        }
        if let Some((_, found)) = best.as_mut() {
            if let Ok(Some(location)) = self.containing_chunk(found.block_no) {
                found.source_key = location.source_key;
                found.occurrence = location.occurrence;
                found.is_main = location.is_main;
            }
        }
        Ok(best.map(|(_, found)| found))
    }

    /// Returns the nearest non-empty main-text chunk for a progress value.
    pub fn chunk_for_progress(&self, progress: f64) -> ReaderResult<Option<u32>> {
        let total_units = self.total_units()?;
        if total_units == 0 {
            return Ok(None);
        }
        let target_units = (progress.clamp(0.0, 1.0) * total_units as f64).floor() as i64;
        let chunk: Option<i64> = self
            .conn
            .query_row(
                "SELECT chunk_no FROM chunks WHERE main_units > 0 AND main_start <= ?1 ORDER BY main_start DESC LIMIT 1",
                params![target_units],
                |row| row.get(0),
            )
            .optional()
            .map_err(read_error)?;
        if chunk.is_some() {
            return Ok(chunk.map(|value| value as u32));
        }
        let first: Option<i64> = self
            .conn
            .query_row(
                "SELECT chunk_no FROM chunks WHERE main_units > 0 ORDER BY main_start ASC LIMIT 1",
                [],
                |row| row.get(0),
            )
            .optional()
            .map_err(read_error)?;
        Ok(first.map(|value| value as u32))
    }

    /// Nearest preceding TOC entry in the same main source. Auxiliary source
    /// positions keep the previous main chapter title instead.
    pub fn chapter_for_block(&self, block_no: u32) -> ReaderResult<Option<String>> {
        let location = self.containing_chunk(block_no)?;
        let Some(location) = location else {
            return Ok(None);
        };
        if !location.is_main {
            return Ok(None);
        }
        let title: Option<String> = self
            .conn
            .query_row(
                "SELECT t.title FROM toc t \
                 JOIN targets tg ON tg.source_id = t.source_id AND tg.fragment = t.fragment \
                 JOIN sources s ON s.source_id = t.source_id \
                 WHERE tg.block_no <= ?1 AND s.is_main = 1 \
                   AND s.source_id = (SELECT source_id FROM chunks WHERE chunk_no = ?2) \
                 ORDER BY tg.block_no DESC, t.ordinal ASC LIMIT 1",
                params![block_no, location.chunk_no],
                |row| row.get(0),
            )
            .optional()
            .map_err(read_error)?;
        Ok(title)
    }

    pub fn resource(&self, resource_id: &str) -> ReaderResult<Option<ResourceRow>> {
        self.conn
            .query_row(
                "SELECT resource_id, kind, ref_key, mime, width, height FROM resources WHERE resource_id = ?1",
                params![resource_id],
                |row| {
                    Ok(ResourceRow {
                        resource_id: row.get(0)?,
                        kind: row.get(1)?,
                        ref_key: row.get(2)?,
                        mime: row.get(3)?,
                        width: row.get::<_, Option<i64>>(4)?.map(|v| v as u32),
                        height: row.get::<_, Option<i64>>(5)?.map(|v| v as u32),
                    })
                },
            )
            .optional()
            .map_err(read_error)
    }
}

/// Records validated dimensions after the user supplies a missing Markdown
/// attachment. The revision index is the only writable derived database.
pub fn update_resource_meta(
    index_path: &Path,
    resource_id: &str,
    mime: &str,
    width: u32,
    height: u32,
) -> ReaderResult<()> {
    let conn = Connection::open(index_path).map_err(read_error)?;
    conn.busy_timeout(Duration::from_secs(3)).ok();
    let changed = conn
        .execute(
            "UPDATE resources SET mime = ?2, width = ?3, height = ?4 WHERE resource_id = ?1",
            params![resource_id, mime, width, height],
        )
        .map_err(read_error)?;
    if changed == 0 {
        return Err(
            ReaderError::new(ErrorCode::InvalidInput, "image").with_detail("unknown resource")
        );
    }
    Ok(())
}
