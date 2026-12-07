-- Preserve explicit manager attestations for historical repair parts without
-- inventory-linked issue movements. This never creates or changes stock.
CREATE TABLE repair_legacy_part_reviews (
    id TEXT PRIMARY KEY NOT NULL,
    repair_id TEXT NOT NULL UNIQUE REFERENCES repairs(id) ON DELETE RESTRICT,
    review_kind TEXT NOT NULL CHECK (review_kind = 'used_acknowledged'),
    evidence TEXT NOT NULL CHECK (length(trim(evidence)) BETWEEN 1 AND 1000),
    actor_id TEXT NOT NULL REFERENCES users(id) ON DELETE RESTRICT,
    approved_by TEXT NOT NULL REFERENCES users(id) ON DELETE RESTRICT,
    occurred_at INTEGER NOT NULL
);

CREATE TRIGGER repair_legacy_part_reviews_no_update
BEFORE UPDATE ON repair_legacy_part_reviews
BEGIN
    SELECT RAISE(ABORT, 'repair legacy part reviews are append-only');
END;

CREATE TRIGGER repair_legacy_part_reviews_no_delete
BEFORE DELETE ON repair_legacy_part_reviews
BEGIN
    SELECT RAISE(ABORT, 'repair legacy part reviews are append-only');
END;
