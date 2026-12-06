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
use serde::{Deserialize, Serialize};
use tera::{Context, Tera};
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
/// The templates of the pages behind the login, embedded in the binary.
const TEMPLATES: [(&str, &str); 5] = [
    (
        "page.html.tera",
        include_str!("../templates/page.html.tera"),
    ),
    (
        "welcome.html.tera",
        include_str!("../templates/welcome.html.tera"),
    ),
    (
        "set-password.html.tera",
        include_str!("../templates/set-password.html.tera"),
    ),
    (
        "events.html.tera",
        include_str!("../templates/events.html.tera"),
    ),
    (
        "admin.html.tera",
        include_str!("../templates/admin.html.tera"),
    ),
];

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
            templates: Arc::new(templates()?),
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

/// The page templates, parsed once, with every value they show escaped as HTML.
fn templates() -> Result<Tera, tera::Error> {
    let mut tera = Tera::default();
    tera.autoescape_on(vec![".html.tera"]);
    tera.add_raw_templates(TEMPLATES)?;
    Ok(tera)
}

/// What the page handlers share.
#[derive(Clone)]
struct Pages {
    db: DatabaseConnection,
    manager: Arc<SessionManager>,
    credentials: Arc<SeaOrmCredentialStore>,
    templates: Arc<Tera>,
}

impl Pages {
    async fn member(&self, username: &str) -> Result<Option<member::Model>, StatusCode> {
        member::Entity::find()
            .filter(member::Column::Username.eq(username))
            .one(&self.db)
            .await
            .map_err(|_| StatusCode::INTERNAL_SERVER_ERROR)
    }

    /// Renders a page template with the embedded frontend's import map added to `context`.
    fn render(&self, template: &str, mut context: Context) -> Result<Html<String>, StatusCode> {
        context.insert("importmap", crate::importmap_tag());
        self.templates
            .render(template, &context)
            .map(Html)
            .map_err(|error| {
                eprintln!("pages: {template} does not render: {error}");
                StatusCode::INTERNAL_SERVER_ERROR
            })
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
            let mut context = Context::new();
            context.insert("name", &display_name);
            context.insert("username", username);
            context.insert("action_id", &action.id);
            return pages.render("set-password.html.tera", context);
        }
    }
    let mut context = Context::new();
    context.insert("name", &display_name);
    context.insert("username", username);
    context.insert("organizer", &organizer);
    pages.render("welcome.html.tera", context)
}

/// An event as the events page lists it.
#[derive(Serialize)]
struct EventItem<'a> {
    name: &'a str,
    slug: &'a str,
    starts_on: Option<&'a str>,
}

async fn events(Extension(pages): Extension<Pages>) -> Result<Html<String>, StatusCode> {
    let rows = event::Entity::find()
        .order_by_desc(event::Column::StartsOn)
        .order_by_asc(event::Column::Name)
        .all(&pages.db)
        .await
        .map_err(|_| StatusCode::INTERNAL_SERVER_ERROR)?;
    let events: Vec<EventItem> = rows
        .iter()
        .map(|event| EventItem {
            name: &event.name,
            slug: &event.slug,
            starts_on: event.starts_on.as_deref(),
        })
        .collect();
    let mut context = Context::new();
    context.insert("events", &events);
    pages.render("events.html.tera", context)
}

/// A member as the organizers' page lists them.
#[derive(Serialize)]
struct MemberRow<'a> {
    name: &'a str,
    username: &'a str,
    role: &'static str,
    status: &'static str,
    login: &'static str,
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
    let mut rows = Vec::with_capacity(members.len());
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
        rows.push(MemberRow {
            name: &member.display_name,
            username: &member.username,
            role,
            status,
            login,
        });
    }
    let mut context = Context::new();
    context.insert("members", &rows);
    context.insert("csrf_token", token.as_deref().unwrap_or_default());
    pages.render("admin.html.tera", context)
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
