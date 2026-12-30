# ADR-061 — Companion pairing security and durable intake

Status: accepted (owner approved starting the security/pairing fixes,
2026-12-30). Supersedes the pairing/credential parts of ADR-037/ADR-042;
the link shape (desktop hosts, phone dials, QR pairing) is unchanged.

## Context

The security review of 2026-12-30 (§§2, 3, 11) found: shipped default
pairing/remote codes (`PAIR-8787` / `RMT-9042`), rotation derived from
UUIDv7, a name-based block-list that renaming bypassed, sellers able to
read the codes and pending intakes, `ping` leaking the shop name, open
CORS, no rate limiting — and, worst, LAN drafts staged in memory and only
persisted when the desktop next read the panel, after the phone had
already been told 202.

## Decision

1. **No default codes.** Pairing and remote codes are CSPRNG
   (`PAIR-XXXX-XXXX-XXXX`, ~60 bits), minted on first owner use and saved.
   The pairing code is single-use with a 10-minute window; the remote code
   re-mints after 30 days and whenever the relay is switched on. Legacy
   defaults stored in an old database are refused outright.
2. **Pairing by proof.** The phone never sends the code: it sends an HMAC
   proof keyed by SHA-256(code). The desktop returns a fresh 32-byte
   per-device secret wrapped with XChaCha20-Poly1305 under a key derived
   from the code, so only a reader of the QR can unwrap it. Only the
   SHA-256 of the device secret is stored on the desktop
   (`companion_devices`, migration `0067`).
3. **Per-device HMAC afterwards.** Hello/intake carry
   `X-Companion-Device/Timestamp/Nonce/Signature`; the signature covers
   method, path, timestamp, nonce and body hash, keyed by the device
   secret's SHA-256. Nonces are recorded (`companion_nonces`) so a
   captured request cannot be replayed inside its ±5-minute window. The
   shared code alone authenticates nothing after pairing.
4. **Revocation is the device row.** Unpairing stamps `revoked_at`;
   renaming the handset does not bypass it. Manual "pair" in the panel
   records a label and issues no credential.
5. **Durable before ACK.** A signed intake is committed to
   `companion_intakes` in a transaction before the 202, keyed by draft
   id: resends are the same draft, the inbox survives a PC restart, and
   decided rows stay as the consumed record. Client-claimed `product_id`
   is cleared at intake; resolution is by barcode or the owner's earlier
   desktop resolution. Expense acceptance is idempotent by intake id
   (`expenses.companion_request_id`, unique where present).
6. **Seller DTO split in the backend.** A seller's status carries empty
   codes/payloads and no pending intakes. `ping` names no shop or port.
   CORS echoes only the app's own WebView/loopback origins, never `*`.
   Auth failures are rate-limited per source IP (5 per 5 minutes → 429).
   Proof/signature comparisons are constant-time.
7. **Legacy state migrates once.** Pre-0067 devices/intakes in
   `app_settings` move into the new tables (devices name-only, intakes
   pending with resolved product preserved, pair codes cleared) and the
   old keys are deleted. Legacy phones must scan one fresh QR.

## Why HMAC, not TLS, on the LAN

The desktop has no public name and no CA-issued certificate, so TLS means
a self-signed certificate the Android companion must pin from the QR.
That is a bigger, more fragile trust bootstrap — certificate rotation
breaks every paired phone — and it solves neither code guessing nor
replay. HMAC signing gives authentication, integrity and replay
resistance, and pairing exposes neither the code nor the device secret to
a passive listener.

Residuals, accepted and documented:

- **No confidentiality.** A passive listener on the shop Wi-Fi can read
  draft contents (costs, IMEIs, photos).
- The stored secret hash is also the HMAC key, so a copy of the database
  can sign as a device until it is revoked (it cannot recover the secret).
- The phone stores its device secret in the app database, protected by
  the Android sandbox, not the keystore.
- A phone clock skewed more than 5 minutes cannot sign; the Arabic error
  tells the user to re-scan, and fixing the clock fixes it.

## Consequences

- QR pairing stays one scan; the payload format is unchanged, with the
  shop name truncated to 12 chars inside the payload so the longer code
  keeps the QR scannable (verified by decoder tests).
- Rotating the pairing code invalidates the old QR only; paired phones
  keep working. Stopping a phone is unpairing it.
- Migration `0067` is additive only; no historical row or calculation
  changes.
