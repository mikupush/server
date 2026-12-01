use crate::clock::Clock;
use crate::file::FileUploadExpirationReader;
use crate::file::error::FileInfoError;
use serde::Serialize;
use uuid::Uuid;

#[derive(Debug, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum FileRegistrationStatus {
    Active,
    Expired,
    NotFound,
}

#[derive(Debug, PartialEq, Serialize)]
pub struct FileStatusEntry {
    pub id: Uuid,
    pub status: FileRegistrationStatus,
}

pub struct FileStatusFinder<R, C> {
    repository: R,
    clock: C,
}

impl<R: FileUploadExpirationReader, C: Clock> FileStatusFinder<R, C> {
    pub fn new(repository: R, clock: C) -> Self {
        Self { repository, clock }
    }

    pub fn find(&self, ids: &[Uuid]) -> Result<Vec<FileStatusEntry>, FileInfoError> {
        if ids.is_empty() {
            return Ok(Vec::new());
        }

        let expirations = self.repository.find_expirations(ids)?;
        let now = self.clock.now();
        let entries = ids
            .iter()
            .map(|id| {
                let status = match expirations.get(id) {
                    None => FileRegistrationStatus::NotFound,
                    Some(Some(expires_at)) if *expires_at <= now => FileRegistrationStatus::Expired,
                    Some(_) => FileRegistrationStatus::Active,
                };
                FileStatusEntry { id: *id, status }
            })
            .collect();
        Ok(entries)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::clock::FakeClock;
    use crate::file::{FileUpload, InMemoryFileUploadRepository};
    use chrono::{Duration, Utc};

    #[test]
    fn finds_registration_statuses_in_request_order() {
        let now = Utc::now().naive_utc();
        let registrations = [None, Some(now + Duration::seconds(1)), Some(now)];
        let files = registrations.map(|expires_at| FileUpload {
            id: Uuid::new_v4(),
            name: "example.txt".to_string(),
            mime_type: "text/plain".to_string(),
            size: 100,
            uploaded_at: now,
            chunked: false,
            expires_at,
        });
        let [without_expiration, expiring, expired] = files.each_ref().map(|file| file.id);
        let repository = InMemoryFileUploadRepository::new(
            files.into_iter().map(|file| (file.id, file)).collect(),
        );
        let finder = FileStatusFinder::new(repository, FakeClock(now));
        let missing = Uuid::new_v4();

        let result = finder
            .find(&[missing, expired, without_expiration, expiring, missing])
            .unwrap();
        let statuses: Vec<_> = result
            .into_iter()
            .map(|file| (file.id, file.status))
            .collect();

        assert_eq!(
            statuses,
            vec![
                (missing, FileRegistrationStatus::NotFound),
                (expired, FileRegistrationStatus::Expired),
                (without_expiration, FileRegistrationStatus::Active),
                (expiring, FileRegistrationStatus::Active),
                (missing, FileRegistrationStatus::NotFound),
            ]
        );
    }
}
