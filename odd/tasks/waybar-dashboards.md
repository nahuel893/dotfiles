# Waybar dashboards — one btop-style flyout per bar module
Objective: each waybar module opens its own floating panel (cpu, memory, disk, network, temperature), btop look, live data.
Branch: master (user commits only when asked) · Delivery: ask-on-risk · Test runner: none (GTK UI); verify with grim screenshots + a scratch driver.

## Specs
- S1: "cada seccion tenga su propio mini-panel-dashboard con informacion referente"
- S2: "CPU -> monitor de % por nucleo y total, y procesos actuales ordenados por consumo de cpu. Disco, lo mismo, ram lo mismo. Agregale mas detalles referentes a cada area."
- S3: "Tambien estaria genial con el de red. Un grafico con el volumen de datos y los kbps que se transfieren. Eso si todo estilo btop"
- S4: "Obviamente cada uno tiene su propio panel."
- S5 (agreed in chat): left click on the module opens its panel, top-right under the bar, read-only, refresh every 1 s while open; graph history starts empty on open.
- S6 (agreed): the `network` click used to open wifi-menu.sh; it moves to middle click, right click keeps nmtui. The calendar moves onto the shared base with unchanged behavior.
- S7 (assumption, from S4): the existing `temperature` module also gets its own panel (CPU temp, GPU, NVMe temps), so GPU/temps are NOT inside the cpu panel.
- S8 (facts found): GPU is AMD (sysfs, no nvidia-smi); k10temp gives only Tctl (no per-core temps); no fans; btrfs subvolumes repeat the same device (dedupe by device); main NIC enp34s0, plus tailscale0 and docker bridges.

## Tasks
- T0 shared base + btop widgets + calendar migration — S5,S6 — inline — DONE (calendar re-verified with driver: next month, other-month day select, today)
- T1 cpu panel — S1,S2,S3 — inline — DONE (screenshot)
- T2 memory panel — S2 — inline — DONE (screenshot)
- T3 disk panel + new waybar `disk` module — S2 — inline — DONE (screenshot; first capture was a one-off translucent frame, repeated twice OK)
- T4 network panel (+ click remap) — S3,S6 — inline — DONE (screenshot + Tab key via driver)
- T5 temperature/GPU panel — S7,S8 — inline — DONE (screenshot; module needed hwmon-path-abs to appear on the bar)
- T6 waybar wiring, docs (DOCS.md), calendar check — all — inline — DONE, uncommitted (user has not asked to commit)
- T7 startup/refresh performance, no feature removed — L7 — inline — DONE (profiled before/after)

## Log
- L1 (2026-11-23, user, original request): "ahora quiero que cada seccion tenga su propio mini-panel-dashboard con informacion referente. CPU -> monitor de % por nucleo y total, y procesos actuales ordenados por consumo de cpu. Disco, lo mismo, ram lo mismo. Agregale mas detalles referentes a cada area."
- L2 (2026-11-23, user): "perfecto. Tambien estaria genial con el de red. Un grafico con el volumen de datos y los kbps que se transfieren. Eso si todo estilo btop"
- L3 (2026-11-23, user): "perfecto. Obviamente cada uno tiene su propio panel. lo que veo que me estas mostrando es un panel general"
- L4: I had said "GPU NVIDIA" earlier; wrong, it is AMD. Corrected to the user in chat.
- L5 (route declaration): all tasks inline. One shared base every panel depends on, and each panel is verified on the same physical screen one at a time, so parallel writers would not be independent.
- L6 (incident): I started a stray `waybar -l debug` by mistake; the user's waybar was gone when I checked. Relaunched with `waybar` (sway's exec_always does `pkill -x waybar; waybar`). The temperature module was invisible before this work (no sensor path); fixed with hwmon-path-abs for k10temp (0000:00:18.3).
- L7 (2026-11-23, user): "Necesito que mejores en cada uno la performance. Sin perder features, ya que tarda bastante en abrirse."
- L8 (perf evidence): before, visible ~600 ms / first data ~1050 ms / tick ~45 ms. Causes: Gtk.Application D-Bus register ~280 ms (190 ms portal probing), LD_PRELOAD re-exec ~50 ms, fixed 450 ms first-tick delay, psutil.process_iter ~48 ms per pass. Fixes: plain Gtk.Window + GLib.MainLoop, GDK_DEBUG=no-portals, LD_PRELOAD in shebang (re-exec kept as fallback), bytecode cached in ~/.cache/dotfiles-flyout, first tick 60 ms (cpu 250 ms), panel presented on scrim map, /proc-based Procs (~5 ms), lspci deferred. After: visible ~230-250 ms, first data ~310-330 ms (cpu ~490 ms), tick ~7 ms.
