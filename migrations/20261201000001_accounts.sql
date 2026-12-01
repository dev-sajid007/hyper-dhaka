-- M07: player accounts and refresh tokens.

CREATE TABLE users (
    id            UUID PRIMARY KEY,
    username      TEXT NOT NULL,
    password_hash TEXT NOT NULL,
    created_at    TIMESTAMPTZ NOT NULL DEFAULT now(),
    last_login_at TIMESTAMPTZ
);

-- Usernames are unique regardless of case ("Rahim" and "rahim" clash).
CREATE UNIQUE INDEX users_username_lower ON users (lower(username));

-- Refresh tokens are stored only as SHA-256 hashes. Each login starts a
-- family; rotation revokes the presented token and issues a successor in the
-- same family. Presenting a revoked token means it was copied, so the whole
-- account's tokens are revoked (reuse detection) -- except within a few
-- seconds of its rotation while the family is still live, which is two
-- tabs refreshing at once rather than theft.
CREATE TABLE refresh_tokens (
    id          UUID PRIMARY KEY,
    user_id     UUID NOT NULL REFERENCES users (id) ON DELETE CASCADE,
    family      UUID NOT NULL,
    token_hash  BYTEA NOT NULL UNIQUE,
    created_at  TIMESTAMPTZ NOT NULL DEFAULT now(),
    expires_at  TIMESTAMPTZ NOT NULL,
    revoked_at  TIMESTAMPTZ,
    -- Set when revoked by rotation (not by logout or reuse detection).
    rotated_at  TIMESTAMPTZ
);

CREATE INDEX refresh_tokens_user ON refresh_tokens (user_id);
