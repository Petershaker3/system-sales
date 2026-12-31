// The till's quick-action buttons: owner order + show/hide for every button,
// old hidden-list values still reading correctly.
import assert from 'node:assert/strict';
import { test } from 'node:test';

import {
  hiddenButtonList,
  hiddenButtonsSummary,
  isQuickActionShown,
  moveQuickAction,
  parsePosButtons,
  parsePosVisibleCount,
  POS_QUICK_ACTIONS,
  shownPosButtons,
  toggleQuickAction,
} from './quick-actions.ts';

test('an empty stored value is the shipped default order, all shown', () => {
  assert.equal(hiddenButtonList(''), '');
  assert.deepEqual(
    shownPosButtons('').map((action) => action.id),
    POS_QUICK_ACTIONS.map((action) => action.id)
  );
  assert.equal(hiddenButtonsSummary(''), 'الكل ظاهر');
});

test('old hidden-list format still hides those buttons, rest shown in default order', () => {
  const parsed = parsePosButtons('imei, camera');
  assert.deepEqual(
    parsed.filter((entry) => entry.hidden).map((entry) => entry.id),
    ['camera', 'imei']
  );
  assert.equal(isQuickActionShown('imei,camera', 'services'), true);
  assert.equal(
    hiddenButtonList('imei,camera'),
    'v2:!camera,repair,part,!imei,services,expense,correction'
  );
  assert.equal(hiddenButtonList('nonsense'), 'v2:camera,repair,part,imei,services,expense,correction');
});

test('reorder and hide keep the owner order exactly', () => {
  const moved = moveQuickAction('', 'services', -1);
  assert.deepEqual(
    parsePosButtons(moved).map((entry) => entry.id),
    ['camera', 'repair', 'part', 'services', 'imei', 'expense', 'correction']
  );
  const hidden = toggleQuickAction(moved, 'camera');
  assert.equal(isQuickActionShown(hidden, 'camera'), false);
  assert.deepEqual(
    shownPosButtons(hidden).map((action) => action.id),
    ['repair', 'part', 'services', 'imei', 'expense', 'correction']
  );
  // Edges do not wrap.
  assert.equal(moveQuickAction('', 'camera', -1), hiddenButtonList('v2:camera,repair,part,imei,services,expense,correction'));
  // Every button is hideable now, services and correction included.
  assert.equal(isQuickActionShown(toggleQuickAction('', 'correction'), 'correction'), false);
});

test('summary names hidden buttons in owner order', () => {
  assert.equal(hiddenButtonsSummary('v2:!services,camera,repair,part,imei,expense,correction'), 'مخفي: خدمات');
  const allHidden = POS_QUICK_ACTIONS.reduce(
    (raw, action) => toggleQuickAction(raw, action.id),
    ''
  );
  assert.equal(hiddenButtonsSummary(allHidden), 'كلهن مخفيين');
});

test('camera and IMEI check share one icon', () => {
  const camera = POS_QUICK_ACTIONS.find((action) => action.id === 'camera');
  const imei = POS_QUICK_ACTIONS.find((action) => action.id === 'imei');
  assert.ok(camera && imei);
  assert.equal(camera.icon, imei.icon);
});

test('visible count beside search defaults to three and clamps to the setting range', () => {
  assert.equal(parsePosVisibleCount(''), 3);
  assert.equal(parsePosVisibleCount('5'), 5);
  assert.equal(parsePosVisibleCount('0'), 0);
  assert.equal(parsePosVisibleCount('99'), 3);
  assert.equal(parsePosVisibleCount('x'), 3);
});
