use crate::bootstrap::AppFileStatusFinder;
use crate::file::FileStatusEntry;
use crate::routes::{ErrorResponse, RouteError};
use actix_web::{HttpResponse, post, web};
use serde::de::{MapAccess, Visitor, value::MapAccessDeserializer};
use serde::{Deserialize, Deserializer, Serialize};
use std::fmt;
use uuid::Uuid;

const MAX_FILE_IDS: usize = 100;

#[derive(Deserialize)]
#[serde(remote = "Self")]
struct FileStatusRequest {
    files: Vec<Uuid>,
}

impl<'de> Deserialize<'de> for FileStatusRequest {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        struct RequestVisitor;

        impl<'de> Visitor<'de> for RequestVisitor {
            type Value = FileStatusRequest;

            fn expecting(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
                formatter.write_str("an object with a files field")
            }

            fn visit_map<M: MapAccess<'de>>(self, map: M) -> Result<Self::Value, M::Error> {
                FileStatusRequest::deserialize(MapAccessDeserializer::new(map))
            }
        }

        // A derived struct deserializer accepts positional arrays as well as objects.
        deserializer.deserialize_map(RequestVisitor)
    }
}

#[derive(Serialize)]
struct FileStatusResponse {
    files: Vec<FileStatusEntry>,
}

#[post("/api/files/status")]
pub async fn post_files_status(
    request: web::Json<FileStatusRequest>,
    finder: web::Data<AppFileStatusFinder>,
) -> HttpResponse {
    let files = request.into_inner().files;
    if files.len() > MAX_FILE_IDS {
        return HttpResponse::BadRequest()
            .json(ErrorResponse::from(RouteError::InvalidRequestBody));
    }

    match web::block(move || finder.find(&files)).await {
        Ok(Ok(files)) => HttpResponse::Ok().json(FileStatusResponse { files }),
        Ok(Err(error)) => HttpResponse::InternalServerError().json(ErrorResponse::from(error)),
        Err(error) => {
            let response: ErrorResponse = error.into();
            HttpResponse::InternalServerError().json(response)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::clock::SystemClock;
    use crate::file::InMemoryFileUploadRepository;
    use crate::routes::json_error_handler;
    use actix_web::http::StatusCode;
    use actix_web::{App, test};
    use serde_json::{Value, json};
    use std::collections::HashMap;
    use std::sync::Arc;

    fn create_finder() -> web::Data<AppFileStatusFinder> {
        let repository = InMemoryFileUploadRepository::new(HashMap::new());
        web::Data::new(AppFileStatusFinder::new(Arc::new(repository), SystemClock))
    }

    #[actix_web::test]
    async fn rejects_invalid_batches_with_bad_request() {
        let app = test::init_service(
            App::new()
                .app_data(create_finder())
                .app_data(web::JsonConfig::default().error_handler(json_error_handler))
                .service(post_files_status),
        )
        .await;
        let invalid_batches = [
            json!({"files": vec![Uuid::new_v4(); 101]}),
            json!({"files": ["invalid-uuid"]}),
            json!({}),
            json!([[]]),
        ];

        for batch in invalid_batches {
            let request = test::TestRequest::post()
                .uri("/api/files/status")
                .set_json(&batch)
                .to_request();
            let response = test::call_service(&app, request).await;
            assert_eq!(response.status(), StatusCode::BAD_REQUEST, "{batch}");
            let error: ErrorResponse = test::read_body_json(response).await;
            assert_eq!(error.code, "InvalidRequestBody");
        }
    }

    #[actix_web::test]
    async fn returns_an_empty_result_for_an_empty_batch() {
        let app = test::init_service(
            App::new()
                .app_data(create_finder())
                .service(post_files_status),
        )
        .await;
        let request = test::TestRequest::post()
            .uri("/api/files/status")
            .set_json(json!({"files": []}))
            .to_request();

        let response = test::call_service(&app, request).await;
        assert_eq!(response.status(), StatusCode::OK);
        let body: Value = test::read_body_json(response).await;
        assert_eq!(body, json!({"files": []}));
    }

    #[actix_web::test]
    async fn reports_unknown_upload_as_not_found() {
        let app = test::init_service(
            App::new()
                .app_data(create_finder())
                .service(post_files_status),
        )
        .await;
        let id = Uuid::new_v4();
        let request = test::TestRequest::post()
            .uri("/api/files/status")
            .set_json(json!({"files": [id]}))
            .to_request();

        let response = test::call_service(&app, request).await;
        assert_eq!(response.status(), StatusCode::OK);
        let body: Value = test::read_body_json(response).await;
        assert_eq!(body, json!({"files": [{"id": id, "status": "not_found"}]}));
    }
}
