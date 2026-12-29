-- WhatsApp open-conversation log: the app opens the shop's own WhatsApp with
-- the message ready and a person presses send, so this table records the
-- opening only — when, by whom, to which normalized number, for what — and
-- never claims a message was sent or delivered. Purely additive; historical
-- rows do not exist and nothing else reads this table.

CREATE TABLE whatsapp_open_log (
    id          TEXT PRIMARY KEY,
    occurred_at INTEGER NOT NULL,
    actor_id    TEXT NULL,
    actor_name  TEXT NULL CHECK (actor_name IS NULL OR length(actor_name) <= 120),
    phone       TEXT NOT NULL CHECK (length(phone) = 11),
    kind        TEXT NOT NULL CHECK (kind IN (
        'receipt', 'repair_ready', 'repair_delivered', 'repair_intake',
        'owner_summary', 'shift', 'overdue', 'service'
    )),
    reference   TEXT NULL CHECK (reference IS NULL OR length(reference) <= 120)
);

CREATE INDEX idx_whatsapp_open_log_occurred
    ON whatsapp_open_log (occurred_at DESC, id DESC);
