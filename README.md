# AstraMem

**Adaptive Android Memory Management**

A lightweight, Rust-powered memory management module focused on smarter RAM handling and guarded memory reclaim.

## Features

- **Adaptive Memory Management** — Dynamically adjusts memory-management behavior.
- **PSI-Based Monitoring** — Tracks memory pressure via Pressure Stall Information (PSI).
- **Process & Global Reclaim** — Supports both per-process and system-wide memory reclaim.
- **Swap-Aware Protection** — Guards reclaim actions based on available swap headroom.
- **Protected Process Support** — Allows protecting critical processes from reclaim.
- **Native Rust Daemon** — Uses a native Rust daemon for low-overhead execution.
- **Automatic Startup** — Starts automatically on boot.

## Installation

### Prerequisites
- Root manager: **KernelSU** or **Magisk**
- Supported architecture: **ARM64** or **ARM32**

### Steps
1. Download the latest **AstraMem** release ZIP.
2. Flash the package in **KernelSU** or **Magisk**.
3. Reboot the device.
4. *(Optional)* Verify the daemon is running and review `config.conf`.

## Configuration

Edit `config.conf` inside the module directory to customize memory-management behavior.

| Option | Default | Description |
| :--- | :--- | :--- |
| `CHECK_SECS` | `5` | Monitoring interval in seconds |
| `GAP_SECS` | `45` | Minimum interval between reclaim actions (seconds) |
| `MAX_CHUNKS` | `2` | Maximum reclaim chunks per operation |
| `MIN_SWAP_FREE_PCT` | `10` | Minimum free swap threshold (%) |
| `MAX_PSI` | `25` | PSI threshold |
| `MAX_PSI_FULL` | `8.0` | Full PSI threshold |
| `PROCESS_PAGEOUT` | `1` | Enable per-process pageout |
| `GLOBAL_RECLAIM` | `1` | Enable global memory reclaim |
| `KILL_CACHED` | `1` | Allow terminating cached processes |
| `CLEAN_CACHE` | `0` | Enable cache cleaning |
| `TUNE` | `1` | Enable supported kernel tuning |
| `MGLRU` | `1` | Enable MGLRU-related handling |
| `DAMON` | `0` | Enable DAMON-related handling |
| `LMK_FIX` | `1` | Enable LMK-related handling |

> **Note:** Kernel tuning and reclaim behavior depend on the interfaces and features exposed by your device's kernel. Adjust settings carefully.

## Compatibility

- **Android:** Android 9 to latest
- **Root:** KernelSU / Magisk
- **Binaries:** ARM64 and ARM32 daemons

Actual feature availability varies by device and kernel.

## Disclaimer

AstraMem modifies memory-management behavior and may affect system stability or background app behavior. Use at your own risk and test configuration changes incrementally.

---

**AstraMem** · Smarter Memory Management
