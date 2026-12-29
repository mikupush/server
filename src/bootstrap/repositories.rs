use std::io;
use std::path::PathBuf;
use std::sync::Arc;
use log::info;
use crate::Settings;
use crate::cache::MokaCache;
use crate::database::{self, DbPool, StorageHealthCheck};
use crate::file::{
    CachedFileUploadRepository, ExpirationCleanupCandidateReader, FileSystemFileUploadRepository,
    FileUploadExpirationReader, FileUploadMokaCacheRepository, FileUploadReadRepository,
    FileUploadWriteRepository, PostgresFileUploadRepository,
};

pub(crate) trait MetadataRepository:
    FileUploadReadRepository
    + FileUploadWriteRepository
    + FileUploadExpirationReader
    + ExpirationCleanupCandidateReader
    + Send
    + Sync
{
}

impl MetadataRepository for PostgresFileUploadRepository {}
impl MetadataRepository for FileSystemFileUploadRepository {}

#[cfg(test)]
impl MetadataRepository for crate::file::InMemoryFileUploadRepository {}

pub(crate) type Source = Arc<dyn MetadataRepository>;
pub(super) type Repository = CachedFileUploadRepository<Source, FileUploadMokaCacheRepository>;

pub(super) struct Repositories {
    pub(super) source: Source,
    pub(super) uploads: Repository,
    pub(super) cache: MokaCache,
}

impl Repositories {
    pub(super) fn from_settings(settings: &Settings) -> io::Result<(Self, StorageHealthCheck)> {
        if let Some(database) = &settings.database {
            info!("using postgresql for the metadata storage");
            return Ok(Self::postgres(database::connect(database)?));
        }

        info!("using filesystem for the metadata storage");
        let root = PathBuf::from(&settings.upload.directory);
        std::fs::create_dir_all(&root)?;
        let source = FileSystemFileUploadRepository::new(settings);
        Ok((
            Self::new(Arc::new(source)),
            StorageHealthCheck::filesystem(root),
        ))
    }

    pub(super) fn postgres(pool: DbPool) -> (Self, StorageHealthCheck) {
        let source = PostgresFileUploadRepository::new(pool.clone());
        (
            Self::new(Arc::new(source)),
            StorageHealthCheck::postgres(pool),
        )
    }

    fn new(source: Source) -> Self {
        let cache = MokaCache::new();
        let metadata_cache = FileUploadMokaCacheRepository::new(cache.clone());
        let uploads = Repository::new(source.clone(), metadata_cache);
        Self {
            source,
            uploads,
            cache,
        }
    }
}
