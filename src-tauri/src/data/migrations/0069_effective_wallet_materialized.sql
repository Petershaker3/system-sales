-- `0069`: materialise the effective wallet of a sale payment.
--
-- Wallet balances used to join the `sale_effective_wallet_attribution`
-- view (a correlated subquery per payment) and scan all of history for
-- every wallet, three times per overview. Measured on a year-size seed
-- (20,000 payments, 10 wallets): ~113ms for one wallet, ~3.45s for the
-- balance+day+period component of one overview, growing forever. The
-- naive one-query GROUP BY over the view measured 23.7s (planner trap),
-- so the fix is a materialised column plus an index, maintained by
-- triggers so every write path (recorded sale, manager review
-- confirm/revoke) stays in sync without service changes.
--
-- Semantics are exactly the old reading:
--   sale + vf/instapay: provenance wallet, else latest confirm review
--                       wallet, else the recorded wallet_id;
--   anything else:      the recorded wallet_id.
-- The view itself is kept for the validation triggers that read it.
-- Additive only; no historical figure changes (backfill below is the
-- same expression the balance queries used).
ALTER TABLE sale_payments ADD COLUMN effective_wallet_id TEXT NULL REFERENCES wallets(id);

-- sale_payments is append-only (0021): the backfill and the sync triggers
-- below are the one sanctioned update, so the guard is narrowed to forbid
-- changing any recorded column while allowing effective_wallet_id alone
-- to move (same drop/backfill/recreate shape as 0030).
DROP TRIGGER sale_payments_no_update;

UPDATE sale_payments SET effective_wallet_id = CASE
  WHEN method IN ('vf','instapay')
       AND (SELECT kind FROM sales WHERE id = sale_payments.sale_id) = 'sale'
  THEN COALESCE(
    (SELECT v.wallet_id FROM sale_wallet_provenance v WHERE v.payment_id = sale_payments.id),
    (SELECT r.wallet_id FROM sale_wallet_reviews r
      WHERE r.payment_id = sale_payments.id AND r.action = 'confirm'
        AND r.sequence = (SELECT MAX(r2.sequence) FROM sale_wallet_reviews r2
                           WHERE r2.payment_id = sale_payments.id)),
    wallet_id)
  ELSE wallet_id END;

CREATE TRIGGER sale_payments_no_update
BEFORE UPDATE ON sale_payments
WHEN NEW.id IS NOT OLD.id
  OR NEW.sale_id IS NOT OLD.sale_id
  OR NEW.payment_no IS NOT OLD.payment_no
  OR NEW.method IS NOT OLD.method
  OR NEW.amount_minor IS NOT OLD.amount_minor
  OR NEW.reference IS NOT OLD.reference
  OR NEW.occurred_at IS NOT OLD.occurred_at
  OR NEW.wallet_id IS NOT OLD.wallet_id
BEGIN
    SELECT RAISE(ABORT, 'sale_payments is append-only');
END;

CREATE INDEX idx_sale_payments_effective_wallet
  ON sale_payments(effective_wallet_id);
CREATE INDEX idx_customer_ledger_wallet
  ON customer_ledger(wallet_id);
CREATE INDEX idx_repairs_pay_wallet ON repairs(pay_wallet_id);
CREATE INDEX idx_repairs_deposit_wallet ON repairs(deposit_wallet_id);
CREATE INDEX idx_repairs_refund_wallet ON repairs(refund_wallet_id);
CREATE INDEX idx_repairs_cancellation_refund_wallet
  ON repairs(cancellation_refund_wallet_id);

-- New payment: effective starts as the recorded wallet. The provenance
-- trigger (0043) fires on the same insert; its row then re-points the
-- column through the provenance trigger below (same value in practice,
-- but the column must follow provenance, not the recorded field).
CREATE TRIGGER sale_payments_effective_wallet_on_insert
AFTER INSERT ON sale_payments
BEGIN
  UPDATE sale_payments SET effective_wallet_id = NEW.wallet_id WHERE id = NEW.id;
END;

CREATE TRIGGER sale_wallet_provenance_effective_wallet
AFTER INSERT ON sale_wallet_provenance
BEGIN
  UPDATE sale_payments SET effective_wallet_id = NEW.wallet_id WHERE id = NEW.payment_id;
END;

-- Manager review: confirm attributes to the reviewed wallet, revoke
-- falls back to the recorded wallet (provenance rows cannot be reviewed,
-- enforced by sale_wallet_review_validate).
CREATE TRIGGER sale_wallet_review_effective_wallet
AFTER INSERT ON sale_wallet_reviews
BEGIN
  UPDATE sale_payments
     SET effective_wallet_id = CASE WHEN NEW.action = 'confirm'
                                    THEN NEW.wallet_id ELSE wallet_id END
   WHERE id = NEW.payment_id;
END;
