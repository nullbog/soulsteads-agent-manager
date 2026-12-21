# Install and maintain Soulsteads software

The **Software** view shows official releases, installation guides, and the resources your machines report. Select a machine to narrow the registrations. Open a resource to see the existing controls for that machine and service; a registered resource is not proof of its package version. An offline machine or absent registration is not proof that software is missing.

## What you can do now

| Task | What Manager can do |
| --- | --- |
| Find a release or installer | Open the product’s official release or installation guide. Follow that product’s instructions on the selected machine. |
| Manage an existing service | Inspect an exact enrollment. Start, stop, or restart existing Linux user services when the owner explicitly granted control. |
| Install Skillstore | Open the managed native Linux installer. The host owner must approve and stage the exact supported artifact; Manager previews the install before confirming it. This is not a general installer for the stable Python package. |
| Upgrade any other product | Use the product’s own package tools and upgrade instructions. The catalog does not execute or automate the upgrade. |

The catalog works without contacting GitHub in the background. Its release snapshots cover twelve stable products and the separate Skillstore Rust preview. ACP, Agent Computer, Chat Connector, and the Skillstore preview are release references without Manager enrollment or install controls. The **Latest release** link is the authoritative starting point for checking current stable versions and assets. The Rust preview links to its exact preview tag. Read release notes and prerequisites before changing a host.

## Approach for managed upgrades

Add a product-specific adapter only after its fresh install, upgrade and recovery can be demonstrated on a disposable host. Manager should remain optional: products retain their own installers, services, credentials, UI, and data.

1. **Define a release and host contract.** Use exact release/OS/architecture and asset digests obtained through an approved catalog or host-local staging. Derive platform on the target and validate its prerequisites. Never let the browser supply shell commands, download URLs, or executable paths.
2. **Bind the preview to host state.** Show the current version if reliably known, proposed version, exact target, configuration or data changes, service state, and backup requirements. Decline unsupported package ownership, ambiguous targets, busy services, or stale previews. Phase one does not upgrade in place while the app is running.
3. **Apply and verify.** Use explicit per-product grants and one-use receipts. Stage and validate before replacing anything. Report binary verification, service state, and app readiness independently. On a lost response, read back the exact ticket rather than repeating the mutation.
4. **Define rollback honestly.** Restoring a binary is not restoring its data. If a schema changed, require the product’s verified restore path. Preserve previous artifacts and do not silently overwrite production state or restart services.

Workboard is the proposed first general adapter: qualify a staged Linux archive on a stopped explicitly enrolled service, preserve the SQLite registry and config, prove a fresh install and a version transition, and exercise restore on an isolated database before supporting real machines. Treat Python-backed release environments and package-manager installs as separate adapters. Agent Manager’s own upgrade needs a separate local path so it can’t strand the console during a remote operation.
