// Font families, loaded one at a time.
//
// Six families ship with the app (the two looks plus the four the owner can
// pick in Settings → الشكل), 48 woff2 files in all. Declaring every @font-face
// up front put all of them in the first CSS the WebView parses, even though a
// shop only ever reads in one family. Each family's faces now live in their
// own stylesheet (`src/styles/fonts/<family>.css`) and are imported the first
// time that family is actually needed: the one in use at startup, and all of
// them when the appearance card draws its previews. The woff2 files themselves
// still ship in the bundle — this only stops the unused families being parsed
// and fetched before the till is usable. `font-display: swap` plus the
// Segoe UI/Tahoma fallbacks in tokens.css cover the brief moment before a
// newly picked family arrives.

export type FontFamilyId = 'changa' | 'vazirmatn' | 'plex' | 'cairo' | 'tajawal' | 'readex';

const LOADERS: Record<FontFamilyId, () => Promise<unknown>> = {
  changa: () => import('../styles/fonts/changa.css'),
  vazirmatn: () => import('../styles/fonts/vazirmatn.css'),
  plex: () => import('../styles/fonts/plex.css'),
  cairo: () => import('../styles/fonts/cairo.css'),
  tajawal: () => import('../styles/fonts/tajawal.css'),
  readex: () => import('../styles/fonts/readex.css'),
};

/**
 * Which family a look/font choice reads in: an explicit pick wins, «خط الطابع»
 * (`auto`) follows the look — Changa for «لافتة الشارع», Vazirmatn for
 * «علبة الموبايل» (tokens.css `--font-plate` / `--font-box`).
 */
export function fontFamilyFor(look: string, font: string): FontFamilyId {
  switch (font) {
    case 'plex':
    case 'cairo':
    case 'tajawal':
    case 'readex':
      return font;
    default:
      return look === 'box' ? 'vazirmatn' : 'changa';
  }
}

const loading = new Map<FontFamilyId, Promise<void>>();

/** Load one family's faces, once. Safe to call on every repaint. */
export function ensureFontFamily(family: FontFamilyId): Promise<void> {
  let pending = loading.get(family);
  if (pending === undefined) {
    pending = LOADERS[family]().then(
      () => undefined,
      () => {
        // A failed chunk leaves the fallback fonts in place; forget the
        // attempt so the next repaint can try again.
        loading.delete(family);
      }
    );
    loading.set(family, pending);
  }
  return pending;
}

/** Load the family a look/font choice needs. */
export function ensureFont(look: string, font: string): Promise<void> {
  return ensureFontFamily(fontFamilyFor(look, font));
}

/** Every family, for the previews on the appearance card. */
export function ensureAllFonts(): Promise<void> {
  return Promise.all(
    (Object.keys(LOADERS) as FontFamilyId[]).map((family) => ensureFontFamily(family))
  ).then(() => undefined);
}
