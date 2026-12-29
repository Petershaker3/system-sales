-- Migration 0063: cancellation refund provenance.
--
-- Purely additive nullable columns on `repairs`. Before this migration a
-- cancellation refund's destination was not recorded: the derived figures
-- assumed the money went back to the same source it came from (a cancelled
-- ticket's deposit and delivery remainder simply dropped out of the wallet
-- balance), and a payout whose source could not be proven stayed an
-- `uncertain_repair_refunds` gap. When the operator states where the
-- cancellation refund actually went (`refund_pay_method` /
-- `refund_wallet_id` on the cancel command), the destination is recorded
-- here and every derived figure follows the recorded destination instead:
-- a Vodafone deposit refunded in cash stays in the wallet and leaves the
-- drawer; a refund back to the wallet leaves the wallet. Historical rows
-- keep NULL here: no destination is invented for them and their figures
-- read exactly as before, uncertain gaps included.

ALTER TABLE repairs ADD COLUMN cancellation_refund_minor INTEGER NULL
    CHECK (cancellation_refund_minor IS NULL OR cancellation_refund_minor > 0);
ALTER TABLE repairs ADD COLUMN cancellation_refund_pay_method TEXT NULL
    CHECK (cancellation_refund_pay_method IS NULL
           OR cancellation_refund_pay_method IN ('cash', 'vf', 'instapay', 'card'));
ALTER TABLE repairs ADD COLUMN cancellation_refund_wallet_id TEXT NULL
    REFERENCES wallets (id) ON DELETE RESTRICT;
ALTER TABLE repairs ADD COLUMN cancellation_refunded_at INTEGER NULL
    CHECK (cancellation_refunded_at IS NULL OR cancellation_refunded_at >= 0);
ALTER TABLE repairs ADD COLUMN cancellation_refunded_by TEXT NULL
    REFERENCES users (id) ON DELETE RESTRICT;

CREATE INDEX idx_repairs_cancellation_refunded_at
    ON repairs (cancellation_refunded_at);
