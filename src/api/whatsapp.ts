/**
 * The WhatsApp open-conversation log (`whatsapp_open_log`, migration 0066).
 *
 * The app never sends a WhatsApp message: it opens the shop's own WhatsApp
 * with the text ready, and a person presses send. This log records exactly
 * that opening — when, by whom, to which number, for what — and nothing more.
 * It is not proof anything was sent, and the UI labels it so.
 */

import { invoke } from '@tauri-apps/api/core';

export type WhatsAppOpenKind =
  | 'receipt'
  | 'repair_ready'
  | 'repair_delivered'
  | 'repair_intake'
  | 'owner_summary'
  | 'shift'
  | 'overdue'
  | 'service';

export interface WhatsAppOpenEntry {
  readonly id: string;
  /** Epoch milliseconds the conversation was opened. */
  readonly occurredAt: number;
  readonly actorName: string | null;
  /** Normalized local number (`01xxxxxxxxx`) the chat was opened on. */
  readonly phone: string;
  readonly kind: WhatsAppOpenKind;
  /** Invoice / ticket / shift reference, when the flow has one. */
  readonly reference: string | null;
}

/** Record one opened conversation. Called only after the chat actually opened. */
export async function recordWhatsAppOpen(
  phone: string,
  kind: WhatsAppOpenKind,
  reference: string | null
): Promise<WhatsAppOpenEntry> {
  return invoke<WhatsAppOpenEntry>('record_whatsapp_open', {
    phone,
    kind,
    reference,
  });
}

/** The most recent openings, newest first. */
export async function listWhatsAppOpenLog(
  limit = 30
): Promise<WhatsAppOpenEntry[]> {
  return invoke<WhatsAppOpenEntry[]>('list_whatsapp_open_log', { limit });
}
