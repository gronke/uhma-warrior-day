//! Access control through zutritt.
//!
//! Members log in with passwords. Organizers invite them, which issues a one-time temporary
//! password and opens the set-password action; the open action locks the account to no
//! permissions until the member has set a password of their own. Members read the events, and
//! organizers also invite.

use std::num::NonZeroUsize;
use std::sync::Arc;
use std::time::Duration;

use async_trait::async_trait;
use axum::extract::Request;
use axum::http::StatusCode;
use axum::response::{Html, IntoResponse, Response};
use axum::routing::{get, post};
use axum::{Extension, Json, Router};
use sea_orm::{
    ActiveModelTrait, ColumnTrait, DatabaseConnection, EntityTrait, QueryFilter, QueryOrder, Set,
    SqlErr,
};
use sea_orm_migration::MigratorTrait;
use serde::Deserialize;
use tower::ServiceExt;
use zutritt::axum::management::{ActionDescriptor, MandatoryActionCatalog};
use zutritt::axum::{
    Assembly, AuthProvider, ClientIp, CsrfPolicy, CsrfToken, Posture, PostureKind, RateLimit,
    RequestLog, SealedAssembly, request_log,
};
use zutritt::core::{AuthContext, PermissionSet, well_known};
use zutritt::session::sea_orm_store::{SeaOrmSessionStore, SessionMigrator};
use zutritt::session::{
    BoxError, IdentitySource, SeaOrmMandatoryActionStore, SessionManager, SessionPolicy,
    UsernamePolicy,
};
use zutritt_provider_password::sea_orm_store::CredentialsMigrator;
use zutritt_provider_password::{
    CredentialStore, PasswordPolicy, PasswordProvider, PasswordProviderConfig, SET_PASSWORD_ACTION,
    SeaOrmCredentialStore, StoredCredential, derive_client_hash, hash_for_storage,
    set_password_satisfied,
};

use crate::entity::{event, member};

/// The password provider's id: its mount below `/auth/local` and its element tags.
pub const PROVIDER: &str = "local";
/// Where the provider's protected routes live: password changes, invites, mandatory actions.
pub const PROVIDER_MOUNT: &str = "/api/local";
/// The salt prefix of the client-side password hashes; changing it invalidates every password.
pub const SALT_PREFIX: &str = "uhma-warrior-day:";
/// What members may do: read the events.
const MEMBER: &str = "uhma:#read";
/// What organizers may do beyond that.
const ORGANIZER: &str = well_known::ADMIN;
/// One username policy for every ingress: `Alice` and `alice` are one member.
const USERNAMES: UsernamePolicy = UsernamePolicy::FoldAsciiCase;

/// zutritt's session manager and the password provider's credential store, on the app's
/// database.
pub struct Access {
    manager: Arc<SessionManager>,
    credentials: Arc<SeaOrmCredentialStore>,
    db: DatabaseConnection,
}

impl Access {
    /// Opens zutritt's stores on the app's database and applies their migrations, which zutritt
    /// records in a table of its own. A server keeps the manager's maintenance running; a command
    /// and a test do not.
    pub async fn open(db: DatabaseConnection, maintained: bool) -> Result<Self, BoxError> {
        SessionMigrator::up(&db, None).await?;
        CredentialsMigrator::up(&db, None).await?;
        let builder = SessionManager::with_mandatory_actions(
            SeaOrmSessionStore::new(db.clone()),
            MembersDirectory { db: db.clone() },
            Arc::new(SeaOrmMandatoryActionStore::new(db.clone())),
            SessionPolicy::default(),
        )?
        .username_policy(USERNAMES);
        let manager = if maintained {
            builder.maintained()
        } else {
            builder.without_maintenance()
        };
        Ok(Self {
            manager,
            credentials: Arc::new(SeaOrmCredentialStore::new(db.clone())),
            db,
        })
    }

    /// Creates or updates an approved member and invites them as the invite route does: the open
    /// set-password action first, then the temporary credential, whose password it answers once.
    /// zutritt #417 tracks a Rust entry point for this.
    pub async fn invite(
        &self,
        username: &str,
        display_name: &str,
        organizer: bool,
    ) -> Result<String, BoxError> {
        let username = USERNAMES.canonical(username)?;
        let role = if organizer {
            member::Role::Organizer
        } else {
            member::Role::Member
        };
        match member::Entity::find()
            .filter(member::Column::Username.eq(username.as_str()))
            .one(&self.db)
            .await?
        {
            Some(existing) => {
                let mut existing: member::ActiveModel = existing.into();
                existing.display_name = Set(display_name.to_owned());
                existing.role = Set(role);
                existing.status = Set(member::Status::Approved);
                existing.update(&self.db).await?;
            }
            None => {
                member::ActiveModel {
                    username: Set(username.clone()),
                    display_name: Set(display_name.to_owned()),
                    role: Set(role),
                    status: Set(member::Status::Approved),
                    ..Default::default()
                }
                .insert(&self.db)
                .await?;
            }
        }
        let temporary = PasswordPolicy::default().generate()?;
        let password_hash = hash_for_storage(&derive_client_hash(
            temporary.as_bytes(),
            &username,
            SALT_PREFIX,
        ))?;
        self.manager
            .create_mandatory_action(&username, SET_PASSWORD_ACTION)
            .await?;
        let credential = StoredCredential {
            password_hash,
            temporary: true,
        };
        if !self.credentials.create(&username, &credential).await? {
            return Err(format!("{username} has a password already").into());
        }
        Ok(temporary)
    }

    /// The posture of the app: every route names whether it is public, needs a session, or
    /// needs a grant; the built frontend, landing page included, is the public fallback.
    fn posture(
        &self,
        provider: &PasswordProvider<SeaOrmCredentialStore>,
    ) -> Result<Posture, BoxError> {
        let provider_routes = provider
            .protected_routes()
            .ok_or("the password provider has no protected routes")?;
        Ok(Posture::new()
            .public("/healthz", get(healthz))
            .authenticated_unverified("/api/me", get(me))
            .authenticated_unverified("/welcome", get(welcome))
            .guarded("/events", get(events), MEMBER)
            .guarded("/admin", get(admin), ORGANIZER)
            .guarded("/admin/members", post(create_member), ORGANIZER)
            .fragment(provider_routes)
            .fallback(frontend))
    }

    /// The sealed assembly, with the login surface below `/auth`, and the posture it protects.
    fn parts(&self, csrf_secret: &[u8]) -> Result<(SealedAssembly, Posture), BoxError> {
        let provider = self.provider();
        let posture = self.posture(&provider)?;
        let providers: Vec<(String, Arc<dyn AuthProvider>)> =
            vec![(PROVIDER.to_owned(), Arc::new(provider))];
        let assembly = Assembly::new(self.manager.clone(), providers)
            .login_rate_limit(RateLimit::per_ip().allow(15).per(Duration::from_secs(60)))
            .api_rate_limit(
                RateLimit::per_user()
                    .allow(600)
                    .per(Duration::from_secs(60)),
            )
            .csrf(CsrfPolicy::try_new(csrf_secret)?)
            .without_session_observer()
            .seal();
        Ok((assembly, posture))
    }

    /// The paths anyone reaches without a session, as zutritt's posture records them.
    pub fn public_routes(&self) -> Result<Vec<String>, BoxError> {
        // The secret keys CSRF tokens only; it does not shape the posture.
        let (assembly, posture) = self.parts(b"the posture map keys no csrf token")?;
        Ok(assembly
            .posture_map(&posture)
            .entries()
            .iter()
            .filter(|entry| {
                matches!(
                    entry.posture,
                    PostureKind::Public
                        | PostureKind::PublicSubtree { .. }
                        | PostureKind::PublicStatic
                )
            })
            .map(|entry| entry.path.clone())
            .collect())
    }

    /// The application behind zutritt: the login and logout surface below `/auth`, the posture,
    /// and the request log, which takes the client's address from the one `X-Forwarded-For`
    /// entry Traefik appends.
    pub fn router(&self, csrf_secret: &[u8]) -> Result<Router, BoxError> {
        let (assembly, posture) = self.parts(csrf_secret)?;
        let pages = Pages {
            db: self.db.clone(),
            manager: self.manager.clone(),
            credentials: self.credentials.clone(),
        };
        let app = assembly.compose(&posture)?.layer(Extension(pages));
        let proxies = NonZeroUsize::new(1).expect("one is not zero");
        Ok(request_log(
            app,
            RequestLog::new(ClientIp::forwarded_for(proxies)),
        ))
    }

    fn provider(&self) -> PasswordProvider<SeaOrmCredentialStore> {
        PasswordProvider::new(
            PasswordProviderConfig::new(PROVIDER, "Password", SALT_PREFIX, PROVIDER_MOUNT),
            self.manager.clone(),
            self.credentials.clone(),
            Arc::new(Catalog {
                credentials: self.credentials.clone(),
            }),
        )
    }
}

/// Members as zutritt sees them: disabled members cannot log in, approved members read, and
/// approved organizers also administer.
#[derive(Clone)]
struct MembersDirectory {
    db: DatabaseConnection,
}

impl MembersDirectory {
    async fn find(&self, username: &str) -> Result<Option<member::Model>, BoxError> {
        Ok(member::Entity::find()
            .filter(member::Column::Username.eq(username))
            .one(&self.db)
            .await?)
    }
}

#[async_trait]
impl IdentitySource for MembersDirectory {
    async fn is_enabled(&self, username: &str) -> Result<bool, BoxError> {
        Ok(self
            .find(username)
            .await?
            .is_some_and(|member| member.status != member::Status::Disabled))
    }

    async fn load_permissions(&self, username: &str) -> Result<PermissionSet, BoxError> {
        let grants: &[&str] = match self.find(username).await?.map(|m| (m.role, m.status)) {
            Some((member::Role::Organizer, member::Status::Approved)) => {
                &[well_known::SELF_MANAGEMENT, MEMBER, ORGANIZER]
            }
            Some((member::Role::Member, member::Status::Approved)) => {
                &[well_known::SELF_MANAGEMENT, MEMBER]
            }
            _ => &[],
        };
        Ok(PermissionSet::from_strings(grants))
    }
}

/// The mandatory actions this deployment knows: setting one's own password after an invite.
struct Catalog {
    credentials: Arc<SeaOrmCredentialStore>,
}

#[async_trait]
impl MandatoryActionCatalog for Catalog {
    fn describe(&self, action_type: &str) -> Option<ActionDescriptor> {
        (action_type == SET_PASSWORD_ACTION).then(|| ActionDescriptor {
            label: "Set your password".into(),
            frontend_module: "/auth/local/set-password-view.js".into(),
        })
    }

    async fn verify_complete(&self, _action_type: &str, username: &str) -> Result<bool, BoxError> {
        set_password_satisfied(&*self.credentials, username).await
    }
}

/// What the page handlers share.
#[derive(Clone)]
struct Pages {
    db: DatabaseConnection,
    manager: Arc<SessionManager>,
    credentials: Arc<SeaOrmCredentialStore>,
}

impl Pages {
    async fn member(&self, username: &str) -> Result<Option<member::Model>, StatusCode> {
        member::Entity::find()
            .filter(member::Column::Username.eq(username))
            .one(&self.db)
            .await
            .map_err(|_| StatusCode::INTERNAL_SERVER_ERROR)
    }
}

/// Liveness probe for deployments and monitoring: `ok` while the database answers.
async fn healthz(Extension(pages): Extension<Pages>) -> Result<&'static str, StatusCode> {
    match pages.db.ping().await {
        Ok(()) => Ok("ok"),
        Err(error) => {
            eprintln!("healthz: the database does not answer: {error}");
            Err(StatusCode::SERVICE_UNAVAILABLE)
        }
    }
}

/// Whom the session belongs to, for the landing page, which shows the login view to visitors
/// only: the username and the member's name.
async fn me(
    Extension(ctx): Extension<AuthContext>,
    Extension(pages): Extension<Pages>,
) -> Result<Json<serde_json::Value>, StatusCode> {
    let username = ctx.username();
    let name = pages
        .member(username)
        .await?
        .map_or_else(|| username.to_owned(), |member| member.display_name);
    Ok(Json(
        serde_json::json!({ "username": username, "name": name }),
    ))
}

/// The page after a login: the set-password view while the invite is open, the member's
/// links afterwards.
async fn welcome(
    Extension(ctx): Extension<AuthContext>,
    Extension(pages): Extension<Pages>,
) -> Result<Html<String>, StatusCode> {
    let username = ctx.username();
    let member = pages.member(username).await?;
    let (display_name, organizer) = member.map_or((username.to_owned(), false), |member| {
        (member.display_name, member.role == member::Role::Organizer)
    });
    if ctx.has_pending_actions() {
        let pending = pages
            .manager
            .pending_mandatory_actions(username)
            .await
            .map_err(|_| StatusCode::INTERNAL_SERVER_ERROR)?;
        if let Some(action) = pending
            .iter()
            .find(|action| action.action_type == SET_PASSWORD_ACTION)
        {
            // The view explains itself; the username lets password managers save the login.
            return Ok(page(
                "Set your password",
                &format!(
                    "<h1>Welcome, {name}</h1>\n\
                     <sys-auth-local-set-password data-username=\"{username}\" \
                     data-action-id=\"{id}\"></sys-auth-local-set-password>",
                    name = escape(&display_name),
                    username = escape(username),
                    id = action.id,
                ),
                &["/auth/local/set-password-view.js"],
            ));
        }
    }
    let admin = if organizer {
        "<li><a href=\"/admin\">Invite members</a></li>\n"
    } else {
        ""
    };
    Ok(page(
        "Welcome",
        &format!(
            "<h1>Welcome, {name}</h1>\n\
             <p>You are logged in as <code>{username}</code>.</p>\n\
             <ul>\n<li><a href=\"/events\">Events</a></li>\n{admin}</ul>\n\
             <uhma-logout></uhma-logout>",
            name = escape(&display_name),
            username = escape(username),
        ),
        &[],
    ))
}

async fn events(Extension(pages): Extension<Pages>) -> Result<Html<String>, StatusCode> {
    let rows = event::Entity::find()
        .order_by_desc(event::Column::StartsOn)
        .order_by_asc(event::Column::Name)
        .all(&pages.db)
        .await
        .map_err(|_| StatusCode::INTERNAL_SERVER_ERROR)?;
    let items: String = rows
        .iter()
        .map(|event| {
            format!(
                "<li>{name} <small>{slug}{day}</small></li>\n",
                name = escape(&event.name),
                slug = escape(&event.slug),
                day = event
                    .starts_on
                    .as_deref()
                    .map(|day| format!(", {}", escape(day)))
                    .unwrap_or_default(),
            )
        })
        .collect();
    let list = if items.is_empty() {
        "<p>No events yet.</p>".to_owned()
    } else {
        format!("<ul>\n{items}</ul>")
    };
    Ok(page(
        "Events",
        &format!("<h1>Events</h1>\n{list}\n<p><a href=\"/welcome\">Back</a></p>"),
        &[],
    ))
}

/// The organizers' page: the invite form and the members with their roles and logins, where
/// `invited` means the temporary password still waits for its one login.
async fn admin(
    Extension(pages): Extension<Pages>,
    CsrfToken(token): CsrfToken,
) -> Result<Html<String>, StatusCode> {
    let members = member::Entity::find()
        .order_by_asc(member::Column::DisplayName)
        .all(&pages.db)
        .await
        .map_err(|_| StatusCode::INTERNAL_SERVER_ERROR)?;
    let mut rows = String::new();
    for member in &members {
        let role = match member.role {
            member::Role::Member => "member",
            member::Role::Organizer => "organizer",
        };
        let status = match member.status {
            member::Status::Pending => "pending",
            member::Status::Approved => "approved",
            member::Status::Disabled => "disabled",
        };
        let login = match pages.credentials.get(&member.username).await {
            Ok(Some(credential)) if credential.temporary => "invited",
            Ok(Some(_)) => "active",
            Ok(None) => "none",
            Err(_) => return Err(StatusCode::INTERNAL_SERVER_ERROR),
        };
        rows.push_str(&format!(
            "<tr><td>{}</td><td><code>{}</code></td><td>{role}</td><td>{status}</td><td>{login}</td></tr>\n",
            escape(&member.display_name),
            escape(&member.username),
        ));
    }
    Ok(page(
        "Invite members",
        &format!(
            "<h1>Invite members</h1>\n\
             <uhma-invite csrf-token=\"{token}\"></uhma-invite>\n\
             <h2>Members</h2>\n\
             <div class=\"scroll\"><table id=\"members\">\n\
             <tr><th>Name</th><th>Username</th><th>Role</th><th>Status</th><th>Login</th></tr>\n\
             {rows}</table></div>\n\
             <p><a href=\"/welcome\">Back</a></p>",
            token = escape(token.as_deref().unwrap_or_default()),
        ),
        &[],
    ))
}

#[derive(Deserialize)]
struct NewMember {
    username: String,
    display_name: String,
    #[serde(default)]
    organizer: bool,
}

/// Creates an approved member for an invite; the invite itself is the password provider's route.
async fn create_member(Extension(pages): Extension<Pages>, Json(new): Json<NewMember>) -> Response {
    let Ok(username) = USERNAMES.canonical(&new.username) else {
        return (StatusCode::BAD_REQUEST, "invalid username").into_response();
    };
    let display_name = new.display_name.trim();
    if display_name.is_empty() {
        return (StatusCode::BAD_REQUEST, "the name must not be empty").into_response();
    }
    let inserted = member::ActiveModel {
        username: Set(username.clone()),
        display_name: Set(display_name.to_owned()),
        role: Set(if new.organizer {
            member::Role::Organizer
        } else {
            member::Role::Member
        }),
        status: Set(member::Status::Approved),
        ..Default::default()
    }
    .insert(&pages.db)
    .await;
    match inserted {
        Ok(_) => (
            StatusCode::CREATED,
            Json(serde_json::json!({ "username": username })),
        )
            .into_response(),
        Err(error) if matches!(error.sql_err(), Some(SqlErr::UniqueConstraintViolation(_))) => {
            (StatusCode::CONFLICT, "the username is taken").into_response()
        }
        Err(_) => StatusCode::INTERNAL_SERVER_ERROR.into_response(),
    }
}

/// The built frontend (landing page, scripts, styles, images, vendored modules) for every path
/// no entry serves.
async fn frontend(request: Request) -> Response {
    match crate::frontend().oneshot(request).await {
        Ok(response) => response,
        Err(never) => match never {},
    }
}

/// A page of the server-rendered app: the shared styles, the import map and the app's module,
/// plus the zutritt views it embeds, framed by the logo, which leads home, and the sponsor.
fn page(title: &str, body: &str, modules: &[&str]) -> Html<String> {
    let scripts: String = modules
        .iter()
        .map(|module| format!("<script type=\"module\" src=\"{module}\"></script>\n"))
        .collect();
    Html(format!(
        "<!doctype html>\n<html lang=\"en\">\n<head>\n<meta charset=\"utf-8\">\n\
         <meta name=\"viewport\" content=\"width=device-width, initial-scale=1\">\n\
         <title>{title}</title>\n<link rel=\"icon\" href=\"/favicon.ico\" sizes=\"48x48\">\n\
         <link rel=\"stylesheet\" href=\"/styles.css\">\n{importmap}\n\
         <script type=\"module\" src=\"/app.js\"></script>\n{scripts}</head>\n<body>\n\
         <header class=\"masthead compact\"><a href=\"/\"><img class=\"logo\" \
         src=\"/images/warrior-day.png\" width=\"1200\" height=\"130\" alt=\"Warrior Day\"></a>\
         </header>\n\
         <main class=\"page\">\n{body}\n</main>\n\
         <footer class=\"sponsor\"><span>Sponsored by</span><img src=\"/images/uhma.png\" \
         width=\"480\" height=\"114\" alt=\"UHMA\"></footer>\n</body>\n</html>\n",
        title = escape(title),
        importmap = crate::importmap_tag(),
    ))
}

/// Escapes text for HTML content and quoted attributes.
fn escape(text: &str) -> String {
    let mut escaped = String::with_capacity(text.len());
    for c in text.chars() {
        match c {
            '&' => escaped.push_str("&amp;"),
            '<' => escaped.push_str("&lt;"),
            '>' => escaped.push_str("&gt;"),
            '"' => escaped.push_str("&quot;"),
            '\'' => escaped.push_str("&#39;"),
            c => escaped.push(c),
        }
    }
    escaped
}
