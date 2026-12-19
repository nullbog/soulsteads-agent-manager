# Soulsteads Agent Manager

![Agent Manager — See where your agents run.](assets/masthead.svg)

[![License: Apache 2.0](https://img.shields.io/badge/license-Apache%202.0-blue)](LICENSE)
[![Rust 2024](https://img.shields.io/badge/Rust-2024-informational?logo=rust)](Cargo.toml)

**Manage Hermes, OpenClaw and Soulsteads agents across machines from one private web console.** See which agents share a gateway before restarting it. Each machine decides what you can see and control, and your agents keep running without Manager.

<a id="start-the-web-console"></a>
## Quickstart

From a Linux checkout with stable Rust and a C compiler, build the app and its embedded web UI:

```sh
cargo build --release --locked
```

[Start the local console](docs/operations.md#start-the-web-console) with a private sign-in key and your first machine.

## Guides

- <a id="additional-machines"></a>[Connect another machine over SSH](docs/operations.md#additional-machines)
- <a id="node-helper"></a>[Choose which profiles and services to manage](docs/operations.md#node-helper)
- <a id="connect-native-applications"></a>[Open Agent Messaging chat and other apps](docs/operations.md#connect-native-applications)
- [Import a Hermes profile or back up an Agent Home](docs/recovery.md)
- <a id="development-checks"></a>[Run development checks](docs/operations.md#development-checks)

[Apache 2.0](LICENSE) · Copyright © 2026 Scott Glover
