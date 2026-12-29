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

use actix_files as fs;
use actix_web::middleware::DefaultHeaders;
use actix_web::{App, HttpServer, web};
use std::time::Duration;
use tracing_actix_web::TracingLogger;

mod cache;
mod clock;
mod config;
mod database;
mod file;
mod jobs;
mod logging;
mod routes;
mod schema;
mod serialization;
mod storage;
mod template;
mod tracing;

pub use config::Settings;
pub use file::{
    ExpirationCleanupCandidateReader, FileSystemFileUploadRepository, FileUpload,
    FileUploadExpirationReader, FileUploadReadRepository, FileUploadRepositoryError,
    FileUploadWriteRepository, PostgresFileUploadRepository,
};

use database::setup_database_connection;
use file::{FileDeleter, FileSystemPartCleanupWorker};
use logging::configure_logging;
use routes::json_error_handler;

pub const SERVER_VERSION: &str = "0.0.21";
pub const SERVER_VERSION_CODE: u64 = 1;

pub async fn serve(settings: Settings) -> std::io::Result<()> {
    // logging config
    let _guard = configure_logging(&settings);

    // database connection pool
    let pool = setup_database_connection(&settings);

    // Workers
    FileSystemPartCleanupWorker::start_consuming(&settings);

    // launch expiration clean job
    if settings.upload.expires_in_seconds.is_some() {
        let candidate_reader = PostgresFileUploadRepository::new(pool.clone());
        let deleter = FileDeleter::get_with_settings(&settings);
        let interval = Duration::from_secs(settings.upload.expiration_cleanup_interval_seconds);
        jobs::ExpirationCleanupJob::new(candidate_reader, deleter).start(interval);
    }

    let settings_clone = settings.clone();
    HttpServer::new(move || {
        App::new()
            .wrap(TracingLogger::default())
            .app_data(web::JsonConfig::default().error_handler(json_error_handler))
            .app_data(web::Data::new(settings_clone.clone()))
            .app_data(web::Data::new(pool.clone()))
            .service(
                web::scope(&settings.server.static_base_path)
                    .wrap(DefaultHeaders::new().add(("Cache-Control", "public, max-age=31536000")))
                    .service(
                        fs::Files::new("/", settings.server.static_directory.clone())
                            .use_etag(true)
                            .use_last_modified(true),
                    ),
            )
            .service(routes::post_file)
            .service(routes::post_files_status)
            .service(routes::delete_file)
            .service(routes::post_upload_file)
            .service(routes::post_upload_part)
            .service(routes::post_upload_ack)
            .service(routes::get_download)
            .service(routes::get_download_part)
            .service(routes::get_health)
            .service(routes::head_health)
            .service(routes::get_file_info)
            .service(routes::get_server_info)
            .service(routes::get_server_icon)
            .default_service(web::route().to(routes::astro_dev_server_proxy))
    })
    .keep_alive(Duration::from_secs(10))
    .bind((settings.server.host, settings.server.port))?
    .run()
    .await
}
