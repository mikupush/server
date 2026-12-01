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

use std::fs;
use std::io::Write;
use std::path::Path;
use actix_web::error::PayloadError;
use tokio::fs::OpenOptions;
use tokio::io::{AsyncRead, AsyncReadExt, AsyncWriteExt};
use tracing::debug;
use uuid::Uuid;

#[cfg(test)]
use crate::config::Upload as UploadSettings;
#[cfg(test)]
use std::path::PathBuf;
use tracing::field::debug;
use crate::tracing::ElapsedTimeTracing;

pub trait ObjectStorageWriter {
    /// Create parent directories and write an entire file with an optional size limit.
    /// Returns the total bytes written.
    /// * `limit` - size limit in bytes (optional)
    async fn write(
        &self,
        reader: impl AsyncRead + Unpin,
        destination: String,
        limit: Option<u64>
    ) -> Result<u64, ObjectStorageWriteError>;

    /// Create parent directories and atomically replace a small object from a byte buffer.
    fn write_atomic(&self, destination: &Path, contents: &[u8]) -> Result<(), ObjectStorageWriteError>;
}

#[derive(Clone)]
pub struct FakeObjectStorageWriter;

impl ObjectStorageWriter for FakeObjectStorageWriter {
    async fn write(
        &self,
        mut reader: impl AsyncRead + Unpin,
        _destination: String,
        _limit: Option<u64>
    ) -> Result<u64, ObjectStorageWriteError> {
        Ok(tokio::io::copy(&mut reader, &mut tokio::io::sink()).await?)
    }

    fn write_atomic(
        &self,
        _destination: &Path,
        _contents: &[u8],
    ) -> Result<(), ObjectStorageWriteError> {
        Ok(())
    }
}

#[derive(Debug, Clone)]
pub struct FileSystemObjectStorageWriter;

impl FileSystemObjectStorageWriter {
    pub fn new() -> Self {
        Self
    }
}

impl ObjectStorageWriter for FileSystemObjectStorageWriter {
    /// Write an entire file with a size limit.
    async fn write(
        &self,
        mut reader: impl AsyncRead + Unpin,
        destination: String,
        limit: Option<u64>
    ) -> Result<u64, ObjectStorageWriteError> {
        let time_trace = ElapsedTimeTracing::new("write_file_to_file_system");
        let destination = Path::new(&destination);
        if let Some(directory) = destination.parent() {
            tokio::fs::create_dir_all(directory).await?;
        }

        debug!("writing content to {:?}", destination);
        let mut file = OpenOptions::new()
            .create(true)
            .write(true)
            .open(&destination)
            .await?;

        let bytes_written = if let Some(limit) = limit {
            debug!("writing content with limit: {} bytes", limit);
            let mut limited_reader = reader.take(limit + 1);
            tokio::io::copy(&mut limited_reader, &mut file).await?
        } else {
            debug!("writing content without limit");
            tokio::io::copy(&mut reader, &mut file).await?
        };

        debug!("wrote {} bytes on {:?}", bytes_written, destination);
        time_trace.trace();
        Ok(bytes_written)
    }

    fn write_atomic(&self, destination: &Path, contents: &[u8]) -> Result<(), ObjectStorageWriteError> {
        if let Some(directory) = destination.parent() {
            fs::create_dir_all(directory)?;
        }

        // The temporary file must be on the same filesystem as the destination.
        let temporary_path = destination.with_file_name(format!(".write-{}.tmp", Uuid::new_v4()));
        let write_result = {
            let mut temporary_file = fs::OpenOptions::new()
                .write(true)
                .create_new(true)
                .open(&temporary_path)?;
            temporary_file
                .write_all(contents)
                .and_then(|()| temporary_file.sync_all())
        };

        if let Err(error) = write_result.and_then(|()| fs::rename(&temporary_path, destination)) {
            let _ = fs::remove_file(temporary_path);
            return Err(error.into());
        }

        Ok(())
    }
}

#[derive(Debug)]
pub enum ObjectStorageWriteError {
    IO(String),
}

impl From<std::io::Error> for ObjectStorageWriteError {
    fn from(error: std::io::Error) -> Self {
        Self::IO(error.to_string())
    }
}

impl From<PayloadError> for ObjectStorageWriteError {
    fn from(error: PayloadError) -> Self {
        Self::IO(error.to_string())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use actix_web::test;
    use bytes::Bytes;
    use std::time::{SystemTime, UNIX_EPOCH};
    use tokio_util::io::StreamReader;

    impl FileSystemObjectStorageWriter {
        pub fn create() -> Self {
            Self::new()
        }
    }

    #[test]
    async fn writes_file_and_creates_missing_parent_directories() {
        let writer = FileSystemObjectStorageWriter::create();
        let stream = tokio_stream::iter(vec![
            tokio::io::Result::Ok(Bytes::from("Hello")),
            tokio::io::Result::Ok(Bytes::from("World")),
        ]);

        let reader = StreamReader::new(stream);
        let directory = std::env::temp_dir().join(format!("mikupush-upload-{}", Uuid::new_v4()));
        let destination = directory.join("content").join("upload.txt");

        writer.write(reader, destination.to_string_lossy().into_owned(), None).await.unwrap();

        assert_eq!("HelloWorld", std::fs::read_to_string(&destination).unwrap());
        std::fs::remove_dir_all(directory).unwrap();
    }

    #[test]
    async fn test_write_file_limited() {
        let now = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_millis();
        let writer = FileSystemObjectStorageWriter::create();
        let stream = tokio_stream::iter(vec![
            tokio::io::Result::Ok(Bytes::from("Hello")),
            tokio::io::Result::Ok(Bytes::from("World")),
        ]);

        let reader = StreamReader::new(stream);
        let destination = test_directory()
            .join(format!("test_{}.txt", Uuid::new_v4()))
            .to_string_lossy()
            .to_string();

        writer.write(reader, destination.clone(), Some(1)).await.unwrap();

        assert_eq!(true, std::fs::exists(&destination).unwrap());
        assert_eq!("He", std::fs::read_to_string(&destination).unwrap());
    }

    fn test_directory() -> PathBuf {
        let directory = PathBuf::from(UploadSettings::default().directory);

        if !std::fs::exists(&directory).unwrap() {
            std::fs::create_dir_all(&directory).unwrap();
        }

        directory
    }
}
