# Flyout panels: Python -> Rust (gtk4-rs), option 1
Objective: port scripts/flyout + sys-panel.py + calendar-popup.py 1:1 to a Rust binary using gtk4-rs + gtk4-layer-shell; same look, data and behavior, faster startup. Option 2 (switch GUI library) comes later, separately.
Branch: master (commit only when the user asks) · Runner: `cargo build --release` + `cargo test` for pure data/format helpers; UI verified by the parent with grim screenshots.

## Specs
- S1: "Migra todo a rust."
- S2: "Vamos primero con la opcion 1, y luego vemos la opcion 2. Seria cambiar la libreria de gui."
- S3 (option 1 as agreed): Rust binary with gtk4-rs + gtk4-layer-shell + cairo, same panels (cpu, memory, disk, network, temperature, calendar), same visuals, same keys/clicks/toggle, same data sources (/proc, /sys, statvfs, getifaddrs, lspci). Target: faster open than Python (~240 ms visible).
- S4 (assumption): crate at `flyout/` (repo root), binary `flyout <cpu|memory|disk|network|temperature|calendar>`; install.sh builds it and copies to ~/.local/bin/flyout; waybar calls `$HOME/.local/bin/flyout <name>`; Python flyouts are removed once the Rust ones are verified ("Migra todo").
- S5: "lo que quiero ganar con rust es rendimiento" -> measure open time (visible + first data) and tick cost vs the Python baseline (visible ~240 ms, data ~320 ms, cpu data ~490 ms, tick ~7 ms).

## Tasks
- R1 crate skeleton + shared base (layer-shell scrim/card, palette from colors.css, pidfile toggle, key handling, tick timer) + widgets (TBox, braille Graph, Meter/MeterRow, Table) + data helpers + cpu panel — S1,S3,S5 — delegated (context backstop) — DONE (cargo test 18+3 pass; visible 217 vs 337 ms, data 314 vs 496 ms, tick 3.6 vs 7.2 ms; provisional, re-measure when user is not gaming)
- R2 memory + disk panels — S3 — delegated, parallel with R3 — DONE in copy (release build, 30+3 tests, clippy clean); registered in repo mod.rs; runtime/screenshots pending (user gaming)
- R3 network + temperature + calendar — S3 — delegated, parallel with R2 — DONE in copy; merged in repo
- R4 parent: visual parity check + timing vs Python, waybar/install.sh wiring, remove Python flyouts, DOCS.md — S3,S4 — inline — pending

## Log
- L1 (2026-11-23, user): "Migra todo a rust."
- L2 (2026-11-23, user): "Vamos primero con la opcion 1, y luego vemos la opcion 2. Seria cambiar la libreria de gui."
- L3 route: delegated writers because the parent context is past the long-session backstop; R2/R3 are disjoint panel files built on R1's API.
- L4 (2026-11-23, user): "lo que quiero ganar con rust es rendimiento"
- L5 (2026-11-23, user): "banca, estoy jugando a csgo, quizas eso te cambia los numeros." -> no windows/screenshots/timing while the user plays; builds with nice -n 19 -j 2.
- L6 route: R2/R3 develop in separate scratch copies of the crate (shared target dir and panels/mod.rs would collide); writers copy back only their panel files, the parent registers them in panels/mod.rs.
- L7 merge: all 6 panels registered; removed the "not yet ported" path and its test, added every_name_is_ported; clippy --all-targets -D warnings clean; cargo test --release 48 unit + 2 cli pass. Next: R4 on-screen parity + timing once the user stops gaming, then waybar/install.sh wiring, remove Python, DOCS.
