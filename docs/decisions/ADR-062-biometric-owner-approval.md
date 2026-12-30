# ADR-062 — Biometric owner approval from a designated phone

Status: proposed on `feat/biometric-approval` (owner's idea, 2026-12-30:
"the PC asks, my phone approves with fingerprint/face, I never type the
PIN in front of anyone"). Not merged; the owner decides after trying it.
Builds on ADR-017 §3 (PIN approval bound to the exact operation, `0068`)
and ADR-061 (per-device companion credentials, `0067`).

## Decision

1. **Designated approvers only.** In settings (الأجهزة والطابعة) the owner
   marks a paired handset «يوافق بالبصمة». Designation requires a manager
   account (never the open till, never a seller), that manager holding a
   PIN, and a handset that holds a per-device credential (it scanned a
   pairing QR — a hand-typed label cannot be marked). The designation
   answers for that manager account; unpairing clears it. A seller's
   status DTO masks the designation like it masks the pairing codes.
2. **The request.** When a sensitive operation needs approval and at
   least one designated approver could answer, the PC opens a request:
   operation kind/target/amount (the same descriptor `0068` binds), an
   Arabic description generated in Rust from the closed kind vocabulary,
   a one-time nonce, the operation hash (SHA-256 over nonce + exact
   operation, absence included), and a 75-second expiry. The waiting
   prompt shows which handset(s) it went to, a countdown, and a cancel
   button — and the PIN pad stays on screen the whole time. No approver
   phone (or the open shop) means no request and no error: the PIN prompt
   stands alone exactly as before. The system never depends on the phone.
3. **The phone prompt.** A designated handset polling the PC is shown
   exactly what is being approved and its amount, big, with approve and
   reject. Nothing else crosses: no customer name, no target id. A
   non-designated phone (a seller's included) is answered `null` and
   learns nothing. Approving runs the native Android `BiometricPrompt`
   (in-repo Tauri plugin, `androidx.biometric`) — fingerprint or face,
   **biometric only**: `DEVICE_CREDENTIAL` is deliberately not allowed,
   because typing the phone PIN at the counter is what this exists to
   avoid; the fallback is the PIN on the PC, and the prompt's negative
   button says so. Rejecting needs no biometric (the safe direction).
4. **The signed decision.** The phone returns HMAC (device secret) over
   request id + decision + operation hash, inside the usual
   signed-request envelope (timestamp, nonce, body hash). The PC verifies
   envelope, designated-approver status (manager still active, still
   holding a PIN), pending-and-unexpired, operation hash recomputed from
   the stored operation, and the decision signature — all fail-closed,
   and every refusal except expiry leaves the request pending so an
   attacker can neither approve nor kill it. Approval stamps the very
   session that asked, bound to the exact operation, in the same
   transaction that consumes the request; the operation then spends it
   once, exactly like a PIN approval. Replay dies at both layers
   (envelope nonce, consumed request).
5. **Audit.** Grants and refusals write the existing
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
- **Presence gate, not cryptographic binding.** The biometric prompt
  gates the app flow; the decision signature is then made by the app's
  Rust side from the stored device secret. Someone with the unlocked
  phone and the app open is the owner as far as this can tell — the same
  trust as the paired credential itself. Binding the signature to a
  Keystore key that only the biometric unlocks is future hardening, not
  claimed here.
- **Weak biometrics admitted.** `BIOMETRIC_WEAK` admits fingerprint and
  face including sensors Android classifies weak (many face-unlock
  implementations). A shop that wants strong-only can tighten the
  authenticator constant in the plugin; the PIN fallback covers phones
  that then cannot answer.
- **Polling, not push.** The phone asks every few seconds while the
  capture screen is open; a locked phone in a pocket does not ring.
  The 75-second window and the always-visible PIN pad are sized for that.

## Verification

Protocol behaviour (designated-only, seller attacker, replay, expiry,
amount-hash tamper, wrong signature, rejection, cancellation, no
approver → PIN only, designation guards, audit method/device) is covered
by `tests/integration/biometric_approval.rs` against real SQLite and the
real LAN handler. The Kotlin prompt is compiled by the Android CI job.
**Unproven until the owner tries it on his handset:** the prompt
appearing, fingerprint/face success and failure, and the end-to-end
timing on the shop Wi-Fi. The browser demo simulates approve/reject with
buttons labelled «تجربة» — no signature exists there and none is claimed.
