# Agent Manager operator guide

[Overview](../README.md) · [Start the console](#start-the-web-console) · [Remote machines](#additional-machines) · [Node policy](#node-helper) · [Development](#development-checks)

Optional fleet management for independent agent machines. Stopping Manager does not stop agents, own their sessions, change routing or replace their native tools.

Use **Setup** for guided registration, new Homes, Hermes import, backup, recovery and moves. [Read the onboarding and recovery guide](../RECOVERY.md) before moving data. Setup generates local operator instructions; the browser cannot read or transfer your agent files.

## Start the web console

Build with stable Rust (1.89 or later), a C compiler and `cargo build --release --locked`. The UI is embedded in the binary. Use Linux with OpenSSH for remote hosts; only unit management needs systemd.

Manager is single-operator software. Set `manager` to the absolute path of the binary you built. Create a new private directory outside your checkouts; do not reuse an existing state directory.

```sh
manager="$PWD/target/release/soulsteads-agent-manager"
umask 077
cd "$HOME" && mkdir -m 700 manager-state && openssl rand -hex 32 > manager-state/key
```

Put the [node policy](#node-helper) in `manager-state/node.toml`, adjusting paths to your installation. Its `id` must match the machine ID (`east` here), not the group. In `manager-state/fleet.toml`, replace the absolute path and omit the `[[app]]` block unless you operate that chat app:

```toml
[[machine]]
id = "east"
group = "studio"
local = "/absolute/path/to/manager-state/node.toml"

[[app]]
node = "east"
resource = "chat"
name = "Agent Chat"
url = "http://127.0.0.1:3420/chat"
embed = true
```

From the same shell, start the console:

```sh
"$manager" serve manager-state --port 7810
```

Open the printed loopback URL and enter the key from the private file. Do not post it to chat. The key is held in page memory, not URL or browser storage. Reload or sign out to clear it. To revoke a key, stop Manager, replace the file and restart.

Do not expose the listener directly; for a remote browser use a private SSH tunnel with the same loopback port at both ends. Only trust apps you operate. Keep all settings and `activity.db` private; restart to load new settings.

**Agents** groups matching agent IDs across machines. Set distinct IDs for unrelated agents. A Home, Hermes or OpenClaw entry without `agents` defaults to its own ID. **Services** includes supporting products. Search and filter observations, inspect a machine or run a granted action. Refresh before acting. A reporting machine can have failed services. The overview metrics describe the selected machine scope before text and product filters. **Activity** shows the latest 200 requests; the database retains older receipts. Requests use unique tickets, one pending request per node, no automatic retries. Unknown means the effect is unresolved, including interrupted operations on server restart. Inspect the target before retrying. Service checks and changes are not a substitute for application-level checks.

### Additional machines

Install the same binary on the remote machine. Give a dedicated SSH key access only to the helper under the account that owns the services. Example prefix for its `authorized_keys` entry (follow with that key's public part):

```text
restrict,command="/opt/bin/soulsteads-agent-manager node /srv/manager/node.toml"
```

In `manager-state/ssh_config` configure the exact alias, a dedicated identity and a previously verified host key file. Use absolute paths. The client requests the fixed command `soulsteads-manager-node`; the forced command above supplies its implementation. No credentials or executable paths are accepted from the browser.

```sshconfig
Host west
  HostName west.example.org
  User operator
  IdentityFile /absolute/path/to/dedicated-key
  UserKnownHostsFile /absolute/path/to/verified-known-hosts
```

Append `[[machine]]` with `id = "west"` and `ssh = "west"` to `fleet.toml`. Set `id = "west"` in that node’s policy. Up to 64 machines report independently in parallel. Unavailable can mean an SSH, policy, version or timeout error. Check the forced command using the inventory request below over `ssh -F manager-state/ssh_config -T -oBatchMode=yes -oStrictHostKeyChecking=yes west soulsteads-manager-node` (substitute `west` in the request). Leave clients disconnected when retiring a machine; remove its SSH grant as well as its inventory entry.

### Connect native applications

`[[app]]` entries bind **browser-reachable** URLs to machine and resource IDs. They also appear independently in Applications, even when the node helper is unavailable. Use a canonical HTTPS URL (or HTTP on loopback), no credentials, query parameters or fragments. An app opens in a new tab by default. Opt in to inline access with `embed = true` only if the app permits framing and has a separate origin. This does not proxy traffic or share Manager credentials. Sign out of native applications separately. Closing a frame may discard unsent drafts.

For [Agent Messaging](https://github.com/soulsteads/soulsteads-agent-messaging/blob/main/docs/WEB.md), enable the web connector separately. Use its real `/chat` page, not the health endpoint. For a remote loopback listener, forward a dedicated port over a separately authorized connection and configure Messaging’s allowed origins to include the exact **chat page origin**. Never expose unauthenticated chat to the network. The signed-in private workspace is a different application; register it separately in new-tab mode. Keep independent chat installations on different origins to isolate browser storage. Native sign-in, app permissions, browser cookie policy and framing restrictions remain in force.

## Node helper

Build with `cargo build --release --locked` on Linux. The helper reads one JSON request from stdin and returns one JSON response. It has no listener. Use a trusted operator account and a private, operator-owned policy, outside agent-writable workspaces. Never give agents write access to the policy, executable, CLI installations or service definitions.

```toml
id = "east"

[[resource]]
id = "atlas"
kind = "home"
path = "/srv/agents/atlas"
cli = "/opt/bin/soulsteads"
agents = ["atlas"]

[[resource]]
id = "chat"
kind = "messaging"
unit = "atlas-chat.service"
agents = ["atlas"]
# control = true  # only for a service you intend to control
```

```sh
printf '%s' '{"op":"inventory","node":"east"}' | "$manager" node manager-state/node.toml
```

Declare one to 128 resources. Use unique short IDs (letters, numbers, dots, underscores, dashes; begin with a letter or number). `agents` are optional logical group IDs, not permissions. Set one or more of:

- `path`: absolute Home, Hermes profile or OpenClaw state directory (checks presence of `soulsteads.json`, `config.yaml` or `openclaw.json` respectively); for other kinds, a file or, for Skillstore, a registry directory. Presence is not validation.
- `unit`: exact canonical systemd user service name, not a glob or alias. The name must end in `.service`; before that suffix, use 1–199 ASCII characters, starting with a letter or digit and containing only letters, digits, `.`, `_`, `@` or `-`. Backslash escapes are not accepted. Use one entry per service, including shared gateways. Only set `control = true` to delegate start, stop and restart. A service interruption can kill child processes, disconnect every linked agent or interrupt work. Confirm active sessions locally first. The helper verifies systemd state and a new invocation on start/restart, not application readiness. Only grant control for persistent daemon services expected to reach `active/running`. This is an operator prerequisite: the helper does not check unit type or transience. A misconfigured grant could start a oneshot or interrupt a transient service even if verification later fails.
- `port`: optional TCP connection probe on the node’s IPv4 loopback. This does not verify protocol, identity or application health.

`cli` is an optional absolute trusted executable path granting an on-demand, output-free native check for an existing `path`. Use `home` (Soulsteads `verify --no-credential-check`), `hermes` (`config check` with HERMES_HOME), `openclaw` (`config validate` with explicit state and config), `messaging` (`--check-config --config`) or `router` (`--check-config`). Checks run from `/` with HOME and a minimal PATH; configure absolute references. Only use trusted configurations: native commands may initialize local state or load plugins. Passing means CLI exit zero; warnings may remain. `skillstore`, `workboard` and `gateway` use service, file and port observations only. No agent files, credentials or command output are returned.

A request with `op` set to `act` needs `node`, resource `id`, an advertised `action` and current `revision`. Actions serialize via an advisory lock on the policy file. The revision binds policy and observed status, not file contents. Use one stable policy and one manager per node; quiesce operations before replacing policy. External administrators and service supervisors can still race an action. On errors or lost replies check actual state before another attempt.

## Development checks

```sh
cargo fmt --check
cargo clippy --locked --all-targets -- -D warnings
cargo test --locked
cargo build --locked
python3 tests/fleet.py
```

With Playwright available to Node and Chromium installed, set `CHROMIUM`, `MANAGER_BIN`, `MESSAGING_BIN` and `ACP_BIN` to absolute executable paths, then `node tests/browser.cjs`. Use Messaging's `soulsteads-messaging` and `acp-fixture` binaries from the same checkout (`cargo build --locked --no-default-features --bin soulsteads-messaging --bin acp-fixture`). This exercises the real browser chat and WebSocket against a disposable test backend, not a live agent. Run from a private scratch working directory on Linux for browser temporary files.
