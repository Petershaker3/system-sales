// Unit tests for the generation-guarded image cache. Run: npm run test:unit
import assert from 'node:assert/strict';
import { test } from 'node:test';

import { createImageCache } from './images-cache.ts';

interface Img {
  readonly productId: string;
  readonly dataUrl: string;
}
const img = (productId: string): Img => ({ productId, dataUrl: `data:${productId}` });

function deferred<T>() {
  let resolve!: (value: T) => void;
  const promise = new Promise<T>((res) => {
    resolve = res;
  });
  return { promise, resolve };
}

test('a set landing mid-read is not overwritten by the stale list', async () => {
  const reads: ReturnType<typeof deferred<Img[]>>[] = [];
  const cache = createImageCache<Img>(() => {
    const d = deferred<Img[]>();
    reads.push(d);
    return d.promise;
  }, 60_000);

  const listing = cache.list();
  await cache.set('p1', async () => img('p1'));
  // The first read started before the set: its snapshot lacks p1.
  reads[0]!.resolve([]);
  // Generation moved, so the cache re-reads instead of installing [].
  await new Promise((r) => setImmediate(r));
  assert.equal(reads.length, 2);
  reads[1]!.resolve([img('p1')]);
  assert.deepEqual((await listing).map((i) => i.productId), ['p1']);
  assert.deepEqual((await cache.list()).map((i) => i.productId), ['p1']);
});

test('a remove landing mid-read does not resurrect the image', async () => {
  let snapshot: Img[] = [img('p1')];
  const reads: ReturnType<typeof deferred<Img[]>>[] = [];
  const cache = createImageCache<Img>(() => {
    const d = deferred<Img[]>();
    reads.push(d);
    return d.promise;
  }, 60_000);

  const listing = cache.list();
  await cache.remove('p1', async () => {
    snapshot = [];
  });
  reads[0]!.resolve([img('p1')]); // stale: read before the remove
  await new Promise((r) => setImmediate(r));
  assert.equal(reads.length, 2);
  reads[1]!.resolve(snapshot);
  assert.deepEqual(await listing, []);
  assert.deepEqual(await cache.list(), []);
});

test('concurrent readers share one read; TTL expiry re-reads', async () => {
  let loads = 0;
  let clock = 1_000;
  const cache = createImageCache<Img>(
    async () => {
      loads += 1;
      return [img('p1')];
    },
    60_000,
    () => clock,
  );
  const [a, b] = await Promise.all([cache.list(), cache.list()]);
  assert.equal(a, b);
  assert.equal(loads, 1);
  clock += 59_999;
  await cache.list();
  assert.equal(loads, 1);
  clock += 2;
  await cache.list();
  assert.equal(loads, 2);
});
