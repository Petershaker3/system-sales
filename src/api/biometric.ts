// The native fingerprint/face prompt (`0070`, ADR-062), via the in-repo
// Tauri plugin. Android shows the system BiometricPrompt — biometric
// only, no device-credential fallback: the PIN on the PC is the fallback,
// and it stays on screen while the phone is being asked. On desktop the
// plugin answers BIOMETRIC_UNAVAILABLE at once and nothing changes.

import { invoke } from '@tauri-apps/api/core';

export type BiometricOutcome = 'authenticated' | 'cancelled' | 'unavailable' | 'failed';

/**
 * Ask Android for a fingerprint/face check. Never throws: every outcome
 * is a value the screen can say in Arabic, and every non-success leaves
 * the approval request pending for a retry or the PIN on the PC.
 */
export async function authenticateBiometric(input: {
  title: string;
  subtitle?: string;
}): Promise<BiometricOutcome> {
  try {
    const response = await invoke<{ authenticated: boolean }>(
      'plugin:biometric-approval|authenticate',
      { title: input.title, subtitle: input.subtitle ?? null },
    );
    return response.authenticated ? 'authenticated' : 'failed';
  } catch (err) {
    const text = typeof err === 'string' ? err : JSON.stringify(err ?? '');
    if (text.includes('BIOMETRIC_CANCELLED')) return 'cancelled';
    if (text.includes('BIOMETRIC_UNAVAILABLE')) return 'unavailable';
    return 'failed';
  }
}
