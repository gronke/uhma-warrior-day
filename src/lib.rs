//! UHMA: Warrior Day, a web application for event organization.

pub mod access;
pub mod db;
pub mod entity;
pub mod exchange;
pub mod migration;
pub mod scoring;

use std::sync::OnceLock;

use axum::Router;
use include_dir::{Dir, include_dir};
use web_modules::Frontend;

/// The frontend baked by `build.rs`: `index.html`, the compiled scripts and styles, the images,
/// and the vendored npm packages below `/web_modules`.
static DIST: Dir<'static> = include_dir!("$OUT_DIR/dist");

/// The embedded frontend, which `access` serves as the public fallback of its posture.
pub(crate) fn frontend() -> Router {
    Frontend::embedded(&DIST).router()
}

/// The import map of the embedded frontend as a `<script>` tag, for server-rendered pages.
pub(crate) fn importmap_tag() -> &'static str {
    static TAG: OnceLock<String> = OnceLock::new();
    TAG.get_or_init(|| {
        let json = DIST
            .get_file("importmap.json")
            .and_then(|file| file.contents_utf8())
            .unwrap_or("{}");
        format!("<script type=\"importmap\">{json}</script>")
    })
}
