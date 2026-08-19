# gitsw (Rust)

Native, optimized rewrite of the Python `gitsw.py` GitHub Account Switcher. Same
commands and config file format (`~/.github_accounts.json`, `~/.ssh/config`),
compiled to a single dependency-free binary.

## Build

```bash
cargo build --release
```

The binary is written to `target/release/gitsw.exe` (Windows) or
`target/release/gitsw` (Linux/macOS).

## Install locally

```bash
cargo install --path .
```

This puts `gitsw` on your `PATH` via `~/.cargo/bin`.

## Commands

Identical to the Python version:

```
gitsw add <name> <email> <username> [--key-name NAME]
gitsw list
gitsw switch <name> [--path PATH]
gitsw clone <account> <repo_url> [--target DIR]
gitsw current [--path PATH]
gitsw test <name>
gitsw fix-remote <name> [--path PATH] [--remote NAME]
gitsw remove <name>
```

## Why this is faster than the Python version

- Single native binary, no Python interpreter or `rich`/`tabulate` import
  startup cost — starts in low single-digit milliseconds vs. the frozen
  PyInstaller `.exe` in `../build/gitsw.exe` (~63 MB).
- `git` subprocess calls use `Command::current_dir()` instead of mutating the
  process's global working directory.
- Release profile builds with LTO, `codegen-units = 1`, and `strip = true`
  for a small, fast binary (~1 MB here on the GNU toolchain).
