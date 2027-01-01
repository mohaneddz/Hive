![Hive](screenshots/cover.avif)

<h1 style="font-family: Arial, sans-serif; font-size: 36px; color: #7C5CFC; display: flex; align-items: center; gap: 12px; border-bottom: 3px solid #7C5CFC; padding-bottom: 8px;">
  Hive — Local-First Photo Library
</h1>

Hive is a local-first desktop photo library and gallery manager. It indexes photos and videos from
folders you choose, and layers on-device AI (face recognition, semantic search, duplicate
detection, OCR, and a gallery chat assistant) on top — all without uploading anything to the cloud.
Built with **Tauri, React, TypeScript, Tailwind CSS, SQLite, and a local ONNX/Candle ML stack**.

---

## Tech Used

![Tauri](https://img.shields.io/badge/Tauri-24C8DB?style=for-the-badge&logo=tauri&logoColor=white)
![React](https://img.shields.io/badge/React-61DAFB?style=for-the-badge&logo=react&logoColor=black)
![TypeScript](https://img.shields.io/badge/TypeScript-3178C6?style=for-the-badge&logo=typescript&logoColor=white)
![Vite](https://img.shields.io/badge/Vite-646CFF?style=for-the-badge&logo=vite&logoColor=white)
![Tailwind CSS](https://img.shields.io/badge/Tailwind_CSS-06B6D4?style=for-the-badge&logo=tailwindcss&logoColor=white)
![Rust](https://img.shields.io/badge/Rust-000000?style=for-the-badge&logo=rust&logoColor=white)
![SQLite](https://img.shields.io/badge/SQLite-003B57?style=for-the-badge&logo=sqlite&logoColor=white)
![pnpm](https://img.shields.io/badge/pnpm-F69220?style=for-the-badge&logo=pnpm&logoColor=white)

---

## Features

- **Gallery & Timeline** — paginated grid view with live indexing progress, folder filters, and an
  undated-photos bucket
- **Viewer** — image zoom/pan/rotate, video playback, slideshow, filmstrip, info drawer, context menu
- **Search** — exact search (SQLite FTS5 over filename/camera/OCR text) and semantic search
  (CLIP ViT-B/32 text-to-image), with server-side filters, pagination, and a gallery chat panel
- **People** — on-device face detection (UltraFace) and recognition (ArcFace) with incremental
  clustering, rename, and a per-person photo grid
- **Places** — GPS-clustered offline world map with zoom, pan, and fullscreen. Online street tiles
  and reverse-geocoded place names are optional.
- **Collections** — manual albums plus rule-based smart views (favorites, hidden, archive) and
  auto-groups (timeline events, trips); auto-tags can be corrected in the viewer
- **Duplicate detection** — perceptual-hash + union-find clustering to surface near-duplicate photos
- **Editor** — crop, rotate, filters, exposure/color adjustment, and metadata editing
- **Utilities** — storage analyzer, library health scan, blur detection, batch rename/convert/compress,
  export, and backup/restore
- **Trash** — restore, permanently delete, or empty
- **Gallery chat** — a local LLM (Qwen2.5-1.5B-Instruct GGUF via `candle`, pure Rust) answers questions
  using filenames, dates, camera metadata, OCR, captions, tags, recognized people, and cached place names
- **Optional AI enrichment** — auto-tags, text recognition, faces, captions, and sensitive-content
  filtering run on new photos in the background once their models are downloaded. Aesthetic ranking
  and best-photo selection run on demand
- **Explorer** — a real drive/folder browser to pick and watch folders, with incremental reindexing on
  file changes
- AI models are downloaded on demand from Settings; enrichment runs locally after download

---

## Screenshots

<table>
  <thead>
    <tr>
      <th>View</th>
      <th>Dark</th>
      <th>Light</th>
    </tr>
  </thead>
  <tbody>
    <tr>
      <td><strong>Home</strong></td>
      <td align="center"><img src="screenshots/dark_01_home.webp" alt="Hive Home (Dark)" width="360"/></td>
      <td align="center"><img src="screenshots/light_01_home.webp" alt="Hive Home (Light)" width="360"/></td>
    </tr>
    <tr>
      <td><strong>Gallery</strong></td>
      <td align="center"><img src="screenshots/dark_02_gallery.webp" alt="Hive Gallery (Dark)" width="360"/></td>
      <td align="center"><img src="screenshots/light_02_gallery.webp" alt="Hive Gallery (Light)" width="360"/></td>
    </tr>
    <tr>
      <td><strong>Collections</strong></td>
      <td align="center"><img src="screenshots/dark_03_collections.webp" alt="Hive Collections (Dark)" width="360"/></td>
      <td align="center"><img src="screenshots/light_03_collections.webp" alt="Hive Collections (Light)" width="360"/></td>
    </tr>
    <tr>
      <td><strong>People</strong></td>
      <td align="center"><img src="screenshots/dark_04_people.webp" alt="Hive People (Dark)" width="360"/></td>
      <td align="center"><img src="screenshots/light_04_people.webp" alt="Hive People (Light)" width="360"/></td>
    </tr>
    <tr>
      <td><strong>Places</strong></td>
      <td align="center"><img src="screenshots/dark_05_places.webp" alt="Hive Places (Dark)" width="360"/></td>
      <td align="center"><img src="screenshots/light_05_places.webp" alt="Hive Places (Light)" width="360"/></td>
    </tr>
    <tr>
      <td><strong>Explorer</strong></td>
      <td align="center"><img src="screenshots/dark_06_explorer.webp" alt="Hive Explorer (Dark)" width="360"/></td>
      <td align="center"><img src="screenshots/light_06_explorer.webp" alt="Hive Explorer (Light)" width="360"/></td>
    </tr>
    <tr>
      <td><strong>Settings</strong></td>
      <td align="center"><img src="screenshots/dark_07_settings.webp" alt="Hive Settings (Dark)" width="360"/></td>
      <td align="center"><img src="screenshots/light_07_settings.webp" alt="Hive Settings (Light)" width="360"/></td>
    </tr>
  </tbody>
</table>

---

## Project Structure

```text
src/
|-- components/             # brand, chat, collections, duplicates, editor, layout, media,
|                            # projects, search, settings, tasks, utilities, ui primitives
|-- pages/                  # Home, Gallery, Viewer, Search, Collections, People, Places,
|                            # Explorer, Utilities, Trash, Settings, Editor, Album detail
|-- hooks/                  # gallery state, theme, window controls
|-- App.tsx                 # Application shell
`-- main.tsx                # React entry point

src-tauri/
|-- src/
|   |-- ai/                 # CLIP, faces, OCR, chat LLM commands
|   |-- commands/           # Tauri command handlers
|   |-- db.rs               # SQLite (rusqlite, WAL) schema/access
|   |-- duplicates.rs        # perceptual-hash duplicate clustering
|   |-- indexing.rs          # file hashing, EXIF, phash indexing
|   |-- jobs.rs              # background job queue + progress events
|   |-- thumbnails.rs        # image/video thumbnail generation
|   `-- watcher.rs           # per-folder file watcher, incremental reindex
|-- capabilities/           # Tauri permission definitions
`-- Cargo.toml               # Rust dependencies (rusqlite, ort, candle, image, kamadak-exif, ...)
```

---

## Getting Started

### Prerequisites

- Node.js 20.19+ on the 20.x line, or Node.js 22.12+
- pnpm
- Rust toolchain
- Tauri system dependencies for your operating system
- `ffmpeg` and `ffprobe` on PATH (optional). They enable video duration, size and capture date, video thumbnails and compression, AVIF decoding in the Rust
  media tools, and a fallback for some files the built-in HEIC and RAW decoders cannot read.

### Install and run

```bash
pnpm install
pnpm tauri dev
```

### Available Scripts

```bash
pnpm dev          # Start Vite
pnpm build        # Type-check and build frontend assets
pnpm typecheck    # Run TypeScript checking
pnpm rust:check   # Check the Rust/Tauri application
cargo test --locked --manifest-path src-tauri/Cargo.toml --lib
pnpm preview      # Preview the production frontend build
pnpm tauri dev    # Run the desktop app
```

---

## Data & Local AI

- The library lives in a local SQLite database (`hive.db`) that only the Rust backend opens.
- Every AI feature (semantic search, face recognition, duplicate detection, OCR, gallery chat) runs
  on-device — no photos or metadata leave the machine.
- The Rust backend (`ort` for ONNX, `candle` for the chat LLM) does the real work; the frontend is a
  thin, reactive view over background jobs and SQLite queries.

## Current Status

Hive is in pre-release development at `0.1.0`. The [roadmap](docs/roadmap.md) tracks completed
work and the remaining release checks. The [media pipeline inventory](docs/media-pipeline.md)
describes format and codec coverage. Files in `docs/state/` are dated historical snapshots.
