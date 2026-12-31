-- 0076: a freshly paired handset is pending until the owner approves the
-- link on the PC (manager + fresh PIN). Scanning the QR only proves the
-- phone saw the code; it grants no intake/approval access by itself.
-- Devices paired before this migration were already trusted in use, so
-- they are grandfathered as approved at their pairing time.
ALTER TABLE companion_devices ADD COLUMN link_approved_at INTEGER NULL
    CHECK (link_approved_at IS NULL OR link_approved_at > 0);
UPDATE companion_devices SET link_approved_at = paired_at
    WHERE secret_hash IS NOT NULL;
