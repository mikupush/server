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

use crate::bootstrap::AppFileInfoFinder;
use crate::file::error::FileInfoError;
use crate::routes::ErrorResponse;
use crate::routes::error::helper;
use crate::tracing::ElapsedTimeTracing;
use actix_web::error::Result;
use actix_web::{HttpResponse, get, web};
use tracing::debug;
use uuid::Uuid;

#[get("/api/file/{id}")]
pub async fn get_file_info(
    finder: web::Data<AppFileInfoFinder>,
    id: web::Path<String>,
) -> Result<HttpResponse> {
    let time_tracing = ElapsedTimeTracing::new("get_file_info");
    let Ok(id) = Uuid::try_from(id.to_string()) else {
        debug!("cant convert id to uuid: {}", id.to_string());
        time_tracing.trace();
        return Ok(helper::invalid_uuid("id", id.to_string()));
    };

    let find_result = match web::block(move || finder.find(&id)).await {
        Ok(result) => result,
        Err(err) => {
            let response: ErrorResponse = err.into();
            time_tracing.trace();
            return Ok(HttpResponse::InternalServerError().json(response));
        }
    };

    time_tracing.trace();
    match find_result {
        Ok(info) => Ok(HttpResponse::Ok().json(info)),
        Err(err) => Ok(handle_get_file_info_failure(err)),
    }
}

fn handle_get_file_info_failure(err: FileInfoError) -> HttpResponse {
    let mut response_builder = match err {
        FileInfoError::NotExists { .. } => HttpResponse::NotFound(),
        _ => HttpResponse::InternalServerError(),
    };

    response_builder.json(ErrorResponse::from(err))
}

#[cfg(test)]
mod tests {
    use crate::bootstrap::{test_services, test_services_with_pool};
    use crate::config::Settings;
    use crate::database::setup_database_connection;
    use crate::file::error::file_delete_codes;
    use crate::file::{FileInfo, FileStatus};
    use crate::routes::error::code;
    use crate::routes::utils::tests::{
        FileCreateFactories, IntegrationTestFileUploadFactory,
        create_test_file_upload, register_test_file,
    };
    use crate::routes::{ErrorResponse, get_file_info};
    use actix_web::http::{Method, StatusCode};
    use actix_web::{App, test};
    use serial_test::serial;
    use uuid::Uuid;

    #[actix_web::test]
    #[serial]
    async fn expired_registration_returns_404_before_cleanup() {
        use crate::file::{FileUploadWriteRepository, PostgresFileUploadRepository};
        use crate::routes::{get_download, get_download_part};

        let settings = Settings::load(None);
        let pool = setup_database_connection(&settings);
        let (content, mut upload) = create_test_file_upload(&settings, pool.clone());
        upload.expires_at = Some(upload.uploaded_at - chrono::Duration::seconds(1));
        let repository = PostgresFileUploadRepository::new(pool.clone());
        repository.save(&upload).unwrap();
        let app = test::init_service(
            App::new()
                .configure(test_services_with_pool(&settings, pool.clone()))
                .service(get_file_info)
                .service(get_download)
                .service(get_download_part),
        )
        .await;

        let id = upload.id;
        for uri in [
            format!("/api/file/{id}"),
            format!("/u/{id}"),
            format!("/u/{id}?raw"),
            format!("/api/file/{id}/download/part/0"),
        ] {
            let request = test::TestRequest::get().uri(&uri).to_request();
            assert_eq!(
                test::call_service(&app, request).await.status(),
                StatusCode::NOT_FOUND,
                "{uri}"
            );
        }
        assert!(content.is_file());
        repository.delete(&id).unwrap();
        std::fs::remove_file(content).unwrap();
    }

    #[actix_web::test]
    async fn test_get_file_info_200_ok() {
        let settings = Settings::load(None);
        let pool = setup_database_connection(&settings);
        let app = test::init_service(
            App::new()
                .configure(test_services_with_pool(&settings, pool.clone()))
                .service(get_file_info),
        )
        .await;

        let (_, file_upload) = create_test_file_upload(&settings, pool.clone());
        let request = test::TestRequest::default()
            .uri(format!("/api/file/{}", file_upload.id.clone()).as_str())
            .method(Method::GET)
            .to_request();
        let response = test::call_service(&app, request).await;
        let status_code = response.status().clone();
        let response = test::read_body(response).await;
        let file_info: FileInfo = serde_json::from_slice(&response).unwrap();

        assert_eq!(status_code, StatusCode::OK);
        assert_eq!(file_upload.name, file_info.name);
        assert_eq!(file_upload.id, file_info.id);
        assert_eq!(file_upload.size, file_info.size);
        assert_eq!(file_upload.uploaded_at, file_info.uploaded_at);
        assert_eq!(file_upload.mime_type, file_info.mime_type);
        assert_eq!(FileStatus::Uploaded, file_info.status);
    }

    #[actix_web::test]
    async fn test_get_file_info_200_ok_chunked() {
        let settings = Settings::load(None);
        let pool = setup_database_connection(&settings);
        let app = test::init_service(
            App::new()
                .configure(test_services_with_pool(&settings, pool.clone()))
                .service(get_file_info),
        )
        .await;

        let factory = IntegrationTestFileUploadFactory::new(&settings, &pool);
        let file_upload = factory
            .create_chunked(FileCreateFactories::text_plain(), 2)
            .await;

        let request = test::TestRequest::default()
            .uri(format!("/api/file/{}", file_upload.id.clone()).as_str())
            .method(Method::GET)
            .to_request();
        let response = test::call_service(&app, request).await;
        let status_code = response.status().clone();
        let response = test::read_body(response).await;
        let file_info: FileInfo = serde_json::from_slice(&response).unwrap();

        assert_eq!(status_code, StatusCode::OK);
        assert_eq!(file_upload.name, file_info.name);
        assert_eq!(file_upload.id, file_info.id);
        assert_eq!(file_upload.size, file_info.size);
        assert_eq!(file_upload.uploaded_at, file_info.uploaded_at);
        assert_eq!(file_upload.mime_type, file_info.mime_type);
        assert_eq!(true, file_info.chunked);
        assert_eq!(Some(2), file_info.chunks);
        assert_eq!(FileStatus::Uploaded, file_info.status);
    }

    #[actix_web::test]
    async fn test_get_file_info_200_ok_not_uploaded_file() {
        let settings = Settings::load(None);
        let pool = setup_database_connection(&settings);

        let app = test::init_service(
            App::new()
                .configure(test_services_with_pool(&settings, pool.clone()))
                .service(get_file_info),
        )
        .await;

        let file_upload = register_test_file(pool);
        let request = test::TestRequest::default()
            .uri(format!("/api/file/{}", file_upload.id.clone()).as_str())
            .method(Method::GET)
            .to_request();
        let response = test::call_service(&app, request).await;
        let status_code = response.status().clone();
        let response = test::read_body(response).await;
        let file_info: FileInfo = serde_json::from_slice(&response).unwrap();

        assert_eq!(status_code, StatusCode::OK);
        assert_eq!(file_upload.name, file_info.name);
        assert_eq!(file_upload.id, file_info.id);
        assert_eq!(file_upload.size, file_info.size);
        assert_eq!(file_upload.uploaded_at, file_info.uploaded_at);
        assert_eq!(file_upload.mime_type, file_info.mime_type);
        assert_eq!(FileStatus::WaitingForUpload, file_info.status);
    }

    #[actix_web::test]
    async fn test_get_file_info_404_not_found() {
        let settings = Settings::load(None);
        let app = test::init_service(
            App::new()
                .configure(test_services(&settings))
                .service(get_file_info),
        )
        .await;

        let id = Uuid::new_v4();
        let request = test::TestRequest::default()
            .uri(format!("/api/file/{id}").as_str())
            .method(Method::GET)
            .to_request();
        let response = test::call_service(&app, request).await;
        let status_code = response.status().clone();
        let response = test::read_body(response).await;
        let response: ErrorResponse = serde_json::from_slice(&response).unwrap();

        assert_eq!(status_code, StatusCode::NOT_FOUND);
        assert_eq!(response.code, file_delete_codes::NOT_EXISTS_CODE);
    }

    #[actix_web::test]
    #[serial]
    async fn test_get_file_info_400_bad_request_invalid_id() {
        let settings = Settings::load(None);
        let app = test::init_service(
            App::new()
                .configure(test_services(&settings))
                .service(get_file_info),
        )
        .await;

        let id = "invalid_uuid";
        let request = test::TestRequest::default()
            .uri(format!("/api/file/{id}").as_str())
            .method(Method::GET)
            .to_request();
        let response = test::call_service(&app, request).await;
        let status_code = response.status().clone();
        let response_body = test::read_body(response).await;

        assert_eq!(status_code, StatusCode::BAD_REQUEST);

        let response_body = serde_json::from_slice::<ErrorResponse>(&response_body).unwrap();
        assert_eq!(response_body.code, code::INVALID_PATH_PARAMETER_CODE);
    }
}
