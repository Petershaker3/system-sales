/**
 * Generation-guarded cache for the product-image set (speed review).
 *
 * Race it closes: a slow list read starts, a set/remove succeeds while it
 * is in flight, then the stale list resolves last and overwrites the
 * patched cache — the just-saved image vanishes (or a removed one returns)
 * until the TTL expires. Every successful mutation bumps the generation;
 * a list read only installs its result if the generation is unchanged
 * since it started, otherwise it re-reads. Concurrent readers still share
 * one in-flight read, and a failed read is never cached.
 */
export interface ImageCache<T extends { readonly productId: string }> {
  list(): Promise<T[]>;
  set(productId: string, save: () => Promise<T>): Promise<T>;
  remove(productId: string, erase: () => Promise<void>): Promise<void>;
}

export function createImageCache<T extends { readonly productId: string }>(
  load: () => Promise<T[]>,
  ttlMs: number,
  now: () => number = Date.now,
): ImageCache<T> {
  let cached: T[] | null = null;
  let cachedAt = 0;
  let inFlight: Promise<T[]> | null = null;
  let generation = 0;

  function list(): Promise<T[]> {
    if (cached !== null && now() - cachedAt < ttlMs) {
      return Promise.resolve(cached);
    }
    if (inFlight !== null) return inFlight;
    const startedAtGeneration = generation;
    inFlight = load().then(
      (images) => {
        inFlight = null;
        if (generation !== startedAtGeneration) {
          // A mutation landed mid-read: this snapshot may predate it.
          // Drop it and read again rather than install stale state.
          return list();
        }
        cached = images;
        cachedAt = now();
        return images;
      },
      (err: unknown) => {
        inFlight = null;
        throw err;
      },
    );
    return inFlight;
  }

  async function set(productId: string, save: () => Promise<T>): Promise<T> {
    const saved = await save();
    generation += 1;
    if (cached !== null) {
      cached = [...cached.filter((img) => img.productId !== productId), saved];
      cachedAt = now();
    }
    return saved;
  }

  async function remove(productId: string, erase: () => Promise<void>): Promise<void> {
    await erase();
    generation += 1;
    if (cached !== null) {
      cached = cached.filter((img) => img.productId !== productId);
      cachedAt = now();
    }
  }

  return { list, set, remove };
}
