-- M10: finished missions per account. The id is the mission instance id
-- chosen by the server, so recording the same result twice is a no-op
-- (idempotent). M11 turns the paid amounts into a ledger balance.

CREATE TABLE mission_progress (
    id          TEXT PRIMARY KEY,
    user_id     UUID NOT NULL REFERENCES users (id) ON DELETE CASCADE,
    kind        TEXT NOT NULL CHECK (kind IN ('delivery', 'passenger', 'errand')),
    outcome     TEXT NOT NULL CHECK (outcome IN ('completed', 'failed', 'abandoned')),
    paid_taka   INTEGER NOT NULL CHECK (paid_taka >= 0),
    duration_ms BIGINT NOT NULL CHECK (duration_ms >= 0),
    finished_at TIMESTAMPTZ NOT NULL DEFAULT now()
);

CREATE INDEX mission_progress_user ON mission_progress (user_id);
