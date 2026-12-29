mod jobs;
mod repositories;
mod services;

use crate::Settings;
use crate::database::{DbPool, setup_database_connection};
use crate::file::FileSystemPartCleanupQueue;
use crate::file::lock::InMemoryChunkedReaderLocker;
use repositories::Repositories;
pub(crate) use services::*;

struct Resources {
    repositories: Repositories,
    locks: InMemoryChunkedReaderLocker,
    queue: FileSystemPartCleanupQueue,
}

impl Resources {
    fn new(settings: &Settings, pool: &DbPool) -> Self {
        Self {
            repositories: Repositories::new(pool),
            locks: InMemoryChunkedReaderLocker::new(),
            queue: FileSystemPartCleanupQueue::from_settings(settings),
        }
    }
}

fn build(settings: &Settings, pool: DbPool) -> (Services, Resources) {
    let resources = Resources::new(settings, &pool);
    let services = Services::new(settings, pool, &resources);
    (services, resources)
}

pub(crate) fn start(settings: &Settings) -> Services {
    let pool = setup_database_connection(settings);
    let (services, resources) = build(settings, pool);
    jobs::start(settings, resources, &services.deleter);
    services
}

#[cfg(test)]
mod tests;

#[cfg(test)]
pub(crate) use tests::{test_services, test_services_with_pool};
