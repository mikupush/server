use super::*;
use crate::database::{DbPool, setup_database_connection};
use actix_web::web;
use actix_web::{App, HttpResponse, test};
use diesel::{PgConnection, r2d2::ConnectionManager};
use uuid::Uuid;

fn build(settings: &Settings, pool: DbPool) -> (Services, Resources) {
    build_services(settings, Repositories::postgres(pool))
}

pub(crate) fn test_services(settings: &Settings) -> impl FnOnce(&mut web::ServiceConfig) {
    test_services_with_pool(settings, setup_database_connection(settings))
}

pub(crate) fn test_services_with_pool(
    settings: &Settings,
    pool: DbPool,
) -> impl FnOnce(&mut web::ServiceConfig) {
    let (services, _) = build(settings, pool);
    move |config| services.configure(config)
}

#[actix_web::test]
async fn workers_share_services_only_within_the_same_server() {
    let manager = ConnectionManager::<PgConnection>::new("postgresql://localhost/mikupush");
    let pool = DbPool::builder().min_idle(Some(0)).build_unchecked(manager);
    let mut settings = Settings::default();
    let directory = std::env::temp_dir().join(Uuid::new_v4().to_string());
    settings.server.state_directory = directory.to_string_lossy().into_owned();
    let (first, _) = build(&settings, pool.clone());
    let worker = first.clone();
    let app = test::init_service(
        App::new()
            .configure(|config| worker.configure(config))
            .route(
                "/",
                web::get().to({
                    let expected = first.uploader.clone();
                    move |uploader: web::Data<AppFileUploader>| {
                        let shared = std::ptr::eq(expected.get_ref(), uploader.get_ref());
                        async move { HttpResponse::Ok().json(shared) }
                    }
                }),
            ),
    )
    .await;
    let shared: bool =
        test::call_and_read_body_json(&app, test::TestRequest::get().to_request()).await;
    assert!(shared);

    settings.server.state_directory = directory.join("second").to_string_lossy().into_owned();
    let (second, _) = build(&settings, pool);
    assert_ne!(
        first.settings.server.state_directory,
        second.settings.server.state_directory
    );
    assert!(!std::ptr::eq(
        first.uploader.get_ref(),
        second.uploader.get_ref()
    ));
    std::fs::remove_dir_all(directory).unwrap();
}

#[actix_web::test]
async fn filesystem_factory_shares_metadata_with_expiration_cleanup() {
    use crate::file::{FileUpload, FileUploadReadRepository, FileUploadWriteRepository};
    use crate::jobs::ExpirationCleanupJob;

    let root = std::env::temp_dir().join(Uuid::new_v4().to_string());
    let mut settings = Settings::default();
    settings.upload.directory = root.join("uploads").to_string_lossy().into_owned();
    settings.server.state_directory = root.join("state").to_string_lossy().into_owned();

    let (repositories, health) = Repositories::from_settings(&settings).unwrap();
    assert!(health.check());
    let (services, resources) = build_services(&settings, (repositories, health));
    let now = chrono::Utc::now().naive_utc();
    let upload = FileUpload {
        id: Uuid::new_v4(),
        name: "expired.txt".into(),
        mime_type: "text/plain".into(),
        size: 0,
        uploaded_at: now,
        chunked: false,
        expires_at: Some(now),
    };

    let repositories = resources.repositories;
    repositories.uploads.save(&upload).unwrap();
    let metadata = root
        .join("uploads")
        .join(upload.id.to_string())
        .join("metadata.json");
    assert!(metadata.exists());
    let job = ExpirationCleanupJob::new(repositories.source, services.deleter.get_ref().clone());
    job.run_once();
    assert!(!metadata.exists());
    assert!(
        repositories
            .uploads
            .find_by_id(&upload.id)
            .unwrap()
            .is_none()
    );
    std::fs::remove_dir_all(root).unwrap();
}
