import { createContext, useCallback, useContext, useRef, type ReactNode } from "react";
import { Link, type LinkProps } from "react-router-dom";

import type { MediaItem } from "@/types/media";

export interface ViewerSequence {
  items: MediaItem[];
  /** Fetches the items after `offset`, for lists that are only partly loaded. */
  loadMore?: (offset: number) => Promise<MediaItem[]>;
}

/** The list the viewer was opened from. It outlives the page, which unmounts on navigation. */
let opened: ViewerSequence | null = null;

/** The list to step through from this item, or null when it was opened on its own. */
export function openedSequence(mediaId: string): ViewerSequence | null {
  return opened?.items.some((item) => item.id === mediaId) ? opened : null;
}

const SequenceContext = createContext<(() => ViewerSequence) | null>(null);

/**
 * Makes previous, next and the slideshow follow `items` for every photo opened inside it.
 * The context value never changes, so cards do not re-render when the list does.
 */
export function MediaSequence({ items, loadMore, children }: ViewerSequence & { children: ReactNode }) {
  const latest = useRef<ViewerSequence>({ items, loadMore });
  latest.current = { items, loadMore };
  const read = useCallback(() => latest.current, []);
  return <SequenceContext.Provider value={read}>{children}</SequenceContext.Provider>;
}

/** Uses `items` unless the page already describes a longer list, such as one split by date. */
export function DefaultMediaSequence({ items, children }: { items: MediaItem[]; children: ReactNode }) {
  const outer = useContext(SequenceContext);
  return outer ? <>{children}</> : <MediaSequence items={items}>{children}</MediaSequence>;
}

/** Opens a photo in the viewer. Every link to a photo should go through here. */
export function MediaLink({ mediaId, ...props }: Omit<LinkProps, "to"> & { mediaId: string }) {
  const readSequence = useContext(SequenceContext);
  return <Link {...props} to={`/media/${mediaId}`} onClick={() => { opened = readSequence?.() ?? null; }} />;
}
