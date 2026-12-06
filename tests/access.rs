//! The access layer end to end over HTTP, as the browser views drive it: invites, the temporary
//! login, the set-password lockdown, and what members and organizers may reach, on a database in
//! memory and with invented accounts.

use axum::Router;
use axum::body::Body;
use axum::http::{Request, StatusCode, header};
use base64::Engine;
use http_body_util::BodyExt;
use serde_json::{Value, json};
use tower::ServiceExt;
use uhma::access::{Access, SALT_PREFIX};
use zutritt_provider_password::{ALGORITHM, ITERATIONS, derive_client_hash};

/// A CSRF secret for tests, long enough for zutritt's policy.
const SECRET: &[u8] = b"a csrf secret for the tests, 32+ bytes long";

struct App {
    access: Access,
    router: Router,
}

struct Reply {
    status: StatusCode,
    body: String,
    /// The session id a `__Host-SID` cookie of the answer sets.
    session: Option<String>,
}

async fn app() -> App {
    let db = uhma::db::open_in_memory().await.unwrap();
    let access = Access::open(db, false).await.unwrap();
    let router = access.router(SECRET).unwrap();
    App { access, router }
}

impl App {
    async fn send(
        &self,
        method: &str,
        path: &str,
        session: Option<&str>,
        csrf: Option<&str>,
        body: Option<Value>,
    ) -> Reply {
        // The client's address as Traefik forwards it, which the per-IP limits key on.
        let mut request = Request::builder()
            .method(method)
            .uri(path)
            .header("x-forwarded-for", "192.0.2.1");
        if let Some(session) = session {
            request = request.header(header::COOKIE, format!("__Host-SID={session}"));
        }
        if let Some(token) = csrf {
            request = request.header("x-csrf-token", token);
        }
        let request = match body {
            Some(json) => request
                .header(header::CONTENT_TYPE, "application/json")
                .body(Body::from(json.to_string())),
            None => request.body(Body::empty()),
        }
        .unwrap();
        let response = self.router.clone().oneshot(request).await.unwrap();
        let status = response.status();
        let session = response
            .headers()
            .get_all(header::SET_COOKIE)
            .iter()
            .filter_map(|value| value.to_str().ok())
            .filter_map(|cookie| cookie.strip_prefix("__Host-SID="))
            .map(|rest| rest.split(';').next().unwrap_or_default().to_owned())
            .find(|session| !session.is_empty());
        let bytes = response.into_body().collect().await.unwrap().to_bytes();
        Reply {
            status,
            body: String::from_utf8_lossy(&bytes).into_owned(),
            session,
        }
    }

    async fn get(&self, path: &str, session: Option<&str>) -> Reply {
        self.send("GET", path, session, None, None).await
    }

    /// Logs in through the password provider and answers the session id.
    async fn login(&self, username: &str, password: &str) -> Reply {
        let mut body = envelope(username, password);
        body["username"] = json!(username);
        self.send("POST", "/auth/local/login", None, None, Some(body))
            .await
    }

    async fn csrf_token(&self, session: &str) -> String {
        let reply = self
            .get("/api/local/mandatory-actions/csrf-token", Some(session))
            .await;
        assert_eq!(reply.status, StatusCode::OK, "{}", reply.body);
        let body: Value = serde_json::from_str(&reply.body).unwrap();
        body["csrf_token"].as_str().unwrap().to_owned()
    }

    /// Finishes an invite as the set-password view does: the temporary login, the own password,
    /// and the completed action; answers the session it ends with.
    async fn onboard(&self, username: &str, temporary: &str, password: &str) -> String {
        let session = self.login(username, temporary).await.session.unwrap();
        let welcome = self.get("/welcome", Some(&session)).await;
        assert_eq!(welcome.status, StatusCode::OK, "{}", welcome.body);
        let action = welcome
            .body
            .split("data-action-id=\"")
            .nth(1)
            .and_then(|rest| rest.split('"').next())
            .expect("the welcome page names the open action")
            .to_owned();

        let mut change = envelope(username, password);
        change["current"] = envelope(username, temporary);
        let token = self.csrf_token(&session).await;
        let changed = self
            .send(
                "PUT",
                &format!("/api/local/password/{username}"),
                Some(&session),
                Some(&token),
                Some(change),
            )
            .await;
        assert_eq!(changed.status, StatusCode::NO_CONTENT, "{}", changed.body);
        let session = changed.session.expect("the change signs in again");

        let token = self.csrf_token(&session).await;
        let completed = self
            .send(
                "POST",
                &format!("/api/local/mandatory-actions/{action}/complete"),
                Some(&session),
                Some(&token),
                None,
            )
            .await;
        assert_eq!(
            completed.status,
            StatusCode::NO_CONTENT,
            "{}",
            completed.body
        );
        session
    }
}

/// The wire envelope of a password, as zutritt's views derive it in the browser.
fn envelope(username: &str, password: &str) -> Value {
    let hash = derive_client_hash(password.as_bytes(), username, SALT_PREFIX);
    json!({
        "hash": base64::engine::general_purpose::STANDARD.encode(hash),
        "algorithm": ALGORITHM,
        "iterations": ITERATIONS,
    })
}

#[tokio::test]
async fn only_the_landing_page_health_and_login_surface_are_public() {
    let app = app().await;
    let mut public = app.access.public_routes().unwrap();
    public.sort();
    assert_eq!(
        public,
        [
            "/",
            "/auth/local",
            "/auth/logout",
            "/auth/modules.json",
            "/auth/providers.json",
            "/healthz",
        ]
    );
}

#[tokio::test]
async fn pages_behind_the_login_refuse_requests_without_a_session() {
    let app = app().await;
    for path in ["/api/me", "/welcome", "/events", "/admin"] {
        let reply = app.get(path, None).await;
        assert_eq!(reply.status, StatusCode::FORBIDDEN, "{path}");
        assert!(
            reply.body.contains("not-authenticated"),
            "{path}: {}",
            reply.body
        );
    }
}

#[tokio::test]
async fn the_landing_page_shows_visitors_the_login_view() {
    let app = app().await;
    let landing = app.get("/", None).await;
    assert_eq!(landing.status, StatusCode::OK);
    assert!(landing.body.contains(r#"src="/auth/local/login-view.js""#));
    let view = app.get("/auth/local/login-view.js", None).await;
    assert_eq!(view.status, StatusCode::TEMPORARY_REDIRECT);
    // The members' area renders the view where `/api/me` refuses, as it does without a session.
    let script = app.get("/app.js", None).await;
    assert!(
        script
            .body
            .contains("<sys-auth-local-login></sys-auth-local-login>")
    );
    assert!(script.body.contains("/api/me"));
}

#[tokio::test]
async fn names_reach_the_pages_escaped() {
    let app = app().await;
    let name = r#"<script>alert("x")</script> & Co"#;
    let temporary = app.access.invite("alice", name, true).await.unwrap();
    let session = app.login("alice", &temporary).await.session.unwrap();
    let locked = app.get("/welcome", Some(&session)).await.body;
    let escaped = "&lt;script&gt;alert(&quot;x&quot;)&lt;&#x2F;script&gt; &amp; Co";
    assert!(locked.contains(escaped), "{locked}");

    let session = app
        .onboard("alice", &temporary, "meadow-sprint-oak-2030")
        .await;
    for path in ["/welcome", "/admin"] {
        let body = app.get(path, Some(&session)).await.body;
        assert!(body.contains(escaped), "{path}: {body}");
        assert!(!body.contains("<script>alert"), "{path}: {body}");
    }
}

#[tokio::test]
async fn an_invited_organizer_is_locked_down_until_choosing_a_password() {
    let app = app().await;
    let temporary = app
        .access
        .invite("Alice", "Alice Example", true)
        .await
        .unwrap();

    let session = app.login("alice", &temporary).await.session.unwrap();
    let events = app.get("/events", Some(&session)).await;
    assert_eq!(events.status, StatusCode::FORBIDDEN);
    assert!(events.body.contains("pending-action"), "{}", events.body);
    let welcome = app.get("/welcome", Some(&session)).await;
    assert!(welcome.body.contains("<h1>Welcome, Alice Example</h1>"));
    assert!(
        welcome
            .body
            .contains(r#"<sys-auth-local-set-password data-username="alice""#)
    );
    assert!(welcome.body.contains(r#"<a href="/"><img class="logo""#));
    let me = app.get("/api/me", Some(&session)).await;
    assert_eq!(me.status, StatusCode::OK, "{}", me.body);
    let me: Value = serde_json::from_str(&me.body).unwrap();
    assert_eq!(
        me,
        json!({ "username": "alice", "name": "Alice Example" }),
        "the landing page knows the session while the invite is open"
    );

    let session = app
        .onboard("alice", &temporary, "meadow-sprint-oak-2030")
        .await;
    for path in ["/welcome", "/events", "/admin"] {
        let reply = app.get(path, Some(&session)).await;
        assert_eq!(reply.status, StatusCode::OK, "{path}: {}", reply.body);
    }
    assert!(
        app.get("/welcome", Some(&session))
            .await
            .body
            .contains("Alice Example")
    );
    assert_eq!(
        app.login("alice", &temporary).await.status,
        StatusCode::UNAUTHORIZED,
        "the temporary password is spent"
    );
    assert_eq!(
        app.login("alice", "meadow-sprint-oak-2030").await.status,
        StatusCode::NO_CONTENT
    );
}

#[tokio::test]
async fn an_organizer_invites_a_member_who_reads_but_does_not_invite() {
    let app = app().await;
    let temporary = app.access.invite("alice", "Alice", true).await.unwrap();
    let organizer = app
        .onboard("alice", &temporary, "meadow-sprint-oak-2030")
        .await;

    // The admin page's form: the member first, then the provider's invite.
    let token = app.csrf_token(&organizer).await;
    let member = json!({ "username": "Bob", "display_name": "Bob Example" });
    let created = app
        .send(
            "POST",
            "/admin/members",
            Some(&organizer),
            Some(&token),
            Some(member),
        )
        .await;
    assert_eq!(created.status, StatusCode::CREATED, "{}", created.body);
    let invited = app
        .send(
            "POST",
            "/api/local/invite/bob",
            Some(&organizer),
            Some(&token),
            None,
        )
        .await;
    assert_eq!(invited.status, StatusCode::CREATED, "{}", invited.body);
    let body: Value = serde_json::from_str(&invited.body).unwrap();
    let temporary = body["temporary_password"].as_str().unwrap().to_owned();
    let refused = app
        .send(
            "POST",
            "/api/local/invite/carol",
            Some(&organizer),
            None,
            None,
        )
        .await;
    assert_eq!(refused.status, StatusCode::FORBIDDEN);
    assert!(refused.body.contains("csrf-required"), "{}", refused.body);
    let bob = "<td>Bob Example</td><td><code>bob</code></td><td>member</td><td>approved</td>";
    let admin = app.get("/admin", Some(&organizer)).await.body;
    assert!(admin.contains(&format!("{bob}<td>invited</td>")), "{admin}");

    let member = app
        .onboard("bob", &temporary, "river-relay-tower-2030")
        .await;
    let admin = app.get("/admin", Some(&organizer)).await.body;
    assert!(admin.contains(&format!("{bob}<td>active</td>")), "{admin}");
    assert_eq!(
        app.get("/events", Some(&member)).await.status,
        StatusCode::OK
    );
    let admin = app.get("/admin", Some(&member)).await;
    assert_eq!(admin.status, StatusCode::FORBIDDEN);
    assert!(admin.body.contains("\"forbidden\""), "{}", admin.body);
    let token = app.csrf_token(&member).await;
    let invite = app
        .send(
            "POST",
            "/api/local/invite/carol",
            Some(&member),
            Some(&token),
            None,
        )
        .await;
    assert_eq!(invite.status, StatusCode::FORBIDDEN, "{}", invite.body);
}
