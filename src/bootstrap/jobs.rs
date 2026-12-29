use std::time::Duration;

use super::{AppFileDeleter, Resources};
use crate::Settings;
use crate::file::{AssembledFilePartsCleaner, FileSystemPartCleanupWorker};
use crate::jobs::ExpirationCleanupJob;
use crate::storage::FileSystemObjectStorageRemover;

pub(super) fn start(settings: &Settings, resources: Resources, deleter: &AppFileDeleter) {
    let Resources {
        repositories,
        locks,
        queue,
    } = resources;
    repositories.cache.start_invalidate_expired();

    let cleaner = AssembledFilePartsCleaner::new(
        FileSystemObjectStorageRemover::new(),
        repositories.uploads,
        settings,
    );
    FileSystemPartCleanupWorker::new(cleaner, locks, queue).start();

    if settings.upload.expires_in_seconds.is_some() {
        let interval = Duration::from_secs(settings.upload.expiration_cleanup_interval_seconds);
        ExpirationCleanupJob::new(repositories.postgres, deleter.clone()).start(interval);
    }
}
