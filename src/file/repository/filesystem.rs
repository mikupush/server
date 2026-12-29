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
use std::fmt::Display;
use std::fs;
use std::io::{BufReader, ErrorKind};
use std::path::{Path, PathBuf};

use chrono::NaiveDateTime;
use uuid::Uuid;
use walkdir::{DirEntry, WalkDir};

use crate::config::Settings;
use crate::file::FileUpload;
use crate::storage::{
    FileSystemObjectStorageReader, FileSystemObjectStorageWriter, ObjectStorageReader,
    ObjectStorageWriteError, ObjectStorageWriter,
};

use super::{
    ExpirationCleanupCandidateReader, FileUploadExpirationReader, FileUploadReadRepository,
    FileUploadRepositoryError, FileUploadWriteRepository,
};

const METADATA_FILENAME: &str = "metadata.json";

#[derive(Debug, Clone)]
pub struct FileSystemFileUploadRepository<
    R = FileSystemObjectStorageReader,
    W = FileSystemObjectStorageWriter,
> {
    settings: Settings,
    reader: R,
    writer: W,
}

impl FileSystemFileUploadRepository {
    pub fn new(settings: &Settings) -> Self {
        Self::with_storage(
            settings,
            FileSystemObjectStorageReader::new(),
            FileSystemObjectStorageWriter::new(),
        )
    }
}

impl<R, W> FileSystemFileUploadRepository<R, W> {
    pub fn with_storage(settings: &Settings, reader: R, writer: W) -> Self {
        Self {
            settings: settings.clone(),
            reader,
            writer,
        }
    }

    fn metadata_path(&self, id: &Uuid) -> PathBuf {
        FileUpload::directory_for_id(id, &self.settings).join(METADATA_FILENAME)
    }

    fn read_cleanup_candidate(
        &self,
        entry: &DirEntry,
    ) -> Result<Option<FileUpload>, FileUploadRepositoryError>
    where
        R: ObjectStorageReader,
    {
        if !entry.file_type().is_dir() {
            return Ok(None);
        }

        let Some(name) = entry.file_name().to_str() else {
            return Ok(None);
        };

        let Ok(id) = Uuid::parse_str(name) else {
            return Ok(None);
        };

        if name != id.to_string() {
            return Ok(None);
        }

        let upload = self.find_by_id(&id)?;
        Ok(upload.filter(|upload| upload.expires_at.is_some()))
    }
}

impl<R: ObjectStorageReader, W> FileUploadReadRepository for FileSystemFileUploadRepository<R, W> {
    fn find_by_id(&self, id: &Uuid) -> Result<Option<FileUpload>, FileUploadRepositoryError> {
        let path = self.metadata_path(id);
        let contents = match self.reader.read(&path.to_string_lossy().into_owned()) {
            Ok(contents) => contents,
            Err(error) if error.kind() == ErrorKind::NotFound => return Ok(None),
            Err(error) => return Err(metadata_error("read", &path, error)),
        };

        let upload: FileUpload = serde_json::from_reader(BufReader::new(contents))
            .map_err(|error| metadata_error("decode", &path, error))?;
        if upload.id != *id {
            return Err(metadata_error(
                "read",
                &path,
                format_args!("expected upload UUID {id}, found {}", upload.id),
            ));
        }

        Ok(Some(upload))
    }
}

impl<R: ObjectStorageReader, W> FileUploadExpirationReader
    for FileSystemFileUploadRepository<R, W>
{
    fn find_expirations(
        &self,
        ids: &[Uuid],
    ) -> Result<HashMap<Uuid, Option<NaiveDateTime>>, FileUploadRepositoryError> {
        let mut expirations = HashMap::with_capacity(ids.len());
        for id in ids {
            if let Some(upload) = self.find_by_id(id)? {
                expirations.insert(*id, upload.expires_at);
            }
        }

        Ok(expirations)
    }
}

impl<R: ObjectStorageReader, W> ExpirationCleanupCandidateReader
    for FileSystemFileUploadRepository<R, W>
{
    fn cleanup_candidates(
        &self,
    ) -> Result<
        impl Iterator<Item = Result<FileUpload, FileUploadRepositoryError>>,
        FileUploadRepositoryError,
    > {
        let root = Path::new(&self.settings.upload.directory);
        let entries = WalkDir::new(root).min_depth(1).max_depth(1);
        let candidates = entries.into_iter().filter_map(move |entry| match entry {
            Ok(entry) => self.read_cleanup_candidate(&entry).transpose(),
            Err(error) => {
                let directory_is_missing = error
                    .io_error()
                    .is_some_and(|io| io.kind() == ErrorKind::NotFound);

                if error.depth() == 0 && directory_is_missing {
                    return None;
                }

                Some(Err(metadata_error("scan upload directory", root, error)))
            }
        });

        Ok(candidates)
    }
}

impl<R, W: ObjectStorageWriter> FileUploadWriteRepository for FileSystemFileUploadRepository<R, W> {
    fn delete(&self, id: &Uuid) -> Result<(), FileUploadRepositoryError> {
        let path = self.metadata_path(id);
        match fs::remove_file(&path) {
            Ok(()) => Ok(()),
            Err(error) if error.kind() == ErrorKind::NotFound => Ok(()),
            Err(error) => Err(metadata_error("delete", &path, error)),
        }
    }

    fn save(&self, upload: &FileUpload) -> Result<(), FileUploadRepositoryError> {
        let path = self.metadata_path(&upload.id);
        let contents =
            serde_json::to_vec(upload).map_err(|error| metadata_error("encode", &path, error))?;
        self.writer
            .write_atomic(&path, &contents)
            .map_err(|ObjectStorageWriteError::IO(error)| metadata_error("save", &path, error))
    }
}

fn metadata_error(action: &str, path: &Path, error: impl Display) -> FileUploadRepositoryError {
    FileUploadRepositoryError::IO(format!("Failed to {action} {}: {error}", path.display()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn batch_status_distinguishes_missing_and_expiring_uploads() {
        use crate::clock::FakeClock;
        use crate::file::{FileRegistrationStatus, FileStatusFinder};

        let directory = TestDirectory::new();
        let repository = FileSystemFileUploadRepository::new(&directory.settings);
        let permanent = sample_upload();
        let now = permanent.uploaded_at;
        let mut expired = sample_upload();
        expired.expires_at = Some(now);
        let mut active = sample_upload();
        active.expires_at = Some(now + chrono::Duration::days(1));
        for upload in [&permanent, &expired, &active] {
            repository.save(upload).unwrap();
        }

        let missing = Uuid::new_v4();
        let finder = FileStatusFinder::new(repository, FakeClock(now));
        let statuses = finder
            .find(&[missing, expired.id, permanent.id, active.id, expired.id])
            .unwrap();
        let statuses: Vec<_> = statuses
            .into_iter()
            .map(|entry| (entry.id, entry.status))
            .collect();

        assert_eq!(
            statuses,
            [
                (missing, FileRegistrationStatus::NotFound),
                (expired.id, FileRegistrationStatus::Expired),
                (permanent.id, FileRegistrationStatus::Active),
                (active.id, FileRegistrationStatus::Active),
                (expired.id, FileRegistrationStatus::Expired),
            ]
        );
    }

    #[test]
    fn scans_dated_metadata_lazily_and_continues_after_corrupt_json() {
        let directory = TestDirectory::new();
        let repository = FileSystemFileUploadRepository::new(&directory.settings);
        let candidates = repository.cleanup_candidates().unwrap();

        let mut expired = sample_upload();
        expired.expires_at = Some(expired.uploaded_at - chrono::Duration::days(1));
        repository.save(&expired).unwrap();
        let mut active = sample_upload();
        active.expires_at = Some(active.uploaded_at + chrono::Duration::days(1));
        repository.save(&active).unwrap();
        repository.save(&sample_upload()).unwrap();

        let corrupt_path = repository.metadata_path(&Uuid::new_v4());
        fs::create_dir(corrupt_path.parent().unwrap()).unwrap();
        fs::write(corrupt_path, b"{").unwrap();

        let (uploads, errors): (Vec<_>, Vec<_>) = candidates.partition(Result::is_ok);
        let uploads: Vec<_> = uploads.into_iter().map(Result::unwrap).collect();
        assert_eq!(uploads.len(), 2);
        assert!(uploads.contains(&expired));
        assert!(uploads.contains(&active));
        assert_eq!(errors.len(), 1);
    }

    #[test]
    fn cleanup_removes_only_expired_uploads_from_disk() {
        use crate::file::FileDeleter;
        use crate::jobs::ExpirationCleanupJob;
        use crate::storage::FileSystemObjectStorageRemover;

        let directory = TestDirectory::new();
        let repository = FileSystemFileUploadRepository::new(&directory.settings);
        let mut expired = sample_upload();
        expired.expires_at = Some(expired.uploaded_at - chrono::Duration::days(1));
        let mut active = sample_upload();
        active.expires_at = Some(active.uploaded_at + chrono::Duration::days(1));
        let permanent = sample_upload();
        let mut content_paths = Vec::new();
        for upload in [&expired, &active, &permanent] {
            repository.save(upload).unwrap();
            let content_directory = upload.content_directory(&directory.settings).unwrap();
            fs::create_dir(&content_directory).unwrap();
            let content = content_directory.join(&upload.name);
            fs::write(&content, b"upload contents").unwrap();
            content_paths.push(content);
        }

        let read_only_repository = FileSystemFileUploadRepository::with_storage(
            &directory.settings,
            FileSystemObjectStorageReader::new(),
            (),
        );
        let deleter = FileDeleter::new(
            read_only_repository.clone(),
            repository.clone(),
            FileSystemObjectStorageRemover::new(),
            &directory.settings,
        );
        let job = ExpirationCleanupJob::new(read_only_repository, deleter);
        job.run_once();
        job.run_once();

        assert_eq!(repository.find_by_id(&expired.id).unwrap(), None);
        assert!(!content_paths[0].exists());
        assert_eq!(repository.find_by_id(&active.id).unwrap(), Some(active));
        assert_eq!(
            repository.find_by_id(&permanent.id).unwrap(),
            Some(permanent)
        );
        for path in &content_paths[1..] {
            assert_eq!(fs::read(path).unwrap(), b"upload contents");
        }
    }

    #[test]
    fn saves_and_replaces_metadata_in_the_upload_directory() {
        let directory = TestDirectory::new();
        let mut upload = sample_upload();
        let repository = FileSystemFileUploadRepository::new(&directory.settings);
        repository.save(&upload).unwrap();

        upload.chunked = true;
        upload.expires_at = Some(upload.uploaded_at + chrono::Duration::days(1));
        repository.save(&upload).unwrap();

        let path = directory
            .root
            .join(upload.id.to_string())
            .join("metadata.json");
        let json = fs::read(path).unwrap();
        assert_eq!(serde_json::from_slice::<FileUpload>(&json).unwrap(), upload);

        let reopened = FileSystemFileUploadRepository::new(&directory.settings);
        assert_eq!(reopened.find_by_id(&upload.id).unwrap(), Some(upload));
    }

    #[test]
    fn delete_only_removes_metadata_and_can_be_repeated() {
        let directory = TestDirectory::new();
        let upload = sample_upload();
        let repository = FileSystemFileUploadRepository::new(&directory.settings);
        repository.save(&upload).unwrap();
        let content_directory = upload.content_directory(&directory.settings).unwrap();
        fs::create_dir(&content_directory).unwrap();
        let content = content_directory.join(&upload.name);
        fs::write(&content, b"upload contents").unwrap();

        repository.delete(&upload.id).unwrap();
        repository.delete(&upload.id).unwrap();

        assert_eq!(repository.find_by_id(&upload.id).unwrap(), None);
        assert_eq!(fs::read(content).unwrap(), b"upload contents");
    }

    #[test]
    fn lookup_of_an_unknown_id_leaves_the_upload_directory_absent() {
        let directory = TestDirectory::new();
        let repository = FileSystemFileUploadRepository::new(&directory.settings);

        assert_eq!(repository.find_by_id(&Uuid::new_v4()).unwrap(), None);
        assert_eq!(fs::read_dir(&directory.root).unwrap().count(), 0);
    }

    #[test]
    fn invalid_json_is_reported_as_an_error() {
        let directory = TestDirectory::new();
        let repository = FileSystemFileUploadRepository::new(&directory.settings);
        let id = Uuid::new_v4();
        let upload_directory = directory.root.join(id.to_string());
        fs::create_dir(&upload_directory).unwrap();
        fs::write(upload_directory.join("metadata.json"), b"{").unwrap();

        let error = repository.find_by_id(&id).unwrap_err();
        assert!(error.to_string().contains("Failed to decode"));
    }

    #[test]
    fn failed_replacement_removes_the_temporary_file() {
        let directory = TestDirectory::new();
        let repository = FileSystemFileUploadRepository::new(&directory.settings);
        let upload = sample_upload();
        let upload_directory = directory.root.join(upload.id.to_string());
        let destination = upload_directory.join("metadata.json");
        fs::create_dir_all(&destination).unwrap();

        assert!(repository.save(&upload).is_err());
        assert_eq!(fs::read_dir(upload_directory).unwrap().count(), 1);
        assert!(destination.is_dir());
    }

    struct TestDirectory {
        root: PathBuf,
        settings: Settings,
    }

    impl TestDirectory {
        fn new() -> Self {
            let root = std::env::temp_dir().join(format!("mikupush-metadata-{}", Uuid::new_v4()));
            fs::create_dir(&root).unwrap();
            let mut settings = Settings::default();
            settings.upload.directory = root.to_str().unwrap().to_owned();
            Self { root, settings }
        }
    }

    impl Drop for TestDirectory {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.root);
        }
    }

    fn sample_upload() -> FileUpload {
        FileUpload {
            id: Uuid::new_v4(),
            name: "metadata.json".to_owned(),
            mime_type: "application/json".to_owned(),
            size: 15,
            uploaded_at: chrono::Utc::now().naive_utc(),
            chunked: false,
            expires_at: None,
        }
    }
}
