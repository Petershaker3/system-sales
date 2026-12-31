import assert from 'node:assert/strict';
import test from 'node:test';

import {
  decideDeviceRole,
  readStoredDeviceRole,
  rememberDeviceRole,
  DEVICE_ROLE_KEY,
  COMPANION_SHOP_KEY,
} from './companion-mode.ts';

const fresh = { phone: true, openMode: true, remoteHost: '', stored: null } as const;

test('a fresh handset with no owner account is asked, QR first', () => {
  assert.deepEqual(decideDeviceRole(fresh), { kind: 'first-run' });
});

test('the computer is never asked and never a companion', () => {
  assert.deepEqual(decideDeviceRole({ ...fresh, phone: false }), { kind: 'standalone' });
  assert.deepEqual(
    decideDeviceRole({ phone: false, openMode: true, remoteHost: '192.168.1.5:8787', stored: 'companion' }),
    { kind: 'standalone' },
  );
});

test('an already-paired phone understands itself immediately', () => {
  assert.deepEqual(
    decideDeviceRole({ ...fresh, remoteHost: '192.168.1.5:8787' }),
    { kind: 'companion' },
  );
  // Even if it was once told standalone, a remembered computer wins: the
  // pairing is the owner's later, deliberate act.
  assert.deepEqual(
    decideDeviceRole({ ...fresh, remoteHost: '192.168.1.5:8787', stored: 'standalone' }),
    { kind: 'companion' },
  );
});

test('a phone with its own owner account is a system, never hijacked', () => {
  assert.deepEqual(decideDeviceRole({ ...fresh, openMode: false }), { kind: 'standalone' });
});

test('the remembered answer is asked exactly once', () => {
  assert.deepEqual(decideDeviceRole({ ...fresh, stored: 'standalone' }), { kind: 'standalone' });
  // Companion chosen but its computer is gone: re-pair by QR, do not fall
  // back to creating an owner account on the phone.
  assert.deepEqual(decideDeviceRole({ ...fresh, stored: 'companion' }), { kind: 'first-run' });
});

test('the role and shop name persist together', () => {
  const store = new Map<string, string>();
  const storage = {
    getItem: (k: string) => store.get(k) ?? null,
    setItem: (k: string, v: string) => void store.set(k, v),
  };
  rememberDeviceRole('companion', 'محل النور', storage);
  assert.equal(store.get(DEVICE_ROLE_KEY), 'companion');
  assert.equal(store.get(COMPANION_SHOP_KEY), 'محل النور');
  assert.equal(readStoredDeviceRole(storage), 'companion');
  assert.equal(readStoredDeviceRole({ getItem: () => 'nonsense' }), null);
  assert.equal(readStoredDeviceRole(null), null);
});
