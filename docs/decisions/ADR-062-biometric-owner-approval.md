# ADR-062 — Biometric owner approval from a designated phone

Status: proposed on `feat/biometric-approval` (owner's idea, 2026-12-30:
"the PC asks, my phone approves with fingerprint/face, I never type the
PIN in front of anyone"). Not merged; the owner decides after trying it.
Builds on ADR-017 §3 (PIN approval bound to the exact operation, `0068`)
and ADR-061 (per-device companion credentials, `0067`).

**Revised after external review (P0):** as first built (`0070`) the
biometric prompt was only a UI gate — JS could call the Rust decide
command directly and Rust HMAC-signed the decision from the device
secret, no finger involved. That is fixed in `0071`: the decision
signature is now ECDSA from an Android Keystore key that Android only
unlocks inside a fresh strong-biometric prompt, so a signature is
impossible without the biometric. The HMAC device-secret envelope stays
as transport authentication only; it signs no decisions.

## Decision

1. **The approver key.** The phone generates an EC P-256 key in the
   Android Keystore (fixed alias, `PURPOSE_SIGN`, `DIGEST_SHA256`,
   `setUserAuthenticationRequired(true)` with **no** validity duration —
   per-use authentication — and
   `setInvalidatedByBiometricEnrollment(true)`). The private key never
   leaves the Keystore. From the capture screen («تفعيل مفتاح البصمة»)
   the phone registers the public key (base64 SPKI DER) with the PC over
   the signed LAN envelope (`POST /api/companion/approval/register-key`);
   the PC validates it parses as P-256, stores it (`0071`), and answers
   with its SHA-256 fingerprint, which settings shows the owner.
   Registering the same key is idempotent; registering a **different**
   key (e.g. after a new finger/face enrollment invalidated the old one)
   clears any designation in the same transaction.
2. **Designation needs the PIN.** In settings (الأجهزة والطابعة) the
   owner marks a paired handset «يوافق بالبصمة». Enabling requires a
   manager account (never the open till, never a seller), a handset with
   a credential **and** a registered approver key, that manager holding
   a PIN, and a **fresh PIN approval bound to exactly this designation**
   (`device_approver_designate`, target = device id), consumed in the
   same transaction that marks the device. The kind deliberately has no
   biometric description, so no biometric request can be opened for it:
   a phone can never designate itself. The designation answers for the
   manager whose PIN approved it; unpairing clears it (and the key). A
   seller's status DTO masks the designation and the key fingerprint
   like it masks the pairing codes. `0071` clears every `0070`
   designation on upgrade — they were made without a key and without
   this PIN step, so the owner re-designates or the PIN stands alone.
3. **The request.** When a sensitive operation needs approval and at
   least one designated approver (key registered, manager still active
   with a PIN) could answer, the PC opens a request: operation
   kind/target/amount (the same descriptor `0068` binds), an Arabic
   description generated in Rust from the closed kind vocabulary, a
   one-time nonce, the operation hash (SHA-256 over nonce + exact
   operation, absence included), and a 75-second expiry. The waiting
   prompt shows which handset(s) it went to, a countdown, and a cancel
   button — and the PIN pad stays on screen the whole time. No approver
   phone (or the open shop) means no request and no error: the PIN prompt
   stands alone exactly as before. The system never depends on the phone.
4. **The phone prompt.** A designated handset polling the PC is shown
   exactly what is being approved and its amount, big, with approve and
   reject. Nothing else crosses: no customer name, no target id. A
   non-designated phone (a seller's included) is answered `null` and
   learns nothing. Approving runs the native Android `BiometricPrompt`
   (in-repo Tauri plugin, `androidx.biometric`) with the signing
   operation as its `CryptoObject` — **`BIOMETRIC_STRONG` only** (was
   `BIOMETRIC_WEAK` in `0070`; a CryptoObject signature demands strong,
   and a weak face unlock must not approve money movement). A phone with
   no strong biometric answers unavailable and the PIN on the PC covers
   it. `DEVICE_CREDENTIAL` is deliberately not allowed either: typing
   the phone PIN at the counter is what this exists to avoid; the
   prompt's negative button says the PIN is on the PC.
5. **The signed decision.** An approval carries the ECDSA signature
   (SHA256withECDSA, base64 DER) over the canonical challenge
   `biometric-approval-v2\n{request_id}\n{decision}\n{operation_hash}\n{device_id}`,
   inside the usual signed-request envelope (timestamp, nonce, body
   hash). The PC rebuilds the challenge from stored rows and verifies:
   envelope, designated-approver status (registered key present, manager
   still active, still holding a PIN), pending-and-unexpired, operation
   hash recomputed from the stored operation, and the ECDSA signature
   under the registered key — all fail-closed, and every refusal except
   expiry leaves the request pending so an attacker can neither approve
   nor kill it. Missing, HMAC-shaped, wrong-key and wrong-challenge
   signatures are all refused the same way. A **rejection** carries no
   biometric signature: refusing is the safe direction, the envelope
   already proves the designated handset sent it, and demanding a
   fingerprint to say no would only push owners toward approving.
   Approval stamps the very session that asked, bound to the exact
   operation, in the same transaction that consumes the request; the
   operation then spends it once, exactly like a PIN approval. Replay
   dies at both layers (envelope nonce, consumed request).
6. **PIN wins the race.** Granting a PIN approval cancels the session's
   pending biometric requests in the same transaction, so the phone
   cannot approve moments later and re-grant behind the PIN's back
   (a late decide answers 409).
7. **Audit.** Grants and refusals write the existing
   `owner_approval_granted` / `owner_approval_failed` events with
   `method: "biometric" | "pin"` and, for biometric, the device id and
   name. The session row carries `approved_method` /
   `approved_device_name` beside the `0068` columns (`0070`, additive;
   existing devices read back unable to approve).

## Limits, stated plainly

- **Signed, not encrypted.** As with companion drafts (ADR-061), the LAN
  transport is plain HTTP with HMAC authentication. A passive listener
  on the shop Wi-Fi can read the description and amount of a request; it
  cannot forge, replay or alter a decision. The payload is kept minimal
  for exactly this reason.
- **Strong biometrics only.** Phones whose face unlock is classified
  weak, or with no fingerprint sensor, cannot approve — by design; the
  PIN fallback covers them. Enrolling a new finger/face invalidates the
  approver key: the phone must re-register («تفعيل مفتاح البصمة») and
  the owner must re-designate with the PIN. That friction is the point:
  a new biometric on the handset is a new approver until the owner says
  otherwise.
- **The unlocked phone is still the owner.** Someone holding the owner's
  unlocked phone can tap approve and present… their own finger, which
  the prompt rejects — the signature needs an enrolled biometric. What
  remains is social: the owner approving what the screen shows. The
  amount and description are shown big for exactly that.
- **Polling, not push.** The phone asks every few seconds while the
  capture screen is open; a locked phone in a pocket does not ring.
  The 75-second window and the always-visible PIN pad are sized for that.

## Verification

Protocol behaviour (designation needs key + PIN and spends it once,
designation kind opens no biometric request, designated-only, seller
attacker, **direct decide with no signature / HMAC-from-device-secret /
wrong key / signature over a different amount, request or device**,
key-change clears designation, same-key idempotent, replay, expiry,
unsigned rejection, cancellation, PIN grant cancelling the pending
request, no approver → PIN only, audit method/device) is covered by
`tests/integration/biometric_approval.rs` against real SQLite and the
real LAN handler, with a test P-256 key standing in for the Keystore
key (same SPKI registration, same DER signatures). The Kotlin
Keystore/prompt code is compiled by the Android CI job. **Unproven
until the owner tries it on his handset:** Keystore key generation and
per-use unlock, the prompt appearing, fingerprint/face success and
failure, enrollment-invalidation behaviour, and the end-to-end timing
on the shop Wi-Fi. The browser demo simulates approve/reject and key
registration with values labelled «تجربة» — no key and no signature
exist there and none is claimed.
