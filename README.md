# Soulsteads Agent Manager

Optional fleet management for independent agent machines. Stopping Manager does not stop agents, own their sessions, change routing or replace their native tools.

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
printf '%s' '{"op":"inventory","node":"east"}' | target/release/soulsteads-agent-manager node node.toml
```

Declare one to 128 resources. Use unique short IDs (letters, numbers, dots, underscores, dashes; begin with a letter or number). `agents` are optional logical group IDs, not permissions. Set one or more of:

- `path`: absolute Home, Hermes profile or OpenClaw state directory (checks presence of `soulsteads.json`, `config.yaml` or `openclaw.json` respectively); for other kinds, a file or, for Skillstore, a registry directory. Presence is not validation.
- `unit`: exact canonical systemd user service name, not a glob or alias. The name must end in `.service`; before that suffix, use 1–199 ASCII characters, starting with a letter or digit and containing only letters, digits, `.`, `_`, `@` or `-`. Backslash escapes are not accepted. Use one entry per service, including shared gateways. Only set `control = true` to delegate start, stop and restart. A service interruption can kill child processes, disconnect every linked agent or interrupt work. Confirm active sessions locally first. The helper verifies systemd state and a new invocation on start/restart, not application readiness. Only grant control for persistent daemon services expected to reach `active/running`. This is an operator prerequisite: the helper does not check unit type or transience. A misconfigured grant could start a oneshot or interrupt a transient service even if verification later fails.
- `port`: optional TCP connection probe on the node’s IPv4 loopback. This does not verify protocol, identity or application health.

`cli` is an optional absolute trusted executable path granting an on-demand, output-free native check for an existing `path`. Use `home` (Soulsteads `verify --no-credential-check`), `hermes` (`config check` with HERMES_HOME), `openclaw` (`config validate` with explicit state and config), `messaging` (`--check-config --config`) or `router` (`--check-config`). Checks run from `/` with HOME and a minimal PATH; configure absolute references. Only use trusted configurations: native commands may initialize local state or load plugins. Passing means CLI exit zero; warnings may remain. `skillstore`, `workboard` and `gateway` use service, file and port observations only. No agent files, credentials or command output are returned.

A request with `op` set to `act` needs `node`, resource `id`, an advertised `action` and current `revision`. Actions serialize via an advisory lock on the policy file. The revision binds policy and observed status, not file contents. Use one stable policy and one manager per node; quiesce operations before replacing policy. External administrators and service supervisors can still race an action. On errors or lost replies check actual state before another attempt.
