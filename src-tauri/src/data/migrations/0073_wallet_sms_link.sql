-- 0073: WalletJard SMS link. Additive: historical wallet ops unchanged.
-- A paired phone forwards parsed wallet/bank SMS as pending companion
-- intakes; nothing posts until the owner approves on the PC. Accounts are
-- identified by (device, account_key) — never merged by sender name alone,
-- because VF-Cash/et money/QNB senders are identical on every handset.
CREATE TABLE companion_intakes_new (
    id TEXT PRIMARY KEY CHECK (length(trim(id)) > 0 AND length(id) <= 128),
    device_id TEXT NULL REFERENCES companion_devices (id) ON DELETE RESTRICT,
    kind TEXT NOT NULL CHECK (kind IN ('product', 'expense', 'invoice_ocr', 'wallet_sms')),
    status TEXT NOT NULL DEFAULT 'pending' CHECK (status IN ('pending', 'accepted', 'rejected')),
    intake_json TEXT NOT NULL,
    resolved_product_id TEXT NULL,
    received_at INTEGER NOT NULL,
    decided_at INTEGER NULL,
    decided_by TEXT NULL,
    applied_ref TEXT NULL
);
INSERT INTO companion_intakes_new SELECT * FROM companion_intakes;
DROP TABLE companion_intakes;
ALTER TABLE companion_intakes_new RENAME TO companion_intakes;
CREATE INDEX idx_companion_intakes_pending ON companion_intakes (status, received_at, id);

CREATE TABLE wallet_sms_accounts (
    device_id TEXT NOT NULL REFERENCES companion_devices(id) ON DELETE RESTRICT,
    account_key TEXT NOT NULL CHECK (length(trim(account_key)) BETWEEN 1 AND 80),
    sender TEXT NOT NULL CHECK (length(trim(sender)) BETWEEN 1 AND 40),
    label TEXT NOT NULL DEFAULT '' CHECK (length(label) <= 80),
    wallet_id TEXT NULL REFERENCES wallets(id),
    created_at INTEGER NOT NULL,
    updated_at INTEGER NOT NULL,
    PRIMARY KEY (device_id, account_key)
);

CREATE TABLE wallet_sms_events (
    message_identity TEXT PRIMARY KEY CHECK (length(message_identity) = 64),
    intake_id TEXT NOT NULL UNIQUE REFERENCES companion_intakes(id),
    device_id TEXT NOT NULL REFERENCES companion_devices(id) ON DELETE RESTRICT,
    account_key TEXT NOT NULL,
    sender TEXT NOT NULL,
    direction TEXT NOT NULL CHECK (direction IN ('in','out')),
    amount_minor INTEGER NOT NULL CHECK (amount_minor > 0),
    fee_minor INTEGER NOT NULL DEFAULT 0 CHECK (fee_minor >= 0),
    balance_after_minor INTEGER NULL CHECK (balance_after_minor IS NULL OR balance_after_minor >= 0),
    occurred_at INTEGER NOT NULL CHECK (occurred_at > 0),
    discrepancy_minor INTEGER NULL,
    status TEXT NOT NULL DEFAULT 'pending' CHECK (status IN ('pending','accepted','rejected')),
    wallet_op_id TEXT NULL,
    adjustment_op_id TEXT NULL,
    classification TEXT NULL,
    decided_by TEXT NULL,
    decided_at INTEGER NULL,
    FOREIGN KEY (device_id, account_key) REFERENCES wallet_sms_accounts(device_id, account_key)
);
CREATE INDEX idx_wallet_sms_events_account_time
    ON wallet_sms_events(device_id, account_key, occurred_at, message_identity);

-- Per-wallet fee rule. 'global' = existing settings tiers/single pair.
-- Editing a rule affects future approvals only; posted ops keep their fee.
ALTER TABLE wallets ADD COLUMN fee_mode TEXT NOT NULL DEFAULT 'global'
    CHECK (fee_mode IN ('global','fixed','percent','tiers'));
ALTER TABLE wallets ADD COLUMN fee_fixed_minor INTEGER NOT NULL DEFAULT 0 CHECK (fee_fixed_minor >= 0);
ALTER TABLE wallets ADD COLUMN fee_percent_bp INTEGER NOT NULL DEFAULT 0 CHECK (fee_percent_bp BETWEEN 0 AND 10000);
ALTER TABLE wallets ADD COLUMN fee_min_minor INTEGER NOT NULL DEFAULT 0 CHECK (fee_min_minor >= 0);
ALTER TABLE wallets ADD COLUMN fee_tiers TEXT NOT NULL DEFAULT '' CHECK (length(fee_tiers) <= 200);
