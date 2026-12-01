-- M11: characters, inventory, an append-only money ledger and owned vehicles.
-- Balances are integer taka and never go negative. Every money movement is
-- a ledger row with a unique idempotency key, written in the same
-- transaction as the balance it changes.

CREATE TABLE characters (
    id         UUID PRIMARY KEY,
    user_id    UUID NOT NULL UNIQUE REFERENCES users (id) ON DELETE CASCADE,
    balance    BIGINT NOT NULL DEFAULT 0 CHECK (balance >= 0),
    shirt      TEXT,
    trousers   TEXT,
    created_at TIMESTAMPTZ NOT NULL DEFAULT now()
);

-- Checkpointed asynchronously (every 30 s and on logout), not every tick.
CREATE TABLE character_state (
    character_id UUID PRIMARY KEY REFERENCES characters (id) ON DELETE CASCADE,
    x            REAL NOT NULL,
    y            REAL NOT NULL,
    z            REAL NOT NULL,
    facing       REAL NOT NULL,
    stamina      REAL NOT NULL CHECK (stamina >= 0 AND stamina <= 100),
    updated_at   TIMESTAMPTZ NOT NULL DEFAULT now()
);

-- The catalogue (kept in sync with the server's at startup).
CREATE TABLE items (
    id    TEXT PRIMARY KEY,
    name  TEXT NOT NULL,
    kind  TEXT NOT NULL CHECK (kind IN ('food', 'shirt', 'trousers', 'vehicle')),
    price INTEGER NOT NULL CHECK (price > 0)
);

CREATE TABLE inventory_entries (
    character_id UUID NOT NULL REFERENCES characters (id) ON DELETE CASCADE,
    item_id      TEXT NOT NULL REFERENCES items (id),
    qty          INTEGER NOT NULL CHECK (qty > 0),
    PRIMARY KEY (character_id, item_id)
);

CREATE TABLE economy_ledger (
    id              UUID PRIMARY KEY,
    character_id    UUID NOT NULL REFERENCES characters (id) ON DELETE CASCADE,
    idempotency_key TEXT NOT NULL UNIQUE,
    delta           BIGINT NOT NULL,
    balance_after   BIGINT NOT NULL CHECK (balance_after >= 0),
    reason          TEXT NOT NULL,
    created_at      TIMESTAMPTZ NOT NULL DEFAULT now()
);

CREATE INDEX economy_ledger_character ON economy_ledger (character_id, created_at);

CREATE TABLE vehicles (
    id         UUID PRIMARY KEY,
    model      TEXT NOT NULL CHECK (model IN ('car', 'cng', 'bus')),
    colour     SMALLINT NOT NULL CHECK (colour >= 0 AND colour < 16),
    created_at TIMESTAMPTZ NOT NULL DEFAULT now()
);

CREATE TABLE vehicle_ownership (
    vehicle_id   UUID PRIMARY KEY REFERENCES vehicles (id) ON DELETE CASCADE,
    character_id UUID NOT NULL REFERENCES characters (id) ON DELETE CASCADE,
    acquired_at  TIMESTAMPTZ NOT NULL DEFAULT now()
);

CREATE INDEX vehicle_ownership_character ON vehicle_ownership (character_id);
