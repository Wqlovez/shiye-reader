use reader_model::{ErrorCode, ReaderError, ReaderResult};
use std::fs;
use std::path::{Path, PathBuf};
use uuid::Uuid;

/// Private data layout. No user-provided path is ever joined under `root`.
#[derive(Debug, Clone)]
pub struct LibraryPaths {
    root: PathBuf,
}

impl LibraryPaths {
    pub fn new(root: impl AsRef<Path>) -> ReaderResult<Self> {
        let root = root.as_ref().to_path_buf();
        let paths = Self { root };
        paths.create_dir(&paths.root)?;
        paths.create_dir(&paths.staging_root())?;
        paths.create_dir(&paths.books_root())?;
        paths.create_dir(&paths.quarantine_root())?;
        Ok(paths)
    }

    pub fn root(&self) -> &Path {
        &self.root
    }

    pub fn library_db(&self) -> PathBuf {
        self.root.join("library.db")
    }

    pub fn staging_root(&self) -> PathBuf {
        self.root.join("staging")
    }

    pub fn books_root(&self) -> PathBuf {
        self.root.join("books")
    }

    pub fn quarantine_root(&self) -> PathBuf {
        self.root.join("quarantine")
    }

    pub fn staging_dir(&self, job_id: &str) -> ReaderResult<PathBuf> {
        self.validated_child(&self.staging_root(), job_id)
    }

    pub fn book_dir(&self, book_id: &str) -> ReaderResult<PathBuf> {
        self.validated_child(&self.books_root(), book_id)
    }

    pub fn revision_dir(&self, book_id: &str, revision: u32) -> ReaderResult<PathBuf> {
        Ok(self.book_dir(book_id)?.join(format!("rev-{revision}")))
    }

    pub fn index_path(&self, book_id: &str, revision: u32) -> ReaderResult<PathBuf> {
        Ok(self.revision_dir(book_id, revision)?.join("index.db"))
    }

    pub fn source_path(&self, book_id: &str) -> ReaderResult<PathBuf> {
        Ok(self.book_dir(book_id)?.join("source"))
    }

    pub fn cover_path(&self, book_id: &str, revision: u32) -> ReaderResult<PathBuf> {
        Ok(self.revision_dir(book_id, revision)?.join("cover.bin"))
    }

    pub fn inline_resource_path(
        &self,
        book_id: &str,
        revision: u32,
        resource_id: &str,
    ) -> ReaderResult<PathBuf> {
        if !valid_resource_id(resource_id) {
            return Err(ReaderError::new(ErrorCode::InvalidInput, "storage")
                .with_detail("invalid resource id"));
        }
        Ok(self
            .revision_dir(book_id, revision)?
            .join("inline")
            .join(format!("{resource_id}.bin")))
    }

    pub fn attachment_path(&self, book_id: &str, asset_id: &str) -> ReaderResult<PathBuf> {
        if Uuid::parse_str(asset_id).is_err() {
            return Err(ReaderError::new(ErrorCode::InvalidInput, "storage")
                .with_detail("invalid attachment id"));
        }
        Ok(self.book_dir(book_id)?.join("attachments").join(asset_id))
    }

    pub fn remove_book_dir(&self, book_id: &str) -> std::io::Result<()> {
        let dir = self.book_dir(book_id).map_err(|error| {
            std::io::Error::new(std::io::ErrorKind::InvalidInput, error.to_string())
        })?;
        remove_dir_if_exists(&dir)
    }

    pub fn remove_staging_dir(&self, job_id: &str) -> std::io::Result<()> {
        let dir = self.staging_dir(job_id).map_err(|error| {
            std::io::Error::new(std::io::ErrorKind::InvalidInput, error.to_string())
        })?;
        remove_dir_if_exists(&dir)
    }

    fn validated_child(&self, parent: &Path, id: &str) -> ReaderResult<PathBuf> {
        if Uuid::parse_str(id).is_err() {
            return Err(ReaderError::new(ErrorCode::InvalidInput, "storage")
                .with_detail("invalid opaque id"));
        }
        Ok(parent.join(id))
    }

    fn create_dir(&self, path: &Path) -> ReaderResult<()> {
        fs::create_dir_all(path).map_err(|error| {
            ReaderError::new(ErrorCode::Io, "storage")
                .with_detail(format!("create directory: {error}"))
        })
    }
}

pub fn valid_resource_id(value: &str) -> bool {
    !value.is_empty()
        && value.len() <= 80
        && value
            .chars()
            .all(|ch| ch.is_ascii_alphanumeric() || matches!(ch, '-' | '_'))
}

pub fn remove_dir_if_exists(path: &Path) -> std::io::Result<()> {
    match fs::symlink_metadata(path) {
        Ok(metadata) => {
            if metadata.file_type().is_symlink() || !metadata.is_dir() {
                return Err(std::io::Error::new(
                    std::io::ErrorKind::InvalidInput,
                    "refusing to remove a non-directory",
                ));
            }
            fs::remove_dir_all(path)
        }
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(()),
        Err(error) => Err(error),
    }
}
