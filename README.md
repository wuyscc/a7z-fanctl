# a7z-fanctl

Lightweight, zero-`unsafe` Rust PWM fan controller for **Radxa Cubie A7Z** on Linux `hwmon` sysfs.

- Reads all configured CPU/SoC thermal zones and drives the fan from the **hottest valid sensor**
- Linear PWM curve with optional **cooling hysteresis**
- Safe `pwmfan` discovery (no fallback to unrelated PWM nodes by default)
- Automatic rediscovery, throttled fault logging, temperature fail-safe, and `SIGTERM`/`SIGINT` shutdown PWM write
- Packaged for **Debian 13 (trixie) arm64** — works on both Radxa official Debian and Armbian

MIT licensed.

## Quick Start

1. **Install** the `.deb` from [Releases](https://github.com/wuyscc/a7z-fanctl/releases) (verify with `SHA256SUMS` first):
   ```sh
   sha256sum --ignore-missing --check SHA256SUMS
   sudo apt-get install "./a7z-fanctl_<version>_arm64.deb"
   ```
2. **Validate and enable** the service:
   ```sh
   sudo /usr/sbin/a7z-fanctl --check-config
   sudo systemctl enable --now a7z-fanctl
   ```
3. **Check status & logs**:
   ```sh
   systemctl status a7z-fanctl
   sudo journalctl -u a7z-fanctl -b --no-pager
   ```

> [!IMPORTANT]
> **Radxa official Debian 13** exposes `pwmfan` out of the box.
> **Armbian (`sun60iw2` vendor 6.6)**: if `pwmfan` is missing, follow [contrib/armbian/README.md](contrib/armbian/README.md) to run `make armbian-install`, reboot, and then enable `a7z-fanctl`.

## Requirements

- Radxa official Debian 13 or Debian 13-based Armbian (`arm64`, `systemd`)
- Kernel driver and device tree exposing a writable `hwmon` `pwm1` node
- At least one readable CPU/SoC temperature node
- No other daemon controlling the same fan

| OS | Verified Image |
|---|---|
| [Radxa Official Debian](https://github.com/radxa-build/radxa-a733) | [Trixie CLI (rsdk-t6)](https://github.com/radxa-build/radxa-a733/releases/download/rsdk-t6/radxa-a733_trixie_cli_t6.output_512.img.xz) |
| [Armbian](https://armbian.com/boards/cubie-a7z) | [Trixie vendor minimal](https://dl.armbian.com/cubie-a7z/Trixie_vendor_minimal) |

## Installation Options

Release assets target Debian 13 `arm64` (dynamically linked against glibc; not for Alpine/musl or macOS):

| Asset | Contents |
|---|---|
| `a7z-fanctl_<version>_arm64.deb` | Debian package (recommended) |
| `a7z-fanctl-<version>-linux-arm64.tar.gz` | Binary, default config, systemd unit, man page, and licenses |
| `SHA256SUMS` | SHA-256 checksums |

### Option 1: Debian package (recommended)

```sh
sudo apt-get install "./a7z-fanctl_<version>_arm64.deb"
```

Config is managed as a Debian conffile: upgrades preserve local edits and restart the service only if it was already running.

### Option 2: Binary tarball

Run directly in the foreground (Ctrl+C triggers `shutdown_pwm`):

```sh
tar -xzf "a7z-fanctl-<version>-linux-arm64.tar.gz"
cd "a7z-fanctl-<version>-linux-arm64"
./a7z-fanctl --check-config --config config/config.toml
sudo ./a7z-fanctl --config config/config.toml
```

Or install manually under `systemd`:

```sh
sudo install -m 0755 a7z-fanctl /usr/sbin/a7z-fanctl
sudo install -d /etc/a7z-fanctl
if ! sudo test -e /etc/a7z-fanctl/config.toml; then
    sudo install -m 0644 config/config.toml /etc/a7z-fanctl/config.toml
fi
sudo install -D -m 0644 a7z-fanctl.service /usr/lib/systemd/system/a7z-fanctl.service
sudo install -D -m 0644 a7z-fanctl.8 /usr/share/man/man8/a7z-fanctl.8
sudo install -d /usr/share/doc/a7z-fanctl
sudo install -m 0644 README.md LICENSE THIRD-PARTY-LICENSES.txt /usr/share/doc/a7z-fanctl/
sudo systemctl daemon-reload
```

Use only one installation method; manually installed files are not managed by `dpkg`.

## Configuration

Edit `/etc/a7z-fanctl/config.toml` (defaults in [config/config.toml](config/config.toml) work as-is on verified A7Z images):

| Option | Default | Notes |
|---|---|---|
| `temp_paths` | `thermal_zone0/temp`, `thermal_zone3/temp` | Full absolute paths. Reads all sensors and uses the **highest valid** temperature; warns on failed sensors |
| `temp_min` / `temp_max` | `40.0` / `75.0` | °C curve bounds (finite, `temp_min < temp_max`) |
| `hysteresis` | `0.0` *(optional)* | °C drop required before lowering fan speed (finite, `>= 0`). Ramping up is always immediate |
| `min_pwm` / `max_pwm` | `60` / `255` | PWM endpoints (`0..=255`, `min_pwm <= max_pwm`) |
| `poll_interval_seconds` | `2` | Control loop interval (positive integer) |
| `rediscovery_interval_seconds` | `10` | Scan retry interval when missing, and log throttle window |
| `disconnected_retry_seconds` | `5` | Retry wait after disconnect or write error |
| `fail_safe_pwm` | `255` | Used when all temperature sensors fail |
| `shutdown_pwm` | `255` *(optional)* | Written on `SIGTERM`/`SIGINT`; omit or comment out to skip (TOML has no `null`) |
| `preferred_hwmon_name` | `"pwmfan"` | Exact `hwmon` `name` match; non-empty, no surrounding whitespace |
| `allow_pwm_fallback` | `false` | Allow falling back to another device with `pwm1` |

Every field except `shutdown_pwm` and `hysteresis` is required; unknown keys and invalid values fail fast with a non-zero exit code.

- Temperatures are integer millidegrees Celsius (`55000` = 55°C), accepted in `−40°C..=150°C`.
- Below `temp_min` → `min_pwm`; above `temp_max` → `max_pwm`; in between → rounded linear interpolation (e.g., 55°C → PWM `144`).
- Devices are sorted by path; exact `preferred_hwmon_name` matches take priority over fallback. Multiple candidates log a warning.

## Daily Management

```sh
sudo systemctl restart a7z-fanctl   # Apply config changes
sudo systemctl stop a7z-fanctl      # Stop control (Unit uses Restart=on-failure)
sudo /usr/sbin/a7z-fanctl --once    # Run one cycle and keep the written PWM
man a7z-fanctl                      # CLI flags and exit codes
```

During steady temperature, identical PWM values are not written repeatedly. After device rediscovery, PWM is written fresh. `SIGKILL` and power loss cannot trigger `shutdown_pwm`.

### Upgrade & Uninstall

**.deb package:**

```sh
sudo apt-get install "./a7z-fanctl_<version>_arm64.deb"   # Upgrade
sudo apt-get remove a7z-fanctl                             # Stop service, keep config
sudo apt-get purge a7z-fanctl                              # Remove config and enablement
```

**Manual tarball:** stop the service, replace the binary and unit file (keeping `/etc/a7z-fanctl/config.toml`), run `sudo systemctl daemon-reload`, and start it again. To uninstall:

```sh
sudo systemctl disable --now a7z-fanctl
sudo rm -f /usr/sbin/a7z-fanctl /usr/lib/systemd/system/a7z-fanctl.service
sudo rm -f /usr/share/man/man8/a7z-fanctl.8
sudo rm -rf /usr/share/doc/a7z-fanctl
sudo systemctl daemon-reload
```

## Troubleshooting

Inspect available thermal zones and `hwmon` nodes:

```sh
for z in /sys/class/thermal/thermal_zone*; do
    printf '%s: ' "$z"; cat "$z/type" "$z/temp"
done
for h in /sys/class/hwmon/hwmon*; do
    printf '%s: ' "$h"; cat "$h/name"
    ls "$h"/pwm1 "$h"/temp*_input 2>/dev/null || true
done
```

`hwmon0` indices are not stable across boots — the controller scans them automatically. **Avoid blindly enabling `allow_pwm_fallback`**, since writing the wrong `pwm1` node can drive unrelated hardware.

- **Permission denied**: check root privileges, sysfs node permissions, read-only mounts, and systemd drop-ins. Do not open write access to all of `/sys`.
- **Missing `pwm1`**: verify kernel driver, device tree overlay, and driver binding.
- **`pwm1_enable`**: read and logged only; never modified automatically. Behavior varies by driver — see the [kernel pwm-fan docs](https://docs.kernel.org/hwmon/pwm-fan.html).
- **Fan does not spin**: stop `a7z-fanctl`, confirm `hwmonX` identity, and test manually:
  ```sh
  sudo systemctl stop a7z-fanctl
  cat /sys/class/hwmon/hwmonX/name
  printf '255\n' | sudo tee /sys/class/hwmon/hwmonX/pwm1
  ```
  If PWM `255` still does not spin the fan, check power, wiring, and driver state. After replacing a fan, verify its minimum starting PWM (default `60`).

## Development

### Requirements

| Task | Tools |
|---|---|
| Build & test | Rust >= 1.85, Cargo, Make, C linker |
| Lint & format | `rustfmt`, `clippy` |
| License notices | Python >= 3.11 |
| `.deb` packaging | Debian 13 `arm64`, `build-essential`, `debhelper` compat 13, `lintian` |

```sh
# Debian setup
sudo apt-get update
sudo apt-get install build-essential debhelper cargo rustc rustfmt rust-clippy python3 lintian
```

### Build & Check

```sh
make fetch   # Download crates locked in Cargo.lock (network required)
make check   # rustfmt, strict clippy (-D warnings), tests, and release build
make build   # Offline release build -> target/release/a7z-fanctl
```

Subsequent builds and tests run with `--locked --offline`. Verify MSRV with `make check CARGO="cargo +1.85.0"`.

- **Rust tests** cover config validation, `SysfsIo` real filesystem semantics (including single-`write(2)` and no-create guarantees), max-temp fallback, hysteresis, rediscovery, fail-safe, CLI parsing, and in-process stop-signal shutdown using an in-memory `FakeSysfs` adapter.
- **Armbian installer tests** run via `make armbian-test` (requires Python 3 and `device-tree-compiler`).

### Packaging & Releases

```sh
make deb              # Build .deb and run lintian (../a7z-fanctl_<ver>_arm64.deb)
make release          # Build .deb, .tar.gz, and SHA256SUMS in dist/ (Debian 13 arm64)
make source-archive   # Create upstream .orig.tar.gz for 3.0 (quilt)
make licenses         # Generate target/THIRD-PARTY-LICENSES.txt
```

GitHub Actions automates both checks and releases:

- **[ci.yml](.github/workflows/ci.yml)** — runs `make check` and `make armbian-test` on pushes and PRs.
- **[release.yml](.github/workflows/release.yml)** — on pushes to `main` (or manual dispatch), computes the next SemVer tag with `git-cliff` ([cliff.toml](cliff.toml)), builds native Debian 13 `arm64` `.deb` / `.tar.gz` / `SHA256SUMS` inside `debian:trixie`, pushes the tag, and publishes the GitHub Release.

### Repository Layout

| Path | Contents |
|---|---|
| `src/main.rs` | Thin process adapter wiring `RealIo`, `/sys/class/hwmon`, and OS signals |
| `src/lib.rs` | Crate root (`#![forbid(unsafe_code)]`) and shared `log()` helper |
| `src/cli.rs` | Typed argument parsing (`Action`) with no hardware dependencies |
| `src/config.rs` | TOML loading and validation (`Config`) |
| `src/controller.rs` | `FanController`: discovery, max-temp read, curve + hysteresis, fault throttling, write dedup |
| `src/io.rs` | `SysfsIo` seam and `RealIo` single-`write(2)` adapter |
| `src/service.rs` | Control loop runner (`run_with_stop` / `run`) with OS signal handling |
| `tests/` | Integration tests (`FakeSysfs` + `RealIo`) and Armbian installer tests |
| `config/` | Default A7Z configuration |
| `debian/` | Debian packaging, hardened `a7z-fanctl.service`, and `a7z-fanctl.8` man page |
| `contrib/armbian/` | Armbian PWM fan overlay, installer script, and setup guide |
| `scripts/` | Deduplicated third-party license notice generator |
| `.github/workflows/` | CI and automated `git-cliff` Debian release workflows |
| `cliff.toml` | Conventional commit SemVer rules for `git-cliff` |

Run `make help` for all targets. Text files use UTF-8, LF endings, and trailing newlines; `Makefile` and `debian/rules` use tabs.
