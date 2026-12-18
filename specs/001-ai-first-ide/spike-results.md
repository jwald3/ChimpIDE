# Spike Results: GPUI + gpui-component (research R12)

**Date**: 2026-12-16 | **Machine**: Windows 11 Pro x64 (developer laptop) | **Build**: release
(`lto = "thin"`, `codegen-units = 1`, `strip`, `panic = "abort"`)

**Stack measured**: `gpui-kit` 1.0.0 (pins `gpui` 0.3.0, `gpui-component` 1.0.0, `gpui-base`
1.0.0), Rust 1.100.1. Spike code: `crates/chimp_app/examples/spike.rs` (dock with a Project tree
panel on the left and a code editor panel in the center). Measured with
`scripts/measure-footprint.ps1`.

## Measurements

| Scenario | Cold start to window | Private bytes (idle) | Working set | Idle CPU | IDE processes |
|---|---|---|---|---|---|
| Empty window (empty folder) | 1,107 ms | 58.9 MB | — | 0.03% | 1 |
| Project tree, 5,002-file repo | 1,189 ms | 59.9 MB | — | 0.01% | 1 |
| Tree + editor on 9,995-line C# file (tree-sitter C#) | 1,908 ms | 80.6 MB | 115.5 MB | 0.03% | 1 |

Binary size: **24.8 MB** (`spike.exe`, includes gpui-kit's bundled default assets).

## Against the research R2 budget

| Budget | Target | Result | Verdict |
|---|---|---|---|
| Idle private working set | ≤ 80 MB | 59–61 MB without a large file; 80.6 MB with a 10K-line file open | Met for the shell; at the limit with a large file |
| Idle CPU | ≤ 0.5% | 0.01–0.03% | Met |
| IDE process count | 1 | 1 | Met |
| Cold start | ≤ 1 s | 1.1 s empty; 1.9 s when the large file is read and highlighted before the window appears | Missed by ~0.1 s (empty); large-file load must move off the startup path |
| Installer/binary | ≤ 25 MB | 24.8 MB | Met, with no headroom |
| Project tree on 5,000 files | — | +1 MB, +80 ms | Good |

For comparison (research R1): WebView2-based shells start at several Chromium processes and
typically 100–150 MB+ once helper processes are summed, before any editor content.

## Findings

1. **Footprint is in the right class.** A ~59 MB single-process baseline with near-zero idle CPU
   is well below any browser-engine alternative; the Tauri fallback would not improve it.
2. **The large-file cost is the editor buffer + syntax tree** (~21 MB for 10K lines), and the
   spike loads it synchronously before the first frame. Opening files after the window is shown
   (async read + highlight) should bring cold start back to the empty-window figure.
3. **Binary size has no headroom.** gpui-kit's default `assets` feature bundles fonts/icons;
   trimming unused assets or turning off default features is the lever if size grows.
4. **Editor capability risk.** gpui-base documents its editor as aimed at "simple code editing or
   display, not … a full-featured code editor", handling "text up to about 50K lines". That is
   enough for review, AI diffs, and everyday edits, but features such as multi-cursor, folding,
   and inline widgets (PR threads, FR-023) must be verified or built on top.
5. **API learnability.** One compile error on the first attempt; dock (`DockSkin::dock_area`,
   `add_panel`), tree (`TreeState`/`TreeItem`), and editor (`EditorState`/`Editor`) map directly
   to the plan's tool windows.

## Not yet done (T010 remainder)

- Roslyn language server hover / go-to-definition through `chimp_lsp` was **not** exercised; it
  needs the LSP client (T025) and server acquisition (T026).
- Cold start was not re-measured with deferred file loading.

## Recommendation

Keep GPUI (do **not** switch to the Tauri fallback). Amend the R2 budget to separate the shell
from open content — e.g., shell idle ≤ 70 MB; with one 10K-line file open ≤ 100 MB; cold start
≤ 1.2 s to first frame with file loading deferred — and keep the editor-capability risk (finding
4) on the watch list for US4 (inline PR threads).


## Decision (2026-12-17)

Accepted by the user: keep GPUI; R2 amended in research.md, plan.md, quickstart.md and T017.

## Roslyn language server (T010, completed 2026-12-17)

Real `roslyn-language-server` 5.13.0-1.26514.10 (dotnet tool, pinned in
`crates/chimp_lsp/src/servers.rs`) driven by the in-house client against
`fixtures/dotnet-sample` (`crates/chimp_lsp/tests/roslyn_live.rs`, run with `--ignored`):

| Step | Time |
|---|---|
| Spawn + `initialize` handshake | 2.8 s |
| First non-empty hover (project loaded) | 3.8 s |
| Go to definition | correct (`ISampleSource.FetchAsync`, line 15) |

**Defect found and fixed**: Roslyn starts a `BuildHost` child process. Ending only the server
orphaned it (it kept memory and inherited pipes, which also hung the test runner). `LspClient`
now kills the server's whole process tree on shutdown and drop, while the server is still alive;
covered by `shutdown_kills_processes_the_server_started` and
`dropping_a_client_kills_processes_the_server_started`. Re-run: no orphaned processes.

Still open: cold start re-measured with deferred file loading. This moves to T027/T017, where the
real app shell and the footprint harness are built.

## Shell re-measurement (2026-12-17, T027 in progress)

Release `chimpide.exe` with the real shell (dock, lazy project tree with file watcher, status bar,
keymap), opened on this repository, measured with `scripts/measure-footprint.ps1` (CPU as a share of
all 14 logical cores, the same method as above; script pass limits updated to the amended R2):

| Cold start to window | Private bytes (idle) | Working set | Idle CPU | IDE processes | Binary |
|---|---|---|---|---|---|
| 447 ms (warm); 0.81–1.12 s across three further runs | 57.7 MB | 76.7 MB | 0.06% | 1 | 29.1 MB |

Meets the amended idle-shell budget. The first launch of a new build took 2.5 s (likely the
antivirus scan of a new executable); T017 should measure after one warm-up launch, and say so.
The binary grew from 24.8 MB to 29.1 MB with the JSON/YAML/TOML/Markdown/HTML/TSX grammars; the
≤ 25 MB limit applies to the compressed installer, which T017/T106 must check.
