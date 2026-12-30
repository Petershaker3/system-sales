-- 0072: paper-invoice OCR drafts join the companion inbox (ADR-063).
-- Widen the kind check; rows and their durable state are preserved.
CREATE TABLE companion_intakes_new (
    id                  TEXT PRIMARY KEY CHECK (length(trim(id)) > 0 AND length(id) <= 128),
    device_id           TEXT NULL REFERENCES companion_devices (id) ON DELETE RESTRICT,
    kind                TEXT NOT NULL CHECK (kind IN ('product', 'expense', 'invoice_ocr')),
    status              TEXT NOT NULL DEFAULT 'pending'
                        CHECK (status IN ('pending', 'accepted', 'rejected')),
    intake_json         TEXT NOT NULL,
    resolved_product_id TEXT NULL,
    received_at         INTEGER NOT NULL,
    decided_at          INTEGER NULL,
    decided_by          TEXT NULL,
    applied_ref         TEXT NULL
);
INSERT INTO companion_intakes_new SELECT * FROM companion_intakes;
DROP TABLE companion_intakes;
ALTER TABLE companion_intakes_new RENAME TO companion_intakes;
CREATE INDEX idx_companion_intakes_pending
    ON companion_intakes (status, received_at, id);
