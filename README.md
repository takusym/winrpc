# winrpc

Windows desktop automation RPC server. Exposes AHK v2 script execution, PowerShell, screenshot, and a cross-process UI lock over HTTP — so Mac/Linux CLI tools can drive a Windows desktop without each embedding their own server.

## Endpoints

| Method | Path | Description |
|---|---|---|
| `GET` | `/health` | Uptime check; with the token, also the winrpc version and protocol (see [Versions](#versions)) |
| `GET` | `/version` | Git commit + platform, and the winrpc version and protocol |
| `POST` | `/ahk-eval` | Execute AHK v2 script (body = script text; `?gui=1` for GUI mode) |
| `POST` | `/run-template` | Execute named AHK template (`{name, vars?, gui?, timeout?}`) |
| `POST` | `/shell` | Execute PowerShell inline (body = command text, 60s timeout) |
| `POST` | `/screenshot` | Screenshot → PNG bytes. Full screen, or a window via `?window=<title>` / `?process=<name>`. Use `&foreground=0` to leave focus alone and fail if the window is minimized. Window captures are lease-guarded (`screenshot-window`) |
| `GET` | `/lock` | Current cross-process UI lock state, plus the active lease (owner, expiry; never its id) |
| `POST` | `/lock/acquire` | Take a UI lease `{owner, ttl_ms?, label?, wait_ms?}` → `{lease, expires_at}`, or `423` |
| `POST` | `/lock/renew` | Extend it `{lease, ttl_ms?}` (capped) → `{expires_at}`, or `410` |
| `POST` | `/lock/release` | End it `{lease}` → `{ok}`, or `410` |
| `POST` | `/lock/force-unlock` | Admin: force-release the UI lock (and any lease) |
| `POST` | `/redeploy` | exit(2) so supervisor restarts with latest code |

## CLI

| Command | Notes |
|---|---|
| `winrpc serve` (default) | Start the server |
| `winrpc ahk-repl [url] [--lease id]` | Pipe stdin lines to `/ahk-eval`; exits `75` if another owner holds a lease |
| `winrpc lock [--url …]` | `GET /lock`: lock state and lease |
| `winrpc lock acquire --owner <who> [--label …] [--ttl s] [--wait s]` | Prints `{lease, expires_at}`; exits `75` if held |
| `winrpc lock renew [lease] [--ttl s]` / `winrpc lock release [lease]` | lease from the argument or `$WINRPC_LEASE` |
| `winrpc upgrade [--check] [--to <version>]` | Installs the latest version with the package manager that installed it (see [Updates](#updates)) |

- URL from the argument / `--url`, else `$WINRPC_URL`; token from the URL username, else `$WINRPC_TOKEN`
  (sent as `Authorization: Bearer`); lease from `--lease`, else `$WINRPC_LEASE` (sent as `X-Winrpc-Lease`).
- The token never prints: help, errors, banners and any other console output mask it
  (`http://***@host`, `abcd…`). The server banner names the file that holds it instead.

## UI Lock

All `/ahk-eval` and `/run-template` requests are serialized via:
1. An in-process async queue (within this server process)
2. A cross-process file lock at `C:\tmp\im-ui.lock`

Multiple clients (wx-cli, qq-cli, …) share the same lock file so their AHK/PS UI operations never interleave.

### Leases: hold the UI across steps

Each request takes the lock for itself only, so a flow such as screenshot → click → screenshot can be
interleaved by another client between its steps. A **lease** holds the lock for the whole flow:

```sh
lease=$(winrpc lock acquire --owner my-tool --label "upload file" --ttl 120 | jq -r .lease)
export WINRPC_LEASE=$lease
curl -X POST -H "X-Winrpc-Lease: $lease" … /screenshot; … /ahk-eval; … /screenshot
winrpc lock renew --ttl 120        # heartbeat for long flows
winrpc lock release
```

- While a lease is held, the holder's requests run without contending for the lock again; a guarded request
  from anyone else gets `423 {holder, label, expires_at}` (the CLI exits `75`), so it can wait or retry later.
- Guarded endpoints: `WINRPC_LEASE_GUARDS` (default `ahk-eval,run-template,shell,screenshot-window`). Full-screen `/screenshot` and
  read-only probes (`/ahk-eval?readonly=1`) are never guarded: they can't break the holder's flow.
- Bounded: each acquire/renew is capped at 10 min, and a lease lives at most 60 min in total. If the
  holder stops renewing, the lease is released when its TTL runs out. The lock file carries the same expiry,
  so other processes take over even if the server itself dies. `force-unlock` ends a lease too.
- While an action runs (holder or per-request), a heartbeat keeps the lock file at least 60 s ahead, renewed every
  15 s. A renew only writes while the file is still ours; a lost lock ends the lease (renew → `410`).
- Known limit: the lock is a plain file without compare-and-swap. The ownership check and the write (and an
  expired-lock takeover by another process) are separate steps, so a holder stalled for more than ~45 s around
  its expiry could still race a takeover. The heartbeat keeps a live action far from expiry.

## AHK Templates

Set `AHK_TEMPLATES_DIR` to point at your app's `ahk/` directory:

```
AHK_TEMPLATES_DIR=C:\path\to\wx-cli\ahk winrpc
```

Template files: `<dir>/<name>.template.ahk` or `<dir>/<name>.ahk`

Magic substitution vars (auto-included if present in the directory):
- `{{FIND_WECHAT}}` → `find-wechat.template.ahk`
- `{{FIND_WECHAT_READONLY}}` → `find-wechat-readonly.template.ahk`
- `{{FIND_WECHAT_PASSIVE}}` → `find-wechat-passive.template.ahk`
- `{{UIA_HELPERS}}` → `uia-helpers.template.ahk`
- `{{FIND_OWNED}}` → `FindOwnedWindow(ownerHwnd, ownerExe, cls, titleSub)` (winrpc's `ahk/lib-find-owned.ahk`)
- `{{IME_OFF}}` → `ImeOff(hwnd)` (winrpc's `ahk/lib-ime-off.ahk`)

Vars a caller does not pass render empty (the templates give them defaults).

winrpc's own templates (in `ahk/`, found even when `AHK_TEMPLATES_DIR` points elsewhere; an app's file of
the same name wins):

| Template | Vars | What it does |
|---|---|---|
| `find-owned-window` | `OWNER_HWND`, `OWNER_EXE`, `CLASS`, `TITLE`, `WAIT_MS` | Finds a dialog by its **owner window**, e.g. Chrome's file picker (`OWNER_EXE=chrome.exe`, `CLASS=#32770`). Prints `hwnd, class, pid, owner hwnd, owner exe`; exit 3 if none |
| `paste-text` | `TEXT_B64`, `TARGET`, `CONTROL`, `SETTLE_MS`, `VERIFY` | Activates the window, focuses the control, turns the IME off, pastes the text through the clipboard and restores the clipboard. `VERIFY=1` reads the control back (exit 6 if the text isn't there) |
| `ime-off` | `TARGET` | Sets the IME of the focused control to direct input (Japanese Windows starts many fields with it on). Run before any typed keys |

## Setup

**Prerequisites (Windows host):**
- [Bun](https://bun.sh) installed
- [AutoHotkey v2](https://www.autohotkey.com/) installed at `C:\Program Files\AutoHotkey\v2\AutoHotkey64.exe` (or set `AHK_EXE` env)

```powershell
# Convention: clone to C:\Users\<user>\ws\winrpc\
git clone https://github.com/snomiao/winrpc C:\Users\$env:USERNAME\ws\winrpc
cd C:\Users\$env:USERNAME\ws\winrpc
bun install
bun src/index.ts
```

The Windows Rust binary uses a hidden, persistent capture worker. For
`bun src/index.ts` from a checkout, build it first with
`cargo build --release --locked --manifest-path rs/Cargo.toml`. The server
uses PowerShell capture when the worker is unavailable. The `Screenshots:`
line it prints at startup says which one it uses. If the binary is elsewhere,
set `WINRPC_CAPTURE_EXE` to it; the worker captures physical pixels, so on a
scaled display image sizes and pixel crops can differ from PowerShell's.

Desktop capture uses native `BitBlt` and Rust PNG encoding by default. Set
`WINRPC_CAPTURE_WGC=1` to use Windows Graphics Capture for windows. Windows
can show a capture border while the session is active, including for up to
three seconds after the last request.

Default port: `12371`. Override with `PORT` env.

For automatic startup at logon, run the following from the repository root
in an elevated PowerShell session. The task runs with elevated privileges and
updates from `origin/main` automatically. It resets its checkout to that branch
on every restart, discarding tracked edits. Keep `WINRPC_DIR` pointed at a
dedicated checkout (default `C:\tmp\winrpc`). The task uses port `12376`
by default. Set `WINRPC_PORT` to override it.

```powershell
powershell -ExecutionPolicy Bypass -File .\scripts\install-schtask.ps1
```

## System Tray

`winrpc tray` (or `bun src/tray.ts`) puts a tray icon on the Windows notification
area for the server running on this host. The icon is blue while `GET /health`
answers and red when it does not; the menu is rebuilt from `/health` + `/lock`
every 5s.

Menu:
- **status line** — the server's version (when the tray has the token), uptime and PID from `/health`, with
  `older than this tray (…)` when the server runs an older winrpc than the tray, e.g. after `winrpc upgrade`
  until the server restarts
- **Copy WINRPC_URL** — puts `http://<token>@localhost:<port>` on the clipboard
- **Open .../health** — opens it in the default browser
- **UI lock** line, plus **Force-unlock UI lock** (enabled only while a lock is held)
- **Restart server** — `POST /redeploy`; the server exits(2) and its supervisor
  relaunches it on the latest code
- **Quit Tray** — closes the icon only; the server keeps running

The tray is a client: it never starts or supervises the server (that is the
scheduled task, see `scripts/install-schtask.ps1`), so it
can be started and quit freely. It reads `WINRPC_TOKEN` from the environment or
`.env.local` and never generates one — a tray started before the server can't
mint a token the server won't have.

Run it window-less (no console flash), e.g. from a shortcut in `shell:startup`:

```
wscript scripts\tray-launch.vbs
```

Set `PORT` (or `winrpc tray --port`) when the server is not on `12371`.

## Updates

A global install (bun, npm or pnpm) asks the npm registry about a newer winrpc at most once a day, in the
background, and says so:

- **Commands** print a notice on stderr when they exit, only at a terminal:

  ```
  winrpc 0.2.0 is available (this is 0.1.0). Update: bun add -g winrpc@latest
  (WINRPC_UPDATES=off turns these notices off.)
  ```

- **`winrpc serve`** checks once a day while it runs, and writes each new notice once to its log, with
  `[update]` in front. **`winrpc tray`** shows it in the icon's tooltip. Neither restarts anything by itself,
  because the clients driving the server would lose it mid-flow.

`winrpc upgrade [--check] [--to <version>]` installs the latest version with the package manager that
installed it. `--check` only reports, and `--to` takes a version or a dist-tag. A running server keeps its
version until it restarts.

- `WINRPC_UPDATES=off|notify|auto` picks what happens. The default is `notify`. `auto` also installs the
  update in the background, and it runs from the next start.
- `WINRPC_NO_UPDATE_NOTIFIER=1` or `NO_UPDATE_NOTIFIER=1` turns it all off.
- It is off in CI, under sudo, and when `NODE_ENV=test`.
- A copy that isn't a global install gets no notice, and `upgrade` leaves it alone. That covers npx, bunx, a
  project's dependency, and a checkout, such as the one `scripts/serve-loop.ps1` keeps current with git.
- The background check and any install run in winrpc's cache directory, with only the variables they need
  (paths, npm, bun and pnpm settings, proxies). A project's `.env` and your tokens, `WINRPC_TOKEN`
  included, never reach them.

It follows [rustify's update standard](https://github.com/snomiao/rustify/blob/main/docs/updates.md).

## Versions

The server shows its version to authenticated clients only. Every answer to a request that carries the token
has `X-Winrpc-Version` (its winrpc version) and `X-Winrpc-Protocol` (a number, raised whenever what goes between
server and client changes incompatibly; now `1`), and `/health` and `/version` give both to such a request too.
A request without the token gets neither, and neither does a 401, so nobody without the token can tell a
vulnerable build by its version. The CLI and the tray send the token they have, and the same two headers for
themselves; the server answers every client as before, whatever they say.

When a client command (`winrpc lock`, `winrpc ahk-repl`) gets an answer from a server older than itself, or on
another protocol, it says so once on stderr, before the answer, with the side to update:

```
The winrpc server at http://winbox:12371 runs winrpc 0.2.0, older than this client (0.3.0). Update the server: `winrpc upgrade` on that machine, then restart `winrpc serve`.
```

- A server that says neither (winrpc 0.1.0, or any server to a client without the token) gets no notice:
  everything works as before.
- A copy run from a checkout gives its package.json version with `+checkout` added (`0.1.0+checkout`). That
  version is not raised between releases, so a checkout's server is shown as it is, but never called older; only
  another protocol is named.
- A newer server on the same protocol gets no notice; a newer protocol asks for this client to be updated.
- The [tray](#system-tray)'s status line shows the server's version.

It follows [rustify's peer levels](https://github.com/snomiao/rustify/blob/main/docs/updates.md#peer-levels) (P1, and
P2 in the tray). winrpc joins no hub or rooms, so there is no minimum version to enforce (P3).

## Environment Variables

| Variable | Default | Description |
|---|---|---|
| `PORT` | `12371` | HTTP listen port |
| `HOST` | `0.0.0.0` | HTTP listen host |
| `AHK_EXE` | `C:\Program Files\AutoHotkey\v2\AutoHotkey64.exe` | AHK v2 executable path |
| `AHK_TEMPLATES_DIR` | `<cwd>/ahk` | Directory containing `.template.ahk` files |
| `IM_UI_LOCK_PATH` | `C:\tmp\im-ui.lock` | Cross-process lock file path |
| `WINRPC_UPDATES` | `notify` | `off`, `notify` or `auto` (see [Updates](#updates)) |

## Used By

- [wx-cli](https://github.com/snomiao/wx-cli) — WeChat desktop automation CLI
