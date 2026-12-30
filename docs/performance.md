# Performance

Measured on an i5-12400 with 16 GB of memory, release build, Windows 11.

## Engine (2026-12-30)

`scripts\measure-speed.ps1` downloads a 2 GB file from a server on the same PC. This finds the engine's own ceiling; the internet will be slower.

| Connections | Speed | CPU cores | Peak memory |
|---|---|---|---|
| 8 | 7.0 to 10.0 Gbit/s | 1.1 to 1.7 | 22 to 26 MB |
| 1 | 9.6 to 10.3 Gbit/s | 0.8 to 0.9 | 12 MB |

The target is at least 2 Gbit/s using under one core. Speed is well past it. CPU goes over one core only when running at several times that speed; use at exactly 2 Gbit/s hasn't been measured.

Memory is for the command-line program. The app will use more because of its window.
