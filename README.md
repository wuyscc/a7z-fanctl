# a7z-fanctl

Automatically controls the Cubie A7Z PWM fan through the Linux hwmon sysfs interface based on CPU/SoC temperature.
Supports linear speed control, device rediscovery, temperature fail-safe handling, and SIGTERM/SIGINT shutdown handling.

Targets Debian 13 (trixie) arm64, supporting Radxa's official Debian image and Debian 13-based Armbian. Licensed under MIT.

## Usage

### Requirements

- Radxa official Debian 13 or Debian 13-based Armbian, arm64, with systemd.
- Fan hardware, kernel driver, and device tree configured so hwmon exposes a writable `pwm1` node.
- At least one readable CPU/SoC temperature node.

Other Linux systems with a compatible hwmon interface can also build and run from source.
This program does not load drivers or modify device trees; stop any other service controlling the same fan before using it.

### OS Installation Differences

| OS Homepage | Verified Image |
|---|---|
| [Radxa Official Debian](https://github.com/radxa-build/radxa-a733) | [Trixie CLI (rsdk-t6)](https://github.com/radxa-build/radxa-a733/releases/download/rsdk-t6/radxa-a733_trixie_cli_t6.output_512.img.xz) |
| [Armbian](https://armbian.cn/boards/cubie-a7z) | [Trixie vendor minimal](https://dl.armbian.com/cubie-a7z/Trixie_vendor_minimal) |

> [!IMPORTANT]
> **Radxa Official Debian**: Verified images already expose the fan interface. Follow the installation and service setup steps below directly.
>
> **Armbian**: If `pwmfan` and `pwm1` are already exposed, install directly. If the interface is missing, follow the [Armbian setup guide](contrib/armbian/README.md) to run `make armbian-install`, reboot manually, and then install the service.

The Armbian image link is a rolling download URL; the included overlay targets the `sun60iw2` vendor 6.6 kernel.
Both systems share the same package, default configuration, and service management commands.

### Download and Install

Select a release on this repository's GitHub **Releases** page and download the package and checksums:

| File | Purpose |
|---|---|
| `a7z-fanctl_<version>_arm64.deb` | Debian package (recommended) |
| `a7z-fanctl-<version>-linux-arm64.tar.gz` | Binary tarball with default config, systemd unit, man page, and licenses |
| `SHA256SUMS` | SHA-256 checksums for the files above |

Both packages target Debian 13 arm64. The binary is dynamically linked against glibc and does not run on Alpine/musl or macOS.
`<version>` denotes the version segment in each filename; the `.deb` version includes the Debian revision.
Replace the placeholders with the actual downloaded filenames. Place the chosen package and `SHA256SUMS` in the same directory and verify integrity first:

```sh
sha256sum --ignore-missing --check SHA256SUMS
```

**Option 1: Install the `.deb` package**

```sh
sudo apt-get install "./a7z-fanctl_<version>_arm64.deb"
```

Then validate the configuration and enable the service as described below.

**Option 2: Use the binary tarball directly**

```sh
tar -xzf "a7z-fanctl-<version>-linux-arm64.tar.gz"
cd "a7z-fanctl-<version>-linux-arm64"
./a7z-fanctl --check-config --config config/config.toml
sudo ./a7z-fanctl --config config/config.toml
```

The last command runs continuously in the foreground; Ctrl+C triggers the shutdown PWM write.
To manage it with systemd, stop the foreground process and install manually:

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

Then start the service using the steps below. Choose only one installation method; manually installed files are not managed by dpkg.

### Default Configuration

The [default configuration](config/config.toml) has been verified on real hardware running both Radxa official Debian and Armbian with the overlay above:
it automatically locates the hwmon device named `pwmfan` and reads CPU thermal zones `zone0` and `zone3` in order.
On A7Z boards running the same kernel and driver, no edits are normally needed—check the config and start the service.

To adjust the fan curve, edit `/etc/a7z-fanctl/config.toml`:

| Option | Default | Description |
|---|---|---|
| `temp_paths` | thermal_zone0/temp, thermal_zone3/temp (see default config for full paths) | Reads all sensors and uses the highest valid temperature; warns on failed sensors. At least one absolute path required |
| `temp_min` / `temp_max` | 40.0 / 75.0 | Curve temperature bounds in °C; finite and `temp_min < temp_max` |
| `hysteresis` | 0.0 (optional) | Degrees °C temperature must drop before lowering fan speed; finite and `>= 0` |
| `min_pwm` / `max_pwm` | 60 / 255 | PWM endpoints; `min_pwm <= max_pwm` |
| `poll_interval_seconds` | 2 | Normal control loop interval |
| `rediscovery_interval_seconds` | 10 | Scan interval when no device is present, and throttle interval for repeated failure logs |
| `disconnected_retry_seconds` | 5 | Wait time before rediscovery after disconnect or write failure |
| `fail_safe_pwm` | 255 | Used when all temperature sensors fail |
| `shutdown_pwm` | 255 | Written on SIGTERM/SIGINT; omit to skip writing on exit |
| `preferred_hwmon_name` | `pwmfan` | Non-empty preferred hwmon `name` |
| `allow_pwm_fallback` | false | Whether to select another device with `pwm1` when the preferred device is missing |

All PWM values are integers in `0..=255`, and all intervals are positive integer seconds. Every option except `shutdown_pwm` and `hysteresis` is required;
unknown fields and invalid values fail with a non-zero exit code. TOML does not support `null`; delete or comment out `shutdown_pwm` to disable the shutdown write.

Temperature nodes report integer millidegrees Celsius (e.g., `55000` means 55°C), accepted in the range −40°C to 150°C.
All configured sensors are read and the highest valid reading is used; invalid or missing sensors log a throttled warning while remaining sensors continue to drive the fan.
Temperatures at or below `temp_min` output `min_pwm`, at or above `temp_max` output `max_pwm`,
and values in between are linearly interpolated and rounded to the nearest integer (e.g., 55°C maps to PWM 144).
Devices are sorted by path; exact `preferred_hwmon_name` matches take priority over fallback. When multiple candidates exist, a warning and the selected device are logged.

### Starting and Daily Management

Validate the configuration and enable the service:

```sh
sudo /usr/sbin/a7z-fanctl --check-config
sudo systemctl enable --now a7z-fanctl
```

Check status and logs:

```sh
systemctl status a7z-fanctl
sudo journalctl -u a7z-fanctl -b --no-pager
```

Configuration is loaded at startup, so restart after editing. To stop fan control, run `stop`:

```sh
sudo systemctl restart a7z-fanctl
sudo systemctl stop a7z-fanctl
```

During normal operation, identical PWM values are not written repeatedly; after rediscovering a device, PWM is written again. If all temperature sensors fail,
`fail_safe_pwm` is written until a sensor recovers. When PWM is unavailable, errors are logged and retried with log throttling for repeated faults.
SIGTERM/SIGINT interrupts waiting and attempts to write `shutdown_pwm`; a write failure logs an error and exits non-zero.
SIGKILL and power loss cannot run the shutdown write. The unit uses `Restart=on-failure`, so an explicit `stop` keeps it stopped.

For debugging, use `--check-config` to validate the config or `--once` to run one cycle and keep the resulting PWM value.
See `a7z-fanctl --help` or `man a7z-fanctl` for all options, mutual exclusions, and exit codes.

### Upgrading and Uninstalling

For `.deb` installs, install the new `.deb` to upgrade. The config file is managed as a Debian conffile, preserving local edits and prompting via dpkg on conflicts.
A running service restarts after upgrade; a stopped service remains stopped.

```sh
sudo apt-get install "./a7z-fanctl_<version>_arm64.deb"
sudo apt-get remove a7z-fanctl  # Stop service, keep config
sudo apt-get purge a7z-fanctl   # Remove config and service enablement
```

For manual tarball installs, stop the service before upgrading, replace the binary and unit file while keeping the existing config,
then run `sudo systemctl daemon-reload` and start the service again. To uninstall manually:

```sh
sudo systemctl disable --now a7z-fanctl
sudo rm -f /usr/sbin/a7z-fanctl /usr/lib/systemd/system/a7z-fanctl.service
sudo rm -f /usr/share/man/man8/a7z-fanctl.8
sudo rm -rf /usr/share/doc/a7z-fanctl
sudo systemctl daemon-reload
```

These commands preserve `/etc/a7z-fanctl/`, which you can remove manually if desired.

### Troubleshooting

After changing kernels, device trees, or fan drivers, if the default configuration cannot find the device, inspect the sysfs nodes:

```sh
for z in /sys/class/thermal/thermal_zone*; do
    printf '%s: ' "$z"; cat "$z/type" "$z/temp"
done
for h in /sys/class/hwmon/hwmon*; do
    printf '%s: ' "$h"; cat "$h/name"
    ls "$h"/pwm1 "$h"/temp*_input 2>/dev/null || true
done
```

Update `temp_paths` and `preferred_hwmon_name` based on the output.
Platform driver names can differ from the hwmon `name`, and indices like `hwmon0` are not stable across boots; the controller scans them automatically.
**Writing to the wrong PWM node can drive unrelated hardware, so avoid blindly enabling fallback.** Fallback is disabled by default;
if `pwmfan` is missing, the service waits and rescans rather than touching other PWM devices.

- **Permission denied**: Check root privileges, node permissions, read-only mounts, and custom systemd drop-ins. Do not grant write access to all of `/sys`.
- **Missing `pwm1`**: Check the kernel driver, device tree, driver binding, and hwmon `name`. Having temperature nodes alone does not imply fan control support.
- **`pwm1_enable`**: Read and logged only; never modified automatically. Semantics vary by driver, so do not assume `1` always means manual mode;
  refer to your kernel's [driver documentation](https://docs.kernel.org/hwmon/pwm-fan.html).
- **Fan does not spin**: Stop the service, confirm the device identity, and test manually. Replace `hwmonX` with the verified directory:

  ```sh
  sudo systemctl stop a7z-fanctl
  cat /sys/class/hwmon/hwmonX/name
  cat /sys/class/hwmon/hwmonX/pwm1_enable  # may not exist
  printf '255\n' | sudo tee /sys/class/hwmon/hwmonX/pwm1
  cat /sys/class/hwmon/hwmonX/pwm1
  ```

  If PWM 255 still does not spin the fan, check power, wiring, device tree, and driver state.
  After replacing a fan, verify its minimum starting PWM; the default `60` may not suit every fan. Do not write `pwm1_enable` blindly.
  When the PWM node is unavailable or unwritable, software cannot guarantee actual fan speed.

## Development

### Requirements

| Task | Requirements |
|---|---|
| Build and test Rust binary | Rust >=1.85, Cargo, Make, C linker, and system dev libraries |
| Formatting and linting | rustfmt, Clippy |
| Generate third-party license notices | Python >=3.11 |
| Build `.deb` package | Debian 13, build-essential, debhelper compat 13, Rust/Cargo, Python, Lintian |

Debian packages are built natively on Debian 13 arm64; cross-compilation is not configured.
macOS can compile and run mocked tests, but the resulting Mach-O binary cannot be installed on Debian or control Linux sysfs.

To set up the full build environment on Debian:

```sh
sudo apt-get update
sudo apt-get install build-essential debhelper cargo rustc rustfmt rust-clippy python3 lintian
```

When using rustup, install the lint components with `rustup component add rustfmt clippy`.
Run all commands below from the repository root.

### Build and Check

```sh
make fetch   # Download dependencies locked in Cargo.lock (network required)
make build   # Offline release build
make check   # Formatting, strict Clippy, tests, and release build
```

The binary is written to `target/release/a7z-fanctl`. You can validate the bundled config with:

```sh
target/release/a7z-fanctl --check-config --config config/config.toml
```

This repository commits `Cargo.lock` instead of vendoring crates; dependencies live in the user's Cargo cache.
Run `make fetch` once before building; subsequent builds and tests use `--locked --offline`.
With rustup, you can verify the MSRV via `make check CARGO="cargo +1.85.0"`
(requires that toolchain along with its rustfmt and Clippy components).

Tests use temporary directories and mocked I/O covering config validation, temperature fallback, device discovery, write recovery, fail-safe handling, and log throttling.
Subprocess tests verify `--once` and SIGTERM/SIGINT without touching real `/sys`.
Armbian overlay installer tests require Python 3 and `device-tree-compiler`, and run via `make armbian-test`.

### Debian Packaging

With the dependency cache populated, run:

```sh
make deb
```

This runs `dpkg-buildpackage -us -uc -b` followed by Lintian, placing outputs in the parent directory,
for example `../a7z-fanctl_<version>_arm64.deb`. You can also invoke `dpkg-buildpackage -us -uc -b`
directly and then run `make lintian`. The binary installs to `/usr/sbin` and the unit to `/usr/lib/systemd/system`.

The source package uses `3.0 (quilt)`. To build a source package:

```sh
make source-archive
dpkg-buildpackage -us -uc -S
```

The source package does not bundle third-party crate sources, so prepare the Cargo cache before building. Packaging runs offline, and cleaning `target/` preserves the user cache.
This is intended for local distribution rather than official Debian archive Rust packaging conventions.

### Generating Release Assets

On a Debian 13 arm64 build host with the dependency cache populated, run:

```sh
make release
```

This builds and checks the `.deb` package, then writes the `.deb`, binary tarball, and `SHA256SUMS` to `dist/`.
Both archives share the same release binary and generated license notices.

### Dependency and License Maintenance

After updating dependencies, verify the lockfile and MSRV compatibility:

```sh
cargo update
make fetch
make licenses
make check
```

`make licenses` generates `target/THIRD-PARTY-LICENSES.txt` for the target's non-dev dependency graph,
deduplicating identical license texts while preserving full copyright notices. The file is not committed; it is generated during Debian builds and packaged automatically.
The script accepts `--target TRIPLE` to select the target platform for license generation.

### Project Layout and Common Commands

| Path | Contents |
|---|---|
| `src/` | Config, temperature reader, hwmon scanner, controller, CLI, and service loop |
| `tests/` | Integration and subprocess tests |
| `config/` | Default A7Z configuration |
| `debian/` | Debian packaging, systemd unit, and man page |
| `contrib/armbian/` | Armbian fan overlay, installer script, and documentation |
| `scripts/` | Third-party license notice generator |

Run `make help` to list all targets; `make fmt`, `make clippy`, and `make test` can be run individually,
and `make clean` removes build artifacts. Text files use UTF-8, LF line endings, and trailing newlines; `Makefile` and `debian/rules` use tabs.
