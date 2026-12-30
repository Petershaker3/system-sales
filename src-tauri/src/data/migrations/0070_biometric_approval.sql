-- `0070`: biometric owner approval from a designated paired phone.
--
-- Additive only: no historical row is rewritten and no calculation changes.
--   * `companion_devices.approval_enabled` + `approver_user_id` — only a
--     device the owner marked in settings, bound to that manager account,
--     may answer an approval request. Every existing device reads back
--     disabled, so upgrading grants nobody a new power.
--   * `biometric_approval_requests` — one row per request the PC opened:
--     the exact operation (kind/target/amount, as `0068` binds a PIN
--     approval), a one-time nonce, the operation hash the phone signs its
--     decision over, and a short expiry. The row is consumed once
--     (approved/rejected/cancelled/expired); a replay finds no pending row.
--     `session_token_hash` is the same SHA-256 the `sessions` table keys
--     on, so the approval stamps exactly the session that asked — never a
--     later sign-in on the same till.
--   * `sessions.approved_method` / `approved_device_name` — how the
--     waiting approval was granted (`pin` or `biometric`, and from which
--     handset), beside the `0068` operation columns. NULL on rows written
--     before this migration, which read as the PIN approvals they were.

ALTER TABLE companion_devices ADD COLUMN approval_enabled INTEGER NOT NULL DEFAULT 0
    CHECK (approval_enabled IN (0, 1));
ALTER TABLE companion_devices ADD COLUMN approver_user_id TEXT NULL
    REFERENCES users (id) ON DELETE RESTRICT;

ALTER TABLE sessions ADD COLUMN approved_method TEXT NULL
    CHECK (approved_method IS NULL OR approved_method IN ('pin', 'biometric'));
ALTER TABLE sessions ADD COLUMN approved_device_name TEXT NULL
    CHECK (approved_device_name IS NULL OR length(approved_device_name) <= 120);

CREATE TABLE biometric_approval_requests (
    id                  TEXT PRIMARY KEY CHECK (length(trim(id)) > 0 AND length(id) <= 128),
    nonce               TEXT NOT NULL UNIQUE CHECK (length(nonce) BETWEEN 16 AND 128),
    session_token_hash  TEXT NOT NULL CHECK (length(session_token_hash) = 64),
    operator_user_id    TEXT NOT NULL REFERENCES users (id) ON DELETE RESTRICT,
    operation_kind      TEXT NOT NULL CHECK (length(trim(operation_kind)) > 0),
    operation_target    TEXT NULL,
    operation_amount_minor INTEGER NULL,
    description         TEXT NOT NULL CHECK (length(trim(description)) > 0 AND length(description) <= 200),
    operation_hash      TEXT NOT NULL CHECK (length(operation_hash) = 64),
    status              TEXT NOT NULL DEFAULT 'pending'
                        CHECK (status IN ('pending', 'approved', 'rejected', 'cancelled', 'expired')),
    created_at          INTEGER NOT NULL,
    expires_at          INTEGER NOT NULL CHECK (expires_at > created_at),
    decided_at          INTEGER NULL,
    decided_device_id   TEXT NULL REFERENCES companion_devices (id) ON DELETE RESTRICT,
    decided_device_name TEXT NULL CHECK (decided_device_name IS NULL OR length(decided_device_name) <= 120)
);

CREATE INDEX idx_biometric_approval_pending
    ON biometric_approval_requests (status, expires_at, created_at);
