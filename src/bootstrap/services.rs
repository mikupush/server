use actix_web::web;

use super::Resources;
use super::repositories::Repository;
use crate::Settings;
use crate::cache::MokaCache;
use crate::clock::SystemClock;
use crate::database::{DatabaseHealthCheck, DbPool};
use crate::file::chunk_size::InMemoryChunkedUploadSizeAccumulator;
use crate::file::lock::InMemoryChunkedReaderLocker;
use crate::file::{
    FileAssembler, FileDeleter, FileInfoFinder, FileReader, FileRegister, FileSizeLimiter,
    FileStatusFinder, FileSystemPartCleanupQueue, FileUploader, PostgresFileUploadRepository,
};
use crate::routes::ServerIconCache;
use crate::storage::{
    FileSystemObjectStorageAppender, FileSystemObjectStorageCounter, FileSystemObjectStorageReader,
    FileSystemObjectStorageRemover, FileSystemObjectStorageWriter,
};

pub(crate) type AppFileRegister = FileRegister<Repository, SystemClock>;

pub(crate) type AppFileUploader =
    FileUploader<Repository, FileSystemObjectStorageWriter, InMemoryChunkedUploadSizeAccumulator>;

pub(crate) type AppFileAssembler = FileAssembler<
    Repository,
    FileSystemObjectStorageReader,
    FileSystemObjectStorageAppender,
    FileSystemPartCleanupQueue,
>;

pub(crate) type AppFileInfoFinder =
    FileInfoFinder<Repository, FileSystemObjectStorageCounter, MokaCache>;

pub(crate) type AppFileStatusFinder = FileStatusFinder<PostgresFileUploadRepository, SystemClock>;

pub(crate) type AppFileReader =
    FileReader<Repository, FileSystemObjectStorageReader, InMemoryChunkedReaderLocker>;

pub(crate) type AppFileDeleter =
    FileDeleter<Repository, Repository, FileSystemObjectStorageRemover>;

#[derive(Clone)]
pub(crate) struct Services {
    pub(super) settings: web::Data<Settings>,
    health: web::Data<DatabaseHealthCheck>,
    icons: web::Data<ServerIconCache>,
    astro: web::Data<reqwest::Client>,

    register: web::Data<AppFileRegister>,
    pub(super) uploader: web::Data<AppFileUploader>,
    assembler: web::Data<AppFileAssembler>,

    info: web::Data<AppFileInfoFinder>,
    status: web::Data<AppFileStatusFinder>,
    reader: web::Data<AppFileReader>,

    pub(super) deleter: web::Data<AppFileDeleter>,
}

impl Services {
    pub(super) fn new(settings: &Settings, pool: DbPool, resources: &Resources) -> Self {
        let repository = &resources.repositories.uploads;
        let limiter = FileSizeLimiter::new(settings);

        Self {
            settings: web::Data::new(settings.clone()),
            health: web::Data::new(DatabaseHealthCheck::new(pool)),
            icons: web::Data::new(ServerIconCache::default()),
            astro: web::Data::new(reqwest::Client::new()),

            register: web::Data::new(FileRegister::new(
                repository.clone(),
                limiter.clone(),
                settings,
                SystemClock,
            )),
            uploader: web::Data::new(FileUploader::new(
                repository.clone(),
                FileSystemObjectStorageWriter::new(),
                settings,
                limiter,
                InMemoryChunkedUploadSizeAccumulator::new(),
            )),
            assembler: web::Data::new(FileAssembler::new(
                settings,
                repository.clone(),
                FileSystemObjectStorageReader::new(),
                FileSystemObjectStorageAppender::new(),
                resources.queue.clone(),
            )),

            info: web::Data::new(FileInfoFinder::new(
                repository.clone(),
                FileSystemObjectStorageCounter::new(),
                resources.repositories.cache.clone(),
                settings,
            )),
            status: web::Data::new(FileStatusFinder::new(
                resources.repositories.postgres.clone(),
                SystemClock,
            )),
            reader: web::Data::new(FileReader::new(
                repository.clone(),
                FileSystemObjectStorageReader::new(),
                resources.locks.clone(),
                settings,
            )),

            deleter: web::Data::new(FileDeleter::new(
                repository.clone(),
                repository.clone(),
                FileSystemObjectStorageRemover::new(),
                settings,
            )),
        }
    }

    pub(crate) fn configure(&self, config: &mut web::ServiceConfig) {
        config
            .app_data(self.settings.clone())
            .app_data(self.health.clone())
            .app_data(self.icons.clone())
            .app_data(self.astro.clone())
            .app_data(self.register.clone())
            .app_data(self.uploader.clone())
            .app_data(self.assembler.clone())
            .app_data(self.info.clone())
            .app_data(self.status.clone())
            .app_data(self.reader.clone())
            .app_data(self.deleter.clone());
    }
}
