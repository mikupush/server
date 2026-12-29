use super::*;
use actix_web::web;
use actix_web::{App, HttpResponse, test};
use diesel::{PgConnection, r2d2::ConnectionManager};
use uuid::Uuid;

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
