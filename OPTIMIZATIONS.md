# Quality-safe optimizations (this fork)

Based on official TrustNo1/Darner. **No resolution / texture / lighting cuts.**

| Change | Effect | Visual impact |
| --- | --- | --- |
| `memmap2` for warm / preload / shader survey | Less RAM copy of multi-GB packs | None |
| Warm uses all logical CPUs (was hard-capped at 4) | Faster first-run shader warm | None |
| Skip RAGE asset extensions in shader scan (`.ytd`, `.awc`, …) | Less wasted I/O | None |
| `known-shaders.bin` walked via mmap; pipelines scan buffer 1 MiB | Faster journal walks | None |
| `run --execute` applies play performance defaults + DLSS | Custom launchers no longer start “naked” | None |
| `run --execute` runs the same first-start / empty-cache shader preload window as `darner play` | Stops mid-game shader compiles (7 fps freezes) | None |
| Emits `victory.exe` beside `darner.exe` | GTA launchers that look for `victory.exe` succeed | None |
| `run --execute` enables MNK + mouse capture/warp + `bindings.ini` | Mouse look 360° works without opening F1 first | None |
| Auto `DARNER_KEEP_RAM_GB` on 16+ GB PCs | Cuts cutscene freezes from Windows paging the title out | None |
| `run --execute` reloads F1 `DARNER_MENU_*` (presets, res, DLSS…) from `darner-settings.txt` | Save And Restart no longer shows everything as NOT Set | None |
| Seeds HIGH picture profile when F1 is all NOT Set | Series X + 1080→1440 + DLSS Quality, no FG — targets ~30 fps on RTX 50 12 GB | Mild upscale vs native 1440 DLAA; still “high” look |
| Warns when Streamline/DLSS is missing | Explains the ~15 fps trap and how to run `get-dlss` | None |
| Forces `DARNER_RELAY=2` when a custom launcher pinned `1` | Measured relay stage (player log stuck at 1) | None |
| Caps window with `DARNER_WINDOW_MAX=2560x1440` | Avoids a 4K OS present on a 4K desktop | Window smaller; scene still from RES/DLSS |
| Re-enables `DARNER_PACK_SMALL=1` | ~190 MB less VRAM on card hashes | None |
| Ignores / scrubs stale `DARNER_STREAMLINE_DIR` without DLL | DLSS can find `%LOCALAPPDATA%\darner\nvidia-sdk` again | None |
| Stronger `DARNER_KEEP_RAM_GB` (16 on 32 GB PCs) | Less cutscene paging when free RAM hit ~1.5 GB | None |
| Without DLSS: force 1080→1440 scene | Avoids Series X 4K pixel load | Same as HIGH seed path |
| `build-launcher.cmd` defaults to `--profile fast` | ~3 min vs 10+ min fat-LTO release | Same as play-nvidia.ps1; `build-launcher.cmd release` for fat LTO |
| `victory` cargo bin kept (AmericasLauncher checks it) | Build button finds `target\release\victory.exe` | Same binary as `darner.exe` |
| `diag` profile uses thin LTO | Faster diagnostics builds | Diag / captures only, not the play FPS path |
| `dev` debug = line-tables-only | Faster `cargo test` links | Backtraces still usable |
| F1 picture rows always re-saved; execute path honours saved Console/RES | Resolution / Console stuck after Save | None |
| `run --execute` uses F1 `DARNER_MENU_CONSOLE` for the real console | CLI `--console series-x` no longer ignores Series S + 720 | Matches F1 |
| Pins `DARNER_DATA_DIR=…\data` + creates `saves\` | Game progress stays next to HOME, not under cache-pareto | None |

F1 defaults, ULTRA PERFORMANCE preset, DLSS, textures, and ambient are **unchanged** from upstream unless noted. Use the stock `Play-Darner.cmd` / `PLAY_FRAMEGEN.cmd` for the launcher.

**Mouse look:** click once in the game window to capture the cursor, then move to turn. F1 → CONTROLS → MOUSE AND KEYBOARD must stay ON.

## First launch after Update Source

1. Rebuild (launcher **Build**).
2. **Launch Game** — a preload window should open and translate/warm shaders before the title.
3. Let it finish (or “Play now” only if you accept hitching).
4. Logs: `%LOCALAPPDATA%\darner\logs\darner-play-*.log`
