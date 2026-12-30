-- `0068`: an owner PIN approval is bound to the operation it was granted
-- for (security review §6). Three nullable columns on `sessions`, beside
-- `approved_by` / `approved_at`: the operation kind (closed vocabulary in
-- `domain::identity::approval_kind`), and where both sides know them
-- exactly, the target and the amount in minor units.
--
-- Additive only. A session row written before this migration reads back
-- with NULLs: an unbound approval, which no sensitive operation will spend
-- any more — the owner simply approves again, for the named operation.
-- `0067` is reserved for the companion pairing work and intentionally
-- skipped here; the two branches meet at merge.
ALTER TABLE sessions ADD COLUMN approved_operation_kind TEXT;
ALTER TABLE sessions ADD COLUMN approved_operation_target TEXT;
ALTER TABLE sessions ADD COLUMN approved_operation_amount_minor INTEGER;
