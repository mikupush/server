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

use std::collections::HashMap;
use std::sync::{Arc, Mutex};

use chrono::NaiveDateTime;
use uuid::Uuid;

use crate::file::FileUpload;

use super::{
    ExpirationCleanupCandidateReader, FileUploadExpirationReader, FileUploadReadRepository,
    FileUploadRepositoryError, FileUploadWriteRepository,
};

#[derive(Debug, Clone)]
pub struct InMemoryFileUploadRepository {
    file_uploads: Arc<Mutex<HashMap<Uuid, FileUpload>>>,
}

impl InMemoryFileUploadRepository {
    pub fn new(items: HashMap<Uuid, FileUpload>) -> Self {
        Self {
            file_uploads: Arc::new(Mutex::new(items)),
        }
    }
}

impl FileUploadReadRepository for InMemoryFileUploadRepository {
    fn find_by_id(
        &self,
        file_upload_id: &Uuid,
    ) -> Result<Option<FileUpload>, FileUploadRepositoryError> {
        let items = self.file_uploads.lock().unwrap();
        Ok(items.get(&file_upload_id).cloned())
    }
}

impl FileUploadExpirationReader for InMemoryFileUploadRepository {
    fn find_expirations(
        &self,
        ids: &[Uuid],
    ) -> Result<HashMap<Uuid, Option<NaiveDateTime>>, FileUploadRepositoryError> {
        let items = self.file_uploads.lock().unwrap();
        let expirations = ids
            .iter()
            .filter_map(|id| items.get(id).map(|file| (*id, file.expires_at)))
            .collect();
        Ok(expirations)
    }
}

impl ExpirationCleanupCandidateReader for InMemoryFileUploadRepository {
    fn cleanup_candidates(
        &self,
    ) -> Result<
        impl Iterator<Item = Result<FileUpload, FileUploadRepositoryError>>,
        FileUploadRepositoryError,
    > {
        let items = self.file_uploads.lock().unwrap();
        let now = chrono::Utc::now().naive_utc();
        let mut expired: Vec<_> = items
            .values()
            .filter(|file| file.is_expired_at(now))
            .cloned()
            .collect();
        expired.sort_by_key(|file| (file.expires_at, file.id));
        Ok(expired.into_iter().map(Ok))
    }
}

impl FileUploadWriteRepository for InMemoryFileUploadRepository {
    fn delete(&self, file_upload_id: &Uuid) -> Result<(), FileUploadRepositoryError> {
        let mut items = self.file_uploads.lock().unwrap();
        items.remove(&file_upload_id);
        Ok(())
    }

    fn save(&self, file_upload: &FileUpload) -> Result<(), FileUploadRepositoryError> {
        let mut items = self.file_uploads.lock().unwrap();
        items.insert(file_upload.id, file_upload.clone());
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use chrono::{Duration, Utc};

    #[test]
    fn find_expired_returns_only_expired_uploads_in_expiration_order() {
        let now = Utc::now().naive_utc();
        let [newest, active, oldest, permanent] = [
            Some(now - Duration::days(1)),
            Some(now + Duration::days(1)),
            Some(now - Duration::days(2)),
            None,
        ]
        .map(|expires_at| FileUpload {
            id: Uuid::new_v4(),
            name: "hatsune_miku.jpg".to_string(),
            mime_type: "image/jpeg".to_string(),
            size: 1024,
            uploaded_at: now,
            chunked: false,
            expires_at,
        });
        let expected = vec![oldest.id, newest.id];
        let repository = InMemoryFileUploadRepository::new(HashMap::from([
            (newest.id, newest),
            (active.id, active),
            (oldest.id, oldest),
            (permanent.id, permanent),
        ]));

        let expired_ids: Vec<_> = repository
            .cleanup_candidates()
            .unwrap()
            .map(Result::unwrap)
            .map(|file| file.id)
            .collect();

        assert_eq!(expired_ids, expected);
    }
}
