import { useCallback, useEffect, useState } from "react";

import { useLibraryEvents } from "@/hooks/useLibraryEvents";
import { getAiStatus, isTauri } from "@/lib/tauri";
import type { AiStatus } from "@/types/media";

export function useAiStatus() {
  const [status, setStatus] = useState<AiStatus | null>(null);

  const refresh = useCallback(async () => {
    if (!isTauri()) return;
    setStatus(await getAiStatus());
  }, []);

  useEffect(() => {
    void refresh();
  }, [refresh]);

  useLibraryEvents(["job:progress", "media:changed"], refresh);

  return { status, refresh };
}
