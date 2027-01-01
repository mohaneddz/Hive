import { useCallback, useEffect, useRef, useState } from "react";
import { useNavigate, useParams } from "react-router-dom";
import {
  Archive,
  ArchiveRestore,
  ChevronLeft,
  ChevronRight,
  Copy,
  Eye,
  EyeOff,
  Heart,
  Info,
  Maximize2,
  Minimize2,
  Moon,
  Pause,
  Play,
  RotateCcw,
  RotateCw,
  Sun,
  Trash2,
  X,
  ZoomIn,
  ZoomOut,
  Grid,
  Check,
  Sparkles,
  FolderPlus,
  SlidersHorizontal,
} from "lucide-react";

import { openedSequence } from "@/components/media/MediaSequence";
import { AddToAlbumDialog } from "@/components/media/AddToAlbumDialog";
import { useShortcuts } from "@/hooks/useShortcuts";

import { MediaViewerContextMenu } from "@/components/media/MediaViewerContextMenu";
import { MediaViewerFilmstrip } from "@/components/media/MediaViewerFilmstrip";
import { MediaViewerInfoDrawer } from "@/components/media/MediaViewerInfoDrawer";
import { getMediaDetail, getMediaPage, getViewableMediaUrl, readMediaUrl, setArchived, setFavorite, setHidden, setTrashed, touchLastViewed } from "@/lib/tauri";
import type { MediaItem } from "@/types/media";
import { cn } from "@/utils/cn";
import { formatDateTime } from "@/utils/format";
import { openPath, revealItemInDir } from "@tauri-apps/plugin-opener";
import { writeText } from "@tauri-apps/plugin-clipboard-manager";

const NAV_WINDOW = 500;
const LOAD_AHEAD = 10;
type StageBgMode = "adaptive" | "dark" | "checkerboard";

export function ViewerPage() {
  const { id } = useParams<{ id: string }>();
  const navigate = useNavigate();

  const [sequence] = useState(() => (id ? openedSequence(id) : null));
  const [neighbors, setNeighbors] = useState<MediaItem[]>(sequence?.items ?? []);
  const neighborsRef = useRef(neighbors);
  neighborsRef.current = neighbors;
  const [item, setItem] = useState<MediaItem | null>(null);
  const [viewableUrl, setViewableUrl] = useState<string | null>(null);

  const [stageBg, setStageBg] = useState<StageBgMode>("adaptive");
  const [zoom, setZoom] = useState(1);
  const [pan, setPan] = useState({ x: 0, y: 0 });
  const [rotation, setRotation] = useState(0);
  const [isDragging, setIsDragging] = useState(false);
  const [dragStart, setDragStart] = useState({ x: 0, y: 0 });

  const [isInfoOpen, setIsInfoOpen] = useState(false);
  const [isPlayingSlideshow, setIsPlayingSlideshow] = useState(false);
  const [slideshowDelay, setSlideshowDelay] = useState(3500);
  const [isFullscreen, setIsFullscreen] = useState(false);
  const [toastMessage, setToastMessage] = useState<string | null>(null);
  const [failure, setFailure] = useState<string | null>(null);

  const [contextMenu, setContextMenu] = useState<{ x: number; y: number } | null>(null);
  const [albumDialog, setAlbumDialog] = useState(false);
  const { matches } = useShortcuts();

  const containerRef = useRef<HTMLDivElement>(null);

  useEffect(() => {
    if (!item || item.id !== id) return;
    let cancelled = false;
    setViewableUrl(null);
    getViewableMediaUrl(item.id)
      .then((url) => { if (!cancelled) setViewableUrl(url); })
      .catch((cause) => { if (!cancelled) setFailure(String(cause)); });
    return () => { cancelled = true; };
  }, [id, item?.id, item?.hash]);

  // Feeds "Continue where you left off" and the "Recently viewed" sort. Losing one is harmless.
  useEffect(() => {
    if (id) void touchLastViewed(id).catch(() => {});
  }, [id]);

  const closeViewer = useCallback(() => {
    if ((window.history.state?.idx ?? 0) > 0) navigate(-1);
    else navigate("/gallery", { replace: true });
  }, [navigate]);

  const showToast = useCallback((msg: string) => {
    setToastMessage(msg);
    setTimeout(() => setToastMessage(null), 2400);
  }, []);

  // Step through the list this photo was opened from, or the library when there was none.
  useEffect(() => {
    if (sequence) return;
    let cancelled = false;
    getMediaPage({ limit: NAV_WINDOW, offset: 0 })
      .then((page) => {
        if (!cancelled) setNeighbors(page.items);
      })
      .catch((cause) => {
        if (!cancelled) setFailure(String(cause));
      });
    return () => {
      cancelled = true;
    };
  }, [sequence]);

  useEffect(() => {
    if (!id) return;
    let cancelled = false;

    setZoom(1);
    setPan({ x: 0, y: 0 });
    setRotation(0);
    setContextMenu(null);
    setFailure(null);

    // The list has enough to show the photo at once. Its flags may be older than an edit made here.
    const listed = neighborsRef.current.find((entry) => entry.id === id);
    if (listed) setItem(listed);
    getMediaDetail(id)
      .then((detail) => {
        if (!cancelled) setItem(detail);
      })
      .catch((cause) => {
        if (!cancelled) setFailure(String(cause));
      });
    return () => {
      cancelled = true;
    };
  }, [id]);

  const index = neighbors.findIndex((entry) => entry.id === id);
  const prevItem = index > 0 ? neighbors[index - 1] : null;
  const nextItem = index >= 0 && index < neighbors.length - 1 ? neighbors[index + 1] : null;

  // Fetch the rest of a partly loaded list shortly before reaching its end.
  const reachedEnd = useRef(false);
  const nearEnd = index >= 0 && index >= neighbors.length - LOAD_AHEAD;
  useEffect(() => {
    if (!nearEnd || !sequence?.loadMore || reachedEnd.current) return;
    let cancelled = false;
    sequence
      .loadMore(neighbors.length)
      .then((more) => {
        if (cancelled) return;
        const known = new Set(sequence.items.map((entry) => entry.id));
        const added = more.filter((entry) => !known.has(entry.id));
        if (added.length === 0) {
          reachedEnd.current = true;
          return;
        }
        // Kept on the sequence too, so it is still complete after a visit to the editor.
        sequence.items = [...sequence.items, ...added];
        setNeighbors(sequence.items);
      })
      // The photos already listed still work; the next step tries again.
      .catch(() => {});
    return () => {
      cancelled = true;
    };
  }, [nearEnd, neighbors.length, sequence]);

  // Replaces the history entry, so closing returns to the list however far you stepped.
  const goTo = useCallback(
    (target: MediaItem | null) => {
      if (target) navigate(`/media/${target.id}`, { replace: true });
    },
    [navigate],
  );

  useEffect(() => {
    if (!isPlayingSlideshow) return;
    const interval = setInterval(() => {
      if (nextItem) {
        goTo(nextItem);
      } else if (neighbors.length > 0) {
        goTo(neighbors[0]); // loops back to the start
      }
    }, slideshowDelay);
    return () => clearInterval(interval);
  }, [isPlayingSlideshow, slideshowDelay, nextItem, neighbors, goTo]);

  useEffect(() => {
    // Bindings come from Settings rather than being written in here, so any of
    // these can be rebound without touching this handler.
    const onKey = (event: KeyboardEvent) => {
      // The album picker owns the keyboard while it is open.
      if (albumDialog) return;
      if (matches(event, "edit") && id) navigate(`/media/${id}/edit`, { replace: true });
      if (matches(event, "previous")) goTo(prevItem);
      if (matches(event, "next")) goTo(nextItem);
      if (matches(event, "close")) {
        if (isInfoOpen) setIsInfoOpen(false);
        else if (contextMenu) setContextMenu(null);
        else closeViewer();
      }
      // "=" sits on the same physical key as "+" on most layouts.
      if (matches(event, "zoomIn") || event.key === "=") handleZoomIn();
      if (matches(event, "zoomOut")) handleZoomOut();
      if (matches(event, "resetZoom")) handleResetZoom();
      if (matches(event, "rotate")) handleRotateCw();
      if (matches(event, "info")) setIsInfoOpen((prev) => !prev);
      if (matches(event, "slideshow")) {
        event.preventDefault();
        setIsPlayingSlideshow((prev) => !prev);
      }
      if (matches(event, "fullscreen")) toggleFullscreen();
      if (matches(event, "trash")) trash();
    };
    window.addEventListener("keydown", onKey);
    return () => window.removeEventListener("keydown", onKey);
  }, [goTo, prevItem, nextItem, navigate, closeViewer, isInfoOpen, contextMenu, albumDialog, id, matches]);

  const toggleFullscreen = () => {
    if (!document.fullscreenElement) {
      document.documentElement.requestFullscreen().catch(() => {});
      setIsFullscreen(true);
    } else {
      document.exitFullscreen().catch(() => {});
      setIsFullscreen(false);
    }
  };

  const handleZoomIn = () => {
    setZoom((prev) => Math.min(prev + 0.25, 4.0));
  };

  const handleZoomOut = () => {
    setZoom((prev) => {
      const next = Math.max(prev - 0.25, 0.5);
      if (next <= 1) setPan({ x: 0, y: 0 });
      return next;
    });
  };

  const handleResetZoom = () => {
    setZoom(1);
    setPan({ x: 0, y: 0 });
  };

  const handleDoubleTap = () => {
    if (zoom === 1) {
      setZoom(2);
    } else {
      handleResetZoom();
    }
  };

  const handleRotateCw = () => {
    setRotation((prev) => (prev + 90) % 360);
  };

  const handleRotateCcw = () => {
    setRotation((prev) => (prev - 90 + 360) % 360);
  };

  const handleWheel = (e: React.WheelEvent) => {
    e.preventDefault();
    if (e.deltaY < 0) {
      handleZoomIn();
    } else {
      handleZoomOut();
    }
  };

  const handleMouseDown = (e: React.MouseEvent) => {
    if (e.button !== 0) return;
    if (zoom > 1) {
      setIsDragging(true);
      setDragStart({ x: e.clientX - pan.x, y: e.clientY - pan.y });
    }
  };

  const handleMouseMove = (e: React.MouseEvent) => {
    if (isDragging && zoom > 1) {
      setPan({
        x: e.clientX - dragStart.x,
        y: e.clientY - dragStart.y,
      });
    }
  };

  const handleMouseUp = () => {
    setIsDragging(false);
  };

  const handleContextMenu = (e: React.MouseEvent) => {
    e.preventDefault();
    setContextMenu({ x: e.clientX, y: e.clientY });
  };

  const toggleFavorite = async () => {
    if (!item) return;
    const next = !item.isFavorite;
    await setFavorite(item.id, next);
    setItem({ ...item, isFavorite: next });
    showToast(next ? "Added to Favorites" : "Removed from Favorites");
  };

  const toggleHidden = async () => {
    if (!item) return;
    const isHidden = !item.isHidden;
    try {
      await setHidden(item.id, isHidden);
      setItem({ ...item, isHidden });
      showToast(isHidden ? "Hidden. Find it in Collections › Hidden" : "Back in your library");
    } catch {
      showToast("Couldn’t change this photo");
    }
  };

  const toggleArchived = async () => {
    if (!item) return;
    const isArchived = !item.isArchived;
    try {
      await setArchived(item.id, isArchived);
      setItem({ ...item, isArchived });
      showToast(isArchived ? "Archived. Find it in Collections › Archive" : "Back in your library");
    } catch {
      showToast("Couldn’t change this photo");
    }
  };

  const trash = async () => {
    if (!item) return;
    await setTrashed(item.id, true);
    showToast("Moved to Trash");
    closeViewer();
  };

  const handleCopyPath = async () => {
    if (!item) return;
    try {
      await writeText(item.path);
      showToast("File path copied to clipboard");
    } catch {
      await navigator.clipboard.writeText(item.path);
      showToast("File path copied to clipboard");
    }
  };

  const handleCopyImage = async () => {
    if (!item) return;
    if (item.mediaType === "video") {
      await handleCopyPath();
      return;
    }
    try {
      const url = await readMediaUrl(item.id, "original");
      const resp = await fetch(url);
      const blob = await resp.blob();
      await navigator.clipboard.write([
        new ClipboardItem({ [blob.type || "image/png"]: blob }),
      ]);
      showToast("Image copied to clipboard");
    } catch (err) {
      showToast("Copied file path to clipboard");
      await handleCopyPath();
    }
  };

  const handleOpenFolder = async () => {
    if (!item) return;
    try {
      await revealItemInDir(item.path);
    } catch {
      await openPath(item.path);
    }
  };

  const cycleStageBg = () => {
    if (stageBg === "adaptive") setStageBg("dark");
    else if (stageBg === "dark") setStageBg("checkerboard");
    else setStageBg("adaptive");
  };

  if (failure && !item) {
    return (
      <div className="fixed inset-0 z-50 grid place-items-center bg-canvas p-6 text-ink">
        <div className="max-w-md rounded-3xl border border-red-500/25 bg-panel p-7 text-center shadow-xl">
          <p className="text-base font-extrabold">Couldn’t open this photo</p>
          <p className="mt-2 break-words text-xs text-red-600">{failure}</p>
          <button onClick={closeViewer} className="mt-5 rounded-xl bg-honey px-4 py-2 text-xs font-extrabold text-[#3b2900]">
            Back to library
          </button>
        </div>
      </div>
    );
  }

  if (!item) {
    return (
      <div className="fixed inset-0 z-50 grid place-items-center bg-canvas text-sm font-medium text-ink-muted">
        <div className="flex flex-col items-center gap-3">
          <div className="size-8 rounded-full border-2 border-honey border-t-transparent animate-spin" />
          <span>Loading image…</span>
        </div>
      </div>
    );
  }

  return (
    <div
      ref={containerRef}
      className={cn(
        "fixed inset-0 z-50 flex flex-col overflow-hidden select-none transition-colors duration-200",
        stageBg === "adaptive" && "bg-canvas/95 text-ink backdrop-blur-2xl",
        stageBg === "dark" && "bg-[#09090b] text-white backdrop-blur-2xl",
        stageBg === "checkerboard" && "bg-canvas text-ink"
      )}
      style={
        stageBg === "checkerboard"
          ? {
              backgroundImage:
                "radial-gradient(#888 1px, transparent 0), radial-gradient(#888 1px, #e5e5e5 0)",
              backgroundPosition: "0 0, 10px 10px",
              backgroundSize: "20px 20px",
            }
          : undefined
      }
      onMouseMove={handleMouseMove}
      onMouseUp={handleMouseUp}
    >
      {toastMessage && (
        <div className="absolute top-16 left-1/2 -translate-x-1/2 z-50 flex items-center gap-2 rounded-full border border-honey/40 bg-panel px-4 py-2 text-xs font-semibold text-ink shadow-xl backdrop-blur-md animate-in fade-in slide-in-from-top-2 duration-150">
          <Check size={14} className="text-honey" />
          <span>{toastMessage}</span>
        </div>
      )}

      <header className="relative z-30 flex h-16 items-center justify-between px-6 border-b border-ink/[.2] bg-panel/40 dark:bg-panel/40 backdrop-blur-md">
        <div className="flex items-center gap-3 min-w-0">
          <button
            onClick={closeViewer}
            className="flex items-center gap-2 rounded-xl border border-ink/[.3] bg-panel/60 px-3 py-1.5 text-xs font-semibold hover:border-honey/50 hover:bg-honey/15 hover:text-honey transition"
            aria-label="Back to Gallery"
          >
            <X size={15} />
            <span>Close</span>
          </button>

          <div className="min-w-0 border-l border-ink/[.3] pl-3">
            <h1 className="text-xs font-bold truncate max-w-[280px] sm:max-w-md">
              {item.filename}
            </h1>
            <p className="text-[11px] text-ink-muted truncate">
              {formatDateTime(item.takenAtOverride ?? item.takenAt ?? item.createdAt)}{" "}
              {item.width && item.height ? `· ${item.width} × ${item.height}` : ""}
            </p>
          </div>
        </div>

        {isPlayingSlideshow && (
          <div className="hidden sm:flex items-center gap-1.5 rounded-full border border-honey/40 bg-honey/10 px-3 py-1 text-[11px] font-bold text-honey animate-pulse">
            <Sparkles size={13} />
            <span>Slideshow Playing</span>
          </div>
        )}

        <div className="flex items-center gap-1.5">
          {item.mediaType === "image" && (
            <button
              onClick={() => navigate(`/media/${item.id}/edit`, { replace: true })}
              className="rounded-xl border border-ink/[.3] bg-panel/60 p-2 text-ink-soft hover:text-honey hover:border-honey/40 transition"
              title="Edit (E)"
              aria-label="Edit photo"
            >
              <SlidersHorizontal size={17} />
            </button>
          )}

          <button
            onClick={() => setAlbumDialog(true)}
            className="rounded-xl border border-ink/[.3] bg-panel/60 p-2 text-ink-soft hover:text-honey hover:border-honey/40 transition"
            title="Add to album"
            aria-label="Add to album"
          >
            <FolderPlus size={17} />
          </button>

          <button
            onClick={toggleFavorite}
            className="rounded-xl border border-ink/[.3] bg-panel/60 p-2 text-ink-soft hover:text-honey hover:border-honey/40 transition"
            title="Toggle Favorite"
            aria-label="Toggle favorite"
          >
            <Heart
              size={17}
              className={cn(item.isFavorite && "fill-honey text-honey")}
            />
          </button>

          <button
            onClick={handleCopyPath}
            className="rounded-xl border border-ink/[.3] bg-panel/60 p-2 text-ink-soft hover:text-honey hover:border-honey/40 transition"
            title="Copy Path"
            aria-label="Copy Path"
          >
            <Copy size={17} />
          </button>

          <button
            onClick={cycleStageBg}
            className="rounded-xl border border-ink/[.3] bg-panel/60 p-2 text-ink-soft hover:text-honey hover:border-honey/40 transition"
            title={`Stage Theme: ${stageBg}`}
            aria-label="Cycle stage background"
          >
            {stageBg === "adaptive" ? (
              <Sun size={17} />
            ) : stageBg === "dark" ? (
              <Moon size={17} />
            ) : (
              <Grid size={17} />
            )}
          </button>

          <button
            onClick={() => setIsInfoOpen((prev) => !prev)}
            className={cn(
              "rounded-xl border border-ink/[.3] bg-panel/60 p-2 text-ink-soft hover:text-honey hover:border-honey/40 transition",
              isInfoOpen && "border-honey text-honey bg-honey/15"
            )}
            title="Toggle Info Panel (I)"
            aria-label="Toggle info panel"
          >
            <Info size={17} />
          </button>

          <button
            onClick={toggleArchived}
            className="rounded-xl border border-ink/[.3] bg-panel/60 p-2 text-ink-soft hover:text-honey hover:border-honey/40 transition"
            title={item.isArchived ? "Unarchive" : "Archive"}
            aria-label={item.isArchived ? "Unarchive" : "Archive"}
          >
            {item.isArchived ? <ArchiveRestore size={17} /> : <Archive size={17} />}
          </button>

          <button
            onClick={toggleHidden}
            className="rounded-xl border border-ink/[.3] bg-panel/60 p-2 text-ink-soft hover:text-honey hover:border-honey/40 transition"
            title={item.isHidden ? "Unhide" : "Hide"}
            aria-label={item.isHidden ? "Unhide" : "Hide"}
          >
            {item.isHidden ? <Eye size={17} /> : <EyeOff size={17} />}
          </button>

          <button
            onClick={trash}
            className="rounded-xl border border-ink/[.3] bg-panel/60 p-2 text-ink-soft hover:text-honey hover:border-honey/40 transition"
            title="Move to Trash"
            aria-label="Move to trash"
          >
            <Trash2 size={17} />
          </button>
        </div>
      </header>

      <div
        className="relative flex flex-1 items-center justify-center overflow-hidden p-6 cursor-grab active:cursor-grabbing"
        onWheel={handleWheel}
        onMouseDown={handleMouseDown}
        onDoubleClick={handleDoubleTap}
        onContextMenu={handleContextMenu}
      >
        {prevItem && (
          <button
            onClick={() => goTo(prevItem)}
            className="absolute left-6 top-1/2 z-20 grid size-12 -translate-y-1/2 place-items-center rounded-2xl border border-white/20 dark:border-white/10 bg-panel/75 text-ink shadow-xl backdrop-blur-xl transition hover:scale-110 hover:border-honey hover:text-honey active:scale-95"
            aria-label="Previous image"
          >
            <ChevronLeft size={24} />
          </button>
        )}

        <div
          className="flex h-full w-full items-center justify-center transition-transform duration-75 ease-out"
          style={{
            transform: `translate(${pan.x}px, ${pan.y}px) scale(${zoom}) rotate(${rotation}deg)`,
            transformOrigin: "center center",
          }}
        >
          {viewableUrl && item.mediaType === "video" ? (
            <video key={item.id} src={viewableUrl} controls preload="metadata" className="max-h-full max-w-full rounded-2xl object-contain shadow-2xl" onClick={(event) => event.stopPropagation()} />
          ) : viewableUrl ? (
            <img src={viewableUrl} alt={item.filename} className="max-h-full max-w-full rounded-2xl object-contain shadow-2xl transition-all duration-150 pointer-events-none" />
          ) : (
            <div className="size-20 animate-pulse rounded-2xl bg-shell" />
          )}
        </div>

        {nextItem && (
          <button
            onClick={() => goTo(nextItem)}
            className="absolute right-6 top-1/2 z-20 grid size-12 -translate-y-1/2 place-items-center rounded-2xl border border-white/20 dark:border-white/10 bg-panel/75 text-ink shadow-xl backdrop-blur-xl transition hover:scale-110 hover:border-honey hover:text-honey active:scale-95"
            aria-label="Next image"
          >
            <ChevronRight size={24} />
          </button>
        )}
      </div>

      <div className="relative z-30 flex flex-col items-center gap-2 pb-4">
        <MediaViewerFilmstrip
          items={neighbors}
          currentId={item.id}
          onSelect={goTo}
        />

        <div className="flex items-center gap-1.5 rounded-2xl border border-white/20 dark:border-white/10 bg-panel/80 p-1.5 shadow-2xl backdrop-blur-2xl text-ink text-xs">
          <button
            onClick={handleZoomOut}
            className="rounded-xl p-2 hover:bg-honey/15 hover:text-honey transition"
            title="Zoom Out (-)"
            aria-label="Zoom out"
          >
            <ZoomOut size={16} />
          </button>

          <button
            onClick={handleResetZoom}
            className="rounded-xl px-2.5 py-1 font-bold text-[11px] hover:bg-honey/15 hover:text-honey transition"
            title="Reset Zoom / Fit to Screen"
            aria-label="Reset zoom"
          >
            {zoom === 1 ? "Fit" : `${Math.round(zoom * 100)}%`}
          </button>

          <button
            onClick={handleZoomIn}
            className="rounded-xl p-2 hover:bg-honey/15 hover:text-honey transition"
            title="Zoom In (+)"
            aria-label="Zoom in"
          >
            <ZoomIn size={16} />
          </button>

          <div className="h-4 w-px bg-ink/[.4] my-auto mx-0.5" />

          <button
            onClick={handleRotateCcw}
            className="rounded-xl p-2 hover:bg-honey/15 hover:text-honey transition"
            title="Rotate Left (Shift+R)"
            aria-label="Rotate left"
          >
            <RotateCcw size={16} />
          </button>

          <button
            onClick={handleRotateCw}
            className="rounded-xl p-2 hover:bg-honey/15 hover:text-honey transition"
            title="Rotate Right (R)"
            aria-label="Rotate right"
          >
            <RotateCw size={16} />
          </button>

          <div className="h-4 w-px bg-ink/[.4] my-auto mx-0.5" />

          <button
            onClick={() => setIsPlayingSlideshow((prev) => !prev)}
            className={cn(
              "rounded-xl p-2 transition",
              isPlayingSlideshow
                ? "bg-honey text-[#3b2900]"
                : "hover:bg-honey/15 hover:text-honey"
            )}
            title="Slideshow (Space)"
            aria-label={isPlayingSlideshow ? "Pause slideshow" : "Play slideshow"}
          >
            {isPlayingSlideshow ? <Pause size={16} /> : <Play size={16} />}
          </button>

          <select
            value={slideshowDelay}
            onChange={(event) => setSlideshowDelay(Number(event.target.value))}
            className="h-8 rounded-lg border border-ink/[.2] bg-panel px-2 text-[11px] font-bold text-ink outline-none"
            aria-label="Slideshow speed"
            title="Slideshow speed"
          >
            <option value={6000}>Slow</option>
            <option value={3500}>Normal</option>
            <option value={2000}>Fast</option>
          </select>

          <button
            onClick={toggleFullscreen}
            className="rounded-xl p-2 hover:bg-honey/15 hover:text-honey transition"
            title="Fullscreen (F)"
            aria-label={isFullscreen ? "Exit fullscreen" : "Enter fullscreen"}
          >
            {isFullscreen ? <Minimize2 size={16} /> : <Maximize2 size={16} />}
          </button>
        </div>
      </div>

      <MediaViewerInfoDrawer
        item={item}
        isOpen={isInfoOpen}
        onClose={() => setIsInfoOpen(false)}
        onCopyPath={handleCopyPath}
        onOpenFolder={handleOpenFolder}
      />

      {contextMenu && (
        <MediaViewerContextMenu
          x={contextMenu.x}
          y={contextMenu.y}
          onClose={() => setContextMenu(null)}
          item={item}
          onZoomIn={handleZoomIn}
          onZoomOut={handleZoomOut}
          onResetZoom={handleResetZoom}
          onRotate={handleRotateCw}
          onToggleFavorite={toggleFavorite}
          onToggleInfo={() => setIsInfoOpen((prev) => !prev)}
          onToggleArchived={toggleArchived}
          onToggleHidden={toggleHidden}
          onTrash={trash}
          onCopyPath={handleCopyPath}
          onCopyImage={handleCopyImage}
          onOpenFolder={handleOpenFolder}
        />
      )}

      {albumDialog && (
        <AddToAlbumDialog mediaIds={[item.id]} onClose={() => setAlbumDialog(false)} />
      )}
    </div>
  );
}
