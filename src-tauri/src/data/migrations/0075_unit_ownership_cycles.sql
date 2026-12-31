-- no-transaction
-- 0075: IMEI ownership cycles. The same device bought back used is a NEW
-- units row (cycle_no+1, previous_unit_id -> prior cycle), never a revival
-- of the sold row: the old cycle keeps its sale_line_id, so the old invoice
-- keeps its link and a return of it after the rebuy is refused explicitly
-- instead of restoring the new cycle / double-counting stock.
-- Global UNIQUE(imei)/UNIQUE(imei2) become in-stock-only uniqueness
-- (partial indexes + cross-column triggers), so historical cycles may
-- repeat an IMEI while two sellable devices never share one.
-- units is an FK parent (sale_lines.unit_id, damaged_stock.unit_id), so
-- the documented FK-off rebuild procedure of 0074 applies; every existing
-- row keeps its id and contents verbatim, as cycle 1.
PRAGMA foreign_keys = OFF;
BEGIN;
PRAGMA legacy_alter_table = ON;

CREATE TABLE units_new (
    id                   TEXT    PRIMARY KEY NOT NULL,
    product_id           TEXT    NOT NULL REFERENCES products (id) ON DELETE RESTRICT,
    imei                 TEXT    NOT NULL CHECK (
        length(imei) = 15
        AND imei GLOB '[0-9][0-9][0-9][0-9][0-9][0-9][0-9][0-9][0-9][0-9][0-9][0-9][0-9][0-9][0-9]'
    ),
    imei2                TEXT    NULL CHECK (
        imei2 IS NULL
        OR (
            length(imei2) = 15
            AND imei2 GLOB '[0-9][0-9][0-9][0-9][0-9][0-9][0-9][0-9][0-9][0-9][0-9][0-9][0-9][0-9][0-9]'
            AND imei2 <> imei
        )
    ),
    color                TEXT    NULL CHECK (
        color IS NULL
        OR (length(trim(color)) BETWEEN 1 AND 40 AND color = trim(color))
    ),
    unit_cost_minor      INTEGER NOT NULL CHECK (unit_cost_minor >= 0),
    status               TEXT    NOT NULL CHECK (status IN ('in_stock', 'sold', 'retired')),
    received_movement_id TEXT    NULL REFERENCES stock_movements (id) ON DELETE RESTRICT,
    sale_line_id         TEXT    NULL REFERENCES sale_lines (id) ON DELETE RESTRICT,
    retired_reason       TEXT    NULL CHECK (retired_reason IS NULL OR length(trim(retired_reason)) > 0),
    created_by           TEXT    NOT NULL REFERENCES users (id) ON DELETE RESTRICT,
    created_at           INTEGER NOT NULL,
    condition_grade      TEXT    NULL CHECK (condition_grade IS NULL OR condition_grade IN ('A', 'B', 'C')),
    battery_health_pct   INTEGER NULL CHECK (battery_health_pct IS NULL OR (battery_health_pct BETWEEN 1 AND 100)),
    accessories          TEXT    NULL CHECK (accessories IS NULL OR length(trim(accessories)) <= 240),
    seller_name          TEXT    NULL CHECK (seller_name IS NULL OR length(trim(seller_name)) <= 120),
    seller_phone         TEXT    NULL CHECK (seller_phone IS NULL OR length(trim(seller_phone)) <= 40),
    seller_national_id   TEXT    NULL CHECK (seller_national_id IS NULL OR (length(seller_national_id) = 14 AND seller_national_id GLOB '[0-9][0-9][0-9][0-9][0-9][0-9][0-9][0-9][0-9][0-9][0-9][0-9][0-9][0-9]')),
    intake_note          TEXT    NULL CHECK (intake_note IS NULL OR length(trim(intake_note)) <= 400),
    cycle_no             INTEGER NOT NULL DEFAULT 1 CHECK (cycle_no >= 1),
    -- Named `units`, not `units_new`: legacy_alter_table keeps references
    -- by name, so after the rename this self-reference lands on the new table.
    previous_unit_id     TEXT    NULL REFERENCES units (id) ON DELETE RESTRICT,
    CHECK (
        (status = 'in_stock' AND sale_line_id IS NULL AND retired_reason IS NULL)
        OR (status = 'sold' AND sale_line_id IS NOT NULL AND retired_reason IS NULL)
        OR (status = 'retired' AND retired_reason IS NOT NULL)
    ),
    CHECK ((cycle_no = 1 AND previous_unit_id IS NULL) OR cycle_no > 1)
);
INSERT INTO units_new
    (id, product_id, imei, imei2, color, unit_cost_minor, status,
     received_movement_id, sale_line_id, retired_reason, created_by, created_at,
     condition_grade, battery_health_pct, accessories,
     seller_name, seller_phone, seller_national_id, intake_note, cycle_no, previous_unit_id)
SELECT id, product_id, imei, imei2, color, unit_cost_minor, status,
       received_movement_id, sale_line_id, retired_reason, created_by, created_at,
       condition_grade, battery_health_pct, accessories,
       seller_name, seller_phone, seller_national_id, intake_note, 1, NULL
FROM units;
DROP TABLE units;
ALTER TABLE units_new RENAME TO units;

CREATE INDEX idx_units_product_status ON units (product_id, status, created_at, id);
CREATE INDEX idx_units_sale_line ON units (sale_line_id);
CREATE INDEX idx_units_imei_cycle ON units (imei, cycle_no DESC, created_at DESC);
CREATE INDEX idx_units_imei2_cycle ON units (imei2, cycle_no DESC, created_at DESC);
CREATE INDEX idx_units_previous ON units (previous_unit_id);
CREATE UNIQUE INDEX idx_units_in_stock_imei ON units (imei) WHERE status = 'in_stock';
CREATE UNIQUE INDEX idx_units_in_stock_imei2 ON units (imei2)
    WHERE status = 'in_stock' AND imei2 IS NOT NULL;

-- Cross-column guard the partial indexes cannot express: one sellable
-- device's IMEI2 must not equal another sellable device's IMEI (or IMEI2).
CREATE TRIGGER units_in_stock_imei_unique_insert
BEFORE INSERT ON units
WHEN NEW.status = 'in_stock' AND EXISTS (
    SELECT 1 FROM units u
    WHERE u.status = 'in_stock'
      AND (u.imei = NEW.imei OR u.imei2 = NEW.imei
           OR (NEW.imei2 IS NOT NULL AND (u.imei = NEW.imei2 OR u.imei2 = NEW.imei2)))
)
BEGIN
    SELECT RAISE(ABORT, 'imei already in stock');
END;
CREATE TRIGGER units_in_stock_imei_unique_update
BEFORE UPDATE ON units
WHEN NEW.status = 'in_stock' AND EXISTS (
    SELECT 1 FROM units u
    WHERE u.status = 'in_stock' AND u.id <> NEW.id
      AND (u.imei = NEW.imei OR u.imei2 = NEW.imei
           OR (NEW.imei2 IS NOT NULL AND (u.imei = NEW.imei2 OR u.imei2 = NEW.imei2)))
)
BEGIN
    SELECT RAISE(ABORT, 'imei already in stock');
END;

PRAGMA legacy_alter_table = OFF;
COMMIT;
PRAGMA foreign_keys = ON;
