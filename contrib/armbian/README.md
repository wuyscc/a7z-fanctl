# Armbian: Cubie A7Z Fan Interface

Applies to the Armbian `sun60iw2` vendor 6.6 kernel on Cubie A7Z.
Does not apply to other boards or mainline kernels.

## Installation

From the repository root, install the required tools and run:

```sh
sudo apt-get update
sudo apt-get install make device-tree-compiler
make armbian-install
```

The command validates the system and device tree, backs up the boot configuration before making changes, and then installs the fan overlay.
It skips installation if the fan interface is already exposed or the identical overlay is already installed; it never replaces the main DTB or reboots automatically.
Backups are stored in the `/boot/a7z-fanctl-backup.*` directory printed by the command.

After installation, reboot manually:

```sh
sudo reboot
```

After reconnecting, verify the fan interface:

```sh
for h in /sys/class/hwmon/hwmon*; do
    [ ! -r "$h/name" ] || { printf '%s: ' "$h"; cat "$h/name"; }
done
```

`pwmfan` should appear. Once you confirm the fan spins, follow the [main README](../../README.md) to install and enable the service,
and verify the fan keeps spinning after slowing down. Do not let another service or kernel thermal governor control the same fan simultaneously.

## Rollback

If the service is enabled, stop and disable it first; then edit `user_overlays` to remove only `cubie-a7z-pwm-fan`, leaving any other entries intact:

```sh
sudo systemctl disable --now a7z-fanctl
sudoedit /boot/armbianEnv.txt
sudo rm -f /boot/overlay-user/cubie-a7z-pwm-fan.dtbo
sudo reboot
```

If restoring from a backup, review any boot configuration changes made after the backup was taken so you do not overwrite changes you want to keep.
