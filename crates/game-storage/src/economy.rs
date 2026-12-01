//! Characters, inventory, the money ledger and owned vehicles.

use sqlx::{Postgres, Row, Transaction};
use uuid::Uuid;

use crate::{Store, StoreError};

#[derive(Debug, Clone, PartialEq)]
pub struct CharacterRow {
    pub id: Uuid,
    pub balance: u64,
    pub shirt: Option<String>,
    pub trousers: Option<String>,
    /// Last checkpoint: position, facing, stamina.
    pub state: Option<([f32; 3], f32, f32)>,
    pub inventory: Vec<(String, u32)>,
    /// (vehicle id, model, colour)
    pub vehicles: Vec<(Uuid, String, u8)>,
}

/// A money movement and what it buys, applied atomically and at most once.
#[derive(Debug, Clone, PartialEq)]
pub struct LedgerOp {
    pub key: String,
    /// Negative = spend.
    pub delta: i64,
    pub reason: String,
    /// Items added (purchases).
    pub add_item: Option<(String, u32)>,
    /// A vehicle bought: (id, model, colour).
    pub vehicle: Option<(Uuid, String, u8)>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Applied {
    Done {
        balance: u64,
    },
    /// The key was used before: nothing changed.
    Duplicate,
    /// The balance would go negative: nothing changed.
    Insufficient,
}

impl Store {
    /// Make the database catalogue match the server's.
    pub async fn sync_items(&self, items: &[(String, String, String, u32)]) -> Result<(), StoreError> {
        for (id, name, kind, price) in items {
            sqlx::query(
                "INSERT INTO items (id, name, kind, price) VALUES ($1, $2, $3, $4)
                 ON CONFLICT (id) DO UPDATE SET name = EXCLUDED.name, kind = EXCLUDED.kind, price = EXCLUDED.price",
            )
            .bind(id)
            .bind(name)
            .bind(kind)
            .bind(i32::try_from(*price).unwrap_or(i32::MAX))
            .execute(&self.pool)
            .await?;
        }
        Ok(())
    }

    /// The user's character, created on first use with `grant` plus what
    /// they earned from missions before characters existed.
    pub async fn load_or_create_character(&self, user: Uuid, grant: u64) -> Result<CharacterRow, StoreError> {
        let mut tx = self.pool.begin().await?;
        let existing =
            sqlx::query("SELECT id FROM characters WHERE user_id = $1").bind(user).fetch_optional(&mut *tx).await?;
        let id: Uuid = match existing {
            Some(r) => r.get("id"),
            None => {
                let id = Uuid::new_v4();
                let earned: i64 = sqlx::query(
                    "SELECT coalesce(sum(paid_taka), 0)::BIGINT AS s FROM mission_progress WHERE user_id = $1 AND outcome = 'completed'",
                )
                .bind(user)
                .fetch_one(&mut *tx)
                .await?
                .get("s");
                let start = i64::try_from(grant).unwrap_or(i64::MAX).saturating_add(earned);
                sqlx::query("INSERT INTO characters (id, user_id, balance) VALUES ($1, $2, $3) ON CONFLICT (user_id) DO NOTHING")
                    .bind(id)
                    .bind(user)
                    .bind(start)
                    .execute(&mut *tx)
                    .await?;
                // A concurrent first login may have won; use whichever exists.
                let id: Uuid = sqlx::query("SELECT id FROM characters WHERE user_id = $1")
                    .bind(user)
                    .fetch_one(&mut *tx)
                    .await?
                    .get("id");
                sqlx::query(
                    "INSERT INTO economy_ledger (id, character_id, idempotency_key, delta, balance_after, reason)
                     VALUES ($1, $2, $3, $4, $4, 'starting grant and earlier mission pay') ON CONFLICT (idempotency_key) DO NOTHING",
                )
                .bind(Uuid::new_v4())
                .bind(id)
                .bind(format!("grant:{user}"))
                .bind(start)
                .execute(&mut *tx)
                .await?;
                id
            }
        };
        tx.commit().await?;
        self.character(id).await
    }

    pub async fn character(&self, id: Uuid) -> Result<CharacterRow, StoreError> {
        let c = sqlx::query("SELECT balance, shirt, trousers FROM characters WHERE id = $1")
            .bind(id)
            .fetch_one(&self.pool)
            .await?;
        let state = sqlx::query("SELECT x, y, z, facing, stamina FROM character_state WHERE character_id = $1")
            .bind(id)
            .fetch_optional(&self.pool)
            .await?
            .map(|r| {
                ([r.get::<f32, _>("x"), r.get::<f32, _>("y"), r.get::<f32, _>("z")], r.get("facing"), r.get("stamina"))
            });
        let inventory =
            sqlx::query("SELECT item_id, qty FROM inventory_entries WHERE character_id = $1 ORDER BY item_id")
                .bind(id)
                .fetch_all(&self.pool)
                .await?
                .into_iter()
                .map(|r| (r.get::<String, _>("item_id"), u32::try_from(r.get::<i32, _>("qty")).unwrap_or(0)))
                .collect();
        let vehicles = sqlx::query(
            "SELECT v.id, v.model, v.colour FROM vehicles v JOIN vehicle_ownership o ON o.vehicle_id = v.id
             WHERE o.character_id = $1 ORDER BY o.acquired_at",
        )
        .bind(id)
        .fetch_all(&self.pool)
        .await?
        .into_iter()
        .map(|r| {
            (r.get::<Uuid, _>("id"), r.get::<String, _>("model"), u8::try_from(r.get::<i16, _>("colour")).unwrap_or(0))
        })
        .collect();
        Ok(CharacterRow {
            id,
            balance: u64::try_from(c.get::<i64, _>("balance")).unwrap_or(0),
            shirt: c.get("shirt"),
            trousers: c.get("trousers"),
            state,
            inventory,
            vehicles,
        })
    }

    /// Apply a money movement (and what it buys) at most once.
    pub async fn apply_ledger(&self, character: Uuid, op: &LedgerOp) -> Result<Applied, StoreError> {
        let mut tx = self.pool.begin().await?;
        let seen = sqlx::query("SELECT 1 FROM economy_ledger WHERE idempotency_key = $1")
            .bind(&op.key)
            .fetch_optional(&mut *tx)
            .await?;
        if seen.is_some() {
            return Ok(Applied::Duplicate);
        }
        let row = sqlx::query(
            "UPDATE characters SET balance = balance + $2 WHERE id = $1 AND balance + $2 >= 0 RETURNING balance",
        )
        .bind(character)
        .bind(op.delta)
        .fetch_optional(&mut *tx)
        .await?;
        let Some(row) = row else { return Ok(Applied::Insufficient) };
        let balance: i64 = row.get("balance");
        sqlx::query(
            "INSERT INTO economy_ledger (id, character_id, idempotency_key, delta, balance_after, reason)
             VALUES ($1, $2, $3, $4, $5, $6)",
        )
        .bind(Uuid::new_v4())
        .bind(character)
        .bind(&op.key)
        .bind(op.delta)
        .bind(balance)
        .bind(&op.reason)
        .execute(&mut *tx)
        .await?;
        if let Some((item, qty)) = &op.add_item {
            add_item(&mut tx, character, item, *qty).await?;
        }
        if let Some((id, model, colour)) = &op.vehicle {
            sqlx::query("INSERT INTO vehicles (id, model, colour) VALUES ($1, $2, $3)")
                .bind(id)
                .bind(model)
                .bind(i16::from(*colour))
                .execute(&mut *tx)
                .await?;
            sqlx::query("INSERT INTO vehicle_ownership (vehicle_id, character_id) VALUES ($1, $2)")
                .bind(id)
                .bind(character)
                .execute(&mut *tx)
                .await?;
        }
        tx.commit().await?;
        Ok(Applied::Done { balance: u64::try_from(balance).unwrap_or(0) })
    }

    /// Remove one `item` (eaten). No money moves.
    pub async fn consume_item(&self, character: Uuid, item: &str) -> Result<bool, StoreError> {
        let mut tx = self.pool.begin().await?;
        let r = sqlx::query(
            "UPDATE inventory_entries SET qty = qty - 1 WHERE character_id = $1 AND item_id = $2 AND qty > 1",
        )
        .bind(character)
        .bind(item)
        .execute(&mut *tx)
        .await?;
        let ok = if r.rows_affected() == 1 {
            true
        } else {
            sqlx::query("DELETE FROM inventory_entries WHERE character_id = $1 AND item_id = $2 AND qty = 1")
                .bind(character)
                .bind(item)
                .execute(&mut *tx)
                .await?
                .rows_affected()
                == 1
        };
        tx.commit().await?;
        Ok(ok)
    }

    pub async fn set_outfit(
        &self,
        character: Uuid,
        shirt: Option<&str>,
        trousers: Option<&str>,
    ) -> Result<(), StoreError> {
        sqlx::query("UPDATE characters SET shirt = $2, trousers = $3 WHERE id = $1")
            .bind(character)
            .bind(shirt)
            .bind(trousers)
            .execute(&self.pool)
            .await?;
        Ok(())
    }

    pub async fn checkpoint(
        &self,
        character: Uuid,
        pos: [f32; 3],
        facing: f32,
        stamina: f32,
    ) -> Result<(), StoreError> {
        sqlx::query(
            "INSERT INTO character_state (character_id, x, y, z, facing, stamina, updated_at)
             VALUES ($1, $2, $3, $4, $5, $6, now())
             ON CONFLICT (character_id) DO UPDATE SET x = EXCLUDED.x, y = EXCLUDED.y, z = EXCLUDED.z,
               facing = EXCLUDED.facing, stamina = EXCLUDED.stamina, updated_at = now()",
        )
        .bind(character)
        .bind(pos[0])
        .bind(pos[1])
        .bind(pos[2])
        .bind(facing)
        .bind(stamina.clamp(0.0, 100.0))
        .execute(&self.pool)
        .await?;
        Ok(())
    }

    /// The ledger is the source of truth: does it add up to the balance?
    pub async fn ledger_consistent(&self, character: Uuid) -> Result<bool, StoreError> {
        let r = sqlx::query(
            "SELECT c.balance = coalesce((SELECT sum(delta) FROM economy_ledger WHERE character_id = c.id), 0) AS ok
             FROM characters c WHERE c.id = $1",
        )
        .bind(character)
        .fetch_one(&self.pool)
        .await?;
        Ok(r.get("ok"))
    }
}

async fn add_item(tx: &mut Transaction<'_, Postgres>, character: Uuid, item: &str, qty: u32) -> Result<(), StoreError> {
    sqlx::query(
        "INSERT INTO inventory_entries (character_id, item_id, qty) VALUES ($1, $2, $3)
         ON CONFLICT (character_id, item_id) DO UPDATE SET qty = inventory_entries.qty + EXCLUDED.qty",
    )
    .bind(character)
    .bind(item)
    .bind(i32::try_from(qty).unwrap_or(i32::MAX))
    .execute(&mut **tx)
    .await?;
    Ok(())
}
