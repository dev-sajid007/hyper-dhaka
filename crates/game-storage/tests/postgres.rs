//! Runs against the database in `TEST_DATABASE_URL` (CI provides one; locally
//! `docker compose up -d postgres`). Skipped with a notice when unset.

use std::time::Duration;

use game_storage::{Refresh, Store, StoreError};

async fn store() -> Option<Store> {
    let Ok(url) = std::env::var("TEST_DATABASE_URL") else {
        eprintln!("TEST_DATABASE_URL not set; skipping Postgres tests");
        return None;
    };
    Some(Store::connect(&url, 4).await.expect("connect + migrate"))
}

fn unique(prefix: &str) -> String {
    format!("{prefix}_{}", &uuid::Uuid::new_v4().simple().to_string()[..12])
}

fn h(n: u8) -> [u8; 32] {
    let mut x = [n; 32];
    x[..16].copy_from_slice(uuid::Uuid::new_v4().as_bytes());
    x
}

const DAY: Duration = Duration::from_secs(86_400);

#[tokio::test]
async fn usernames_are_unique_case_insensitively() {
    let Some(s) = store().await else { return };
    let name = unique("Rahim");
    let u = s.create_user(&name, "$argon2id$x").await.unwrap();
    assert!(matches!(s.create_user(&name.to_lowercase(), "h").await, Err(StoreError::UsernameTaken)));
    let a = s.account_by_username(&name.to_uppercase()).await.unwrap().unwrap();
    assert_eq!(a.user, u);
    assert_eq!(a.password_hash, "$argon2id$x");
    assert_eq!(s.user(u.id).await.unwrap(), Some(u.clone()));
    assert!(s.account_by_username(&unique("nobody")).await.unwrap().is_none());
    s.touch_login(u.id).await.unwrap();
    assert!(s.ping().await);
}

#[tokio::test]
async fn refresh_rotation_and_reuse_detection() {
    let Some(s) = store().await else { return };
    let u = s.create_user(&unique("karim"), "h").await.unwrap();
    let (t1, t2, t3) = (h(1), h(2), h(3));
    s.insert_refresh(u.id, &t1, DAY).await.unwrap();
    assert_eq!(s.rotate_refresh(&t1, &t2, DAY).await.unwrap(), Refresh::Rotated(u.clone()));
    // A second tab presenting t1 moments later gets its own successor.
    let t1b = h(11);
    assert_eq!(s.rotate_refresh(&t1, &t1b, DAY).await.unwrap(), Refresh::Rotated(u.clone()));
    // Once the grace window is over, t1 is theft (simulated by ageing it).
    sqlx_age(&s, &t1).await;
    // A second device's family is unaffected until reuse is detected.
    let other = h(9);
    s.insert_refresh(u.id, &other, DAY).await.unwrap();
    // Replaying the rotated-away t1 is theft: everything is revoked.
    assert_eq!(s.rotate_refresh(&t1, &t3, DAY).await.unwrap(), Refresh::Reused);
    assert_eq!(s.rotate_refresh(&t2, &t3, DAY).await.unwrap(), Refresh::Reused);
    assert_eq!(s.rotate_refresh(&other, &t3, DAY).await.unwrap(), Refresh::Reused);
    assert_eq!(s.rotate_refresh(&h(7), &t3, DAY).await.unwrap(), Refresh::Invalid);
}

/// Pretend `hash` was rotated a minute ago.
async fn sqlx_age(s: &Store, hash: &[u8; 32]) {
    sqlx::query("UPDATE refresh_tokens SET rotated_at = now() - interval '60 seconds' WHERE token_hash = $1")
        .bind(hash.as_slice())
        .execute(s.pool())
        .await
        .unwrap();
}

#[tokio::test]
async fn grace_does_not_survive_logout() {
    let Some(s) = store().await else { return };
    let u = s.create_user(&unique("nadia"), "h").await.unwrap();
    let (a, b) = (h(1), h(2));
    s.insert_refresh(u.id, &a, DAY).await.unwrap();
    assert_eq!(s.rotate_refresh(&a, &b, DAY).await.unwrap(), Refresh::Rotated(u.clone()));
    s.revoke_family(&b).await.unwrap();
    // Within seconds of rotation, but the family is logged out: reuse.
    assert_eq!(s.rotate_refresh(&a, &h(3), DAY).await.unwrap(), Refresh::Reused);
}

#[tokio::test]
async fn missions_are_recorded_once_and_totalled() {
    let Some(s) = store().await else { return };
    let u = s.create_user(&unique("mitu"), "h").await.unwrap();
    assert_eq!(s.mission_totals(u.id).await.unwrap(), (0, 0));
    let id = unique("mission");
    assert!(s.record_mission(&id, u.id, "delivery", "completed", 85, 40_000).await.unwrap());
    assert!(!s.record_mission(&id, u.id, "delivery", "completed", 85, 40_000).await.unwrap(), "idempotent");
    s.record_mission(&unique("mission"), u.id, "passenger", "failed", 0, 90_000).await.unwrap();
    s.record_mission(&unique("mission"), u.id, "errand", "completed", 60, 300_000).await.unwrap();
    assert_eq!(s.mission_totals(u.id).await.unwrap(), (2, 145));
    assert!(s.record_mission(&unique("mission"), u.id, "heist", "completed", 1, 1).await.is_err(), "kind checked");
}

#[tokio::test]
async fn expiry_logout_and_revoke_all() {
    let Some(s) = store().await else { return };
    let u = s.create_user(&unique("salma"), "h").await.unwrap();
    let expired = h(1);
    s.insert_refresh(u.id, &expired, Duration::ZERO).await.unwrap();
    assert_eq!(s.rotate_refresh(&expired, &h(2), DAY).await.unwrap(), Refresh::Invalid);

    let (a, b) = (h(3), h(4));
    s.insert_refresh(u.id, &a, DAY).await.unwrap();
    s.insert_refresh(u.id, &b, DAY).await.unwrap();
    s.revoke_family(&a).await.unwrap();
    assert_eq!(s.rotate_refresh(&a, &h(5), DAY).await.unwrap(), Refresh::Reused);
    // Reuse revoked b too.
    assert_eq!(s.rotate_refresh(&b, &h(6), DAY).await.unwrap(), Refresh::Reused);

    let c = h(7);
    s.insert_refresh(u.id, &c, DAY).await.unwrap();
    s.revoke_all(u.id).await.unwrap();
    assert_eq!(s.rotate_refresh(&c, &h(8), DAY).await.unwrap(), Refresh::Reused);
    s.purge_expired().await.unwrap();
}
