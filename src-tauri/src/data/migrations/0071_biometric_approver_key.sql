-- `0071`: the biometric decision is signed by an Android Keystore key, not
-- by the paired device secret (external review P0 on `0070`/`ADR-062`).
--
-- Additive columns, one deliberate clearing:
--   * `companion_devices.approver_public_key` — the base64 SPKI DER of the
--     handset's EC P-256 Keystore public key. The private half never leaves
--     the phone and Android only lets it sign after a fresh strong-biometric
--     prompt, so an approval signature cannot be produced by app code alone.
--   * `companion_devices.approver_key_registered_at` — when that key was
--     registered over the signed LAN envelope.
--   * Every existing designation is cleared. A `0070` designation was made
--     without a registered key and without the owner-PIN step designation
--     now requires, so upgrading must not carry it forward: the owner
--     re-designates (key registered first, then PIN on the PC), or the PIN
--     prompt simply stands alone as before. No calculation changes.

ALTER TABLE companion_devices ADD COLUMN approver_public_key TEXT NULL
    CHECK (approver_public_key IS NULL
        OR (length(trim(approver_public_key)) > 0
            AND length(approver_public_key) <= 512));
ALTER TABLE companion_devices ADD COLUMN approver_key_registered_at INTEGER NULL;

UPDATE companion_devices SET approval_enabled = 0, approver_user_id = NULL;
