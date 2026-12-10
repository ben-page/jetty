# Installing Jetty

From a checkout, run:

```
scripts/install.sh
```

It installs `jetty`, `jetty-server` and `jetty-tray` with `cargo install --locked` (into `~/.cargo/bin`), then the
desktop entry and icons under `~/.local/share` (no root). Run it again after pulling to upgrade.

- **A running server keeps its old build.** The script names it if one is running; restart it to use the new build.
  Restarting the server ends its terminals; a server that saves layouts brings its workspaces back with fresh shells
  ([details](workspaces.md#after-a-crash-a-reboot-or-an-upgrade)).
- **A new window meets an older server.** If the running server is too old to show the new window, the window says so
  and offers **Restart Now…**, which asks first and then restarts the server (every terminal ends), or **Later**, which
  closes this window; the old server and your other windows keep working.
- **An old window meets a newer server.** The window says it is older than the server. Close it and start Jetty
  again.
- **The tray helper must sit next to the server.** The server starts `jetty-tray` from its own directory, once, when it
  starts; with no `jetty-tray` there, there is no tray icon and no desktop notifications.
- **`scripts/install.sh --uninstall`** removes the three binaries, the desktop entry and the icons. Your settings and
  sessions stay.
