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

F1 defaults, ULTRA PERFORMANCE preset, DLSS, textures, and ambient are **unchanged** from upstream. Use the stock `Play-Darner.cmd` / `PLAY_FRAMEGEN.cmd` for the launcher.

## First launch after Update Source

1. Rebuild (launcher **Build**).
2. **Launch Game** — a preload window should open and translate/warm shaders before the title.
3. Let it finish (or “Play now” only if you accept hitching).
4. Logs: `%LOCALAPPDATA%\darner\logs\darner-play-*.log`
