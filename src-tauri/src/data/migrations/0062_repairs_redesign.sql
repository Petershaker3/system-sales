-- Migration 0062: repairs redesign (owner-approved intake/completion layout).
--
-- Purely additive: nullable/defaulted columns on `repairs` plus two new
-- tables. No existing row is rewritten, no historical figure moves, and the
-- legacy part fields (`part_name`, `part_supplier`, `parts_cost_minor`,
-- `due_label`) keep their exact historical meaning. A ticket that gains
-- `repair_part_lines` rows is a line ticket: its lines are the truth for
-- parts cost and the legacy fields stay empty, so nothing double-counts.
--
-- Deposit/refund provenance columns are part of the same additive step:
-- before this migration a Vodafone deposit at intake was accepted but its
-- method/wallet were overwritten at delivery, so the wallet never received
-- the deposit. New tickets record where the deposit actually landed
-- (`deposit_pay_method`/`deposit_wallet_id`) and, when the final price is
-- below the deposit, the explicit refund that went back
-- (`refund_*`). Historical rows keep NULL there: their deposit source is
-- not invented, and every derived figure reads exactly as before.
-- `original_estimated_price_minor` freezes the first quoted estimate so a
-- later price increase can be checked against the customer's approval;
-- historical rows keep NULL and fall back to their current estimate.

ALTER TABLE repairs ADD COLUMN brand_id TEXT NULL
    REFERENCES brands (id) ON DELETE RESTRICT;
ALTER TABLE repairs ADD COLUMN model_name TEXT NULL
    CHECK (model_name IS NULL OR (length(model_name) BETWEEN 1 AND 160
           AND model_name = trim(model_name)));
ALTER TABLE repairs ADD COLUMN device_condition TEXT NOT NULL DEFAULT ''
    CHECK (length(device_condition) <= 240);
ALTER TABLE repairs ADD COLUMN due_at INTEGER NULL
    CHECK (due_at IS NULL OR due_at >= 0);
ALTER TABLE repairs ADD COLUMN ready_at INTEGER NULL
    CHECK (ready_at IS NULL OR ready_at >= 0);
ALTER TABLE repairs ADD COLUMN waiting_reason TEXT NULL
    CHECK (waiting_reason IS NULL OR waiting_reason IN ('part', 'approval'));
ALTER TABLE repairs ADD COLUMN approved_price_minor INTEGER NULL
    CHECK (approved_price_minor IS NULL OR approved_price_minor >= 0);
ALTER TABLE repairs ADD COLUMN approved_at INTEGER NULL
    CHECK (approved_at IS NULL OR approved_at >= 0);
ALTER TABLE repairs ADD COLUMN approved_by TEXT NULL
    REFERENCES users (id) ON DELETE RESTRICT;
ALTER TABLE repairs ADD COLUMN approval_method TEXT NULL
    CHECK (approval_method IS NULL
           OR approval_method IN ('whatsapp', 'call', 'in_shop'));
ALTER TABLE repairs ADD COLUMN original_estimated_price_minor INTEGER NULL
    CHECK (original_estimated_price_minor IS NULL
           OR original_estimated_price_minor >= 0);
ALTER TABLE repairs ADD COLUMN deposit_pay_method TEXT NULL
    CHECK (deposit_pay_method IS NULL
           OR deposit_pay_method IN ('cash', 'vf', 'instapay', 'card'));
ALTER TABLE repairs ADD COLUMN deposit_wallet_id TEXT NULL
    REFERENCES wallets (id) ON DELETE RESTRICT;
ALTER TABLE repairs ADD COLUMN refund_minor INTEGER NULL
    CHECK (refund_minor IS NULL OR refund_minor > 0);
ALTER TABLE repairs ADD COLUMN refund_pay_method TEXT NULL
    CHECK (refund_pay_method IS NULL
           OR refund_pay_method IN ('cash', 'vf', 'instapay', 'card'));
ALTER TABLE repairs ADD COLUMN refund_wallet_id TEXT NULL
    REFERENCES wallets (id) ON DELETE RESTRICT;
ALTER TABLE repairs ADD COLUMN refunded_at INTEGER NULL
    CHECK (refunded_at IS NULL OR refunded_at >= 0);
ALTER TABLE repairs ADD COLUMN refunded_by TEXT NULL
    REFERENCES users (id) ON DELETE RESTRICT;

CREATE INDEX idx_repairs_due_at ON repairs (due_at);
CREATE INDEX idx_repairs_brand ON repairs (brand_id);

-- Fault chips the shop reuses, stored once instead of per machine.
-- Deleting a preset is hiding it (`hidden = 1`); history keeps its text.
CREATE TABLE repair_fault_presets (
    id           TEXT    PRIMARY KEY NOT NULL,
    label        TEXT    NOT NULL COLLATE NOCASE CHECK (
        length(label) BETWEEN 1 AND 120 AND label = trim(label)
    ),
    service_kind TEXT    NOT NULL CHECK (service_kind IN ('hardware', 'software')),
    sort_order   INTEGER NOT NULL DEFAULT 0,
    hidden       INTEGER NOT NULL DEFAULT 0 CHECK (hidden IN (0, 1)),
    created_by   TEXT    NOT NULL REFERENCES users (id) ON DELETE RESTRICT,
    created_at   INTEGER NOT NULL CHECK (created_at >= 0),
    UNIQUE (label, service_kind)
) STRICT;

-- One expected/used/removed part on a ticket. `expected` is paper only:
-- no expense, no stock movement, no parts cost until completion confirms
-- it as `used`. `removed` rows are kept, never deleted, so the ticket
-- still shows what was planned and then dropped.
CREATE TABLE repair_part_lines (
    id            TEXT    PRIMARY KEY NOT NULL,
    repair_id     TEXT    NOT NULL REFERENCES repairs (id) ON DELETE RESTRICT,
    state         TEXT    NOT NULL CHECK (state IN ('expected', 'used', 'removed')),
    part_name     TEXT    NOT NULL CHECK (
        length(part_name) BETWEEN 1 AND 120 AND part_name = trim(part_name)
    ),
    price_minor   INTEGER NOT NULL DEFAULT 0 CHECK (price_minor >= 0),
    supplier_id   TEXT    NULL REFERENCES suppliers (id) ON DELETE RESTRICT,
    supplier_name TEXT    NOT NULL DEFAULT '' CHECK (length(supplier_name) <= 120),
    product_id    TEXT    NULL REFERENCES products (id) ON DELETE RESTRICT,
    created_by    TEXT    NOT NULL REFERENCES users (id) ON DELETE RESTRICT,
    created_at    INTEGER NOT NULL CHECK (created_at >= 0),
    confirmed_by  TEXT    NULL REFERENCES users (id) ON DELETE RESTRICT,
    confirmed_at  INTEGER NULL CHECK (confirmed_at IS NULL OR confirmed_at >= 0),
    removed_by    TEXT    NULL REFERENCES users (id) ON DELETE RESTRICT,
    removed_at    INTEGER NULL CHECK (removed_at IS NULL OR removed_at >= 0)
) STRICT;

CREATE INDEX idx_repair_part_lines_repair
    ON repair_part_lines (repair_id, created_at ASC, id ASC);

-- Append-only record of a deposit correction made through the classified
-- edit command. The original intake posting is immutable, so the delta is
-- its own fact: cash deltas join the shift's repair cash events, wallet
-- deltas are already reflected by the derived wallet balance reading
-- `deposit_minor` + `deposit_wallet_id`.
CREATE TABLE repair_money_adjustments (
    id           TEXT    PRIMARY KEY NOT NULL,
    repair_id    TEXT    NOT NULL REFERENCES repairs (id) ON DELETE RESTRICT,
    kind         TEXT    NOT NULL CHECK (kind IN ('deposit_delta')),
    signed_minor INTEGER NOT NULL CHECK (signed_minor <> 0),
    pay_method   TEXT    NOT NULL CHECK (
        pay_method IN ('cash', 'vf', 'instapay', 'card')
    ),
    wallet_id    TEXT    NULL REFERENCES wallets (id) ON DELETE RESTRICT,
    shift_id     TEXT    NULL REFERENCES shifts (id) ON DELETE RESTRICT,
    drawer_id    TEXT    NULL REFERENCES cash_drawers (id) ON DELETE RESTRICT,
    actor_id     TEXT    NOT NULL REFERENCES users (id) ON DELETE RESTRICT,
    occurred_at  INTEGER NOT NULL CHECK (occurred_at >= 0)
) STRICT;

CREATE INDEX idx_repair_money_adjustments_repair
    ON repair_money_adjustments (repair_id, occurred_at ASC, id ASC);

CREATE TRIGGER repair_money_adjustments_no_update
BEFORE UPDATE ON repair_money_adjustments
BEGIN
    SELECT RAISE(ABORT, 'repair money adjustments are append-only');
END;

CREATE TRIGGER repair_money_adjustments_no_delete
BEFORE DELETE ON repair_money_adjustments
BEGIN
    SELECT RAISE(ABORT, 'repair money adjustments are append-only');
END;

-- The `0057` guard keeps a legacy ticket's typed part cost from mixing
-- with stock-issued cost. A line ticket is exempt: its lines are the
-- validated truth (service-side), and its parts cost is the used lines'
-- sum, which may legitimately include a supplier part beside a stock part.
DROP TRIGGER repairs_reject_mixed_cost_after_linked_issue;
CREATE TRIGGER repairs_reject_mixed_cost_after_linked_issue
BEFORE UPDATE OF part_name, parts_cost_minor ON repairs
WHEN EXISTS (SELECT 1 FROM repair_part_issues i WHERE i.repair_id=NEW.id)
 AND NOT EXISTS (SELECT 1 FROM repair_part_lines l WHERE l.repair_id=NEW.id)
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
