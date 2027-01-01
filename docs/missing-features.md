# What Hive is missing

Audit of 2027-01-01. Items marked **live** were reproduced in a running release build against a
disposable 400-file library. The rest were found by reading the code. Effort: S, M, L.

## Broken

- [ ] **Restoring a backup stops Hive from opening** (live, S). The SQL plugin preloads `hive.db`
  before `take_pending_restore` replaces it, so every launch fails with "Access is denied". The
  function deletes the WAL first, which can also lose recent changes. Way out by hand: delete
  `hive.db.pending-restore`. Nothing in the frontend uses the SQL plugin, so it can be removed.
- [ ] **Exact search fails on `-`, `.`, `'` and brackets** (live, S). `IMG-2021-003.jpg` returns
  "no such column: 2021". Terms have to be quoted for FTS5 in `commands/search.rs`.
- [ ] **Deleted files stay in the library** (live, M). The watcher ignores removals, so a rename
  leaves a duplicate entry. A rescan does not clean up either; only Utilities > Missing does.
- [ ] **Files added while Hive is closed are never indexed** (live, S). Nothing scans at startup,
  and a scan interrupted by closing the app is not resumed.
- [ ] **A filter with no matches is a dead end** (live, S). The toolbar disappears with the results
  and the page claims "No media yet".

## Built in the backend, unreachable in the UI

- [ ] **Hide and Archive** (S). `set_hidden` and `set_archived` have no caller, so both views in
  Collections stay empty (only automatic sensitive-content hiding fills Hidden).
- [ ] **Continue where you left off, Recently viewed** (live, S). `touch_last_viewed` has no caller.

## Incomplete

- [ ] **Viewer navigation ignores where you came from** (S). Previous, next, filmstrip and slideshow
  always use the newest 500 library items, even from an album, a search or a person.
- [ ] **Hidden photos show up in People and smart albums** (S). Both only exclude trashed items.
- [ ] **Tags you removed still count** in smart albums, album suggestions and chat (S).
- [ ] **New photos are not enriched after a restart** (M). Scans only run AI models that already
  happen to be in memory, and never run faces, captions or sensitive-content checks.
- [ ] **Videos have no duration, size or capture date** (M).
- [ ] **A failed model download keeps showing as running** (S). `fail_job` never emits an event.
- [ ] **Archive says "still searchable"** but search excludes archived items (S).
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
