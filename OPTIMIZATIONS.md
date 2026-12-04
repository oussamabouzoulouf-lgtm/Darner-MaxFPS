# Quality-safe optimizations (this fork)

Based on official TrustNo1/Darner. **No resolution / texture / lighting cuts.**

| Change | Effect | Visual impact |
| --- | --- | --- |
| `memmap2` for warm / preload / shader survey | Less RAM copy of multi-GB packs | None |
| Warm uses all logical CPUs (was hard-capped at 4) | Faster first-run shader warm | None |
| Skip RAGE asset extensions in shader scan (`.ytd`, `.awc`, …) | Less wasted I/O | None |
| `known-shaders.bin` walked via mmap; pipelines scan buffer 1 MiB | Faster journal walks | None |

F1 defaults, ULTRA PERFORMANCE preset, DLSS, textures, and ambient are **unchanged** from upstream. Use the stock `Play-Darner.cmd` / `PLAY_FRAMEGEN.cmd` for the launcher.
