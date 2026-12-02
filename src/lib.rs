//! UHMA: Warrior Day, a web application for event organization.

pub mod db;
pub mod entity;
pub mod exchange;
pub mod migration;
pub mod scoring;

use axum::Router;
use axum::extract::State;
use axum::http::StatusCode;
use axum::routing::get;
use include_dir::{Dir, include_dir};
use sea_orm::DatabaseConnection;
use web_modules::Frontend;

/// The frontend baked by `build.rs`: `index.html`, the compiled scripts and styles, and the
/// vendored npm packages below `/web_modules`.
static DIST: Dir<'static> = include_dir!("$OUT_DIR/dist");

/// All routes of the application; the embedded frontend answers every path no other route claims.
pub fn app(db: DatabaseConnection) -> Router {
    Router::new()
        .route("/healthz", get(healthz))
        .with_state(db)
        .merge(Frontend::embedded(&DIST).router())
}

/// Liveness probe for deployments and monitoring: `ok` while the database answers.
async fn healthz(State(db): State<DatabaseConnection>) -> Result<&'static str, StatusCode> {
    match db.ping().await {
        Ok(_) => Ok("ok"),
        Err(error) => {
            eprintln!("healthz: the database does not answer: {error}");
            Err(StatusCode::SERVICE_UNAVAILABLE)
        }
    }
}
