import { useEffect, useState } from "react";

const STEP = 60;

/**
 * Renders a long list a screenful at a time. Place an element with `sentinelRef` after the
 * visible items; more are added whenever it comes near the viewport. Passing a different array
 * starts over, so keep its identity stable between renders.
 */
export function useGrowingList<T>(items: T[]) {
  const [source, setSource] = useState(items);
  const [count, setCount] = useState(STEP);
  // State, not a ref: the observer has to follow when the page swaps the element out and back.
  const [sentinel, sentinelRef] = useState<HTMLDivElement | null>(null);

  if (source !== items) {
    setSource(items);
    setCount(STEP);
  }

  const hasMore = count < items.length;
  useEffect(() => {
    if (!sentinel || !hasMore) return;
    // A new observer reports at once, so the list keeps growing until the screen is full.
    const observer = new IntersectionObserver(
      (entries) => {
        if (entries.some((entry) => entry.isIntersecting)) setCount((current) => current + STEP);
      },
      { rootMargin: "800px" },
    );
    observer.observe(sentinel);
    return () => observer.disconnect();
  }, [count, hasMore, items, sentinel]);

  return { visible: items.slice(0, count), sentinelRef };
}
