# Installation

## With the install script

```bash
curl -fsSL https://raw.githubusercontent.com/maceeek/kde-ai-usage-monitor/main/packaging/install.sh | bash
```

On Arch, CachyOS and other Arch-based systems this builds and installs the
latest release as a pacman package (or updates `kde-ai-usage-monitor-git` if
that is what you have); pacman asks before it changes anything. Everywhere else
it builds the current `main` and installs it into `~/.local`, without root. For
that you need `git` and `cargo` with Rust 1.87 or newer, from your distribution
or from [rustup](https://rustup.rs).

Run the same command again to update, then
[load the new version](#loading-a-new-version). To remove the monitor, see
[Uninstalling](#uninstalling).

## Arch and CachyOS with paru

paru can install and update the monitor straight from this repository, like a
package from the AUR. Add the repository's PKGBUILDs to `/etc/paru.conf`:

```ini
[kde-ai-usage-monitor]
Url = https://github.com/maceeek/kde-ai-usage-monitor.git
Path = packaging/arch
```

Then install it once with paru, so paru knows where it comes from. Pick one of
the two packages:

```bash
paru -Sya
paru -S kde-ai-usage-monitor       # tagged releases
paru -S kde-ai-usage-monitor-git   # every commit on main
```

From then on, `paru -Syu` updates it with the rest of the system:

- **`kde-ai-usage-monitor`** follows releases. A release is a version bump on
  `main`; paru sees the new `pkgver` and rebuilds.
- **`kde-ai-usage-monitor-git`** follows `main`. As with any `-git` package,
  paru looks for new commits with `paru -Syu --devel`, or on every plain
  `paru -Syu` after adding `Devel` to the `[options]` of `/etc/paru.conf`.

Both build locally, run the test suite, and install the binary to `/usr/bin`
and the applet to `/usr/share/plasma/plasmoids`. They conflict with each other,
so switching is a plain `paru -S` of the other one.

## Arch and CachyOS by hand

```bash
git clone https://github.com/maceeek/kde-ai-usage-monitor.git
cd kde-ai-usage-monitor/packaging/arch/kde-ai-usage-monitor   # or …-git
makepkg -si
```

To update, `git pull` and run `makepkg -si` again in the same directory.

## From a checkout, on any distribution

```bash
git clone https://github.com/maceeek/kde-ai-usage-monitor.git
cd kde-ai-usage-monitor
./packaging/install.sh
```

This installs into `~/.local`, without root. You need `cargo`
(`pacman -S rust`, `dnf install cargo`, or rustup).

## From a release archive

Each [release](https://github.com/maceeek/kde-ai-usage-monitor/releases) has an
archive with the command already built for x86_64, so this needs neither Git nor
Rust. Unpack it and run the script inside:

```bash
tar xf kde-ai-usage-monitor-*-x86_64.tar.gz
./kde-ai-usage-monitor-*-x86_64/install.sh
```

It installs into `~/.local`, without root, on Arch too. Releases up to 0.2.0
build from source even so.

## Loading a new version

After an update, restart Plasma, or remove the widget and add it again:

```bash
kquitapp6 plasmashell && kstart plasmashell
```

## Uninstalling

The copy in `~/.local`:

```bash
curl -fsSL https://raw.githubusercontent.com/maceeek/kde-ai-usage-monitor/main/packaging/install.sh | bash -s -- --uninstall
```

or, from a checkout, `./packaging/install.sh --uninstall`.

The package: `sudo pacman -R kde-ai-usage-monitor` (or
`kde-ai-usage-monitor-git`).
