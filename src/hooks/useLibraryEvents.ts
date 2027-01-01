import { useEffect, useRef } from "react";
import { listen } from "@tauri-apps/api/event";

import { isTauri } from "@/lib/tauri";

/** A scan announces new photos several times a second; views only need to catch up this often. */
const REFRESH_INTERVAL_MS = 1000;

/**
 * Runs `refresh` when any of `events` fires: right away for a lone event, then at most once
 * per interval. Never starts a refresh while the previous one is still running, and always
 * runs once more after the last event so the final state is shown.
 */
export function useLibraryEvents(events: readonly string[], refresh: () => unknown) {
  const latest = useRef(refresh);
  latest.current = refresh;
  const eventKey = events.join("|");

  useEffect(() => {
    if (!isTauri()) return;
    let disposed = false;
    let busy = false;
    let dirty = false;

    const run = async () => {
      if (busy) {
        dirty = true;
        return;
      }
      busy = true;
      do {
        dirty = false;
        try {
          await latest.current();
        } catch (cause) {
          console.error("Library refresh failed", cause);
        }
        await new Promise((resolve) => setTimeout(resolve, REFRESH_INTERVAL_MS));
      } while (dirty && !disposed);
      busy = false;
    };

    const subscriptions = eventKey.split("|").map((event) => listen(event, () => void run()));
    return () => {
      disposed = true;
      subscriptions.forEach((subscription) => void subscription.then((dispose) => dispose()));
    };
  }, [eventKey]);
}
