# Footprint measurements

TM memory = private working set (what Task Manager shows). Private bytes = committed memory incl. graphics driver. CPU = average over the run, as % of all logical CPUs.

| Label | Date | Seconds | Avg TM memory MB | Max TM memory MB | Avg private bytes MB | Avg CPU % |
|---|---|---|---|---|---|---|
| T3 collapsed idle | 2026-12-06 15:08 | 60 | 24.6 | 24.6 | 48.1 | 0 |
| T4 collapsed idle (after expand) | 2026-12-06 15:19 | 60 | 34.8 | 35.2 | 62.3 | 0.009 |
| T5 idle (poll 100ms, hooks) | 2026-12-06 15:33 | 60 | 29.4 | 29.4 | 53.1 | 0.015 |
| T7 idle, music playing (slim) | 2026-12-06 15:53 | 30 | 37.6 | 38.3 | 63.9 | 0.008 |
| T10 idle (notch shape, restyle) | 2026-12-06 16:23 | 20 | 42.8 | 43.2 | 71.1 | 0 |

## Lofi (engine while playing)

Measured in release mode (`opt-level = "s"`, LTO) rendering 30 minutes (1,800 s) of 32 kHz stereo audio across all three moods on a 12-logical-CPU PC:

- **CPU while playing:** 14.50 s CPU time for 1,800 s of audio (~124× real-time) = **~0.81% of one core** (**~0.067%** of all 12 logical CPUs).
- **CPU while paused or never started:** **0%** (no thread before first Play; paused closes `waveOut` and blocks on a Win32 event).
- **Memory while playing:** **~0.5 MB** working set for `Engine` (`Synth` + `FxChain` delay/reverb buffers ~370 KB) and four 2048-frame `waveOut` PCM buffers + scratch (~48 KB), with zero heap allocations during `Engine::render`.
- Full-process `scripts/measure.ps1` row while playing in the live app is still to be recorded on a live run.
