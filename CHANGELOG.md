# Changelog

All notable changes to CottonData are documented in this file.

## [0.14.0] — 2026-12-08

### Added
- **UPDATE / DELETE Without `WHERE` Safety Guard**:
  - Real-time SQL linter and safety analyzer flagging `UPDATE` and `DELETE` statements lacking a top-level `WHERE` clause (including CTE `WITH ...` queries, subquery `WHERE` false-negatives, and empty `WHERE` clauses).
  - Non-jumping **Safety guard** banner positioned directly below the SQL editor with a 1-click **`Add WHERE`** quick-fix button (and `Add WHERE in Editor` action).
  - Pre-execution confirmation modal with asynchronous impacted row count (`SELECT COUNT(*) FROM <table>`) and a direct **`Proceed`** action when the user intentionally wants to run without `WHERE`.
  - Configurable in **Settings → Query Safety** (`confirm_unsafe_dml`, enabled by default and always enforced on Production connections); `cottondata-cli query` also blocks unqualified `UPDATE`/`DELETE` unless `--allow-unsafe-write` is passed.
- **Searchable Database / Schema Picker**: top-bar database selector now opens a searchable dropdown with auto-focused filter input (`Search database…`), prefix-first matching, and keyboard navigation (`Enter` / `Esc`).
- **Tab Right-Click Context Menu & Inline Rename**: right-clicking any document/console tab exposes **Rename tab** (also triggered on double-click with inline editing), **Duplicate console** / **Open SQL in new console**, **New console**, **Close tab**, **Close other tabs**, and **Close tabs to the right**.
- **Sticky Pin Column (`Pin column`)**: right-click any column header or data cell in query results or table views to **Pin column** / **Unpin column** (or **Unpin all columns**); pinned columns stay frozen on the left during horizontal scrolling.
- **Linux Prebuilt Archives**: prebuilt `CottonData-linux-x64.tar.gz` and `CottonData-linux-arm64.tar.gz` release packages (`eframe` `wayland`/`x11` and `rfd` `xdg-portal` + `tokio`).

### Changed
- **CLI `query` is read-only by default**: writes need the new `--allow-write` flag, so scripts and AI agents cannot change data by accident. A server slot marked Read-Only stays read-only even with the flag.

### Fixed
- **Read-Only Guard bypasses**: the guard now checks every statement of a multi-statement script (`SELECT 1; DROP TABLE t` was allowed), rejects MySQL executable comments (`/*! DROP TABLE t */`), backslash-escaped quotes and SQL Server bracket identifiers that hide a write, `SELECT ... INTO`, `INTO OUTFILE`, `MERGE`, `EXPLAIN ANALYZE` of writes, `FLUSH`, and `SET GLOBAL`/`PERSIST`/`TRANSACTION`/`PASSWORD`. Applies to MySQL, SQL Server, PostgreSQL, and SQLite.

## [0.13.0] — 2026-11-30

### Added
- **Data Grid Refresh Controls**: visible **Refresh** button at the left of the table Data Grid toolbar (`Cmd/Ctrl+R`), safe reload of the current filter, sort, and page with the existing unsaved-change guard, and a one-shot automatic reload when returning to a table tab or app window after two seconds. No background polling or fixed five-second refresh.
- **WHERE Column Autocomplete**: schema-aware column suggestions in the table Data Grid `WHERE` bar, including all columns after a space or operator, `Tab`/`Enter` to accept, `Esc` to dismiss, caret-aware insertion, and suppression inside string literals and comments.
- **Schema JSON Export for CottonAPI**: right-click a database or schema and choose **Export schema JSON…** to write a `SchemaSnapshot` contract for the CottonAPI Contracts tab. Supports MySQL and SQL Server.
- **CLI SQL Server Support & Schema Export**: `cottondata-cli` now connects to SQL Server (`--engine mssql`), and `schema <server>` exports a schema snapshot with optional `--detail`, `--format json|text`, and `--out <path>`.

### Fixed
- Table page reloads preserve manually resized column widths when the column set is unchanged.
- Activation-triggered table reloads no longer add duplicate query history entries.

## [0.12.1] — 2026-11-27

### Fixed
- **Data Grid toolbar giant vertical white gap on wide displays (e.g. MacBook Pro M1 Pro)**: removed the nested `ui.scope` wrapper inside `with_ghost_visuals` (`ghost_button`, `tinted_ghost_button`, `icon_button`), rendered `pill` badges atomically without a nested `Frame` child `Ui`, replaced `ui.add_enabled_ui` inside wrapped toolbars with `icon_button_enabled`, forced single-line `TextWrapMode::Extend` on toolbar buttons/labels, and pre-wrapped `ComboBox` / `styled_text_input` / `segmented_tabs` inside `ui.horizontal_wrapped`. Previously, when a button like `+ Row`, `Filter`, or `Row list` landed at the right edge of a wrapped toolbar row, its text collapsed one character per line vertically and inflated both Row 1 and Row 2 into a large white gap.

## [0.12.0] — 2026-11-27

### Added
- **DataGrip-Style SQL Code Folding (`crates/sql/src/fold.rs`, `crates/desktop/src/app/sql_fold.rs`)**:
  - Fold and unfold multi-line SQL statements, multi-line clauses (`SELECT`, `FROM`, `JOIN..ON`, `WHERE`, `GROUP BY`, `HAVING`, `ORDER BY`, `SET`, `VALUES`, `UNION`), CTEs (`WITH ... AS (...)`), subqueries and parenthesized blocks, `CASE ... END`, procedural blocks (`BEGIN ... END`, `BEGIN TRY/CATCH`, `IF ... END IF`), PostgreSQL dollar-quoted bodies (`$$ ... $$`), multi-line comments (`/* ... */`, consecutive `--`/`#`), and custom `-- region Name` / `-- endregion` blocks.
  - True document line numbers in the gutter, hover scope guide line & range tint, `Alt+Click` recursive fold/unfold, clickable inline fold pills (`… 12 lines`, `… )`, `… END`) with syntax-highlighted SQL hover preview tooltips, toolbar Fold/Unfold buttons, and keyboard shortcuts (`Cmd/Ctrl+Alt+[`, `Cmd/Ctrl+Alt+]`, `Cmd/Ctrl+Alt+Shift+[`, `Cmd/Ctrl+Alt+Shift+]`).
  - Document-level undo/redo stack, full-text clipboard copy/cut across collapsed folds, safe fold-boundary Backspace auto-unfolding, doc-space syntax highlighting, fold-aware Find & Replace and line editing shortcuts, and automatic fold persistence in workspace sessions (`sessions.json`).
- **Live SQL Error Highlighting & 1-Click Quick-Fix Suggestions (`crates/sql/src/lint.rs`, driver diagnostics)**:
  - Real-time static SQL linter detecting unclosed quotes/parentheses/comments/`CASE`/`BEGIN`, trailing commas before clauses, keyword typos (`SELCT`, `FORM`, `WHER`, `GROPU BY`, etc.), `GROUP`/`ORDER` without `BY`, `= NULL` / `!= NULL` predicates, dialect mismatches (`LIMIT` on SQL Server, `IFNULL`/backticks on PostgreSQL, `ILIKE` on non-PostgreSQL), and schema-aware unknown table/column checks with fuzzy *"Did you mean…?"* suggestions.
  - Structured server error locations across PostgreSQL/CockroachDB (`position`, `SQLSTATE`, server hints), MySQL (`near '...' at line N`, error codes `1052`/`1054`/`1055`/`1064`/`1146`/`1305`), SQL Server (`TokenError::line()`, codes `102`/`156`/`207`/`208`/`209`/`8120`), and SQLite.
  - Squiggly error/warning underlines, hover & keyboard (`Alt+Enter` / `Cmd/Ctrl+.`) Quick-Fix popover with 1-click patches, and an actionable error banner with *Jump* and *Apply Fix*.
- **Query Execution Status Indicators**:
  - Green checkmark (`✓`) and red cross (`✗`) indicators both in the SQL editor gutter on executed query lines (with hover summary tooltips) and beside the editor status bar.

### Changed
- **Top-Right Toast Notifications**: moved workspace toast overlays from bottom-right to top-right just below the document tab strip so the `+` New Console button remains unobstructed.

## [0.11.1] — 2026-11-27

### Fixed
- **Crash on launch with non-ASCII SQL**: `split_statements` sliced the script at byte offsets that could fall inside a multibyte character (accented letters, smart quotes, emoji, CJK), aborting the app on the first frame after a session was restored. The `DELIMITER` keyword and the active delimiter are now matched on bytes.
- **Windows build**: PostgreSQL Unix socket support is limited to Unix platforms, and the in-app updater compiles against `zip` 2.

### Added
- Prebuilt Windows portable archive (`CottonData-windows-x64.zip`) and install instructions in the README.

## [0.11.0] — 2026-11-27

### Added
- **Fast Auto-Limited Queries & Infinite Scroll (`crates/sql/src/paging.rs`, `crates/grid/src/page.rs`)**:
  - Automatic server-side row cap (`page_size = 100` by default) for unbounded `SELECT` queries across all five engines (`SET SESSION sql_select_limit` on MySQL/MariaDB, batched `SET ROWCOUNT` on SQL Server, cursor-capped reads on PostgreSQL, `LIMIT` push-down on CockroachDB, and early step termination on SQLite), with a toolbar `Limit` selector (`50`, `100`, `200`, `500`, `1,000`, `Unlimited`).
  - Automatic infinite-scroll continuation (`FetchMoreRows` + `ColumnarPage::append_page`) and $O(1)$ keyset seek pagination for single-PK Table Tabs.
- **Click-to-Sort Column Headers (`DESC → ASC → Default`)**:
  - Click any column header in both **Table Tabs** and **SQL Console** results to cycle `DESC → ASC → Default`, with right-pinned sort icons (`SORT_DESCENDING` / `SORT_ASCENDING`, hover `ARROWS_DOWN_UP`) that never clip behind `…`.
  - Instant zero-copy in-memory sorting when all rows are loaded, and automatic server-side `ORDER BY` + continuation across all five dialects when more rows exist on the server.
  - Column header right-click context menu (*Sort Descending*, *Sort Ascending*, *Clear Sort*, *Auto-fit all columns*, *Reset column widths*).
- **Drag-and-Drop Server Reordering in Database Explorer**:
  - Drag servers with the grip handle (with ghost pill, 2px insertion indicator, `Esc` cancel, and *Move Up / Move Down* context menu actions) backed by a decoupled display order in `ServerRegistry` so live connections remain uninterrupted and `#1..#N` / `Cmd+1..0` shortcuts stay in sync.
- **Custom Environment Labels & Colors**:
  - Choose **CUSTOM** in the connection dialog to define any environment label (up to 24 characters), pick from 8 high-contrast color swatches with live badge preview, and toggle the **Production safety guard** (backward-compatible with existing `servers.json`).
- **Cross-Platform In-App Self-Updater (`crates/desktop/src/updater.rs`, `.github/workflows/release.yml`)**:
  - Top-bar update button, Settings *Updates* section (with startup auto-check toggle), and modal progress viewer powered by pure-Rust `ureq` + mandatory `SHA256SUMS.txt` verification.
  - Automated install & relaunch on **macOS** (`.app` atomic swap + `codesign --verify` + LaunchServices refresh), **Windows** (Inno Setup `/SILENT` upgrade & Portable zip atomic swap), and **Linux** (writable tarball atomic swap & `.deb` handoff), paired with a multi-OS GitHub Actions release workflow.
- **Grid & Navigation Ergonomics**:
  - `Cmd/Ctrl+K` Quick Switcher across servers, schemas, and tables.
  - `Cmd/Ctrl+Shift+F` instant in-memory row filter bar (`matched/total rows`).
  - `Cmd/Ctrl+C` copy cell or selected rows as TSV, `Cmd/Ctrl+R` refresh, instant `~row_estimate` on the Count rows button, and hover pretty-preview tooltips for long text and JSON cells.

### Changed
- **New App Icon**: refreshed application icon across macOS (`.icns`), Windows (`.ico`), and Linux (`.png`).
- **Aggressive RAM & Binary Size Optimizations**:
  - Single-owner `Arc<ColumnarPage>` (eliminates 2× result grid copy) + `shrink_to_fit()`, 16 MiB default grid memory budget with cleanup on tab close, 64-entry LRU cap on DDL `table_details`, `Arc<SchemaCatalog>` without deep snapshots, worker thread & Tokio runtime teardown on Disconnect, and immediate `mi_collect(true)` OS page reclamation.
  - Zero-clone MySQL row decoding, cached SQL syntax highlighting (`Arc<Galley>`) and search match caching, zero-alloc `Cow<'_, str>` cell rendering fast path, and precomputed outbound FK column flags.
  - Removed unused `eframe/default_fonts`, subsetted Phosphor icons (477 KB → 23.4 KB), switched macOS fallback icon to 256px, and enabled `opt-level = "z"` + `lto = "fat"` — shrinking the macOS bundle from **17 MB → 11 MB** (`CottonData-macos-arm64.zip` **8.9 MB → 6.2 MB**).

## [0.10.0] — 2026-11-26

### Added
- **PostgreSQL driver (`crates/postgres`)** for PostgreSQL 9.6+ and compatible services (Supabase, Neon, TimescaleDB): cursor-based paging so large `SELECT`s only fetch one page, inline editing of single-table `SELECT` results using the row description's origin table and key metadata, booleans as `true`/`false`, `bytea` as `\x…`, arrays and JSONB as text, `pg_get_*def`-accurate DDL with indexes, constraints and comments, views and materialized views, routines, inbound and outbound foreign keys, `pg_stat_activity` process list with cancel, health metrics, `EXPLAIN` and `EXPLAIN (ANALYZE, BUFFERS)` that rolls back data changes, server-side Read-Only via `default_transaction_read_only`, emulated manual-commit mode, savepoint-safe grid saves inside open transactions, Stop through the native cancel protocol, SQLSTATE-aware errors with hints and line/column positions, all five TLS modes (with correct SNI through SSH tunnels), and Unix sockets.
- **CockroachDB support** on the same driver with automatic detection: `SHOW CREATE TABLE` DDL, `SHOW INDEXES`, `SHOW CLUSTER QUERIES` process list with `CANCEL QUERY`, cluster health, and page-capped reads that cancel the remainder of a large result instead of streaming it.
- **SQLite driver (`crates/sqlite`)**: open or create database files, attached databases as schemas, foreign keys enforced, page limits without full scans, editable results via column metadata, triggers, indexes and foreign keys (both directions), `EXPLAIN QUERY PLAN` tree plus a timed run that is rolled back, health from PRAGMAs, and Stop via interrupt.
- Connection dialog: engine cards for all five engines, `postgres://` / `postgresql://` / `cockroachdb://` / `sqlite:` URLs (libpq `sslmode` and `sslrootcert` included, CockroachDB detected from port 26257 or `*.cockroachlabs.cloud`), and a database-file picker with Browse and New for SQLite.

### Changed
- SQL statement splitter understands PostgreSQL dollar-quoted bodies and JSONB `#>`/`#>>` operators; `?` is no longer treated as a query parameter on PostgreSQL-family connections because it is a JSONB operator there.
- Table Structure Editor and Schema Compare generate PostgreSQL, CockroachDB and SQLite DDL, and explain clearly when SQLite needs a table rebuild.
- Full-table-scan warnings in the Explain panel recognise PostgreSQL, CockroachDB and SQLite plans.
- Host/port/SSH-tunnel resolution is shared by all network drivers (`cottondata-driver::resolve_tcp_target`), and killing a process is a `DatabaseSession` method so each engine can cancel in its own way.

### Fixed
- **Phosphor UI icons**: subset `Inter-Regular.ttf` to strip Private Use Area glyphs so Inter no longer shadows Phosphor icons across the toolbar, explorer, and modals.
- **HD app icon**: preserve macOS `.app` bundle's native multi-resolution `AppIcon.icns` (up to 1024×1024) at runtime instead of overwriting it with a 64×64 bitmap, and embed high-resolution PNG icons (`512px` on macOS, `256px` on Windows/Linux) for non-bundle launches and HiDPI window/taskbar icons.

## [0.9.0] — 2026-11-26

### Changed
- **Typography**: the UI now uses **Inter** and the SQL editor and result grid use **JetBrains Mono**, both embedded under the SIL Open Font License (`assets/fonts/`).
- **Unified macOS titlebar**: the window content extends under a transparent titlebar, so the native title strip no longer clashes with the dark theme. The top strip still drags the window, and double-click toggles zoom.
- **Calmer toolbars**: ghost button icons use the muted text color; tinted buttons (Stop, Commit, Rollback) only show their color while enabled.
- **Fewer borders**: cards are separated by fill and a soft shadow instead of a 1px border, and inset panels use a softer divider stroke.

## [0.8.1] — 2026-11-26

### Changed
- **SQL autocomplete popup (`completion_popup.rs`)**: completions now appear in a floating popup anchored at the caret instead of a button row under the editor, with kind icons (table, column, function, keyword, system variable), matched-prefix highlight, and right-aligned details. Navigate with `↑/↓`, accept with `Enter`/`Tab`, dismiss with `Esc`, reopen with `Ctrl+Space`.

### Fixed
- Accepting a completion now moves the caret to the end of the inserted word and keeps editor focus.

## [0.8.0] — 2026-11-26

### Added
- **Table Structure Editor (`crates/sql/src/ddl_builder.rs`, `structure_editor.rs`)**: add, rename, modify, or drop columns, indexes, and foreign keys through a tabbed form with live syntax-highlighted `ALTER TABLE` SQL preview (MySQL & SQL Server), *Open in SQL Console*, and PROD safety confirmation.
- **Streaming CSV / TSV / JSON / JSONL Import (`crates/grid/src/import.rs`, `import_modal.rs`)**: constant-memory file import wizard with RFC 4180 CSV/TSV & streaming JSON parsers, auto-column mapping, `Empty → NULL` controls, full-file **Dry-Run Validation** (NOT NULL & numeric checks), and batched multi-row `INSERT` execution inside an atomic transaction with live row progress and Cancel/rollback.
- **Cross-Server Schema Compare (`crates/introspect/src/diff.rs`, `schema_compare.rs`)**: compare any two servers/schemas (e.g., DEV vs STAGING) to view new, modified, and extra tables, column/index/FK diffs, and generate a migration SQL script (with optional destructive `DROP` toggle) ready to open in SQL Console.
- **Read-Only ER Diagram (`er_diagram.rs`)**: interactive pan/zoom schema ER diagram canvas displaying table cards with PK/FK badges and Bézier foreign key relationship lines, table search filter, relation highlighting on click, and double-click to open table data.

### Fixed
- **Windows & Linux cross-platform polish**: OS-aware shortcut hints (`Ctrl` / `Alt` on Windows/Linux instead of hardcoded macOS `⌘` / `⌥` in grid context menus), `CREATE_NO_WINDOW` flag for Windows SSH tunnel processes (`crates/driver/src/tunnel.rs`), and updated Windows binary metadata in `crates/desktop/build.rs`.

## [0.7.0] — 2026-11-26

### Added
- **Foreign Key Navigation (Outbound & Inbound)**:
  - Introspects both outbound and inbound foreign keys (`InboundForeignKeyInfo`) for MySQL (`information_schema.key_column_usage`) and SQL Server (`sys.foreign_keys`), quietly preloading table metadata for open table tabs and single-table `SELECT` console results.
  - Outbound FK cells display link styling and hover tooltips; `Cmd/Ctrl+Click` or right-click → *Go to `table.column`* opens the referenced table pre-filtered to that value.
  - Right-click any referenced key column → *Find referencing rows* lists all child tables pointing to that column and opens a filtered tab in one click.
  - DDL & Indexes inspector now also lists **Referenced by** inbound foreign keys.
- **Parameterized Queries (`:name` and `?`)**:
  - Lexer-aware parameter extractor and dialect-safe binder in `crates/sql/src/params.rs` (ignores string literals, quoted identifiers, comments, `:=`, and `::`; preserves leading-zero codes like `"01"` as strings in `Auto` mode).
  - Running a parameterized query opens a `modal_shell` **Query Parameters** dialog with value inputs, type selectors (`Auto`, `Text`, `Number`, `NULL`, `Raw SQL`), live syntax-highlighted bound SQL preview, `Cmd/Ctrl+Enter` execution, and automatic per-query value memory.

## [0.6.0] — 2026-11-26

### Added
- **Find & Replace in SQL Editor (`Cmd/Ctrl+F` / `Cmd/Ctrl+H`)**: inline find/replace bar with live syntax-preserving match highlights, active-match contrast, Case-Sensitive (`Aa`) and Whole-Word (`W`) toggles, match counter, Prev/Next navigation, Replace, and Replace All (`crates/sql/src/edit.rs`).
- **SQL Editor Line Editing Shortcuts**: Toggle Line Comment (`Cmd/Ctrl+/`), Duplicate Line / Selection (`Cmd/Ctrl+Shift+D`), and Move Line Up/Down (`Alt+↑` / `Alt+↓`) with accurate UTF-8 cursor and selection tracking.
- **Searchable History & Saved Queries / Snippets**: real-time search + OK/Failed status filter + *Open in New Tab* / *Save as Snippet* in History, plus a new **Saved Queries** deck (`snippets.json`) with Global or per-server scope, folders, pin-to-top, and `Cmd/Ctrl+Shift+S` save modal.
- **Constant-Memory Streaming Full-Result Export**: `DatabaseSession::stream_query` (MySQL `query_iter` + SQL Server `QueryStream`) paired with `StreamExporter` streams entire tables or full query results directly to CSV, TSV, JSON Lines, JSON Array, or SQL `INSERT` files on a background thread with live row progress and Cancel support while staying well within the 32 MiB RAM guardrail.

## [0.5.1] — 2026-11-26

### Fixed
- Pixel-aligned `option_card` and `toggle_card` icons, checkboxes, and text vertically to card center, and switched side-by-side card rows (Database Engine, TLS Mode, Theme selector) to top-aligned horizontal layout.

## [0.5.0] — 2026-11-26

### Added
- **Premium Modal System (`ui_kit/modal.rs`, `ui_kit/form.rs`)**: centered dialog cards with dimmed backdrop scrim, shadow, icon badge header + subtitle, `Esc` dismiss, and styled form primitives across all dialogs (New/Edit Connection, Settings, Workspace Sessions, Preview Staged Transaction, Unsaved Cell Changes, and Compare Rows).
- **Redesigned Connection Form**: tabbed **General / Security & TLS / SSH Tunnel** layout, selectable Engine cards (`MySQL` / `SQL Server`), color-coded Environment pills, show/hide password toggle, **Paste Connection URL** parser (`mysql://`, `mariadb://`, `mssql://`, `sqlserver://`), live **Test Connection** button with latency and server version readout, `Cmd/Ctrl+Enter` save, and right-click **Duplicate server…** in Database Explorer.
- **Reopen Closed Tab (`Cmd/Ctrl+Shift+T`)**: restores up to 10 recently closed console/table tabs.
- **Syntax-highlighted SQL Preview**: staged transaction preview now highlights SQL, adds a Copy SQL button, and displays a Production warning banner when targeting PROD servers.

### Fixed
- **Reliable Workspace Auto-Save**: flushes `sessions.json` immediately on `ViewportEvent::CloseRequested` (`Cmd+Q` / window close), lowers typing debounce from 1200 ms to 400 ms, persists on query execution and editor focus loss, saves `editor_height` and per-tab `show_sql_editor` state, and surfaces disk save errors instead of silently ignoring them.

## [0.4.4] — 2026-11-26

### Fixed
- Auto-dismissing toast notifications (`Success` / `Info` 4 s, `Warning` 6 s, `Error` 10 s) with hover-to-pause and reactive repaint scheduling.
- Show actual server names (`Connected to #4 <name>`) instead of generic slot numbers, use warning tone for lost connections, and automatically clear stale error banners when a new query runs or succeeds.
- Wrapped long banner messages cleanly so they never overlap the dismiss `×` button.

## [0.4.3] — 2026-11-26

### Fixed
- Responsive top toolbar layout (`TopBarLayout`) with calibrated label breakpoints, truncated `ComboBox` labels, and clipped right-hand controls so badges and server pickers never overlap transaction buttons (`Rollback`) on narrower windows.

## [0.4.2] — 2026-11-26

### Fixed
- Prevented `Database Explorer` header text from overlapping the `System` toggle on narrow sidebars.
- Prevented the left sidebar from auto-expanding horizontally while typing in the search filter.
- Fixed fast typing lag and focus loss in the Explorer filter via stable explicit widget IDs, zero-allocation case-insensitive matching, per-schema match capping while filtering, and viewport culling for offscreen table rows.

## [0.4.1] — 2026-11-26

### Fixed
- Eliminated black framebuffer gap on the sidebar right edge during Explorer search overflow and matched `eframe::App::clear_color` to the active theme backdrop.

## [0.4.0] — 2026-11-26

### Added
- **Multi-Result Sub-Tabs**: `Run all` (`Cmd/Ctrl+Shift+Enter`) and `Run selected` execute multiple statements and open independent *Result 1*, *Result 2*, … sub-tabs.
- **SQL Editor Upgrades**: line numbers gutter with active-line highlight, visible 12 px draggable editor splitter, and expand/compact editor toggle.
- **Grid Column Drag-Resize**: drag column dividers to resize and double-click to auto-fit.
- **Vertical Record View Drawer**: right-click any row → *View row as list* with column search, *Hide NULLs*, *Pretty JSON*, Prev/Next row navigation, inline editing, and Copy JSON.
- **Compare 2 Rows Diff**, **Quick Filter** (`=` / `!=`), and **Copy column as `IN (...)`**.

## [0.3.0] — 2026-11-26

### Added
- **DataGrip-style Inline Cell Editing**: inline editing directly inside table tabs and single-table `SELECT` console results (`Double-click`, `Enter`, `F2`, or type-to-edit), `org_name` tracking, `Unique NOT NULL` key fallback, `Set NULL`/`DEFAULT`, lazy full-cell fetch for >4 KiB truncated values, `SAVEPOINT`-safe atomic commits, direct `Cmd/Ctrl+S` on non-PROD + mandatory SQL Preview on PROD, and Unsaved Changes Guard modal.
- **Unified Database Explorer**: merged Connections and Schema Navigator into one full-height tree with auto-connect on expand, cross-server filtering, routines display, and full right-click menus.
- **Workspace Polish**: auto-collapsed SQL editor on table tabs (`Show SQL` toggle), environment color accents on document tabs, `EXPLAIN` guard for non-explainable statements (`SHOW CREATE TABLE`, etc.), and fixed Read-Only guard for parenthesized `SELECT`/`UNION` and `TABLE` queries.
- Replaced GitHub Actions release workflows with local release helper `scripts/publish-release.sh`.

## [0.2.0] — 2026-11-25

### Added
- **SQL Server Support** via `tiberius` + `rustls` with shared `DatabaseSession` driver abstraction (`crates/driver`, `crates/mssql`).
- **Configurable Server Limit** (1–64 saved servers) in Settings.
- **Persistent Workspace Sessions** with keep-alive ping and automatic reconnect.
- **Reference-style UI**, aligned Data Grid, row selection & copy/export, and progress indicators.
