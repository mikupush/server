mod jobs;
mod repositories;
mod services;

use crate::Settings;
use crate::database::StorageHealthCheck;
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
    fn new(settings: &Settings, repositories: Repositories) -> Self {
        Self {
            repositories,
            locks: InMemoryChunkedReaderLocker::new(),
            queue: FileSystemPartCleanupQueue::from_settings(settings),
        }
    }
}

fn build_services(
    settings: &Settings,
    (repositories, health): (Repositories, StorageHealthCheck),
) -> (Services, Resources) {
    let resources = Resources::new(settings, repositories);
    let services = Services::new(settings, health, &resources);
    (services, resources)
}

pub(crate) fn start(settings: &Settings) -> std::io::Result<Services> {
    let repositories = Repositories::from_settings(settings)?;
    let (services, resources) = build_services(settings, repositories);
    jobs::start(settings, resources, &services.deleter);
    Ok(services)
}

#[cfg(test)]
mod tests;

#[cfg(test)]
pub(crate) use tests::{test_services, test_services_with_pool};
