# Installing Jetty

From a checkout, run:

```
scripts/install.sh
```

It installs `jetty`, `jetty-server` and `jetty-tray` with `cargo install --locked` (into `~/.cargo/bin`), then the
desktop entry and icons under `~/.local/share` (no root). Run it again after pulling to upgrade.

- **A running server keeps its old build.** The script names it if one is running; restart it to use the new build.
  Restarting the server ends its terminals.
- **The tray helper must sit next to the server.** The server starts `jetty-tray` from its own directory, once, when it
  starts; with no `jetty-tray` there, there is no tray icon and no desktop notifications.
- **`scripts/install.sh --uninstall`** removes the three binaries, the desktop entry and the icons. Your settings and
  sessions stay.
