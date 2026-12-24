# Changelog

## Unreleased

### Added
- Result grids: select several rows from the strip on their left (⌘/Ctrl-click, Shift-click) and copy them as TSV or JSON. Query results and MongoDB documents get the right-click copy menu too.
- Result grids: Shift-click a sort arrow to sort by several columns. Table viewers sort the whole table in the database.
- SQL editor: each value of an `INSERT … VALUES` is labelled with the column it goes to. Turn it off in Settings → Appearance → Query editor.
- Connection form: a missing host, file or URL, or a port that isn't one, is marked on its field and stops Test, Connect and Save.

### Fixed
- The third click on a sort arrow in query results sorted descending instead of going back to the query's own order.
- Two result columns with the same name were hidden and copied as one.
- An invalid port in the connection form or a pasted Postgres URL was silently replaced with 5432 (22 for SSH).

### Changed
- Copied rows keep column order and JSON types; in TSV a NULL is an empty field and values with tabs or line breaks are quoted.
- Now built on the official GPUI release (0.3) through gpui-kit 1.1.
- Tab strip shows a menu button when the tabs do not fit; its entries read "Unnamed" until gpui-kit labels dock tabs.
- Dependencies updated; the MongoDB driver is now 3.11.

## v2026.10.0

### Added
- Redis engine: key browser, key viewer and console.
- SQL editor: formatting, autocomplete for Postgres and Redis, context-aware column completion (FROM/JOIN scope and aliases), identifier quoting, and syntax-error / schema-lint diagnostics.
- Tabs: kind icons, hover info, right-click context menu, per-tab close button (max width 120px).
- Database switcher above the catalog for Postgres and Redis.
- Same-value column highlight in result grids (Settings toggle).
- Datetime hover card on result-grid cells.
- New-connection button in the icon rail.
- Rotating log file and Help → Open Logs.
- Icons on filter, export, refresh and run buttons.

### Changed
- Desktop app now uses gpui-kit (0.8) as its only GPUI dependency; dock, command palette and overlays migrated.
- Table viewer pagination grouped into the footer.
- Toggle Sidebar hides only the catalog pane; Queries pane collapses when empty.
- Status dot shows only when connected; history status removed from the status bar.
- MongoDB driver upgraded 2.8 → 3.9, with public-DNS fallback for `mongodb+srv`.
- Removed the first-run setup window.
- Shared query editor, table inspector and data viewer panels across SQLite and Postgres; engine logic moved into engine crates.
- Session saves and query-lane store writes run off the UI thread.
- Release profile tuned; dead code removed.

### Fixed
- Postgres query cells decoded by type (blank cells).
- Session restore: no longer replaced by dashboard plus blank query; tabs kept until connection is up; Dashboard tab serialization.
- Closing Redis console and key view tabs.
- Duplicate connection names are rejected on save.
- Postgres schemas always nest in the catalog.
- Per-frame quit dialog log spam.
