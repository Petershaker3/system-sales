-- 0065_wallets_customer_request.sql
-- Wallets redesign: a customer wallet operation may name the customer's
-- number (`customer_number`, optional — a deposit/withdrawal still records
-- without one), and every operation may carry the client's idempotency
-- identity (`request_id`) so a retried save returns the operation already
-- recorded instead of posting the money twice. Purely additive: historical
-- rows keep NULL in both columns and read exactly as before.

ALTER TABLE wallet_ops ADD COLUMN customer_number TEXT NULL
    CHECK (customer_number IS NULL OR (length(customer_number) BETWEEN 7 AND 21));
ALTER TABLE wallet_ops ADD COLUMN request_id TEXT NULL
    CHECK (request_id IS NULL OR (length(trim(request_id)) > 0 AND length(request_id) <= 128));

-- One operation per client request, ever. NULLs (every historical row and
-- any caller that sends no identity) never collide.
CREATE UNIQUE INDEX idx_wallet_ops_request_id
    ON wallet_ops (request_id) WHERE request_id IS NOT NULL;

-- The void-only immutability trigger (`0024`) predates both columns; widen
-- it so a void transition cannot rewrite who the operation was for or which
-- request recorded it. Same rule, two more columns.
DROP TRIGGER wallet_ops_only_void_transition;
CREATE TRIGGER wallet_ops_only_void_transition
BEFORE UPDATE ON wallet_ops
BEGIN
    SELECT RAISE(ABORT, 'voided wallet operation is immutable')
    WHERE OLD.voided_at IS NOT NULL;
    SELECT RAISE(ABORT, 'wallet operation core fields are immutable')
    WHERE NEW.id <> OLD.id
       OR COALESCE(NEW.wallet_id, '') <> COALESCE(OLD.wallet_id, '')
       OR COALESCE(NEW.to_wallet_id, '') <> COALESCE(OLD.to_wallet_id, '')
       OR NEW.kind <> OLD.kind
       OR COALESCE(NEW.via, '') <> COALESCE(OLD.via, '')
       OR COALESCE(NEW.service_type, '') <> COALESCE(OLD.service_type, '')
       OR COALESCE(NEW.reference, '') <> COALESCE(OLD.reference, '')
       OR COALESCE(NEW.customer_number, '') <> COALESCE(OLD.customer_number, '')
       OR COALESCE(NEW.request_id, '') <> COALESCE(OLD.request_id, '')
       OR NEW.amount_minor <> OLD.amount_minor
       OR NEW.fee_minor <> OLD.fee_minor
       OR COALESCE(NEW.note, '') <> COALESCE(OLD.note, '')
       OR NEW.created_by <> OLD.created_by
       OR NEW.created_at <> OLD.created_at
       OR NEW.voided_at IS NULL;
END;
