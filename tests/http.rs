//! Requests against the router, without binding a socket.

use axum::body::Body;
use axum::http::{Request, StatusCode, header};
use http_body_util::BodyExt;
use tower::ServiceExt;

struct Reply {
    status: StatusCode,
    content_type: String,
    body: String,
}

async fn get(path: &str) -> Reply {
    let response = uhma::app()
        .oneshot(Request::get(path).body(Body::empty()).unwrap())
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
async fn healthz_answers_ok() {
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
    assert!(reply.body.contains("#b45309"));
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
async fn sources_and_manifests_are_not_served() {
    for path in [
        "/app.ts",
        "/styles.scss",
        "/index.html.tera",
        "/package.json",
    ] {
        assert_eq!(get(path).await.status, StatusCode::NOT_FOUND, "{path}");
    }
}
