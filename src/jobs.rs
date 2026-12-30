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

use crate::file::FileDeleter;
use crate::file::{
    ExpirationCleanupCandidateReader, FileUploadReadRepository, FileUploadWriteRepository,
};
use crate::storage::ObjectStorageRemover;
use std::thread;
use std::time::Duration;
use tracing::{debug, error, info};

const EXPIRATION_DELETE_DELAY_MS: u64 = 100;

pub(crate) struct ExpirationCleanupJob<Candidates, Reader, Writer, Remover> {
    candidate_reader: Candidates,
    deleter: FileDeleter<Reader, Writer, Remover>,
}

impl<Candidates, Reader, Writer, Remover> ExpirationCleanupJob<Candidates, Reader, Writer, Remover>
where
    Candidates: ExpirationCleanupCandidateReader,
    Reader: FileUploadReadRepository,
    Writer: FileUploadWriteRepository,
    Remover: ObjectStorageRemover,
{
    pub(crate) fn new(
        candidate_reader: Candidates,
        deleter: FileDeleter<Reader, Writer, Remover>,
    ) -> Self {
        Self {
            candidate_reader,
            deleter,
        }
    }

    pub(crate) fn start(self, interval: Duration)
    where
        Self: Send + 'static,
    {
        info!(
            "launching file cleanup job with {} seconds between scans",
            interval.as_secs()
        );

        thread::spawn(move || {
            loop {
                self.run_once();
                thread::sleep(interval);
            }
        });
    }

    pub(crate) fn run_once(&self) {
        info!("starting cleanup of expired files");
        let candidates = match self.candidate_reader.cleanup_candidates() {
            Ok(candidates) => candidates,
            Err(error) => {
                error!("failed to fetch expired files: {error}");
                return;
            }
        };

        for candidate in candidates {
            let file = match candidate {
                Ok(file) => file,
                Err(error) => {
                    error!("failed to read expired cleanup candidate: {error}");
                    thread::sleep(Duration::from_millis(EXPIRATION_DELETE_DELAY_MS));
                    continue;
                }
            };

            if !file.is_expired_at(chrono::Utc::now().naive_utc()) {
                thread::sleep(Duration::from_millis(EXPIRATION_DELETE_DELAY_MS));
                continue;
            }

            let result = self.deleter.delete_if_expired(file.id);

            let is_deleted = match result {
                Ok(is_deleted) => is_deleted,
                Err(error) => {
                    error!("failed to delete expired file {}: {error:?}", file.id);
                    thread::sleep(Duration::from_millis(EXPIRATION_DELETE_DELAY_MS));
                    continue;
                }
            };

            if is_deleted {
                debug!("deleted expired file: {}", file.id)
            } else {
                debug!("expired cleanup candidate no longer applies: {}", file.id);
            }

            thread::sleep(Duration::from_millis(EXPIRATION_DELETE_DELAY_MS));
        }

        info!("finished cleanup of expired files");
    }
}
