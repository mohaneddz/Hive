import type { MediaItem } from "@/types/media";

/**
 * Takes the order and contents of `next`, but keeps the old object for every item that did not
 * change. Memoized cards then skip rendering, so new photos slot in around the existing ones.
 */
export function mergeItems(previous: MediaItem[], next: MediaItem[]): MediaItem[] {
  const known = new Map(previous.map((item) => [item.id, item]));
  const merged = next.map((item) => {
    const old = known.get(item.id);
    return old && JSON.stringify(old) === JSON.stringify(item) ? old : item;
  });
  const unchanged =
    merged.length === previous.length && merged.every((item, index) => item === previous[index]);
  return unchanged ? previous : merged;
}
