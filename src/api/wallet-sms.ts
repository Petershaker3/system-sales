import { invoke } from '@tauri-apps/api/core';
import type { RawWalletSms } from '../screens/mobile/wallet-sms.ts';

export interface SmsStatus {
  granted: boolean;
  optedIn: boolean;
}

export async function smsStatus(): Promise<SmsStatus> {
  return invoke<SmsStatus>('plugin:wallet-sms|sms_status');
}

export async function requestSmsPermission(): Promise<SmsStatus> {
  return invoke<SmsStatus>('plugin:wallet-sms|request_sms_permission');
}

export async function setSmsOptIn(enabled: boolean): Promise<SmsStatus> {
  return invoke<SmsStatus>('plugin:wallet-sms|set_sms_opt_in', { enabled });
}

export async function drainWalletSms(sinceMs: number): Promise<RawWalletSms[]> {
  const result = await invoke<{ messages: RawWalletSms[] }>(
    'plugin:wallet-sms|drain_wallet_sms',
    { sinceMs },
  );
  return result.messages;
}

/** Ack one drained message after its draft is durably saved (or discarded). */
export async function ackWalletSms(identity: string): Promise<void> {
  await invoke('plugin:wallet-sms|ack_wallet_sms', { identity });
}
