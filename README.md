<div align="center">

# AstraMem

**Adaptive memory management for rooted Android, written in Rust**

![version](https://img.shields.io/badge/version-1.0.0--astrax-blue)
![language](https://img.shields.io/badge/rust-no%20dependencies-orange)
![abi](https://img.shields.io/badge/abi-arm64--v8a%20%7C%20armeabi--v7a-green)
![root](https://img.shields.io/badge/root-required-red)

[Features](#features) | [Installation](#installation) | [Usage](#usage) | [Configuration](#configuration) | [Building](#building)

</div>

---

## Overview

AstraMem is a userspace daemon that monitors memory pressure and reclaims memory from idle applications. It ships as a root module with no third-party Rust dependencies.

## Features

- **Pressure-aware scheduling.** Wakes on PSI triggers and app switches, with periodic polling as a fallback.
- **Native compaction.** Rust classifies VMAs and uses `process_madvise`: `some` cools private file mappings; `full` pages out private anonymous mappings and cools other mappings.
- **Native reclaim path.** Uses `pidfd_open`, bounded iovec batches, partial-result handling, and `/proc/PID/reclaim` fallback when supported.
- **Memory trim.** Sends the Android `MODERATE` trim callback to eligible cached processes through ActivityManager.
- **Strict app protection.** Foreground, recently active, protected, and locked apps are excluded from pageout and daemon kills.
- **Kill disabled by default.** Cached-process termination requires explicit `KILL_CACHED=1` opt-in.
- **Reversible kernel tuning.** Adjusts VM parameters and restores the original values when disabled.
- **Process inspection.** Live view of foreground and background processes from a terminal.

---

Compaction runs through native syscalls. Only the trim callback goes through
ActivityManager (`cmd activity`), because it needs a framework Binder call.

## Architecture

```mermaid
flowchart LR
    A[PSI / app switch / timer] --> B{RAM high?}
    B -- no --> A
    B -- yes --> C[Classify processes]
    C --> D[Native compaction]
    D --> E[Cached-process trim callback]
    E --> F[Global reclaim]
    F --> A
```

## Installation

1. Download or [build](#building) `AstraMem-<version>.zip`.
2. Flash it in your root manager.
3. Reboot, wait a minute, then check:

```sh
su -c 'unitrd -info'
```

> If `unitrd` is not found, use `/data/adb/modules/astramem/system/bin/unitrd`.

## Usage

All commands require root.

| Command | Description |
|---|---|
| `unitrd -info` | Daemon status, memory, locked apps and recent log |
| `unitrd -service 1000` | Live process view, refreshed every 1000 ms |
| `unitrd -kill com.app` | Stop a background app |
| `unitrd -kill com.app -force` | Force-stop, even if locked or protected |
| `unitrd -W config="KEY=VALUE"` | Edit one configuration key |
| `unitrd dry-run` | Show each decision without changing anything |

## Configuration

Edit `/data/adb/modules/astramem/config.conf`. Changes apply without a reboot.

Every key in `config.conf` can be changed with `-W`. Run `unitrd --help` for the full list and ranges.

```sh
su -c 'unitrd -W config="GAP_SECS=30"'
su -c 'unitrd -W config="PROTECT=com.whatsapp org.telegram.messenger"'
```

`PROTECT` replaces the whole list. An empty value restores the built-in default.

| Key | Meaning |
|---|---|
| `START_PCT` / `STOP_PCT` | When cleaning starts and where it aims to stop |
| `GAP_SECS` | Minimum pause between cleaning runs |
| `PROTECT` | Apps that must never be touched |
| `LOCK_SECS` | How long an active app stays locked |
| `KILL_CACHED` / `MAX_KILL` | Optional cached-app termination; disabled by default |
| `MIN_ADJ_PAGEOUT` | Minimum OOM adjustment eligible for full compaction (default 900) |
| `MIN_SWAP_FREE_PCT` | Minimum free swap percentage before anonymous pageout (default 20) |
| `TUNE` | Kernel tuning on or off |

Default targets by RAM size:

| RAM | Start | Target |
|---|---|---|
| ≤ 4 GB | 75% | 62% |
| ≤ 6 GB | 70% | 57% |
| ≤ 8 GB | 65% | 52% |
| > 8 GB | 62% | 50% |

## Building

Needs Linux (or WSL / proot Ubuntu) with `rustup` and `zip`.

```sh
sh scripts/build-multi.sh          # release
sh scripts/build-multi.sh debug    # debug
```

The zip is written to `dist/`. GitHub Actions can also build a debug zip with `.github/workflows/build.yml`.

## Troubleshooting

```sh
su -c 'tail -n 20 /data/local/tmp/astramem.log'
```

- **App still reloads:** add it to `PROTECT` and set its battery mode to unrestricted.
- **Phone feels laggy:** raise `STOP_PCT` and `GAP_SECS`.

## Limitations

AstraMem cannot make apps immune to `lmkd` or vendor killers such as Samsung Chimera. Targets are goals, not guarantees, and aggressive cleaning can make returning to an app slower.

---

<div align="center">

Maintained by **f0xs1x**

</div>
