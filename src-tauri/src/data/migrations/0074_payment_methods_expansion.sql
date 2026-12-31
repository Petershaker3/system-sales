-- no-transaction
-- 0074: sale payment methods expansion. Etisalat/Orange/WE/bank wallets can
-- receive sale payments linked to their wallet balance, and a trade-in
-- device credit is its own payment kind ('tradein'), never drawer cash.
-- Historical rows are copied verbatim; only CHECK lists widen.
--
-- Both rebuilt tables are FK parents with live child rows (wallet_ops,
-- sale_payments, provenance/reviews, ...). SQLite's documented rebuild
-- procedure therefore applies: foreign_keys OFF *before* BEGIN (the pragma
-- is a no-op inside a transaction, and defer_foreign_keys does not forgive
-- dropping a parent table -- the deferred violation still fails COMMIT even
-- after the table is recreated under the same name with the same ids, which
-- is exactly how this migration first failed on a populated schema-68 DB).
-- The explicit BEGIN/COMMIT keeps the rebuild atomic; foreign_keys is
-- restored ON after COMMIT, and a failed migration aborts db::open, so the
-- pool (and its FK-off connection) is dropped rather than handed out.
PRAGMA foreign_keys = OFF;
BEGIN;
PRAGMA legacy_alter_table = ON;

CREATE TABLE wallets_new (
    id TEXT PRIMARY KEY CHECK (length(trim(id)) > 0 AND length(id) <= 64),
    name TEXT NOT NULL CHECK (length(trim(name)) > 0 AND length(name) <= 80),
    number TEXT NOT NULL DEFAULT '' CHECK (length(number) <= 80),
    color TEXT NOT NULL DEFAULT '#1d4f91' CHECK (color GLOB '#[0-9A-Fa-f][0-9A-Fa-f][0-9A-Fa-f][0-9A-Fa-f][0-9A-Fa-f][0-9A-Fa-f]'),
    opening_balance_minor INTEGER NOT NULL DEFAULT 0 CHECK (opening_balance_minor >= 0),
    min_alert_minor INTEGER NOT NULL DEFAULT 0 CHECK (min_alert_minor >= 0),
    max_limit_minor INTEGER NOT NULL DEFAULT 0 CHECK (max_limit_minor >= 0),
    daily_limit_minor INTEGER NOT NULL DEFAULT 0 CHECK (daily_limit_minor >= 0),
    pay_method TEXT NULL CHECK (pay_method IS NULL OR pay_method IN ('vf', 'instapay', 'et', 'orange', 'we', 'bank')),
    sort INTEGER NOT NULL DEFAULT 0,
    hidden INTEGER NOT NULL DEFAULT 0 CHECK (hidden IN (0, 1)),
    is_custom INTEGER NOT NULL DEFAULT 0 CHECK (is_custom IN (0, 1)),
    created_at INTEGER NOT NULL CHECK (created_at >= 0),
    company TEXT NULL CHECK (company IS NULL OR (length(trim(company)) > 0 AND length(company) <= 80)),
    monthly_limit_minor INTEGER NOT NULL DEFAULT 0 CHECK (monthly_limit_minor >= 0),
    fee_mode TEXT NOT NULL DEFAULT 'global' CHECK (fee_mode IN ('global','fixed','percent','tiers')),
    fee_fixed_minor INTEGER NOT NULL DEFAULT 0 CHECK (fee_fixed_minor >= 0),
    fee_percent_bp INTEGER NOT NULL DEFAULT 0 CHECK (fee_percent_bp BETWEEN 0 AND 10000),
    fee_min_minor INTEGER NOT NULL DEFAULT 0 CHECK (fee_min_minor >= 0),
    fee_tiers TEXT NOT NULL DEFAULT '' CHECK (length(fee_tiers) <= 200)
) STRICT;
INSERT INTO wallets_new SELECT * FROM wallets;
DROP TABLE wallets;
ALTER TABLE wallets_new RENAME TO wallets;
CREATE INDEX idx_wallets_sort ON wallets(sort ASC, id ASC);
CREATE INDEX idx_wallets_company ON wallets (company, sort ASC, id ASC);
CREATE TRIGGER wallets_no_delete_default_or_used
BEFORE DELETE ON wallets
BEGIN
    SELECT RAISE(ABORT, 'default wallets cannot be deleted; hide them instead')
    WHERE OLD.is_custom = 0;
    SELECT RAISE(ABORT, 'wallet with recorded operations cannot be deleted')
    WHERE EXISTS (
        SELECT 1 FROM wallet_ops WHERE wallet_id = OLD.id OR to_wallet_id = OLD.id
    );
END;
-- The seeded Etisalat/Orange/WE wallets now receive their own sale payments.
UPDATE wallets SET pay_method = 'et' WHERE id = 'et' AND pay_method IS NULL;
UPDATE wallets SET pay_method = 'orange' WHERE id = 'or' AND pay_method IS NULL;
UPDATE wallets SET pay_method = 'we' WHERE id = 'we' AND pay_method IS NULL;
INSERT OR IGNORE INTO wallets
    (id, name, number, color, opening_balance_minor, min_alert_minor,
     max_limit_minor, daily_limit_minor, pay_method, sort, hidden, is_custom, created_at)
VALUES ('bank', 'محفظة بنكية / تحويل بنكي', '', '#14532d', 0, 0, 0, 0, 'bank', 6, 0, 0, 0);

CREATE TABLE sale_payments_new (
    id            TEXT    PRIMARY KEY NOT NULL,
    sale_id       TEXT    NOT NULL REFERENCES sales (id) ON DELETE RESTRICT,
    payment_no    INTEGER NOT NULL CHECK (payment_no > 0),
    method        TEXT    NOT NULL
                    CHECK (method IN ('cash', 'vf', 'instapay', 'card', 'install', 'credit',
                                      'et', 'orange', 'we', 'bank', 'tradein')),
    amount_minor  INTEGER NOT NULL CHECK (amount_minor >= 0),
    reference     TEXT    NULL
                    CHECK (reference IS NULL OR (length(trim(reference)) > 0 AND length(reference) <= 120)),
    occurred_at   INTEGER NOT NULL,
    wallet_id     TEXT    NULL REFERENCES wallets (id),
    effective_wallet_id TEXT NULL REFERENCES wallets(id),
    UNIQUE (sale_id, payment_no)
);
INSERT INTO sale_payments_new SELECT * FROM sale_payments;
DROP TABLE sale_payments;
ALTER TABLE sale_payments_new RENAME TO sale_payments;
CREATE INDEX idx_sale_payments_sale ON sale_payments (sale_id);
CREATE INDEX idx_sale_payments_method_occurred ON sale_payments (method, occurred_at);
CREATE INDEX idx_sale_payments_effective_wallet ON sale_payments(effective_wallet_id);
CREATE TRIGGER sale_payments_credit_requires_customer
BEFORE INSERT ON sale_payments
WHEN NEW.method = 'credit'
 AND (SELECT customer_id FROM sales WHERE id = NEW.sale_id) IS NULL
BEGIN
    SELECT RAISE(ABORT, 'credit payment requires a linked customer on the sale');
END;
CREATE TRIGGER sale_payments_no_delete
BEFORE DELETE ON sale_payments
BEGIN
    SELECT RAISE(ABORT, 'sale_payments is append-only');
END;
CREATE TRIGGER sale_wallet_provenance_on_insert AFTER INSERT ON sale_payments
WHEN NEW.wallet_id IS NOT NULL AND NEW.method IN ('vf','instapay','et','orange','we','bank')
 AND (SELECT kind FROM sales WHERE id=NEW.sale_id) = 'sale'
BEGIN
    INSERT INTO sale_wallet_provenance(payment_id,wallet_id,kind)
    VALUES(NEW.id,NEW.wallet_id,'recorded_on_sale');
END;
CREATE TRIGGER sale_payments_wallet_matches_method BEFORE INSERT ON sale_payments
WHEN NEW.wallet_id IS NOT NULL
 AND COALESCE((SELECT w.pay_method FROM wallets w WHERE w.id=NEW.wallet_id),'') <> NEW.method
 AND NOT EXISTS (
    SELECT 1 FROM sales reversal JOIN sale_payments original ON original.sale_id=reversal.reverses_sale_id
    JOIN sale_effective_wallet_attribution e ON e.payment_id=original.id AND e.wallet_id=NEW.wallet_id
    WHERE reversal.id=NEW.sale_id AND reversal.kind='reversal' AND original.method=NEW.method
 )
BEGIN SELECT RAISE(ABORT,'wallet must receive method or match reviewed original'); END;
CREATE TRIGGER cash_sale_payment_post AFTER INSERT ON sale_payments
WHEN NEW.method='cash' AND NEW.amount_minor>0
BEGIN
 INSERT INTO cash_source_postings(source_kind,source_id,shift_id,drawer_id,signed_minor,actor_id,occurred_at)
 SELECT 'sale_payment',NEW.id,sh.id,sd.drawer_id,CASE s.kind WHEN 'sale' THEN NEW.amount_minor ELSE -NEW.amount_minor END,s.sold_by,NEW.occurred_at
 FROM sales s LEFT JOIN shifts sh ON sh.status='open' AND NEW.occurred_at >= sh.opened_at LEFT JOIN shift_drawers sd ON sd.shift_id=sh.id WHERE s.id=NEW.sale_id;
END;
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
CREATE TRIGGER sale_payments_effective_wallet_on_insert
AFTER INSERT ON sale_payments
BEGIN
  UPDATE sale_payments SET effective_wallet_id = NEW.wallet_id WHERE id = NEW.id;
END;

DROP VIEW IF EXISTS sale_effective_wallet_attribution;
CREATE VIEW sale_effective_wallet_attribution AS
SELECT p.id AS payment_id,
       COALESCE(v.wallet_id,
         (SELECT r.wallet_id FROM sale_wallet_reviews r
          WHERE r.payment_id=p.id AND r.sequence=(SELECT MAX(r2.sequence) FROM sale_wallet_reviews r2 WHERE r2.payment_id=p.id)
            AND r.action='confirm')) AS wallet_id
FROM sale_payments p
JOIN sales s ON s.id=p.sale_id AND s.kind='sale'
LEFT JOIN sale_wallet_provenance v ON v.payment_id=p.id
WHERE p.method IN ('vf','instapay','et','orange','we','bank');

PRAGMA legacy_alter_table = OFF;
COMMIT;
PRAGMA foreign_keys = ON;
