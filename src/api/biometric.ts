// The native biometric approver key + prompt (`0071`, ADR-062), via the
// in-repo Tauri plugin.
//
// The signature that approves an operation is made by an EC P-256 private
// key inside the Android Keystore, unlocked by the system BiometricPrompt
// (strong biometric only, no device-credential fallback: the PIN on the
// PC is the fallback and stays on screen while the phone is being asked).
// Nothing in this layer — or in Rust — can produce that signature without
// the owner's finger/face; this module only carries the public key (for
// registration) and the finished signature (to the PC). On desktop the
// plugin answers BIOMETRIC_UNAVAILABLE at once and nothing changes.

import { invoke } from '@tauri-apps/api/core';

export interface ApproverKey {
  /** Base64 SPKI DER of the Keystore approver public key. */
  readonly publicKey: string;
  /** Hex SHA-256 of that DER — the identity settings shows the owner. */
  readonly fingerprint: string;
  /**
   * The previous key was invalidated (a new finger/face was enrolled) and
   * this is a fresh one: re-registering clears the designation PC-side
   * until the owner designates again with the PIN.
   */
  readonly changed: boolean;
}

export type EnsureApproverKeyOutcome =
  | { readonly status: 'ready'; readonly key: ApproverKey }
  | { readonly status: 'unavailable' | 'no-enrolled' | 'failed' };

export type SignChallengeOutcome =
  | { readonly status: 'signed'; readonly signature: string }
  | { readonly status: 'cancelled' | 'unavailable' | 'no-enrolled' | 'failed' | 'key-invalidated' };

function outcomeOf(err: unknown): 'cancelled' | 'unavailable' | 'no-enrolled' | 'failed' | 'key-invalidated' {
  const text = typeof err === 'string' ? err : JSON.stringify(err ?? '');
  if (text.includes('BIOMETRIC_CANCELLED')) return 'cancelled';
  if (text.includes('BIOMETRIC_KEY_INVALIDATED')) return 'key-invalidated';
  if (text.includes('BIOMETRIC_NO_ENROLLED')) return 'no-enrolled';
  if (text.includes('BIOMETRIC_UNAVAILABLE')) return 'unavailable';
  return 'failed';
}

/**
 * The handset's approver public key, generating the Keystore key if this
 * is the first time. Never throws: `unavailable` means no strong
 * biometric is enrolled (or this is not Android) and the PIN stands alone.
 */
export async function ensureApproverKey(): Promise<EnsureApproverKeyOutcome> {
  try {
    const key = await invoke<ApproverKey>('plugin:biometric-approval|ensure_approver_key');
    return { status: 'ready', key };
  } catch (err) {
    const outcome = outcomeOf(err);
    return { status: outcome === 'unavailable' || outcome === 'no-enrolled' ? outcome : 'failed' };
  }
}

/**
 * The exact string the Keystore key signs for one decision (`0071`).
 * Mirrors `biometric_approval_challenge` in Rust, which rebuilds it from
 * stored rows — a signature over anything else does not verify.
 */
export function biometricApprovalChallenge(input: {
  requestId: string;
  decision: 'approved' | 'rejected';
  operationHash: string;
  deviceId: string;
}): string {
  return [
    'biometric-approval-v2',
    input.requestId,
    input.decision,
    input.operationHash,
    input.deviceId,
  ].join('\n');
}

/**
 * Ask Android to sign `challenge` after a strong-biometric prompt. Never
 * throws: every non-success leaves the approval request pending for a
 * retry or the PIN on the PC.
 */
export async function signBiometricChallenge(input: {
  title: string;
  subtitle?: string;
  challenge: string;
}): Promise<SignChallengeOutcome> {
  try {
    const response = await invoke<{ signature: string }>(
      'plugin:biometric-approval|sign_challenge',
      { title: input.title, subtitle: input.subtitle ?? null, challenge: input.challenge },
    );
    return { status: 'signed', signature: response.signature };
  } catch (err) {
    return { status: outcomeOf(err) };
  }
}
