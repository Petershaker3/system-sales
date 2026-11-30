-- Persist issue-request identity so a lost response can be retried without
-- applying a second inventory movement. A deliberate additional unit uses a
-- new request key.
CREATE TABLE repair_part_issue_requests (
    request_key TEXT PRIMARY KEY NOT NULL CHECK (length(trim(request_key)) BETWEEN 1 AND 80),
    repair_id TEXT NOT NULL REFERENCES repairs(id) ON DELETE RESTRICT,
    product_id TEXT NOT NULL REFERENCES products(id) ON DELETE RESTRICT,
    issue_id TEXT NOT NULL UNIQUE REFERENCES repair_part_issues(id) ON DELETE RESTRICT,
    created_at INTEGER NOT NULL CHECK (created_at > 0)
);

CREATE INDEX idx_repair_part_issue_requests_repair
    ON repair_part_issue_requests(repair_id, created_at, request_key);

CREATE TRIGGER repair_part_issue_requests_match_issue
BEFORE INSERT ON repair_part_issue_requests
WHEN NOT EXISTS (
    SELECT 1 FROM repair_part_issues i
     WHERE i.id = NEW.issue_id
       AND i.repair_id = NEW.repair_id
       AND i.product_id = NEW.product_id
)
BEGIN
    SELECT RAISE(ABORT, 'repair-part request must match its inventory issue');
END;

CREATE TRIGGER repair_part_issue_requests_append_only_update
BEFORE UPDATE ON repair_part_issue_requests
BEGIN SELECT RAISE(ABORT, 'repair-part request identities are append-only'); END;

CREATE TRIGGER repair_part_issue_requests_append_only_delete
BEFORE DELETE ON repair_part_issue_requests
BEGIN SELECT RAISE(ABORT, 'repair-part request identities are append-only'); END;

-- Do not reinterpret an old free-text/aggregate cost as the new inventory
-- ledger. Keep the old cost pending for explicit owner review.
CREATE TRIGGER repair_part_issues_reject_unreviewed_legacy_cost
BEFORE INSERT ON repair_part_issues
WHEN EXISTS (
    SELECT 1 FROM repairs r
     WHERE r.id = NEW.repair_id
       AND (trim(COALESCE(r.part_name, '')) <> '' OR COALESCE(r.parts_cost_minor, 0) <> 0)
)
BEGIN
    SELECT RAISE(ABORT, 'unreviewed historical repair-part cost must remain unresolved');
END;

CREATE TRIGGER repairs_reject_mixed_cost_after_linked_issue
BEFORE UPDATE OF part_name, parts_cost_minor ON repairs
WHEN EXISTS (SELECT 1 FROM repair_part_issues i WHERE i.repair_id=NEW.id)
 AND (trim(COALESCE(NEW.part_name, '')) <> ''
      OR (COALESCE(NEW.parts_cost_minor, 0) <> 0
          AND NOT (
              NEW.status IN ('delivered', 'cancelled')
              AND COALESCE(NEW.parts_cost_minor, 0) = COALESCE((
                  SELECT SUM(i.unit_cost_minor)
                    FROM repair_part_issues i
                   WHERE i.repair_id = NEW.id
              ), 0)
          )))
BEGIN
    SELECT RAISE(ABORT, 'linked repair-part costs must match issued inventory cost');
END;

CREATE TRIGGER repair_parts_settlement_rejects_mixed_legacy_cost
BEFORE UPDATE OF cancelled_parts_status, cancelled_parts_cost_minor ON repairs
WHEN NEW.cancelled_parts_status IS NOT NULL
 AND (trim(COALESCE(NEW.part_name, '')) <> ''
      OR (COALESCE(NEW.parts_cost_minor, 0) <> 0
          AND COALESCE(NEW.parts_cost_minor, 0) <> COALESCE((
              SELECT SUM(i.unit_cost_minor)
                FROM repair_part_issues i
               WHERE i.repair_id = NEW.id
          ), 0)))
 AND EXISTS (SELECT 1 FROM repair_part_issues i WHERE i.repair_id = NEW.id)
BEGIN
    SELECT RAISE(ABORT, 'linked repair-part cost must match issued inventory cost');
END;
