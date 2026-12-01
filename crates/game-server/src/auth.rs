//! `/api/v1/auth/*`: accounts, guest sessions, refresh-cookie rotation and the
//! WebSocket ticket check.
//!
//! The browser holds two credentials:
//! - a refresh token in an `HttpOnly; SameSite=Strict; Path=/api/v1/auth`
//!   cookie (30 days, rotated on every use, stored hashed);
//! - a short-lived session ticket (10 min) in memory, sent once in the
//!   WebSocket `hello`.

use std::net::{IpAddr, SocketAddr};
use std::sync::Arc;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use axum::extract::{ConnectInfo, State};
use axum::http::{header, HeaderMap, HeaderValue, StatusCode};
use axum::response::{IntoResponse, Response};
use axum::Json;
use game_auth::{
    dummy_verify, hash_password, new_refresh_token, refresh_hash, validate_password, validate_username,
    verify_password, Claims, RateLimiter, TicketKey, TICKET_TTL_MS,
};
use game_core::{Identity, Profile};
use game_network::Authenticator;
use game_protocol::VehicleModel;
use game_protocol::{AuthError, Credentials, Session, UserInfo};
use game_storage::{Refresh, Store, StoreError};
use tokio::sync::Semaphore;

use crate::AppState;

pub const REFRESH_COOKIE: &str = "hd_refresh";
pub const REFRESH_TTL: Duration = Duration::from_secs(30 * 24 * 3600);
const COOKIE_PATH: &str = "/api/v1/auth";

pub struct AuthService {
    store: Option<Store>,
    key: TicketKey,
    guests: bool,
    cookie_secure: bool,
    trust_proxy: bool,
    /// Argon2id uses 19 MiB per hash: cap concurrent hashes.
    hashing: Semaphore,
    login_ip: RateLimiter,
    login_user: RateLimiter,
    register_ip: RateLimiter,
    guest_ip: RateLimiter,
    refresh_ip: RateLimiter,
}

pub struct AuthOptions {
    pub store: Option<Store>,
    pub key: TicketKey,
    pub guests: bool,
    pub cookie_secure: bool,
    pub trust_proxy: bool,
}

fn now_ms() -> u64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_millis() as u64).unwrap_or(0)
}

type Reply = Result<Response, (StatusCode, Json<AuthError>)>;

fn fail(status: StatusCode, code: &str, message: impl Into<String>) -> (StatusCode, Json<AuthError>) {
    (status, Json(AuthError { code: code.into(), message: message.into() }))
}

fn internal(e: impl std::fmt::Display) -> (StatusCode, Json<AuthError>) {
    tracing::error!("auth backend error: {e}");
    fail(StatusCode::SERVICE_UNAVAILABLE, "unavailable", "authentication is temporarily unavailable")
}

impl AuthService {
    pub fn new(o: AuthOptions) -> Self {
        let cpus = std::thread::available_parallelism().map_or(2, |n| n.get());
        Self {
            store: o.store,
            key: o.key,
            guests: o.guests,
            cookie_secure: o.cookie_secure,
            trust_proxy: o.trust_proxy,
            hashing: Semaphore::new(cpus.clamp(1, 8)),
            login_ip: RateLimiter::new(20, 20),
            login_user: RateLimiter::new(5, 5),
            register_ip: RateLimiter::new(5, 5),
            guest_ip: RateLimiter::new(120, 120),
            refresh_ip: RateLimiter::new(60, 60),
        }
    }

    pub fn accounts(&self) -> bool {
        self.store.is_some()
    }

    pub fn guests(&self) -> bool {
        self.guests
    }

    pub fn store(&self) -> Option<&Store> {
        self.store.as_ref()
    }

    /// The WebSocket `hello` check: a valid, unexpired ticket is required.
    /// Accounts get their stored mission totals.
    pub fn authenticator(self: &Arc<Self>) -> Authenticator {
        let this = self.clone();
        Arc::new(move |ticket: Option<String>| {
            let this = this.clone();
            Box::pin(async move {
                let ticket = ticket.ok_or("a session ticket is required")?;
                let claims = this.key.verify(&ticket, now_ms()).map_err(|e| e.to_string())?;
                if claims.guest && !this.guests {
                    return Err("guest play is disabled".to_string());
                }
                let (mut done, mut earned) = (0, 0);
                let mut profile = Profile::guest();
                if let (false, Some(store), Ok(id)) = (claims.guest, this.store(), claims.sub.parse::<uuid::Uuid>()) {
                    match store.mission_totals(id).await {
                        Ok(t) => (done, earned) = t,
                        Err(e) => tracing::warn!("mission totals unavailable: {e}"),
                    }
                    // Without the character the economy could not be saved: refuse.
                    let c = store.load_or_create_character(id, game_economy::STARTING_GRANT).await.map_err(|e| {
                        tracing::error!(user = %id, "character load failed: {e}");
                        "your character could not be loaded; try again shortly".to_string()
                    })?;
                    profile = profile_of(&c);
                }
                Ok(Identity {
                    key: claims.sub,
                    name: claims.name,
                    guest: claims.guest,
                    missions_completed: done,
                    missions_earned: earned,
                    profile,
                })
            })
        })
    }

    fn session(&self, sub: &str, name: &str, guest: bool) -> Session {
        let (ticket, claims) = self.key.issue(sub, name, guest, now_ms());
        Session {
            user: user_info(&claims),
            ticket,
            ticket_expires_in_ms: u32::try_from(TICKET_TTL_MS).unwrap_or(u32::MAX),
        }
    }

    fn cookie(&self, token: &str, max_age: Duration) -> HeaderValue {
        let secure = if self.cookie_secure { "; Secure" } else { "" };
        let v = format!(
            "{REFRESH_COOKIE}={token}; HttpOnly; SameSite=Strict; Path={COOKIE_PATH}; Max-Age={}{secure}",
            max_age.as_secs()
        );
        HeaderValue::from_str(&v).expect("cookie is ASCII")
    }

    fn client_ip(&self, peer: SocketAddr, headers: &HeaderMap) -> IpAddr {
        if self.trust_proxy {
            // The proxy appends the address it saw: take the right-most entry.
            let forwarded = headers
                .get("x-forwarded-for")
                .and_then(|v| v.to_str().ok())
                .and_then(|v| v.rsplit(',').next())
                .and_then(|ip| ip.trim().parse().ok());
            if let Some(ip) = forwarded {
                return ip;
            }
        }
        peer.ip()
    }

    async fn hash(&self, password: String) -> Result<String, (StatusCode, Json<AuthError>)> {
        let _permit = self.hashing.acquire().await.map_err(internal)?;
        tokio::task::spawn_blocking(move || hash_password(&password)).await.map_err(internal)
    }

    async fn verify(&self, hash: Option<String>, password: String) -> Result<bool, (StatusCode, Json<AuthError>)> {
        let _permit = self.hashing.acquire().await.map_err(internal)?;
        tokio::task::spawn_blocking(move || match hash {
            Some(h) => verify_password(&h, &password),
            None => {
                dummy_verify(&password);
                false
            }
        })
        .await
        .map_err(internal)
    }

    /// Start a refresh family and build the session response.
    async fn signed_in(&self, store: &Store, id: uuid::Uuid, name: &str, status: StatusCode) -> Reply {
        let (token, hash) = new_refresh_token();
        store.insert_refresh(id, &hash, REFRESH_TTL).await.map_err(internal)?;
        let mut res = (status, Json(self.session(&id.to_string(), name, false))).into_response();
        res.headers_mut().insert(header::SET_COOKIE, self.cookie(&token, REFRESH_TTL));
        Ok(res)
    }
}

/// The in-game profile of a stored character.
fn profile_of(c: &game_storage::CharacterRow) -> Profile {
    let model = |m: &str| match m {
        "car" => Some(VehicleModel::Car),
        "cng" => Some(VehicleModel::Cng),
        "bus" => Some(VehicleModel::Bus),
        _ => None,
    };
    Profile {
        character: Some(c.id.to_string()),
        balance: c.balance,
        inventory: c.inventory.clone(),
        outfit: game_protocol::Outfit { shirt: c.shirt.clone(), trousers: c.trousers.clone() },
        stamina: c.state.map_or(game_protocol::STAMINA_MAX, |s| s.2),
        vehicles: c
            .vehicles
            .iter()
            .filter_map(|(id, m, colour)| Some((id.simple().to_string(), model(m)?, *colour)))
            .collect(),
        resume: c.state.map(|(p, facing, _)| (game_protocol::Vec3::new(p[0], p[1], p[2]), facing)),
    }
}

fn user_info(c: &Claims) -> UserInfo {
    UserInfo { id: c.sub.clone(), username: c.name.clone(), guest: c.guest }
}

fn refresh_cookie(headers: &HeaderMap) -> Option<String> {
    headers
        .get_all(header::COOKIE)
        .iter()
        .filter_map(|v| v.to_str().ok())
        .flat_map(|v| v.split(';'))
        .filter_map(|kv| kv.trim().split_once('='))
        .find(|(k, _)| *k == REFRESH_COOKIE)
        .map(|(_, v)| v.to_string())
        .filter(|v| !v.is_empty() && v.len() <= 128)
}

/// Browsers send `Origin` on every POST; refuse other sites' pages. (The
/// refresh cookie is also `SameSite=Strict`.)
fn check_origin(s: &AppState, headers: &HeaderMap) -> Result<(), (StatusCode, Json<AuthError>)> {
    match headers.get(header::ORIGIN) {
        Some(o) if !o.to_str().is_ok_and(|o| s.allowed_origins.iter().any(|a| a == o)) => {
            Err(fail(StatusCode::FORBIDDEN, "origin_not_allowed", "origin not allowed"))
        }
        _ => Ok(()),
    }
}

fn limited() -> (StatusCode, Json<AuthError>) {
    fail(StatusCode::TOO_MANY_REQUESTS, "rate_limited", "too many attempts; wait a minute and try again")
}

fn accounts(s: &AppState) -> Result<&Store, (StatusCode, Json<AuthError>)> {
    s.auth.store().ok_or_else(|| {
        fail(StatusCode::SERVICE_UNAVAILABLE, "accounts_disabled", "accounts are not enabled on this server")
    })
}

pub async fn register(
    State(s): State<AppState>,
    ConnectInfo(peer): ConnectInfo<SocketAddr>,
    headers: HeaderMap,
    Json(c): Json<Credentials>,
) -> Reply {
    check_origin(&s, &headers)?;
    let store = accounts(&s)?;
    let ip = s.auth.client_ip(peer, &headers);
    if !s.auth.register_ip.check(&ip.to_string(), Instant::now()) {
        return Err(limited());
    }
    validate_username(&c.username).map_err(|m| fail(StatusCode::BAD_REQUEST, "invalid_username", m))?;
    validate_password(&c.password).map_err(|m| fail(StatusCode::BAD_REQUEST, "invalid_password", m))?;
    let hash = s.auth.hash(c.password).await?;
    let user = match store.create_user(&c.username, &hash).await {
        Ok(u) => u,
        Err(StoreError::UsernameTaken) => {
            return Err(fail(StatusCode::CONFLICT, "username_taken", "that username is taken"));
        }
        Err(e) => return Err(internal(e)),
    };
    tracing::info!(user = %user.id, "account registered");
    s.auth.signed_in(store, user.id, &user.username, StatusCode::CREATED).await
}

pub async fn login(
    State(s): State<AppState>,
    ConnectInfo(peer): ConnectInfo<SocketAddr>,
    headers: HeaderMap,
    Json(c): Json<Credentials>,
) -> Reply {
    check_origin(&s, &headers)?;
    let store = accounts(&s)?;
    let ip = s.auth.client_ip(peer, &headers);
    let now = Instant::now();
    if c.username.len() > 64 || c.password.len() > 512 {
        return Err(fail(StatusCode::UNAUTHORIZED, "invalid_credentials", "wrong username or password"));
    }
    if !s.auth.login_ip.check(&ip.to_string(), now) || !s.auth.login_user.check(&c.username.to_lowercase(), now) {
        return Err(limited());
    }
    let account = store.account_by_username(&c.username).await.map_err(internal)?;
    let ok = s.auth.verify(account.as_ref().map(|a| a.password_hash.clone()), c.password).await?;
    let Some(account) = account.filter(|_| ok) else {
        return Err(fail(StatusCode::UNAUTHORIZED, "invalid_credentials", "wrong username or password"));
    };
    store.touch_login(account.user.id).await.map_err(internal)?;
    s.auth.signed_in(store, account.user.id, &account.user.username, StatusCode::OK).await
}

pub async fn refresh(
    State(s): State<AppState>,
    ConnectInfo(peer): ConnectInfo<SocketAddr>,
    headers: HeaderMap,
) -> Reply {
    check_origin(&s, &headers)?;
    let store = accounts(&s)?;
    if !s.auth.refresh_ip.check(&s.auth.client_ip(peer, &headers).to_string(), Instant::now()) {
        return Err(limited());
    }
    let unauthorized = |s: &AppState| {
        let mut res = fail(StatusCode::UNAUTHORIZED, "not_signed_in", "sign in to continue").into_response();
        res.headers_mut().insert(header::SET_COOKIE, s.auth.cookie("", Duration::ZERO));
        Ok(res)
    };
    let Some(old) = refresh_cookie(&headers) else { return unauthorized(&s) };
    let (token, new_hash) = new_refresh_token();
    match store.rotate_refresh(&refresh_hash(&old), &new_hash, REFRESH_TTL).await.map_err(internal)? {
        Refresh::Rotated(user) => {
            let mut res = Json(s.auth.session(&user.id.to_string(), &user.username, false)).into_response();
            res.headers_mut().insert(header::SET_COOKIE, s.auth.cookie(&token, REFRESH_TTL));
            Ok(res)
        }
        Refresh::Invalid | Refresh::Reused => unauthorized(&s),
    }
}

pub async fn logout(State(s): State<AppState>, headers: HeaderMap) -> Reply {
    check_origin(&s, &headers)?;
    if let (Some(store), Some(token)) = (s.auth.store(), refresh_cookie(&headers)) {
        store.revoke_family(&refresh_hash(&token)).await.map_err(internal)?;
    }
    let mut res = StatusCode::NO_CONTENT.into_response();
    res.headers_mut().insert(header::SET_COOKIE, s.auth.cookie("", Duration::ZERO));
    Ok(res)
}

pub async fn guest(State(s): State<AppState>, ConnectInfo(peer): ConnectInfo<SocketAddr>, headers: HeaderMap) -> Reply {
    check_origin(&s, &headers)?;
    if !s.auth.guests {
        return Err(fail(StatusCode::FORBIDDEN, "guests_disabled", "guest play is disabled on this server"));
    }
    if !s.auth.guest_ip.check(&s.auth.client_ip(peer, &headers).to_string(), Instant::now()) {
        return Err(limited());
    }
    let id = uuid::Uuid::new_v4();
    let name = format!("guest-{}", &id.simple().to_string()[..5]);
    Ok(Json(s.auth.session(&format!("guest:{id}"), &name, true)).into_response())
}

/// `Authorization: Bearer <ticket>` → who the ticket belongs to.
pub async fn me(State(s): State<AppState>, headers: HeaderMap) -> Reply {
    let ticket = headers
        .get(header::AUTHORIZATION)
        .and_then(|v| v.to_str().ok())
        .and_then(|v| v.strip_prefix("Bearer "))
        .ok_or_else(|| fail(StatusCode::UNAUTHORIZED, "not_signed_in", "missing bearer ticket"))?;
    let claims = s
        .auth
        .key
        .verify(ticket.trim(), now_ms())
        .map_err(|e| fail(StatusCode::UNAUTHORIZED, "invalid_ticket", e.to_string()))?;
    Ok(Json(user_info(&claims)).into_response())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_refresh_cookie() {
        let mut h = HeaderMap::new();
        h.append(header::COOKIE, HeaderValue::from_static("a=1; hd_refresh=abc_DEF-123; b=2"));
        assert_eq!(refresh_cookie(&h).as_deref(), Some("abc_DEF-123"));
        let mut h = HeaderMap::new();
        h.append(header::COOKIE, HeaderValue::from_static("hd_refresh="));
        assert_eq!(refresh_cookie(&h), None);
    }
}
