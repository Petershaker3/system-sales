-- Migration 0060: merchants become a quick list, and a supplier delivery
-- becomes a purchase invoice with a balance (stock redesign, owner request).
--
-- WHAT THIS ADDS
--
-- 1. `suppliers`: the merchant quick list. `name_key` is the normalised
--    (trimmed, lower-cased) name and is UNIQUE, so «النور» typed twice — or
--    with different spacing/case — is one merchant, never two. `name` keeps
--    the spelling the operator first typed. Phone and note are optional
--    labels; nothing here is money.
-- 2. `products.supplier_id`: the item's default merchant — who it usually
--    comes from. Nullable: an item nobody has sourced yet names nobody.
-- 3. `purchase_invoices`: one whole supplier delivery as one document, with
--    its total and what was paid against it. The balance owed is always
--    derived (`total_minor - paid_minor`), never stored, so it cannot drift
--    from the two figures it comes from. `supplier_name` is a snapshot of the
--    merchant's name as it read on the day, so renaming a merchant later
--    cannot rewrite an old invoice. `supplier_id` may be NULL: a delivery
--    from nobody named is still a purchase with a balance.
-- 4. `stock_movements.supplier_id` / `purchase_invoice_id`: the link from a
--    receipt line to its merchant and its invoice. The old `supplier_name`
--    snapshot column (`0014`) is untouched and keeps being written.
--
-- BACKFILL, AND WHAT IT DELIBERATELY DOES NOT DO
--
-- Merchants are backfilled from the DISTINCT supplier names history already
-- recorded on receipt movements, and those movements are linked by the
-- normalised name. That is naming what already happened, not inventing a
-- trade: no quantity, no cost, no total and no balance is created or changed
-- by this migration, and historical figures read exactly as they did before.
--
-- One exclusion: a used handset's seller was written into `supplier_name`
-- (`create_used_phone`), and a person who sold the shop one phone is not a
-- merchant. Those movements are distinguishable — the unit they received
-- carries a condition grade or a seller name, which a new-phone unit never
-- does — so they neither create a merchant nor get linked. If the same name
-- also delivered real stock, the merchant is created from that delivery and
-- only the used-phone movement stays unlinked.
--
-- No `purchase_invoices` are backfilled. History recorded deliveries, not
-- what was paid against them; inventing invoices would invent balances owed.
-- `products.supplier_id` is likewise left NULL: an item's default merchant is
-- a choice going forward, not a guess from its last delivery.
--
-- The movement link is the only UPDATE `stock_movements` will ever see, so
-- the append-only trigger is taken down for its duration and put back,
-- unchanged, in this same file — the same exception `0030` made. The new
-- columns get the same receipt-only guards `supplier_name` has (`0014`), and
-- opening stock may name neither a merchant nor an invoice (`0020`): it is
-- what was already on the shelf, not a purchase.
--
-- Purely additive. No table is rebuilt and no PRAGMA is used, so this runs
-- inside the ordinary SQLx migration transaction.

CREATE TABLE suppliers (
    id         TEXT    PRIMARY KEY NOT NULL,
    name       TEXT    NOT NULL CHECK (
        length(name) BETWEEN 1 AND 120 AND name = trim(name)
    ),
    -- The identity of a merchant for the quick list: one row per normalised
    -- name, however the operator capitalised or spaced it when typing.
    name_key   TEXT    NOT NULL UNIQUE CHECK (
        length(name_key) BETWEEN 1 AND 120 AND name_key = trim(name_key)
    ),
    phone      TEXT    NULL CHECK (
        phone IS NULL OR (length(phone) BETWEEN 1 AND 40 AND phone = trim(phone))
    ),
    note       TEXT    NULL CHECK (
        note IS NULL OR (length(note) BETWEEN 1 AND 300 AND note = trim(note))
    ),
    created_by TEXT    NOT NULL REFERENCES users (id) ON DELETE RESTRICT,
    created_at INTEGER NOT NULL,
    updated_by TEXT    NOT NULL REFERENCES users (id) ON DELETE RESTRICT,
    updated_at INTEGER NOT NULL
);

CREATE TABLE purchase_invoices (
    id            TEXT    PRIMARY KEY NOT NULL,
    supplier_id   TEXT    NULL REFERENCES suppliers (id) ON DELETE RESTRICT,
    -- Snapshot, not a join: the name as it read on the invoice's day.
    supplier_name TEXT    NULL CHECK (
        supplier_name IS NULL
        OR (length(supplier_name) BETWEEN 1 AND 120
            AND supplier_name = trim(supplier_name))
    ),
    document_ref  TEXT    NULL CHECK (
        document_ref IS NULL
        OR (length(document_ref) BETWEEN 1 AND 60
            AND document_ref = trim(document_ref))
    ),
    purchase_date TEXT    NULL CHECK (
        purchase_date IS NULL
        OR (length(purchase_date) = 10
            AND purchase_date GLOB '[0-9][0-9][0-9][0-9]-[0-9][0-9]-[0-9][0-9]')
    ),
    total_minor   INTEGER NOT NULL CHECK (total_minor >= 0),
    -- What was handed over against this invoice. Never more than the total:
    -- overpaying a supplier is a different fact and gets its own record when
    -- the shop asks for one, not a negative balance here.
    paid_minor    INTEGER NOT NULL DEFAULT 0
        CHECK (paid_minor >= 0 AND paid_minor <= total_minor),
    note          TEXT    NULL CHECK (
        note IS NULL OR (length(note) BETWEEN 1 AND 300 AND note = trim(note))
    ),
    created_by    TEXT    NOT NULL REFERENCES users (id) ON DELETE RESTRICT,
    created_at    INTEGER NOT NULL
);

CREATE INDEX idx_purchase_invoices_supplier
    ON purchase_invoices (supplier_id, created_at DESC, id DESC);
CREATE INDEX idx_purchase_invoices_created
    ON purchase_invoices (created_at DESC, id DESC);

-- The item's default merchant. NULL is «not sourced yet», the one spelling.
ALTER TABLE products ADD COLUMN supplier_id TEXT NULL
    REFERENCES suppliers (id) ON DELETE RESTRICT;

CREATE INDEX idx_products_supplier ON products (supplier_id);

ALTER TABLE stock_movements ADD COLUMN supplier_id TEXT NULL
    REFERENCES suppliers (id) ON DELETE RESTRICT;

ALTER TABLE stock_movements ADD COLUMN purchase_invoice_id TEXT NULL
    REFERENCES purchase_invoices (id) ON DELETE RESTRICT;

CREATE INDEX idx_stock_movements_supplier ON stock_movements (supplier_id);
CREATE INDEX idx_stock_movements_purchase_invoice
    ON stock_movements (purchase_invoice_id);

-- Only a receipt is a purchase, so only a receipt may name its merchant or
-- its invoice — the same rule `0014` put on the name snapshot.
CREATE TRIGGER stock_movements_supplier_link_only_on_receipt
BEFORE INSERT ON stock_movements
WHEN NEW.kind <> 'receipt'
     AND (NEW.supplier_id IS NOT NULL OR NEW.purchase_invoice_id IS NOT NULL)
BEGIN
    SELECT RAISE(ABORT, 'only a receipt may link a supplier or purchase invoice');
END;

CREATE TRIGGER stock_movements_supplier_link_only_on_receipt_update
BEFORE UPDATE ON stock_movements
WHEN NEW.kind <> 'receipt'
     AND (NEW.supplier_id IS NOT NULL OR NEW.purchase_invoice_id IS NOT NULL)
BEGIN
    SELECT RAISE(ABORT, 'only a receipt may link a supplier or purchase invoice');
END;

-- Opening stock is not a purchase (`0020`), so it links to no merchant and
-- no invoice either.
CREATE TRIGGER stock_movements_opening_has_no_supplier_link
BEFORE INSERT ON stock_movements
WHEN NEW.receipt_kind = 'opening'
     AND (NEW.supplier_id IS NOT NULL OR NEW.purchase_invoice_id IS NOT NULL)
BEGIN
    SELECT RAISE(ABORT, 'opening stock may not link a supplier or purchase invoice');
END;

CREATE TRIGGER stock_movements_opening_has_no_supplier_link_update
BEFORE UPDATE ON stock_movements
WHEN NEW.receipt_kind = 'opening'
     AND (NEW.supplier_id IS NOT NULL OR NEW.purchase_invoice_id IS NOT NULL)
BEGIN
    SELECT RAISE(ABORT, 'opening stock may not link a supplier or purchase invoice');
END;

-- Backfill the merchant list from the names history already recorded.
-- A receipt that received a used handset (its unit carries a grade or a
-- seller) named a person, not a merchant, and is excluded. The merchant
-- takes the spelling, actor and moment of its earliest such delivery.
INSERT INTO suppliers (id, name, name_key, phone, note,
                       created_by, created_at, updated_by, updated_at)
SELECT
    lower(hex(randomblob(4))) || '-' || lower(hex(randomblob(2))) || '-7' ||
        substr(lower(hex(randomblob(2))), 2) || '-' ||
        substr('89ab', abs(random()) % 4 + 1, 1) ||
        substr(lower(hex(randomblob(2))), 2) || '-' ||
        lower(hex(randomblob(6))),
    first.supplier_name,
    first.name_key,
    NULL,
    NULL,
    first.actor_id,
    first.occurred_at,
    first.actor_id,
    first.occurred_at
FROM (
    SELECT m.supplier_name,
           lower(trim(m.supplier_name)) AS name_key,
           m.actor_id,
           m.occurred_at,
           ROW_NUMBER() OVER (
               PARTITION BY lower(trim(m.supplier_name))
               ORDER BY m.occurred_at ASC, m.id ASC
           ) AS rn
      FROM stock_movements m
     WHERE m.kind = 'receipt'
       AND m.supplier_name IS NOT NULL
       AND (m.receipt_kind IS NULL OR m.receipt_kind = 'supplier')
       AND NOT EXISTS (
               SELECT 1 FROM units u
                WHERE u.received_movement_id = m.id
                  AND (u.condition_grade IS NOT NULL OR u.seller_name IS NOT NULL)
           )
) first
WHERE first.rn = 1;

-- Link those historical receipts to their merchant by the normalised name.
-- The snapshot text itself is not touched, and no figure moves.
DROP TRIGGER stock_movements_no_update;

UPDATE stock_movements
   SET supplier_id = (
       SELECT s.id FROM suppliers s
        WHERE s.name_key = lower(trim(stock_movements.supplier_name))
   )
 WHERE kind = 'receipt'
   AND supplier_name IS NOT NULL
   AND (receipt_kind IS NULL OR receipt_kind = 'supplier')
   AND NOT EXISTS (
           SELECT 1 FROM units u
            WHERE u.received_movement_id = stock_movements.id
              AND (u.condition_grade IS NOT NULL OR u.seller_name IS NOT NULL)
       );

CREATE TRIGGER stock_movements_no_update
BEFORE UPDATE ON stock_movements
BEGIN
    SELECT RAISE(ABORT, 'stock_movements is append-only');
END;
