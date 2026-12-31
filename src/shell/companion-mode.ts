// What this device IS in the shop: the system itself, or its helper.
//
// The computer holds the database and the owner account (`ADR-016`); a phone
// is a companion that dials it (`ADR-042`). The flaw this closes: a fresh
// phone opened as a brand-new system of its own — open operator, owner-setup
// banner, full till — and the pairing lived buried inside «الالتقاط», so
// scanning the computer's QR was something the owner had to go hunting for
// after the phone had already decided it was a shop.
//
// The decision is made once, at first run on a handset with no owner account
// of its own, and remembered. A phone that already paired (the backend
// remembers its computer) is a companion without being asked again; a phone
// that already has an owner account is a system and is never hijacked into
// companion mode by an update. Presentation only, like `device.ts`: Rust
// still decides every permission (`spec:210`).

import { ref } from 'vue';

export type DeviceRole = 'companion' | 'standalone';

export const DEVICE_ROLE_KEY = 'mshop.deviceRole.v1';
export const COMPANION_SHOP_KEY = 'mshop.companionShop.v1';

export interface DeviceRoleInputs {
  /** A handset (see `device.ts`); the computer is never asked. */
  readonly phone: boolean;
  /** No owner account has been claimed on THIS device (`ADR-039` open mode). */
  readonly openMode: boolean;
  /** The computer this handset already sends to; `''` when it has none. */
  readonly remoteHost: string;
  /** The role remembered from first run; `null` when never asked. */
  readonly stored: DeviceRole | null;
}

export type DeviceRoleDecision =
  /** Enter the shell as the shop's helper; no owner setup on this phone. */
  | { readonly kind: 'companion' }
  /** Enter the shell as the system itself (the computer, or a chosen till). */
  | { readonly kind: 'standalone' }
  /** First run on a fresh handset: ask, with the QR scan first. */
  | { readonly kind: 'first-run' };

export function decideDeviceRole(inputs: DeviceRoleInputs): DeviceRoleDecision {
  if (!inputs.phone) return { kind: 'standalone' };
  // Already paired: the QR was scanned once and the computer is remembered,
  // so the phone understands itself immediately on every later start.
  if (inputs.remoteHost.trim() !== '') return { kind: 'companion' };
  if (inputs.stored === 'companion') {
    // Chosen as a helper but its computer is gone (unpaired, replaced):
    // ask again with the QR, never fall back to owner setup on the phone.
    return inputs.openMode ? { kind: 'first-run' } : { kind: 'companion' };
  }
  if (inputs.stored === 'standalone') return { kind: 'standalone' };
  // Never asked. An owner account on this phone means it already IS a
  // system; only a fresh handset (open mode) gets the first-run question.
  return inputs.openMode ? { kind: 'first-run' } : { kind: 'standalone' };
}

/** The one copy of the decided role; set from `App.vue` at start-up. */
export const deviceRole = ref<DeviceRole>('standalone');
/** The shop this companion belongs to, as its QR named it. */
export const companionShopName = ref('');

export function isCompanionMode(): boolean {
  return deviceRole.value === 'companion';
}

function defaultStorage(): Storage | null {
  try {
    return typeof localStorage === 'undefined' ? null : localStorage;
  } catch {
    return null;
  }
}

export function readStoredDeviceRole(
  storage: Pick<Storage, 'getItem'> | null = defaultStorage(),
): DeviceRole | null {
  try {
    const raw = storage?.getItem(DEVICE_ROLE_KEY);
    return raw === 'companion' || raw === 'standalone' ? raw : null;
  } catch {
    return null;
  }
}

export function readCompanionShopName(
  storage: Pick<Storage, 'getItem'> | null = defaultStorage(),
): string {
  try {
    return storage?.getItem(COMPANION_SHOP_KEY)?.trim() ?? '';
  } catch {
    return '';
  }
}

/** Remember the first-run answer so the question is asked exactly once. */
export function rememberDeviceRole(
  role: DeviceRole,
  shopName = '',
  storage: Pick<Storage, 'setItem'> | null = defaultStorage(),
): void {
  deviceRole.value = role;
  if (role === 'companion' && shopName.trim() !== '') {
    companionShopName.value = shopName.trim();
  }
  try {
    storage?.setItem(DEVICE_ROLE_KEY, role);
    if (role === 'companion' && shopName.trim() !== '') {
      storage?.setItem(COMPANION_SHOP_KEY, shopName.trim());
    }
  } catch {
    // A storage that refuses still leaves the role decided for this run;
    // failing to persist must not trap the phone on the question.
  }
}

/** Apply a start-up decision that needs no question. */
export function applyDeviceRole(role: DeviceRole): void {
  deviceRole.value = role;
  if (role === 'companion' && companionShopName.value === '') {
    companionShopName.value = readCompanionShopName();
  }
}
