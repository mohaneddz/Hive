# What Hive is missing

Audit of 2027-01-01. Items marked **live** were reproduced in a running release build against a
disposable 400-file library. The rest were found by reading the code. Effort: S, M, L.
Everything that was listed as broken, incomplete or unreachable from the UI was fixed the same day.

## Slow

Measured with synthetic libraries.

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
