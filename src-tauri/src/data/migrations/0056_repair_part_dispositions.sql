-- Record inventory-backed repair parts and their evidence-backed cancellation fate.
-- Historical free-text part names and aggregate costs are intentionally not linked.

-- The prior marker did not describe a disposition; NULL represents a still-open review.
UPDATE repairs SET cancelled_parts_status = NULL WHERE cancelled_parts_status = 'unknown';

CREATE TRIGGER repairs_reject_unknown_parts_status_insert
BEFORE INSERT ON repairs
WHEN NEW.cancelled_parts_status = 'unknown'
BEGIN SELECT RAISE(ABORT, 'repair parts settlement requires evidence-backed dispositions'); END;

CREATE TRIGGER repairs_reject_unknown_parts_status_update
BEFORE UPDATE OF cancelled_parts_status ON repairs
WHEN NEW.cancelled_parts_status = 'unknown'
BEGIN SELECT RAISE(ABORT, 'repair parts settlement requires evidence-backed dispositions'); END;

CREATE TABLE repair_part_issues (
    id TEXT PRIMARY KEY NOT NULL,
    repair_id TEXT NOT NULL REFERENCES repairs(id) ON DELETE RESTRICT,
    product_id TEXT NOT NULL REFERENCES products(id) ON DELETE RESTRICT,
    stock_movement_id TEXT NOT NULL UNIQUE REFERENCES stock_movements(id) ON DELETE RESTRICT,
    unit_cost_minor INTEGER NOT NULL CHECK (unit_cost_minor >= 0),
    issued_by TEXT NOT NULL REFERENCES users(id) ON DELETE RESTRICT,
    issued_at INTEGER NOT NULL
);

CREATE INDEX idx_repair_part_issues_repair ON repair_part_issues(repair_id, issued_at);
CREATE INDEX idx_repair_part_issues_product ON repair_part_issues(product_id, issued_at);

CREATE TRIGGER repair_part_issue_movement_matches
BEFORE INSERT ON repair_part_issues
WHEN NOT EXISTS (
    SELECT 1
      FROM stock_movements m
      JOIN repairs r ON r.id = NEW.repair_id
      JOIN products p ON p.id = NEW.product_id
     WHERE m.id = NEW.stock_movement_id
       AND m.product_id = NEW.product_id
       AND m.kind = 'adjustment'
       AND m.quantity_delta = -1
       AND m.cost_delta_minor = -NEW.unit_cost_minor
       AND m.actor_id = NEW.issued_by
       AND m.occurred_at = NEW.issued_at
       AND r.status NOT IN ('cancelled', 'delivered')
       AND p.disposition = 'quantity'
)
BEGIN
    SELECT RAISE(ABORT, 'repair part issue must reference its matching stock removal');
END;

CREATE TRIGGER repair_part_issues_append_only_update
BEFORE UPDATE ON repair_part_issues
BEGIN SELECT RAISE(ABORT, 'repair part issues are append-only'); END;
CREATE TRIGGER repair_part_issues_append_only_delete
BEFORE DELETE ON repair_part_issues
BEGIN SELECT RAISE(ABORT, 'repair part issues are append-only'); END;

CREATE TABLE repair_part_dispositions (
    id TEXT PRIMARY KEY NOT NULL,
    issue_id TEXT NOT NULL UNIQUE REFERENCES repair_part_issues(id) ON DELETE RESTRICT,
    disposition TEXT NOT NULL CHECK (disposition IN ('sellable_return', 'damaged', 'consumed')),
    evidence TEXT NOT NULL CHECK (length(trim(evidence)) BETWEEN 1 AND 1000),
    unit_cost_minor INTEGER NOT NULL CHECK (unit_cost_minor >= 0),
    stock_movement_id TEXT UNIQUE REFERENCES stock_movements(id) ON DELETE RESTRICT,
    actor_id TEXT NOT NULL REFERENCES users(id) ON DELETE RESTRICT,
    occurred_at INTEGER NOT NULL,
    CHECK ((disposition = 'sellable_return' AND stock_movement_id IS NOT NULL)
        OR (disposition IN ('damaged', 'consumed') AND stock_movement_id IS NULL))
);

CREATE INDEX idx_repair_part_dispositions_kind_time
    ON repair_part_dispositions(disposition, occurred_at);

CREATE TRIGGER repairs_cancelled_parts_settlement_requires_complete_evidence
BEFORE UPDATE OF cancelled_parts_status, cancelled_parts_cost_minor ON repairs
WHEN NEW.status = 'cancelled' AND NEW.cancelled_parts_status IS NOT NULL
BEGIN
    SELECT CASE WHEN NEW.cancelled_parts_status NOT IN ('no_parts', 'used')
        THEN RAISE(ABORT, 'cancelled parts settlement status is invalid') END;

    SELECT CASE WHEN NEW.cancelled_parts_status = 'used' AND NOT EXISTS (
        SELECT 1
          FROM repair_part_issues i
          JOIN repair_part_dispositions d ON d.issue_id = i.id
         WHERE i.repair_id = NEW.id AND d.disposition IN ('damaged','consumed')
    ) THEN RAISE(ABORT, 'used settlement requires a documented consumed or damaged issue') END;

    SELECT CASE WHEN NEW.cancelled_parts_status = 'used' AND EXISTS (
        SELECT 1 FROM repair_part_issues i
         WHERE i.repair_id = NEW.id
           AND NOT EXISTS (SELECT 1 FROM repair_part_dispositions d WHERE d.issue_id = i.id)
    ) THEN RAISE(ABORT, 'used settlement requires every issued unit to be documented') END;

    SELECT CASE WHEN NEW.cancelled_parts_status = 'used' AND NEW.cancelled_parts_cost_minor != COALESCE((
        SELECT SUM(i.unit_cost_minor)
          FROM repair_part_issues i
          JOIN repair_part_dispositions d ON d.issue_id = i.id
         WHERE i.repair_id = NEW.id AND d.disposition IN ('damaged','consumed')
    ), 0) THEN RAISE(ABORT, 'used settlement cost must match documented dispositions') END;

    SELECT CASE WHEN NEW.cancelled_parts_status = 'no_parts' AND EXISTS (
        SELECT 1 FROM repair_part_issues i
         WHERE i.repair_id = NEW.id
           AND NOT EXISTS (SELECT 1 FROM repair_part_dispositions d WHERE d.issue_id = i.id)
    ) THEN RAISE(ABORT, 'no-parts settlement requires all issued units to be resolved') END;

    SELECT CASE WHEN NEW.cancelled_parts_status = 'no_parts' AND EXISTS (
        SELECT 1 FROM repair_part_issues i
          JOIN repair_part_dispositions d ON d.issue_id = i.id
         WHERE i.repair_id = NEW.id AND d.disposition IN ('damaged','consumed')
    ) THEN RAISE(ABORT, 'no-parts settlement cannot include consumed or damaged units') END;

    SELECT CASE WHEN NEW.cancelled_parts_status = 'no_parts' AND NOT EXISTS (
        SELECT 1 FROM repair_part_issues i WHERE i.repair_id = NEW.id
    ) AND (trim(NEW.part_name) != '' OR COALESCE(NEW.parts_cost_minor, 0) != 0)
        THEN RAISE(ABORT, 'unlinked historical part data cannot be declared as no parts') END;

    SELECT CASE WHEN NEW.cancelled_parts_status = 'no_parts' AND COALESCE(NEW.cancelled_parts_cost_minor, 0) != 0
        THEN RAISE(ABORT, 'no-parts settlement cost must be zero') END;
END;

CREATE TRIGGER repair_part_disposition_evidence_and_movement
BEFORE INSERT ON repair_part_dispositions
BEGIN
    SELECT CASE WHEN NOT EXISTS (
        SELECT 1
          FROM repair_part_issues i
          JOIN repairs r ON r.id = i.repair_id
         WHERE i.id = NEW.issue_id
           AND r.status = 'cancelled'
           AND i.unit_cost_minor = NEW.unit_cost_minor
    ) THEN RAISE(ABORT, 'repair part disposition requires a cancelled repair and recorded issue cost') END;

    SELECT CASE WHEN NEW.disposition = 'sellable_return' AND NOT EXISTS (
        SELECT 1
          FROM repair_part_issues i
          JOIN stock_movements original ON original.id = i.stock_movement_id
          JOIN stock_movements returned ON returned.id = NEW.stock_movement_id
         WHERE i.id = NEW.issue_id
           AND returned.product_id = i.product_id
           AND returned.kind = 'adjustment'
           AND returned.quantity_delta = 1
           AND returned.cost_delta_minor = NEW.unit_cost_minor
           AND returned.unit_cost_minor = NEW.unit_cost_minor
           AND returned.reverses_movement_id = original.id
           AND returned.actor_id = NEW.actor_id
           AND returned.occurred_at = NEW.occurred_at
    ) THEN RAISE(ABORT, 'sellable return must reverse the recorded issue movement at its cost') END;
END;

CREATE TABLE repair_damaged_stock (
    disposition_id TEXT PRIMARY KEY NOT NULL
        REFERENCES repair_part_dispositions(id) ON DELETE RESTRICT,
    product_id TEXT NOT NULL REFERENCES products(id) ON DELETE RESTRICT,
    quantity INTEGER NOT NULL DEFAULT 1 CHECK (quantity = 1),
    unit_cost_minor INTEGER NOT NULL CHECK (unit_cost_minor >= 0),
    evidence TEXT NOT NULL CHECK (length(trim(evidence)) BETWEEN 1 AND 1000),
    recorded_by TEXT NOT NULL REFERENCES users(id) ON DELETE RESTRICT,
    recorded_at INTEGER NOT NULL
);

CREATE TABLE repair_part_losses (
    disposition_id TEXT PRIMARY KEY NOT NULL
        REFERENCES repair_part_dispositions(id) ON DELETE RESTRICT,
    repair_id TEXT NOT NULL REFERENCES repairs(id) ON DELETE RESTRICT,
    product_id TEXT NOT NULL REFERENCES products(id) ON DELETE RESTRICT,
    amount_minor INTEGER NOT NULL CHECK (amount_minor >= 0),
    evidence TEXT NOT NULL CHECK (length(trim(evidence)) BETWEEN 1 AND 1000),
    recorded_by TEXT NOT NULL REFERENCES users(id) ON DELETE RESTRICT,
    recorded_at INTEGER NOT NULL
);

CREATE TRIGGER repair_damaged_stock_matches_disposition
BEFORE INSERT ON repair_damaged_stock
WHEN NOT EXISTS (
    SELECT 1
      FROM repair_part_dispositions d
      JOIN repair_part_issues i ON i.id = d.issue_id
     WHERE d.id = NEW.disposition_id
       AND d.disposition = 'damaged'
       AND i.product_id = NEW.product_id
       AND d.unit_cost_minor = NEW.unit_cost_minor
       AND d.evidence = NEW.evidence
       AND d.actor_id = NEW.recorded_by
       AND d.occurred_at = NEW.recorded_at
)
BEGIN SELECT RAISE(ABORT, 'damaged stock must match its documented disposition'); END;

CREATE TRIGGER repair_part_loss_matches_disposition
BEFORE INSERT ON repair_part_losses
WHEN NOT EXISTS (
    SELECT 1
      FROM repair_part_dispositions d
      JOIN repair_part_issues i ON i.id = d.issue_id
     WHERE d.id = NEW.disposition_id
       AND d.disposition = 'damaged'
       AND i.repair_id = NEW.repair_id
       AND i.product_id = NEW.product_id
       AND d.unit_cost_minor = NEW.amount_minor
       AND d.evidence = NEW.evidence
       AND d.actor_id = NEW.recorded_by
       AND d.occurred_at = NEW.recorded_at
)
BEGIN SELECT RAISE(ABORT, 'repair part loss must match its documented disposition'); END;

CREATE TRIGGER repair_part_dispositions_append_only_update
BEFORE UPDATE ON repair_part_dispositions
BEGIN SELECT RAISE(ABORT, 'repair part dispositions are append-only'); END;
CREATE TRIGGER repair_part_dispositions_append_only_delete
BEFORE DELETE ON repair_part_dispositions
BEGIN SELECT RAISE(ABORT, 'repair part dispositions are append-only'); END;
CREATE TRIGGER repair_damaged_stock_append_only_update
BEFORE UPDATE ON repair_damaged_stock
BEGIN SELECT RAISE(ABORT, 'repair damaged stock is append-only'); END;
CREATE TRIGGER repair_damaged_stock_append_only_delete
BEFORE DELETE ON repair_damaged_stock
BEGIN SELECT RAISE(ABORT, 'repair damaged stock is append-only'); END;
CREATE TRIGGER repair_part_losses_append_only_update
BEFORE UPDATE ON repair_part_losses
BEGIN SELECT RAISE(ABORT, 'repair part losses are append-only'); END;
CREATE TRIGGER repair_part_losses_append_only_delete
BEFORE DELETE ON repair_part_losses
BEGIN SELECT RAISE(ABORT, 'repair part losses are append-only'); END;

CREATE TRIGGER repair_part_damaged_and_loss_rows
AFTER INSERT ON repair_part_dispositions
WHEN NEW.disposition = 'damaged'
BEGIN
    INSERT INTO repair_damaged_stock
        (disposition_id, product_id, quantity, unit_cost_minor, evidence, recorded_by, recorded_at)
    SELECT NEW.id, i.product_id, 1, NEW.unit_cost_minor, NEW.evidence, NEW.actor_id, NEW.occurred_at
      FROM repair_part_issues i WHERE i.id = NEW.issue_id;

    INSERT INTO repair_part_losses
        (disposition_id, repair_id, product_id, amount_minor, evidence, recorded_by, recorded_at)
    SELECT NEW.id, i.repair_id, i.product_id, NEW.unit_cost_minor, NEW.evidence, NEW.actor_id, NEW.occurred_at
      FROM repair_part_issues i WHERE i.id = NEW.issue_id;
END;
