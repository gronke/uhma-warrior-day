//! Requests against the app behind zutritt, without binding a socket, on a database in memory.

use axum::body::Body;
use axum::http::{Request, StatusCode, header};
use http_body_util::BodyExt;
use tower::ServiceExt;

struct Reply {
    status: StatusCode,
    content_type: String,
    body: String,
}

/// A CSRF secret for tests, long enough for zutritt's policy.
const SECRET: &[u8] = b"a csrf secret for the tests, 32+ bytes long";

async fn get(path: &str) -> Reply {
    let db = uhma::db::open_in_memory().await.unwrap();
    let access = uhma::access::Access::open(db, false).await.unwrap();
    // The client's address as Traefik forwards it, which the per-IP limits key on.
    let request = Request::get(path)
        .header("x-forwarded-for", "192.0.2.1")
        .body(Body::empty())
        .unwrap();
    let response = access
        .router(SECRET)
        .unwrap()
        .oneshot(request)
        .await
        .unwrap();
    let status = response.status();
    let content_type = response
        .headers()
        .get(header::CONTENT_TYPE)
        .map(|value| value.to_str().unwrap().to_owned())
        .unwrap_or_default();
    let bytes = response.into_body().collect().await.unwrap().to_bytes();
    Reply {
        status,
        content_type,
        body: String::from_utf8_lossy(&bytes).into_owned(),
    }
}

#[tokio::test]
async fn healthz_answers_ok_while_the_database_answers() {
    let reply = get("/healthz").await;
    assert_eq!(reply.status, StatusCode::OK);
    assert_eq!(reply.body, "ok");
}

#[tokio::test]
async fn index_loads_the_app_through_the_import_map() {
    let reply = get("/").await;
    assert_eq!(reply.status, StatusCode::OK);
    assert!(
        reply.content_type.starts_with("text/html"),
        "{}",
        reply.content_type
    );
    assert!(reply.body.contains("<uhma-app></uhma-app>"));
    assert!(reply.body.contains(r#"<script type="importmap">"#));
    assert!(reply.body.contains("/web_modules/lit/index.js"));
}

#[tokio::test]
async fn app_is_compiled_from_typescript() {
    let reply = get("/app.js").await;
    assert_eq!(reply.status, StatusCode::OK);
    assert!(
        reply.content_type.contains("javascript"),
        "{}",
        reply.content_type
    );
    assert!(reply.body.contains("customElements.define"));
    assert!(
        !reply.body.contains("(): this"),
        "type annotations survived"
    );
}

#[tokio::test]
async fn styles_are_compiled_from_scss() {
    let reply = get("/styles.css").await;
    assert_eq!(reply.status, StatusCode::OK);
    assert!(
        reply.content_type.starts_with("text/css"),
        "{}",
        reply.content_type
    );
    assert!(reply.body.contains("#c06f20"));
    assert!(!reply.body.contains("$accent"), "SCSS variables survived");
}

#[tokio::test]
async fn lit_is_vendored() {
    let reply = get("/web_modules/lit/index.js").await;
    assert_eq!(reply.status, StatusCode::OK);
    assert!(
        reply.content_type.contains("javascript"),
        "{}",
        reply.content_type
    );
}

#[tokio::test]
async fn the_landing_page_shows_the_logos_the_artwork_and_its_icons() {
    let reply = get("/").await;
    for needle in [
        r#"alt="Warrior Day""#,
        r#"alt="UHMA""#,
        "/images/tyr-and-fenrir-480.jpg",
        r#"<link rel="icon" href="/favicon.ico""#,
        r#"<link rel="apple-touch-icon" href="/images/apple-touch-icon.png">"#,
    ] {
        assert!(reply.body.contains(needle), "{needle}");
    }
}

#[tokio::test]
async fn images_and_the_favicon_are_served_as_images() {
    for (path, content_type) in [
        ("/favicon.ico", "image/x-icon"),
        ("/images/warrior-day.png", "image/png"),
        ("/images/uhma.png", "image/png"),
        ("/images/tyr-and-fenrir-480.jpg", "image/jpeg"),
        ("/images/tyr-and-fenrir-960.jpg", "image/jpeg"),
        ("/images/apple-touch-icon.png", "image/png"),
        ("/images/icon-512.png", "image/png"),
    ] {
        let reply = get(path).await;
        assert_eq!(reply.status, StatusCode::OK, "{path}");
        assert_eq!(reply.content_type, content_type, "{path}");
    }
}

#[tokio::test]
async fn sources_and_manifests_are_not_served() {
    for path in [
        "/app.ts",
        "/styles.scss",
        "/index.html.tera",
        "/package.json",
        "/page.html.tera",
        "/templates/page.html.tera",
    ] {
        assert_eq!(get(path).await.status, StatusCode::NOT_FOUND, "{path}");
    }
}
