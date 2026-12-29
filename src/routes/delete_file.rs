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

use crate::bootstrap::AppFileDeleter;
use crate::file::error::FileDeleteError;
use crate::routes::ErrorResponse;
use actix_web::error::Result;
use actix_web::{delete, web, HttpResponse};
use tracing::debug;
use uuid::Uuid;
use crate::routes::error::helper;
use crate::tracing::ElapsedTimeTracing;

#[delete("/api/file/{id}")]
pub async fn delete_file(
    deleter: web::Data<AppFileDeleter>,
    id: web::Path<String>
) -> Result<HttpResponse> {
    let time_tracing = ElapsedTimeTracing::new("delete_file");
    let Ok(id) = Uuid::try_from(id.to_string()) else {
        debug!("cant convert id to uuid: {}", id.to_string());
        return Ok(helper::invalid_uuid("id", id.to_string()))
    };

    let result = match web::block(move || deleter.delete(id)).await {
        Ok(res) => res,
        Err(err) => {
            let response: ErrorResponse = err.into();
            return Ok(HttpResponse::InternalServerError().json(response))
        }
    };

    time_tracing.trace();
    match result {
        Ok(_) => Ok(HttpResponse::Ok().finish()),
        Err(err) => Ok(handle_delete_file_failure(err))
    }
}

fn handle_delete_file_failure(err: FileDeleteError) -> HttpResponse {
    let mut response_builder = match err {
        FileDeleteError::NotExists { .. } => HttpResponse::NotFound(),
        _ => HttpResponse::InternalServerError()
    };

    response_builder.json(ErrorResponse::from(err))
}

#[cfg(test)]
mod tests {
    use crate::bootstrap::{test_services, test_services_with_pool};
    use crate::config::Settings;
    use crate::database::{setup_database_connection, DbPool};
    use crate::file::error::file_delete_codes;
    use crate::file::FileUploadModel;
    use crate::routes::utils::tests::create_test_file_upload;
    use crate::routes::{delete_file, get_file_info, ErrorResponse};
    use crate::schema::file_uploads;
    use actix_web::http::{Method, StatusCode};
    use actix_web::{test, App};
    use diesel::{OptionalExtension, QueryDsl, RunQueryDsl};
    use serial_test::serial;
    use uuid::Uuid;
    use crate::routes::error::code;

    #[actix_web::test]
    async fn test_delete_file_200_ok() {
        let settings = Settings::load(None);
        let pool = setup_database_connection(&settings);
        let app = test::init_service(
            App::new()
                .configure(test_services_with_pool(&settings, pool.clone()))
                .service(delete_file)
                .service(get_file_info)
        ).await;

        let (path, file_upload) = create_test_file_upload(&settings, pool.clone());
        let request = test::TestRequest::default()
            .uri(format!("/api/file/{}", file_upload.id.clone()).as_str())
            .method(Method::DELETE)
            .to_request();
        let response = test::call_service(&app, request).await;

        assert_eq!(response.status(), StatusCode::OK);
        assert!(!path.exists(), "file should be deleted");
        assert_file_upload_deleted_in_database(file_upload.id, pool.clone());

        let request = test::TestRequest::get()
            .uri(&format!("/api/file/{}", file_upload.id))
            .to_request();
        let response = test::call_service(&app, request).await;
        assert_eq!(response.status(), StatusCode::NOT_FOUND);
        let error: ErrorResponse = test::read_body_json(response).await;
        assert_eq!(error.code, crate::file::error::file_info_codes::NOT_EXISTS_CODE);
    }

    #[actix_web::test]
    async fn test_delete_file_404_not_found() {
        let settings = Settings::load(None);
        let app = test::init_service(
            App::new()
                .configure(test_services(&settings))
                .service(delete_file)
        ).await;

        let id = Uuid::new_v4();
        let request = test::TestRequest::default()
            .uri(format!("/api/file/{id}").as_str())
            .method(Method::DELETE)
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
    async fn test_delete_file_400_bad_request_invalid_id() {
        let settings = Settings::load(None);
        let app = test::init_service(
            App::new()
                .configure(test_services(&settings))
                .service(delete_file)
        ).await;

        let id = "invalid_uuid";
        let request = test::TestRequest::default()
            .uri(format!("/api/file/{id}").as_str())
            .method(Method::DELETE)
            .to_request();
        let response = test::call_service(&app, request).await;
        let status_code = response.status().clone();
        let response_body = test::read_body(response).await;

        assert_eq!(status_code, StatusCode::BAD_REQUEST);

        let response_body = serde_json::from_slice::<ErrorResponse>(&response_body).unwrap();
        assert_eq!(response_body.code, code::INVALID_PATH_PARAMETER_CODE);
    }

    fn assert_file_upload_deleted_in_database(id: Uuid, pool: DbPool) {
        let mut connection = pool.get().unwrap();
        let file_upload: Option<FileUploadModel> = file_uploads::table
            .find(id)
            .first(&mut connection)
            .optional()
            .unwrap();

        assert!(file_upload.is_none(), "file upload should be deleted from database");
    }
}
