-- Owner-approved, evidence-backed cost correction for old cancelled repair parts.
CREATE TABLE repair_historical_part_cost_reviews (
    id TEXT PRIMARY KEY NOT NULL,
    repair_id TEXT NOT NULL UNIQUE REFERENCES repairs(id) ON DELETE RESTRICT,
    cost_minor INTEGER NOT NULL CHECK (cost_minor >= 0),
    evidence_reference TEXT NOT NULL CHECK (length(trim(evidence_reference)) BETWEEN 1 AND 1000),
    actor_id TEXT NOT NULL REFERENCES users(id) ON DELETE RESTRICT,
    approved_by TEXT NOT NULL REFERENCES users(id) ON DELETE RESTRICT,
    occurred_at INTEGER NOT NULL
);

CREATE TRIGGER repair_historical_part_cost_reviews_no_update
BEFORE UPDATE ON repair_historical_part_cost_reviews
BEGIN SELECT RAISE(ABORT, 'historical repair cost reviews are append-only'); END;
CREATE TRIGGER repair_historical_part_cost_reviews_no_delete
BEFORE DELETE ON repair_historical_part_cost_reviews
BEGIN SELECT RAISE(ABORT, 'historical repair cost reviews are append-only'); END;

DROP TRIGGER repairs_cancelled_parts_settlement_requires_complete_evidence;
CREATE TRIGGER repairs_cancelled_parts_settlement_requires_complete_evidence
BEFORE UPDATE OF cancelled_parts_status, cancelled_parts_cost_minor ON repairs
WHEN NEW.status = 'cancelled' AND NEW.cancelled_parts_status IS NOT NULL
BEGIN
    SELECT CASE WHEN NEW.cancelled_parts_status NOT IN ('no_parts', 'used')
        THEN RAISE(ABORT, 'cancelled parts settlement status is invalid') END;

    SELECT CASE WHEN EXISTS (SELECT 1 FROM repair_historical_part_cost_reviews h WHERE h.repair_id=NEW.id)
        AND (NEW.cancelled_parts_status != 'used' OR NEW.cancelled_parts_cost_minor != (
            SELECT h.cost_minor FROM repair_historical_part_cost_reviews h WHERE h.repair_id=NEW.id
        ) OR EXISTS (SELECT 1 FROM repair_part_issues i WHERE i.repair_id=NEW.id))
        THEN RAISE(ABORT, 'historical cost review does not match this legacy repair') END;

    SELECT CASE WHEN NEW.cancelled_parts_status = 'used' AND NOT EXISTS (
        SELECT 1 FROM repair_part_issues i JOIN repair_part_dispositions d ON d.issue_id=i.id
         WHERE i.repair_id=NEW.id AND d.disposition IN ('damaged','consumed')
    ) AND NOT EXISTS (SELECT 1 FROM repair_historical_part_cost_reviews h WHERE h.repair_id=NEW.id)
        THEN RAISE(ABORT, 'used settlement requires documented consumed parts or historical cost evidence') END;

    SELECT CASE WHEN NEW.cancelled_parts_status = 'used' AND EXISTS (
        SELECT 1 FROM repair_part_issues i WHERE i.repair_id=NEW.id
          AND NOT EXISTS (SELECT 1 FROM repair_part_dispositions d WHERE d.issue_id=i.id)
    ) THEN RAISE(ABORT, 'used settlement requires every issued unit to be documented') END;

    SELECT CASE WHEN NEW.cancelled_parts_status = 'used'
        AND NOT EXISTS (SELECT 1 FROM repair_historical_part_cost_reviews h WHERE h.repair_id=NEW.id)
        AND NEW.cancelled_parts_cost_minor != COALESCE((
            SELECT SUM(i.unit_cost_minor) FROM repair_part_issues i
            JOIN repair_part_dispositions d ON d.issue_id=i.id
            WHERE i.repair_id=NEW.id AND d.disposition IN ('damaged','consumed')
        ),0) THEN RAISE(ABORT, 'used settlement cost must match documented dispositions') END;

    SELECT CASE WHEN NEW.cancelled_parts_status = 'no_parts' AND EXISTS (
        SELECT 1 FROM repair_part_issues i WHERE i.repair_id=NEW.id
          AND NOT EXISTS (SELECT 1 FROM repair_part_dispositions d WHERE d.issue_id=i.id)
    ) THEN RAISE(ABORT, 'no-parts settlement requires all issued units to be resolved') END;
    SELECT CASE WHEN NEW.cancelled_parts_status = 'no_parts' AND EXISTS (
        SELECT 1 FROM repair_part_issues i JOIN repair_part_dispositions d ON d.issue_id=i.id
         WHERE i.repair_id=NEW.id AND d.disposition IN ('damaged','consumed')
    ) THEN RAISE(ABORT, 'no-parts settlement cannot include consumed or damaged units') END;
    SELECT CASE WHEN NEW.cancelled_parts_status = 'no_parts' AND NOT EXISTS (
        SELECT 1 FROM repair_part_issues i WHERE i.repair_id=NEW.id
    ) AND (trim(NEW.part_name) != '' OR COALESCE(NEW.parts_cost_minor,0) != 0)
        THEN RAISE(ABORT, 'unlinked historical part data cannot be declared as no parts') END;
    SELECT CASE WHEN NEW.cancelled_parts_status = 'no_parts' AND COALESCE(NEW.cancelled_parts_cost_minor,0) != 0
        THEN RAISE(ABORT, 'no-parts settlement cost must be zero') END;
END;
