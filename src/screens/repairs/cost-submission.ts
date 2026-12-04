/** Keep hidden cost values out of seller requests so the backend preserves them. */
export function partsCostForSubmission(canSeeCost: boolean, enteredMinor: number): number | null {
  return canSeeCost ? enteredMinor : null;
}
