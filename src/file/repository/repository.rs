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
use std::fmt::{self, Display};
use std::sync::Arc;

use chrono::NaiveDateTime;
use uuid::Uuid;

use crate::file::FileUpload;

#[derive(Debug)]
pub enum FileUploadRepositoryError {
    IO(String),
}

impl Display for FileUploadRepositoryError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::IO(message) => formatter.write_str(message),
        }
    }
}

impl std::error::Error for FileUploadRepositoryError {}

pub trait FileUploadReadRepository {
    fn find_by_id(
        &self,
        file_upload_id: &Uuid,
    ) -> Result<Option<FileUpload>, FileUploadRepositoryError>;
}

pub trait FileUploadWriteRepository {
    fn delete(&self, file_upload_id: &Uuid) -> Result<(), FileUploadRepositoryError>;
    fn save(&self, file_upload: &FileUpload) -> Result<(), FileUploadRepositoryError>;
}

pub trait FileUploadCacheCoordinator {
    /// Runs a cache fill or source mutation exclusively for this upload ID.
    fn with_exclusive_access<T>(
        &self,
        id: &Uuid,
        operation: impl FnOnce() -> Result<T, FileUploadRepositoryError>,
    ) -> Result<T, FileUploadRepositoryError>;
}

pub trait FileUploadExpirationReader {
    /// Omits missing IDs and includes existing uploads without an expiration as `None`.
    fn find_expirations(
        &self,
        ids: &[Uuid],
    ) -> Result<HashMap<Uuid, Option<NaiveDateTime>>, FileUploadRepositoryError>;
}

pub type CleanupCandidates<'a> =
    Box<dyn Iterator<Item = Result<FileUpload, FileUploadRepositoryError>> + 'a>;

pub trait ExpirationCleanupCandidateReader {
    /// Iterates over cleanup candidates with an expiration date. An adapter may narrow the
    /// candidates to those already due. Recoverable scan errors are emitted as individual items.
    fn cleanup_candidates(&self) -> Result<CleanupCandidates<'_>, FileUploadRepositoryError>;
}

impl<T: FileUploadReadRepository + ?Sized> FileUploadReadRepository for Arc<T> {
    fn find_by_id(&self, id: &Uuid) -> Result<Option<FileUpload>, FileUploadRepositoryError> {
        self.as_ref().find_by_id(id)
    }
}

impl<T: FileUploadWriteRepository + ?Sized> FileUploadWriteRepository for Arc<T> {
    fn save(&self, upload: &FileUpload) -> Result<(), FileUploadRepositoryError> {
        self.as_ref().save(upload)
    }

    fn delete(&self, id: &Uuid) -> Result<(), FileUploadRepositoryError> {
        self.as_ref().delete(id)
    }
}

impl<T: FileUploadExpirationReader + ?Sized> FileUploadExpirationReader for Arc<T> {
    fn find_expirations(
        &self,
        ids: &[Uuid],
    ) -> Result<HashMap<Uuid, Option<NaiveDateTime>>, FileUploadRepositoryError> {
        self.as_ref().find_expirations(ids)
    }
}

impl<T: ExpirationCleanupCandidateReader + ?Sized> ExpirationCleanupCandidateReader for Arc<T> {
    fn cleanup_candidates(&self) -> Result<CleanupCandidates<'_>, FileUploadRepositoryError> {
        self.as_ref().cleanup_candidates()
    }
}
