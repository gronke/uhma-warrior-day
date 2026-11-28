//! UHMA: Warrior Day, a web application for event organization.

use axum::Router;
use axum::routing::get;
use include_dir::{Dir, include_dir};
use web_modules::Frontend;

/// The frontend baked by `build.rs`: `index.html`, the compiled scripts and styles, and the
/// vendored npm packages below `/web_modules`.
static DIST: Dir<'static> = include_dir!("$OUT_DIR/dist");

/// All routes of the application; the embedded frontend answers every path no other route claims.
pub fn app() -> Router {
    Router::new()
        .route("/healthz", get(healthz))
        .merge(Frontend::embedded(&DIST).router())
}

/// Liveness probe for deployments and monitoring.
async fn healthz() -> &'static str {
    "ok"
}
