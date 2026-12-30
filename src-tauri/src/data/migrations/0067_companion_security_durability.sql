-- Companion security + durability (security review 2026-12-30, sections 2/3/11).
--
-- Additive only: no historical row is rewritten and no calculation changes.
--   * `companion_devices` — one row per paired handset. Only the SHA-256 of
--     the per-device secret is stored (`secret_hash`); revocation is a
--     timestamp on the row, so unpairing revokes the credential itself and
--     renaming the handset cannot bypass it. Legacy handsets migrated from
--     `app_settings` carry a NULL hash: they are known by name only and must
--     scan a fresh pairing QR before they can push again.
--   * `companion_intakes` — the durable inbox. A LAN draft is committed here
--     (in a transaction) BEFORE the desktop acknowledges it, keyed by the
--     draft/request id, so a resend after a crash or a PC restart is the
--     same draft, never a duplicate. Accepted/rejected rows stay as the
--     consumed record that makes replay harmless.
--   * `companion_nonces` — HMAC request nonces already seen, so a captured
--     signed request cannot be replayed inside its timestamp window.
--   * `expenses.companion_request_id` — the intake id an expense came from,
--     unique where present, so accepting the same expense draft twice (or
--     after a crash between the expense and the inbox decision) records the
--     money once. Historical expenses keep NULL and read exactly as before.

CREATE TABLE companion_devices (
    id          TEXT PRIMARY KEY CHECK (length(trim(id)) > 0),
    name        TEXT NOT NULL CHECK (length(trim(name)) > 0 AND length(name) <= 120),
    model       TEXT NOT NULL DEFAULT '' CHECK (length(model) <= 120),
    secret_hash TEXT NULL CHECK (secret_hash IS NULL OR length(secret_hash) = 64),
    paired_at   INTEGER NOT NULL,
    last_seen_at INTEGER NOT NULL DEFAULT 0,
    revoked_at  INTEGER NULL
);

CREATE TABLE companion_intakes (
    id                  TEXT PRIMARY KEY CHECK (length(trim(id)) > 0 AND length(id) <= 128),
    device_id           TEXT NULL REFERENCES companion_devices (id) ON DELETE RESTRICT,
    kind                TEXT NOT NULL CHECK (kind IN ('product', 'expense')),
    status              TEXT NOT NULL DEFAULT 'pending'
                        CHECK (status IN ('pending', 'accepted', 'rejected')),
    payload_json        TEXT NOT NULL,
    resolved_product_id TEXT NULL,
    received_at         INTEGER NOT NULL,
    decided_at          INTEGER NULL,
    decided_by          TEXT NULL,
    applied_ref         TEXT NULL
);

CREATE INDEX idx_companion_intakes_pending
    ON companion_intakes (status, received_at, id);

CREATE TABLE companion_nonces (
    device_id TEXT NOT NULL,
    nonce     TEXT NOT NULL CHECK (length(nonce) BETWEEN 16 AND 128),
    seen_at   INTEGER NOT NULL,
    PRIMARY KEY (device_id, nonce)
);

CREATE INDEX idx_companion_nonces_seen
    ON companion_nonces (seen_at);

ALTER TABLE expenses ADD COLUMN companion_request_id TEXT NULL
    CHECK (companion_request_id IS NULL OR length(trim(companion_request_id)) > 0);

CREATE UNIQUE INDEX idx_expenses_companion_request
    ON expenses (companion_request_id)
    WHERE companion_request_id IS NOT NULL;
