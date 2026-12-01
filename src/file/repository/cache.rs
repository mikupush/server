// Miku Push! Server is the backend behind Miku Push!
// Copyright (C) 2025  Miku Push! Team
//
// This program is free software: you can redistribute it and/or modify
// it under the terms of the GNU Affero General Public License as published by
// the Free Software Foundation, either version 3 of the License, or
// (at your option) any later version.
//
// This program is distributed in the hope that it will be useful,
// but WITHOUT ANY WARRANTY; without even the implied warranty of
// MERCHANTABILITY or FITNESS FOR A PARTICULAR PURPOSE.  See the
// GNU Affero General Public License for more details.
//
// You should have received a copy of the GNU Affero General Public License
// along with this program.  If not, see <https://www.gnu.org/licenses/>.

use std::hash::{BuildHasher, RandomState};
use std::sync::{Arc, LazyLock, Mutex};
use std::time::Duration;

use uuid::Uuid;

use crate::cache::{Cache, MokaCache};
use crate::config::Settings;
use crate::file::FileUpload;

use super::{
    FileUploadCacheCoordinator, FileUploadReadRepository, FileUploadRepositoryError,
    FileUploadWriteRepository, PostgresFileUploadRepository,
};

const FILE_UPLOAD_CACHE_TTL: Duration = Duration::from_secs(15);
const LOCK_COUNT: usize = 64;

static MOKA_FILE_UPLOAD_CACHE: LazyLock<FileUploadMokaCacheRepository> =
    LazyLock::new(|| FileUploadMokaCacheRepository::new(MokaCache::current()));

#[derive(Debug, Clone)]
pub struct FileUploadMokaCacheRepository {
    cache: MokaCache,
    locks: Arc<[Mutex<()>; LOCK_COUNT]>,
    hash_builder: RandomState,
}

impl FileUploadMokaCacheRepository {
    /// Clone the adapter when sharing a Moka cache so its locks are shared too.
    pub fn new(cache: MokaCache) -> Self {
        Self {
            cache,
            locks: Arc::new(std::array::from_fn(|_| Mutex::new(()))),
            hash_builder: RandomState::new(),
        }
    }

    fn key(id: &Uuid) -> String {
        format!("mikupush:file_upload:{id}")
    }
}

impl FileUploadCacheCoordinator for FileUploadMokaCacheRepository {
    fn with_exclusive_access<T>(
        &self,
        id: &Uuid,
        operation: impl FnOnce() -> Result<T, FileUploadRepositoryError>,
    ) -> Result<T, FileUploadRepositoryError> {
        let index = self.hash_builder.hash_one(id) as usize % self.locks.len();
        let _lock = self.locks[index].lock().map_err(|error| {
            FileUploadRepositoryError::IO(format!("File upload cache lock: {error}"))
        })?;
        operation()
    }
}

impl FileUploadReadRepository for FileUploadMokaCacheRepository {
    fn find_by_id(&self, id: &Uuid) -> Result<Option<FileUpload>, FileUploadRepositoryError> {
        Ok(self.cache.get(&Self::key(id)))
    }
}

impl FileUploadWriteRepository for FileUploadMokaCacheRepository {
    fn delete(&self, id: &Uuid) -> Result<(), FileUploadRepositoryError> {
        self.cache.invalidate(&Self::key(id));
        Ok(())
    }

    fn save(&self, upload: &FileUpload) -> Result<(), FileUploadRepositoryError> {
        self.cache
            .set(&Self::key(&upload.id), upload, Some(FILE_UPLOAD_CACHE_TTL));
        Ok(())
    }
}

#[derive(Debug, Clone)]
pub struct CachedFileUploadRepository<R, C> {
    source: R,
    cache: C,
}

impl<R, C> CachedFileUploadRepository<R, C> {
    pub fn new(source: R, cache: C) -> Self {
        Self { source, cache }
    }
}

impl<R, C> FileUploadReadRepository for CachedFileUploadRepository<R, C>
where
    R: FileUploadReadRepository,
    C: FileUploadReadRepository + FileUploadWriteRepository + FileUploadCacheCoordinator,
{
    fn find_by_id(&self, id: &Uuid) -> Result<Option<FileUpload>, FileUploadRepositoryError> {
        if let Some(upload) = self.cache.find_by_id(id)? {
            return Ok(Some(upload));
        }

        // Coordinate fills with writes so an in-flight read cannot reinsert stale metadata.
        self.cache.with_exclusive_access(id, || {
            if let Some(upload) = self.cache.find_by_id(id)? {
                return Ok(Some(upload));
            }

            let upload = self.source.find_by_id(id)?;
            if let Some(upload) = &upload {
                self.cache.save(upload)?;
            }

            Ok(upload)
        })
    }
}

impl<R, C> FileUploadWriteRepository for CachedFileUploadRepository<R, C>
where
    R: FileUploadWriteRepository,
    C: FileUploadWriteRepository + FileUploadCacheCoordinator,
{
    fn delete(&self, id: &Uuid) -> Result<(), FileUploadRepositoryError> {
        self.cache.with_exclusive_access(id, || {
            self.source.delete(id)?;
            self.cache.delete(id)
        })
    }

    fn save(&self, upload: &FileUpload) -> Result<(), FileUploadRepositoryError> {
        self.cache.with_exclusive_access(&upload.id, || {
            self.source.save(upload)?;
            self.cache.save(upload)
        })
    }
}

pub type CachedPostgresFileUploadRepository =
    CachedFileUploadRepository<PostgresFileUploadRepository, FileUploadMokaCacheRepository>;

impl CachedPostgresFileUploadRepository {
    pub fn get_with_settings(settings: &Settings) -> Self {
        Self::new(
            PostgresFileUploadRepository::get_with_settings(settings),
            MOKA_FILE_UPLOAD_CACHE.clone(),
        )
    }

    #[cfg(test)]
    pub fn for_integration(pool: &crate::database::DbPool) -> Self {
        Self::new(
            PostgresFileUploadRepository::new(pool.clone()),
            FileUploadMokaCacheRepository::new(MokaCache::initialize()),
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::file::InMemoryFileUploadRepository;
    use std::collections::HashMap;

    impl FileUploadCacheCoordinator for InMemoryFileUploadRepository {
        fn with_exclusive_access<T>(
            &self,
            _id: &Uuid,
            operation: impl FnOnce() -> Result<T, FileUploadRepositoryError>,
        ) -> Result<T, FileUploadRepositoryError> {
            // The test double is accessed by a single thread.
            operation()
        }
    }

    #[test]
    fn find_by_id_fills_the_cache_on_a_miss() {
        let upload = sample_upload();
        let source =
            InMemoryFileUploadRepository::new(HashMap::from([(upload.id, upload.clone())]));
        let cache = FileUploadMokaCacheRepository::new(MokaCache::new());
        let repository = CachedFileUploadRepository::new(source.clone(), cache);

        assert_eq!(
            repository.find_by_id(&upload.id).unwrap(),
            Some(upload.clone())
        );
        source.delete(&upload.id).unwrap();

        assert_eq!(repository.find_by_id(&upload.id).unwrap(), Some(upload));
    }

    #[test]
    fn save_updates_the_source_and_replaces_the_cached_value() {
        let mut upload = sample_upload();
        let source =
            InMemoryFileUploadRepository::new(HashMap::from([(upload.id, upload.clone())]));
        let cache = InMemoryFileUploadRepository::new(HashMap::new());
        cache.save(&upload).unwrap();
        let repository = CachedFileUploadRepository::new(source.clone(), cache.clone());

        upload.chunked = true;
        repository.save(&upload).unwrap();

        assert_eq!(source.find_by_id(&upload.id).unwrap(), Some(upload.clone()));
        assert_eq!(cache.find_by_id(&upload.id).unwrap(), Some(upload));
    }

    fn sample_upload() -> FileUpload {
        FileUpload {
            id: Uuid::new_v4(),
            name: "upload.jpg".to_string(),
            mime_type: "image/jpeg".to_string(),
            size: 1024,
            uploaded_at: chrono::Utc::now().naive_utc(),
            chunked: false,
            expires_at: None,
        }
    }
}
