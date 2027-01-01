import { useCallback, useEffect, useRef, useState } from "react";

import * as api from "@/lib/tauri";
import { useJobProgress } from "@/hooks/useJobProgress";
import { useLibraryEvents } from "@/hooks/useLibraryEvents";
import type { Folder, MediaItem, MediaSort } from "@/types/media";
import { mergeItems } from "@/utils/mergeItems";

const PAGE_SIZE = 60;

type PageFilters = { mediaType?: string; favoritesOnly?: boolean; folderId?: string; sort?: MediaSort };

export function useMediaLibrary() {
  const [folders, setFolders] = useState<Folder[]>([]);
  const [items, setItems] = useState<MediaItem[]>([]);
  const [total, setTotal] = useState(0);
  const [loading, setLoading] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const jobs = useJobProgress();

  // What is on screen right now, so a background refresh asks for the same view.
  const filters = useRef<PageFilters>({});
  const loadedCount = useRef(0);
  loadedCount.current = items.length;
  // Bumped by every page load; answers to older requests are dropped.
  const generation = useRef(0);

  const refreshFolders = useCallback(async () => {
    if (!api.isTauri()) return;
    try {
      setFolders(await api.listFolders());
    } catch (cause) {
      setError(String(cause));
    }
  }, []);

  const loadPage = useCallback(
    async (offset = 0, options: PageFilters = filters.current) => {
      if (!api.isTauri()) return;
      filters.current = options;
      const request = ++generation.current;
      setLoading(true);
      setError(null);
      try {
        const page = await api.getMediaPage({ limit: PAGE_SIZE, offset, ...options });
        if (request !== generation.current) return;
        setItems((prev) => {
          if (offset === 0) return page.items;
          // Photos indexed since the last page shift the offsets, which can repeat items.
          const shown = new Set(prev.map((item) => item.id));
          return [...prev, ...page.items.filter((item) => !shown.has(item.id))];
        });
        setTotal(page.total);
      } catch (cause) {
        if (request === generation.current) setError(String(cause));
      } finally {
        if (request === generation.current) setLoading(false);
      }
    },
    [],
  );

  /** Brings the loaded items up to date in place: no spinner, no reset, same filters. */
  const refreshItems = useCallback(async () => {
    const request = generation.current;
    const page = await api.getMediaPage({
      limit: Math.max(PAGE_SIZE, loadedCount.current),
      offset: 0,
      ...filters.current,
    });
    // A page load that started meanwhile has newer data than this answer.
    if (request !== generation.current) return;
    setItems((prev) => mergeItems(prev, page.items));
    setTotal(page.total);
  }, []);

  const cancelJob = useCallback(async (jobId: string) => {
    if (!api.isTauri()) return;
    await api.cancelJob(jobId);
  }, []);

  const addFolder = useCallback(
    async (path: string) => {
      const folder = await api.addWatchedFolder(path);
      await refreshFolders();
      void api.scanFolder(folder.id);
      await loadPage(0);
      return folder;
    },
    [refreshFolders, loadPage],
  );

  const removeFolder = useCallback(
    async (folderId: string) => {
      await api.removeWatchedFolder(folderId);
      await refreshFolders();
      await loadPage(0);
    },
    [refreshFolders, loadPage],
  );

  const rescan = useCallback(
    async (folderId: string) => {
      void api.scanFolder(folderId);
      await loadPage(0);
    },
    [loadPage],
  );

  useEffect(() => {
    void refreshFolders();
    void loadPage(0);
  }, [refreshFolders, loadPage]);

  useLibraryEvents(["media:changed", "media:flagged"], refreshItems);

  return {
    folders,
    items,
    setItems,
    total,
    loading,
    error,
    jobs,
    addFolder,
    removeFolder,
    rescan,
    cancelJob,
    loadPage,
    refreshFolders,
  };
}
