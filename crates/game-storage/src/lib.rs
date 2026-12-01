//! PostgreSQL persistence. Queries are runtime-checked (no compile-time
//! database needed); the integration tests exercise every query against a
//! real server.

use std::time::Duration;

use sqlx::postgres::{PgPool, PgPoolOptions};
use sqlx::Row;
use uuid::Uuid;

mod economy;

pub use economy::{Applied, CharacterRow, LedgerOp};
pub use sqlx::migrate::MigrateError;

static MIGRATOR: sqlx::migrate::Migrator = sqlx::migrate!("../../migrations");

#[derive(Debug, thiserror::Error)]
pub enum StoreError {
    #[error("username already taken")]
    UsernameTaken,
    #[error("database error: {0}")]
    Db(#[from] sqlx::Error),
    #[error("migration failed: {0}")]
    Migrate(#[from] MigrateError),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct User {
    pub id: Uuid,
    pub username: String,
}

#[derive(Debug, Clone)]
pub struct Account {
    pub user: User,
    pub password_hash: String,
}

/// Outcome of presenting a refresh token.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Refresh {
    /// Valid: the presented token is now revoked and the successor stored.
    Rotated(User),
    /// Unknown or expired.
    Invalid,
    /// Already revoked: every token of the account has been revoked.
    Reused,
}

/// A token rotated this recently may be presented again (concurrent
/// refreshes from two tabs) and gets a successor instead of tripping reuse
/// detection, as long as its family has not been logged out.
pub const ROTATION_GRACE_SECS: f64 = 10.0;

#[derive(Clone)]
pub struct Store {
    pool: PgPool,
}

impl Store {
    /// Connect and apply pending migrations.
    pub async fn connect(url: &str, max_connections: u32) -> Result<Self, StoreError> {
        let pool = PgPoolOptions::new()
            .max_connections(max_connections)
            .acquire_timeout(Duration::from_secs(5))
            .connect(url)
            .await?;
        MIGRATOR.run(&pool).await?;
        Ok(Self { pool })
    }

    /// The connection pool (tests and maintenance tasks).
    pub fn pool(&self) -> &PgPool {
        &self.pool
    }

    pub async fn ping(&self) -> bool {
        sqlx::query("SELECT 1").execute(&self.pool).await.is_ok()
    }

    pub async fn create_user(&self, username: &str, password_hash: &str) -> Result<User, StoreError> {
        let id = Uuid::new_v4();
        let res = sqlx::query("INSERT INTO users (id, username, password_hash) VALUES ($1, $2, $3)")
            .bind(id)
            .bind(username)
            .bind(password_hash)
            .execute(&self.pool)
            .await;
        match res {
            Ok(_) => Ok(User { id, username: username.to_string() }),
            Err(sqlx::Error::Database(e)) if e.is_unique_violation() => Err(StoreError::UsernameTaken),
            Err(e) => Err(e.into()),
        }
    }

    /// Case-insensitive lookup.
    pub async fn account_by_username(&self, username: &str) -> Result<Option<Account>, StoreError> {
        let row = sqlx::query("SELECT id, username, password_hash FROM users WHERE lower(username) = lower($1)")
            .bind(username)
            .fetch_optional(&self.pool)
            .await?;
        Ok(row.map(|r| Account {
            user: User { id: r.get("id"), username: r.get("username") },
            password_hash: r.get("password_hash"),
        }))
    }

    pub async fn user(&self, id: Uuid) -> Result<Option<User>, StoreError> {
        let row =
            sqlx::query("SELECT id, username FROM users WHERE id = $1").bind(id).fetch_optional(&self.pool).await?;
        Ok(row.map(|r| User { id: r.get("id"), username: r.get("username") }))
    }

    pub async fn touch_login(&self, id: Uuid) -> Result<(), StoreError> {
        sqlx::query("UPDATE users SET last_login_at = now() WHERE id = $1").bind(id).execute(&self.pool).await?;
        Ok(())
    }

    /// Store the first token of a new family (a login or registration).
    pub async fn insert_refresh(&self, user: Uuid, hash: &[u8; 32], ttl: Duration) -> Result<(), StoreError> {
        sqlx::query(
            "INSERT INTO refresh_tokens (id, user_id, family, token_hash, expires_at)
             VALUES ($1, $2, $3, $4, now() + make_interval(secs => $5))",
        )
        .bind(Uuid::new_v4())
        .bind(user)
        .bind(Uuid::new_v4())
        .bind(hash.as_slice())
        .bind(ttl.as_secs_f64())
        .execute(&self.pool)
        .await?;
        Ok(())
    }

    /// Rotate `old` → `new` atomically, with reuse detection.
    pub async fn rotate_refresh(&self, old: &[u8; 32], new: &[u8; 32], ttl: Duration) -> Result<Refresh, StoreError> {
        let mut tx = self.pool.begin().await?;
        let row = sqlx::query(
            "SELECT t.user_id, t.family, t.revoked_at IS NOT NULL AS revoked, t.expires_at <= now() AS expired,
                    t.rotated_at > now() - make_interval(secs => $2)
                      AND EXISTS (SELECT 1 FROM refresh_tokens f
                                  WHERE f.family = t.family AND f.revoked_at IS NULL AND f.expires_at > now())
                      AS in_grace,
                    u.username
             FROM refresh_tokens t JOIN users u ON u.id = t.user_id
             WHERE t.token_hash = $1 FOR UPDATE OF t",
        )
        .bind(old.as_slice())
        .bind(ROTATION_GRACE_SECS)
        .fetch_optional(&mut *tx)
        .await?;
        let Some(row) = row else { return Ok(Refresh::Invalid) };
        let user = User { id: row.get("user_id"), username: row.get("username") };
        let in_grace = row.get::<Option<bool>, _>("in_grace").unwrap_or(false);
        if row.get::<bool, _>("revoked") && !in_grace {
            sqlx::query("UPDATE refresh_tokens SET revoked_at = now() WHERE user_id = $1 AND revoked_at IS NULL")
                .bind(user.id)
                .execute(&mut *tx)
                .await?;
            tx.commit().await?;
            tracing::warn!(user = %user.id, "refresh token reuse detected; all sessions revoked");
            return Ok(Refresh::Reused);
        }
        if row.get::<bool, _>("expired") {
            return Ok(Refresh::Invalid);
        }
        let family: Uuid = row.get("family");
        sqlx::query(
            "UPDATE refresh_tokens SET revoked_at = coalesce(revoked_at, now()), rotated_at = coalesce(rotated_at, now())
             WHERE token_hash = $1",
        )
        .bind(old.as_slice())
            .execute(&mut *tx)
            .await?;
        sqlx::query(
            "INSERT INTO refresh_tokens (id, user_id, family, token_hash, expires_at)
             VALUES ($1, $2, $3, $4, now() + make_interval(secs => $5))",
        )
        .bind(Uuid::new_v4())
        .bind(user.id)
        .bind(family)
        .bind(new.as_slice())
        .bind(ttl.as_secs_f64())
        .execute(&mut *tx)
        .await?;
        tx.commit().await?;
        Ok(Refresh::Rotated(user))
    }

    /// Logout: revoke the presented token's whole family.
    pub async fn revoke_family(&self, hash: &[u8; 32]) -> Result<(), StoreError> {
        sqlx::query(
            "UPDATE refresh_tokens SET revoked_at = now()
             WHERE revoked_at IS NULL AND family = (SELECT family FROM refresh_tokens WHERE token_hash = $1)",
        )
        .bind(hash.as_slice())
        .execute(&self.pool)
        .await?;
        Ok(())
    }

    pub async fn revoke_all(&self, user: Uuid) -> Result<(), StoreError> {
        sqlx::query("UPDATE refresh_tokens SET revoked_at = now() WHERE user_id = $1 AND revoked_at IS NULL")
            .bind(user)
            .execute(&self.pool)
            .await?;
        Ok(())
    }

    /// Record a finished mission. Idempotent: the same `id` twice is a no-op.
    pub async fn record_mission(
        &self,
        id: &str,
        user: Uuid,
        kind: &str,
        outcome: &str,
        paid_taka: u32,
        duration_ms: u64,
    ) -> Result<bool, StoreError> {
        let r = sqlx::query(
            "INSERT INTO mission_progress (id, user_id, kind, outcome, paid_taka, duration_ms)
             VALUES ($1, $2, $3, $4, $5, $6) ON CONFLICT (id) DO NOTHING",
        )
        .bind(id)
        .bind(user)
        .bind(kind)
        .bind(outcome)
        .bind(i32::try_from(paid_taka).unwrap_or(i32::MAX))
        .bind(i64::try_from(duration_ms).unwrap_or(i64::MAX))
        .execute(&self.pool)
        .await?;
        Ok(r.rows_affected() == 1)
    }

    /// Completed missions and taka earned by `user`.
    pub async fn mission_totals(&self, user: Uuid) -> Result<(u32, u64), StoreError> {
        let row = sqlx::query(
            "SELECT count(*) FILTER (WHERE outcome = 'completed') AS done, coalesce(sum(paid_taka), 0)::BIGINT AS earned
             FROM mission_progress WHERE user_id = $1",
        )
        .bind(user)
        .fetch_one(&self.pool)
        .await?;
        let done: i64 = row.get("done");
        let earned: i64 = row.get("earned");
        Ok((u32::try_from(done).unwrap_or(u32::MAX), u64::try_from(earned).unwrap_or(0)))
    }

    /// Housekeeping: drop tokens expired for over a day.
    pub async fn purge_expired(&self) -> Result<u64, StoreError> {
        let r = sqlx::query("DELETE FROM refresh_tokens WHERE expires_at < now() - interval '1 day'")
            .execute(&self.pool)
            .await?;
        Ok(r.rows_affected())
    }
}
