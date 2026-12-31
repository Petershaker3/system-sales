<script setup lang="ts">
// Root component.
//
// Two states an operator can be in, decided once at start-up and never guessed:
//   1. login            — accounts exist, nobody is signed in
//   2. shell            — an operator is signed in (AppShell: rail, top bar,
//                         and the screens of the approved mockup)
//
// There is no third state for "this device has no account". `ADR-039` removed the
// first-run form: the shop opens on its own operator and sells, and the owner account
// is made afterwards from الإعدادات ← المستخدمين والصلاحيات — the one place an account
// is created. So the lock card is never asked to double as a repair screen: if a
// start-up failed to prepare the shop and there is nobody to sign in as, it says so
// and sends the owner to start the program again, because preparing the shop is what
// a start-up does.
//
// Signing in wears the mockup's lock card (LockCard): pick who is working, then
// their PIN, or the password for an account with no PIN yet (ADR-017 §2).
// Ctrl+L and «قفل» lock the screen: the session ends and the lock card covers
// the running screens, so open invoices are still there for whoever signs in
// next (`docs/PLAN.md` §4). Switching user from the chip is a PIN sign-in too.
//
// A sensitive operation asks for the owner's PIN through the one approval
// prompt mounted here (`shell/approval.ts`, ADR-017 §3). Locking, switching or
// signing out backs out of a pending request: the session it was for is gone.
//
// The frontend never decides *authorisation*; it only reflects what Rust
// reports. Hiding a screen is presentation, not security (`spec:210`).

import { nextTick, onBeforeUnmount, onMounted, ref, watch } from 'vue';
import * as api from './api/identity';
import { describeError } from './api/errors';
import type { Session, UserSummary } from './api/identity';
import ForcedPasswordChange from './components/ForcedPasswordChange.vue';
import * as lifecycle from './api/lifecycle';
import AppShell from './shell/AppShell.vue';
import ApprovalPrompt from './shell/ApprovalPrompt.vue';
import { dismissApproval, pendingApproval } from './shell/approval';
import LockCard from './shell/LockCard.vue';
import CompanionFirstRun from './shell/CompanionFirstRun.vue';
import {
  applyDeviceRole,
  decideDeviceRole,
  readStoredDeviceRole,
} from './shell/companion-mode';
import { isPhone } from './shell/device';
import { companionOverview } from './api/companion';
import { openMode, readOpenMode } from './shell/open-mode';
import PinSetup from './shell/PinSetup.vue';
import Toasts from './ui/Toasts.vue';
import { clearToasts, toast } from './ui/toast';
import { resetSharedCart } from './screens/pos/cart';
import { resetPendingTradeIns } from './screens/pos/pendingTradeIn';

type View = 'loading' | 'login' | 'forced-change' | 'first-run' | 'shell';

const view = ref<View>('loading');
const session = ref<Session | null>(null);
const users = ref<UserSummary[]>([]);
/** Whether the list was read once. «nobody on this device» is only a fact after that. */
const usersLoaded = ref(false);
const error = ref<string>('');

const busy = ref(false);
/**
 * Whether the backend says this account must change its password.
 *
 * Held separately from `view` so it can be refreshed after the change without
 * re-deciding the whole screen, and so the shell does not query for it on every
 * render.
 */
const mustChangePassword = ref(false);

/** The lock card covers the running screens (Ctrl+L, «قفل»); the session has ended. */
const locked = ref(false);
const lockCard = ref<InstanceType<typeof LockCard> | null>(null);
/** The «اعمل PIN» / «غيّر الـ PIN» window, when open. */
const pinSetup = ref<{ first: boolean; offered: boolean } | null>(null);

// Rust sends a stable code, never prose. Rendering happens here so the Arabic
// wording lives in one reviewable file (`api/errors.ts`) rather than in domain
// logic, and so another locale needs no Rust change.
function report(err: unknown): void {
  error.value = describeError(err);
}

async function decideView(): Promise<void> {
  try {
    // `needsSetup` is read and dropped on purpose: no screen opens on it (`ADR-039`).
    // The shop runs, the card in الإعدادات carries the one way to make the account,
    // and a device with nothing on it is claimed by the same command.
    readOpenMode(await api.bootstrapStatus());
  } catch (err) {
    report(err);
    view.value = 'login';
    return;
  }

  // A session lives in the OS credential store, so it can outlive the process.
  // Asking is the only way to know.
  try {
    const current = await api.whoami();
    if (current !== null) {
      session.value = current;
      // A fresh handset decides what it is before it becomes a till: with
      // no owner account of its own it is asked once, QR first, and a phone
      // that already paired with the shop computer is its companion
      // without being asked again (`shell/companion-mode.ts`).
      if (isPhone()) {
        let remoteHost = '';
        try {
          remoteHost = (await companionOverview()).remoteHost;
        } catch {
          // No answer about a remembered computer is not a pairing.
        }
        const decision = decideDeviceRole({
          phone: true,
          openMode: openMode.value.active,
          remoteHost,
          stored: readStoredDeviceRole(),
        });
        if (decision.kind === 'first-run') {
          view.value = 'first-run';
          return;
        }
        applyDeviceRole(decision.kind);
      }
      // A forced password change narrows the session to exactly that one
      // operation, so the shell would refuse every command until it is done.
      mustChangePassword.value = await lifecycle.passwordChangeRequired();
      view.value = mustChangePassword.value ? 'forced-change' : 'shell';
      await loadUsers();
      return;
    }
  } catch {
    // Fall through to the login screen: an unavailable credential store must
    // never be papered over with a fake session.
  }

  // A fresh phone has no local account at all (`0076`): no owner row is
  // created here, so there is nobody to sign in as. It goes to the
  // companion first-run (QR → PC approval → fingerprint), or straight
  // into the companion shell when it already paired. The display
  // session below grants nothing — Rust authorizes phone-side calls by
  // the device credential and the PC link approval.
  if (isPhone()) {
    let remoteHost = '';
    try {
      remoteHost = (await companionOverview()).remoteHost;
    } catch {
      // No remembered computer: first run asks.
    }
    const stored = readStoredDeviceRole();
    session.value = {
      userId: 'companion',
      displayName: 'موبايل مساعد',
      role: 'sales',
      assurance: 'normal',
    } as Session;
    if (remoteHost !== '' || stored === 'companion') {
      applyDeviceRole('companion');
      view.value = 'shell';
    } else if (stored === 'standalone') {
      session.value = null;
      view.value = 'login';
      await loadUsers();
    } else {
      view.value = 'first-run';
    }
    return;
  }

  view.value = 'login';
  await loadUsers();
}

async function afterFirstRun(): Promise<void> {
  // Standalone created a real owner session; companion has none.
  try {
    const current = await api.whoami();
    if (current !== null) session.value = current;
  } catch {
    // Companion display session stands.
  }
  view.value = 'shell';
  await loadUsers();
}

/** The people on the lock card and in the switch menu (no secret material). */
async function loadUsers(): Promise<void> {
  try {
    users.value = await api.listUsers();
  } catch (err) {
    report(err);
  } finally {
    usersLoaded.value = true;
  }
}

/**
 * Read the operator again after open mode ended (`ADR-039`).
 *
 * Claiming the open row signs the owner in with their new password, so the
 * session the shell is holding has been replaced underneath it: the name on the
 * chip and the list on the lock card are the ones to refresh. Nothing here
 * grants anything — `whoami` asks Rust, as always.
 */
async function reloadAfterClaim(): Promise<void> {
  try {
    const current = await api.whoami();
    if (current !== null) session.value = current;
  } catch {
    // The claim succeeded even if the re-read failed; the next sign-in settles it.
  }
  await loadUsers();
}

// The card in الإعدادات flips the flag when it claims the account; the shell's
// chip and lock affordances follow that, rather than the card reaching up to them.
watch(openMode, (next, previous) => {
  if (previous.active && !next.active) void reloadAfterClaim();
});

/** Someone signed in on the lock card: the first sign-in, or after a lock. */
async function onSignedIn(next: Session, method: 'pin' | 'password'): Promise<void> {
  session.value = next;
  locked.value = false;
  error.value = '';
  await afterSignIn(method);
}

/** Someone else signed in from the user chip; the screens and their invoices stay. */
async function onSwitched(next: Session): Promise<void> {
  dismissApproval();
  session.value = next;
  await enterAfterAuth();
  toast(`${next.displayName} شغّال دلوقتي`, 'info');
}

async function afterSignIn(method: 'pin' | 'password'): Promise<void> {
  await enterAfterAuth();
  await loadUsers();
  // A password sign-in on an account with no PIN: offer one («بعدين» skips it).
  const mine = users.value.find((user) => user.id === session.value?.userId);
  if (method === 'password' && view.value === 'shell' && mine !== undefined && !mine.hasPin) {
    pinSetup.value = { first: true, offered: true };
  }
}

/** Lock the screen: cover it first, then end the session. */
async function lockScreen(): Promise<void> {
  // Nothing to lock while the shop runs without an account (`ADR-039`): the lock
  // ends a session, and there is no session row to end — the card would open on a
  // list of accounts that signs nobody in.
  if (locked.value || view.value !== 'shell' || openMode.value.active) return;
  locked.value = true;
  pinSetup.value = null;
  dismissApproval();
  clearToasts();
  try {
    await api.logout();
  } catch {
    // The cover is up either way, and the next sign-in replaces any session left.
  }
  await loadUsers();
}

/** The switch menu picked someone with no PIN: lock, and open the card on them. */
async function lockFor(userId: string): Promise<void> {
  await lockScreen();
  await nextTick();
  lockCard.value?.open(userId);
}

async function signOut(): Promise<void> {
  if (openMode.value.active) return;
  busy.value = true;
  error.value = '';
  try {
    await api.logout();
    // Held invoices/trade-in belong to the signed-in operator's session;
    // sign-out (unlike lock/switch) must not hand them to the next user.
    resetSharedCart();
    resetPendingTradeIns();
    session.value = null;
    mustChangePassword.value = false;
    locked.value = false;
    pinSetup.value = null;
    dismissApproval();
    view.value = 'login';
    await loadUsers();
  } catch (err) {
    report(err);
  } finally {
    busy.value = false;
  }
}

/** Enter the shell, or the forced-change gate if one is pending. */
async function enterAfterAuth(): Promise<void> {
  try {
    mustChangePassword.value = await lifecycle.passwordChangeRequired();
  } catch {
    // If the flag cannot be read, fall back to the shell: the backend still
    // enforces the restriction, so showing the gate speculatively would be
    // guessing at state the operator cannot act on.
    mustChangePassword.value = false;
  }
  view.value = mustChangePassword.value ? 'forced-change' : 'shell';
}

/** The forced change succeeded; the session is usable again. */
function afterForcedChange(): void {
  mustChangePassword.value = false;
  view.value = 'shell';
  error.value = '';
}

function openPinSetup(): void {
  const mine = users.value.find((user) => user.id === session.value?.userId);
  pinSetup.value = { first: !(mine?.hasPin ?? false), offered: false };
}

async function afterPinSaved(): Promise<void> {
  pinSetup.value = null;
  await loadUsers();
}

/** Answer the pending owner-approval request (the prompt reports how it ended). */
function settleApproval(approved: boolean): void {
  pendingApproval.value?.settle(approved);
}

/**
 * The browser demo's sign-in hint; an empty string (and no text) in real builds.
 *
 * `?empty=1` gets no hint either: that demo is a device with no accounts, and a card
 * naming four passwords under a line that says there is nobody on the device is a bug
 * in the demo, not a joke.
 */
const demoHint =
  import.meta.env.VITE_DEMO === '1' &&
  !new URLSearchParams(window.location.search).has('empty')
    ? 'للتجربة بس: الـ PIN بيتر 1111، يوسف 2222، مارينا 3333، وكلمة السر لكل الحسابات 1234. كود استرجاع بيتر 2345-6789-ABCD-EFGH-JKMN. البيانات وهمية ومش بتتحفظ.'
    : '';

async function afterSignOut(): Promise<void> {
  await signOut();
  if (view.value === 'login') toast('اتسجّل الخروج', 'info');
}

/** Ctrl+L locks from anywhere in the shell (the mockup's shortcut). */
function onGlobalKey(event: KeyboardEvent): void {
  if (view.value !== 'shell' || locked.value || openMode.value.active) return;
  if ((event.ctrlKey || event.metaKey) && !event.altKey && event.code === 'KeyL') {
    event.preventDefault();
    event.stopPropagation();
    void lockScreen();
  }
}

onMounted(() => {
  window.addEventListener('keydown', onGlobalKey, true);
  void decideView();
});
onBeforeUnmount(() => window.removeEventListener('keydown', onGlobalKey, true));
</script>

<template>
  <CompanionFirstRun
    v-if="view === 'first-run' && session"
    :session="session"
    @done="afterFirstRun"
  />

  <AppShell
    v-else-if="view === 'shell' && session"
    :session="session"
    :busy="busy"
    :users="users"
    @sign-out="afterSignOut"
    @lock="lockScreen"
    @switched="onSwitched"
    @set-pin="openPinSetup"
    @open-lock-for="lockFor"
    @refresh-users="loadUsers"
  />

  <!-- The lock: over the running screens, so open invoices survive it. -->
  <div v-if="view === 'shell' && locked" class="lock over">
    <LockCard ref="lockCard" :users="users" :hint="demoHint" @signed-in="onSignedIn" />
  </div>

  <!-- State 2: accounts exist, nobody signed in. -->
  <div v-else-if="view === 'login'" class="lock">
    <div class="stack-center">
      <LockCard :users="users" :hint="demoHint" @signed-in="onSignedIn" />
      <!--
        The dead end, said out loud. `ADR-039` deleted the first-run form, so a device
        with no accounts and no open operator has nothing to sign in with — and the one
        repair that does not open a second door is the next start-up, which runs
        `ensure_open_account` again. Telling the owner that is what makes the state
        survivable; telling them which files to copy is what makes the next step
        (deleting the database) not the first thing they try.
      -->
      <div v-if="usersLoaded && users.length === 0" class="lock-card muted empty-device" role="status">
        مفيش على الجهاز ده أي حساب، والبرنامج فتح من غير ما يجهّز المحل. اقفل البرنامج
        وافتحه تاني — كل تشغيل بيجهّز المحل من غير حساب. لو لسه نفس الشاشة، خد نسخة من
        <code dir="ltr">shop.db</code>
        و
        <code dir="ltr">shop.db-wal</code>
        الأول، ومتمسحش حاجة لحد ما حد يبص عليها.
      </div>
      <p v-if="error" class="err-msg auth-error" role="alert">{{ error }}</p>
    </div>
  </div>

  <div v-else-if="view !== 'shell'" class="lock">
    <div class="lock-card">
      <div class="logo" aria-hidden="true">م</div>
      <h1>نقطة البيع</h1>

      <p v-if="view === 'loading'" class="muted">لحظة واحدة…</p>


      <!--
        State 3: signed in, but the backend requires a password change first. The
        backend refuses every other command in this state, so this screen is not a
        convenience and has no exit by design.
      -->
      <div v-else-if="view === 'forced-change'" class="legacy-panel auth-form">
        <ForcedPasswordChange @changed="afterForcedChange" />
      </div>

      <p v-if="error" class="err-msg auth-error" role="alert">{{ error }}</p>
    </div>
  </div>

  <PinSetup
    v-if="pinSetup && view === 'shell' && !locked"
    :first="pinSetup.first"
    :offered="pinSetup.offered"
    @close="pinSetup = null"
    @saved="afterPinSaved"
  />

  <!-- The owner's PIN for one sensitive operation (ADR-017 §3). -->
  <ApprovalPrompt
    v-if="pendingApproval && view === 'shell' && !locked"
    :label="pendingApproval.label"
    :operation="pendingApproval.operation"
    :setup="pendingApproval.setup"
    @approved="settleApproval(true)"
    @cancel="settleApproval(false)"
  />

  <Toasts />
</template>

<style scoped>
/*
 * The empty-device note is its own card under the lock card and in the card's voice:
 * muted, not red. Nothing on this screen is the owner's fault, and `role="status"`
 * says so to a screen reader too.
 */
.empty-device {
  padding: 18px 22px;
  line-height: 1.85;
}
.empty-device code {
  font-size: 0.85em;
}
.auth-form {
  text-align: start;
  margin-top: 16px;
}
.auth-error {
  margin-top: 12px;
}
.hint {
  font-size: 0.8rem;
  color: var(--muted);
}
.stack-center {
  display: grid;
  justify-items: center;
  gap: 10px;
}
</style>
