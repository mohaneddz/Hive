# What Hive is missing

Audit of 2027-01-01. Items marked **live** were reproduced in a running release build against a
disposable 400-file library. The rest were found by reading the code. Effort: S, M, L.
Everything that was listed as broken, and the features the UI could not reach, were fixed the same day.

## Incomplete

- [ ] **Viewer navigation ignores where you came from** (S). Previous, next, filmstrip and slideshow
  always use the newest 500 library items, even from an album, a search or a person.
- [ ] **Tags you removed still count** in smart albums, album suggestions and chat (S).
- [ ] **New photos are not enriched after a restart** (M). Scans only run AI models that already
  happen to be in memory, and never run faces, captions or sensitive-content checks.
- [ ] **Videos have no duration, size or capture date** (M).
- [ ] **A failed model download keeps showing as running** (S). `fail_job` never emits an event.
- [ ] **Removing a folder leaves its search rows, thumbnails and face crops behind** (S).

## Slow

Measured with 10,000 synthetic photos. These run on the main thread, so the window freezes.

- [ ] Timeline by day: 12.6 s. One extra full table scan per day in `get_timeline` (S).
- [ ] Places: 5.4 s at city precision, 15.6 s at street precision, same cause (S). The test data
  spreads photos over 879 places, so a typical library will be faster.
- [ ] Opening `C:\` in Explorer: 1.6 s (M).
- [ ] The window still lags for seconds while AI backfills run (live, M). Every command slows down,
  not only the AI ones, so the cause is not the model lock. Embedding runs at about 4 photos/s.
- [ ] No index covers the gallery's sort order: 8 ms at 10,000 photos, 27 ms at 50,000 (S).

## Planned in `.idea`, not started

Similar-image search, side-by-side compare, histogram, command palette, system tray, autostart,
background and object removal, super resolution, plugins.

## Release

- [ ] Clean-machine installer check, upgrade test, signing and tag (see `roadmap.md`).
- [ ] No CI and no frontend tests.
