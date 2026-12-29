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

use chrono::NaiveDateTime;
use diesel::pg::PgRowByRowLoadingMode;
use diesel::result::Error as DieselError;
use diesel::{BoolExpressionMethods, ExpressionMethods, OptionalExtension, QueryDsl, RunQueryDsl};
use r2d2::Error as PoolError;
use uuid::Uuid;

use crate::config::Settings;
use crate::database::{DbPool, build_database_pool};
use crate::file::{FileUpload, FileUploadModel};
use crate::schema::file_uploads;
use crate::tracing::ElapsedTimeTracing;

use super::{
    CleanupCandidates, ExpirationCleanupCandidateReader, FileUploadExpirationReader,
    FileUploadReadRepository, FileUploadRepositoryError, FileUploadWriteRepository,
};

const EXPIRATION_CLEANUP_BATCH_SIZE: usize = 100;

#[derive(Debug, Clone)]
pub struct PostgresFileUploadRepository {
    db_pool: DbPool,
}

impl PostgresFileUploadRepository {
    pub fn new(db_pool: DbPool) -> Self {
        Self { db_pool }
    }

    /// Connects to an existing database without applying schema migrations.
    pub fn connect_existing(settings: &Settings) -> Result<Self, FileUploadRepositoryError> {
        let database = settings.database.as_ref().ok_or_else(|| {
            FileUploadRepositoryError::IO(
                "Configure PostgreSQL before copying upload metadata".into(),
            )
        })?;
        Ok(Self::new(build_database_pool(database)?))
    }

    /// Visits every upload once, reading the PostgreSQL result one row at a time.
    pub fn visit_uploads<E>(
        &self,
        mut visit: impl FnMut(FileUpload) -> Result<(), E>,
    ) -> Result<(), E>
    where
        E: From<FileUploadRepositoryError>,
    {
        let mut connection = self
            .db_pool
            .get()
            .map_err(FileUploadRepositoryError::from)?;
        let records = file_uploads::table
            .order(file_uploads::id.asc())
            .load_iter::<FileUploadModel, PgRowByRowLoadingMode>(&mut *connection)
            .map_err(FileUploadRepositoryError::from)?;

        for record in records {
            let upload = record
                .map(FileUpload::from)
                .map_err(FileUploadRepositoryError::from)?;
            visit(upload)?;
        }

        Ok(())
    }

    fn load_cleanup_batch(
        &self,
        cutoff: NaiveDateTime,
        after: Option<(NaiveDateTime, Uuid)>,
    ) -> Result<Vec<FileUploadModel>, FileUploadRepositoryError> {
        let trace_time = ElapsedTimeTracing::new("postgres_find_expired_files");
        let mut connection = self.db_pool.get()?;
        let mut query = file_uploads::table
            .filter(file_uploads::expires_at.le(cutoff))
            .order((file_uploads::expires_at.asc(), file_uploads::id.asc()))
            .limit(EXPIRATION_CLEANUP_BATCH_SIZE as i64)
            .into_boxed();

        if let Some((expires_at, id)) = after {
            query = query
                .filter(file_uploads::expires_at.ge(expires_at))
                .filter(
                    file_uploads::expires_at
                        .gt(expires_at)
                        .or(file_uploads::id.gt(id)),
                );
        }

        let records = query.load(&mut connection)?;
        trace_time.trace();
        Ok(records)
    }
}

impl From<PoolError> for FileUploadRepositoryError {
    fn from(value: PoolError) -> Self {
        Self::IO(format!("PostgreSQL connection pool: {value}"))
    }
}

impl From<DieselError> for FileUploadRepositoryError {
    fn from(value: DieselError) -> Self {
        Self::IO(format!("Diesel query failed: {value}"))
    }
}

impl FileUploadReadRepository for PostgresFileUploadRepository {
    fn find_by_id(
        &self,
        file_upload_id: &Uuid,
    ) -> Result<Option<FileUpload>, FileUploadRepositoryError> {
        let trace_time = ElapsedTimeTracing::new("postgres_find_file_by_id");
        let mut connection = self.db_pool.get()?;
        let record: Option<FileUploadModel> = file_uploads::table
            .find(file_upload_id)
            .first(&mut connection)
            .optional()?;

        trace_time.trace();
        Ok(record.map(FileUpload::from))
    }
}

impl FileUploadExpirationReader for PostgresFileUploadRepository {
    fn find_expirations(
        &self,
        ids: &[Uuid],
    ) -> Result<HashMap<Uuid, Option<NaiveDateTime>>, FileUploadRepositoryError> {
        let mut connection = self.db_pool.get()?;
        let records = file_uploads::table
            .filter(file_uploads::id.eq_any(ids))
            .select((file_uploads::id, file_uploads::expires_at))
            .load::<(Uuid, Option<NaiveDateTime>)>(&mut connection)?;
        Ok(records.into_iter().collect())
    }
}

impl ExpirationCleanupCandidateReader for PostgresFileUploadRepository {
    fn cleanup_candidates(&self) -> Result<CleanupCandidates<'_>, FileUploadRepositoryError> {
        let cutoff = chrono::Utc::now().naive_utc();
        let mut batch = self.load_cleanup_batch(cutoff, None)?.into_iter();
        let mut more = batch.len() == EXPIRATION_CLEANUP_BATCH_SIZE;
        let mut cursor = None;

        // Release the connection between batches while the job throttles deletions.
        Ok(Box::new(std::iter::from_fn(move || {
            loop {
                if let Some(record) = batch.next() {
                    cursor = record.expires_at.map(|expires_at| (expires_at, record.id));
                    return Some(Ok(FileUpload::from(record)));
                }

                if !more {
                    return None;
                }

                match self.load_cleanup_batch(cutoff, cursor) {
                    Ok(records) => {
                        more = records.len() == EXPIRATION_CLEANUP_BATCH_SIZE;
                        batch = records.into_iter();
                    }
                    Err(error) => {
                        more = false;
                        return Some(Err(error));
                    }
                }
            }
        })))
    }
}

impl FileUploadWriteRepository for PostgresFileUploadRepository {
    fn delete(&self, file_upload_id: &Uuid) -> Result<(), FileUploadRepositoryError> {
        let trace_time = ElapsedTimeTracing::new("postgres_delete_file_by_id");
        let mut connection = self.db_pool.get()?;
        diesel::delete(file_uploads::table.find(file_upload_id)).execute(&mut connection)?;

        trace_time.trace();
        Ok(())
    }

    fn save(&self, file_upload: &FileUpload) -> Result<(), FileUploadRepositoryError> {
        let trace_time = ElapsedTimeTracing::new("postgres_save_file");
        let mut connection = self.db_pool.get()?;
        let model: FileUploadModel = file_upload.clone().into();

        diesel::insert_into(file_uploads::table)
            .values(&model)
            .on_conflict(file_uploads::id)
            .do_update()
            .set(&model)
            .execute(&mut connection)?;

        trace_time.trace();
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::database::setup_database_connection;
    use chrono::Utc;
    use serial_test::serial;

    #[test]
    #[serial]
    fn postgres_cleanup_pages_in_expiration_order_while_removing_candidates() {
        let pool = setup_database_connection(&Settings::load(None));
        let repository = PostgresFileUploadRepository::new(pool);
        let [newest, active, oldest, permanent] = uploads_with_different_expirations();
        let mut expired_with_same_date = vec![oldest.clone(); EXPIRATION_CLEANUP_BATCH_SIZE + 1];
        for upload in &mut expired_with_same_date {
            upload.id = Uuid::new_v4();
        }
        expired_with_same_date.sort_by_key(|upload| upload.id);
        let mut expected: Vec<_> = expired_with_same_date
            .iter()
            .map(|upload| upload.id)
            .collect();
        expected.push(newest.id);
        let mut uploads = expired_with_same_date;
        uploads.extend([newest, active, permanent]);
        for upload in &uploads {
            repository.save(upload).unwrap();
        }

        let expired_ids: Vec<_> = repository
            .cleanup_candidates()
            .unwrap()
            .map(Result::unwrap)
            .filter(|file| uploads.iter().any(|upload| upload.id == file.id))
            .map(|file| {
                repository.delete(&file.id).unwrap();
                file.id
            })
            .collect();

        for upload in &uploads {
            repository.delete(&upload.id).unwrap();
        }
        assert_eq!(expired_ids, expected);
    }

    fn uploads_with_different_expirations() -> [FileUpload; 4] {
        let now = Utc::now().naive_utc();
        let mut oldest: FileUpload = create_file_upload().into();
        oldest.expires_at = Some(now - chrono::Duration::days(2));
        let mut newest: FileUpload = create_file_upload().into();
        newest.expires_at = Some(now - chrono::Duration::days(1));
        let mut active: FileUpload = create_file_upload().into();
        active.expires_at = Some(now + chrono::Duration::days(1));
        let permanent: FileUpload = create_file_upload().into();
        [newest, active, oldest, permanent]
    }

    #[test]
    #[serial]
    fn test_find_by_id() {
        let pool = setup_database_connection(&Settings::load(None));
        let repository = PostgresFileUploadRepository::new(pool.clone());
        let file_upload = insert_file_upload(&pool);

        let stored = repository.find_by_id(&file_upload.id).unwrap();

        let stored = stored.expect("file upload should exist after save");
        assert_eq!(stored.id, file_upload.id);
        assert_eq!(stored.name, file_upload.name);
        assert_eq!(stored.mime_type, file_upload.mime_type);
        assert_eq!(stored.size, file_upload.size);
    }

    #[test]
    #[serial]
    fn test_find_by_id_not_found() {
        let pool = setup_database_connection(&Settings::load(None));
        let repository = PostgresFileUploadRepository::new(pool.clone());

        let result = repository.find_by_id(&Uuid::new_v4()).unwrap();

        assert!(result.is_none());
    }

    #[test]
    #[serial]
    fn test_delete_file_upload() {
        let pool = setup_database_connection(&Settings::load(None));
        let repository = PostgresFileUploadRepository::new(pool.clone());
        let file_upload = insert_file_upload(&pool);

        repository.delete(&file_upload.id).unwrap();

        let stored = find_file_upload(&pool, file_upload.id);
        assert!(
            stored.is_none(),
            "file upload should be removed from database"
        );
    }

    #[test]
    #[serial]
    fn test_save_insert_file_upload() {
        let pool = setup_database_connection(&Settings::load(None));
        let repository = PostgresFileUploadRepository::new(pool.clone());
        let file_upload: FileUpload = create_file_upload().into();

        repository.save(&file_upload.clone()).unwrap();

        let stored = find_file_upload(&pool, file_upload.id);
        assert!(stored.is_some(), "file upload should be saved to database");
        assert_eq!(
            file_upload,
            stored.unwrap().into(),
            "saved file upload should be equals to expected"
        );
    }

    #[test]
    #[serial]
    fn test_save_update_file_upload() {
        let pool = setup_database_connection(&Settings::load(None));
        let repository = PostgresFileUploadRepository::new(pool.clone());
        let mut file_upload: FileUpload = create_file_upload().into();

        repository.save(&file_upload.clone()).unwrap();

        let stored = find_file_upload(&pool, file_upload.id);
        assert!(stored.is_some(), "file upload should be saved to database");
        assert_eq!(
            file_upload,
            stored.unwrap().into(),
            "saved file upload should be equals to expected"
        );

        file_upload.name = "new_name.jpg".to_string();
        repository.save(&file_upload.clone()).unwrap();

        let stored = find_file_upload(&pool, file_upload.id);
        assert_eq!(
            file_upload,
            stored.unwrap().into(),
            "saved file upload should be equals to expected"
        );
    }

    fn create_file_upload() -> FileUploadModel {
        FileUploadModel {
            id: Uuid::new_v4(),
            name: "hatsune_miku.jpg".to_string(),
            mime_type: "image/jpeg".to_string(),
            size: 1024,
            uploaded_at: Utc::now().naive_utc(),
            chunked: false,
            expires_at: None,
        }
    }

    fn insert_file_upload(pool: &DbPool) -> FileUpload {
        let model = create_file_upload();
        let mut connection = pool.get().unwrap();

        diesel::insert_into(file_uploads::table)
            .values(&model)
            .execute(&mut connection)
            .unwrap();

        model.into()
    }

    fn find_file_upload(pool: &DbPool, id: Uuid) -> Option<FileUploadModel> {
        let mut connection = pool.get().unwrap();

        file_uploads::table
            .find(id)
            .first(&mut connection)
            .optional()
            .unwrap()
    }
}
