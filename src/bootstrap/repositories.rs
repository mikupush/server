use crate::cache::MokaCache;
use crate::database::DbPool;
use crate::file::{
    CachedPostgresFileUploadRepository, FileUploadMokaCacheRepository, PostgresFileUploadRepository,
};

pub(super) type Repository = CachedPostgresFileUploadRepository;

pub(super) struct Repositories {
    pub(super) postgres: PostgresFileUploadRepository,
    pub(super) uploads: Repository,
    pub(super) cache: MokaCache,
}

impl Repositories {
    pub(super) fn new(pool: &DbPool) -> Self {
        let postgres = PostgresFileUploadRepository::new(pool.clone());
        let cache = MokaCache::new();
        let metadata_cache = FileUploadMokaCacheRepository::new(cache.clone());
        let uploads = Repository::new(postgres.clone(), metadata_cache);

        Self {
            postgres,
            uploads,
            cache,
        }
    }
}
