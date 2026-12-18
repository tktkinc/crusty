# Browser preview

Run `bin/crusty new demo`, then `cd demo` and `./crusty watch`. The Apple Silicon macOS package includes a native host. The development commands require Python 3. The compiler and host run without calling an external toolchain.

- `crusty watch [directory] [--addr IP] [--port N] [--platform NAME] [--l4]` defaults to the current project and 127.0.0.1:5173. Use port 0 to choose a free port. Open the printed IP address in a browser.
- [watch-tailscale.sh](../watch-tailscale.sh) looks up the Mac's Tailscale IPv4 address and passes it to the repository's compiler. It takes an optional project directory and port. The default demo lives in `target/tally`.
- Watch runs trusted native app code. Only bind to an interface where you trust everyone with access. HTTP clients share one app and can read compiler diagnostics. There is no authentication.
- New projects get editable copies of [app.rs](starter/app.rs) and [style.css](starter/style.css). Treat the pinned SDK in `.crusty/sdk` as immutable. Its files are hard links when possible. The project launcher uses this SDK. The repository launcher uses the latest build instead.

Watch selects macOS source variants by default. With `--platform android`, it tries `name.android.rs` before `name.rs`. With `--l4`, it tries `name.android.l4.rs`, `name.android.rs`, `name.l4.rs`, then `name.rs`. The same rules apply to the `app.rs` entry and nested modules. Removing an override makes watch rebuild with the next available source. The platform flag selects source files for the installed preview host.

The [typed HTML components](lib.rs) support text, classes, disabled buttons and clicks. The native host runs the Rust UI and sends batches of node creation, placement, replacement, attribute changes, text and removal over server-sent events. The [client](client.js) posts node IDs for clicks. New tabs and reconnects get the current tree. Returning to a background tab also refreshes the preview.

A successful Rust edit remounts the app and resets its state. A failed edit shows diagnostics and keeps the previous app running. CSS changes preserve state. Watch builds directly on edits and reports function cache hits. It saves the native object under `.crusty` after mounting and refreshes the compiler checkpoint with a separate check after 750 ms of idle time. A matching source and platform can reuse the native object at startup.

The terminal shows local time to the millisecond and summarizes each Rust edit on one line, for example `app.rs:53  998 → 1234`. For larger edits it shows the first changed line, the span and the number of additional files. Startup totals start at CLI entry. Edit totals start when polling detects a change. Browser confirmation uses two animation frame callbacks and a return request, so it includes transport time. When a browser connects after startup, its frame timer starts at connection.

Run `python3 crusty/watch_test.py` from the repository root to exercise the installed preview.
