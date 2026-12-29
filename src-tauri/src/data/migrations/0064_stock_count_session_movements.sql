-- 0064_stock_count_session_movements.sql
--
-- A stock count is a DOCUMENT too (2026-12-29: «الجرد» door + draft +
-- session). Every adjustment movement one count approval writes carries the
-- count session id in `document_id` and the reason/note in `note`, so
-- «جرد يوم كذا طلع إيه؟» is one ledger query instead of reconstructing it
-- from audit rows.
--
-- `0035` reserved `document_id`/`note` for receipts and enforced it with
-- two triggers. This migration only widens that rule: an `adjustment` may
-- carry `document_id` + `note` (the count session), while the supplier
-- paperwork (`document_ref`, `purchase_date`) stays receipt-only, and a
-- sale/reversal still carries none of it. No column is added, no row is
-- rewritten, and historical movements keep NULL exactly as written.
--
-- Purely additive in effect: two triggers are replaced by stricter-shaped
-- equivalents. No table is rebuilt and no PRAGMA is used, so this runs
-- inside the ordinary SQLx migration transaction.

DROP TRIGGER stock_movements_document_only_on_receipt;
DROP TRIGGER stock_movements_document_only_on_receipt_update;

CREATE TRIGGER stock_movements_document_only_on_receipt_or_adjustment
BEFORE INSERT ON stock_movements
WHEN (NEW.kind NOT IN ('receipt', 'adjustment')
      AND (NEW.document_id IS NOT NULL
           OR NEW.document_ref IS NOT NULL
           OR NEW.purchase_date IS NOT NULL
           OR NEW.note IS NOT NULL))
     OR (NEW.kind = 'adjustment'
         AND (NEW.document_ref IS NOT NULL
              OR NEW.purchase_date IS NOT NULL))
BEGIN
    SELECT RAISE(ABORT, 'only a receipt or a stock-count adjustment may carry a document');
END;

CREATE TRIGGER stock_movements_document_only_on_receipt_or_adjustment_update
BEFORE UPDATE ON stock_movements
WHEN (NEW.kind NOT IN ('receipt', 'adjustment')
      AND (NEW.document_id IS NOT NULL
           OR NEW.document_ref IS NOT NULL
           OR NEW.purchase_date IS NOT NULL
           OR NEW.note IS NOT NULL))
     OR (NEW.kind = 'adjustment'
         AND (NEW.document_ref IS NOT NULL
              OR NEW.purchase_date IS NOT NULL))
BEGIN
    SELECT RAISE(ABORT, 'only a receipt or a stock-count adjustment may carry a document');
END;
