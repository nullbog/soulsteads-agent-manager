# Manage credentials in Vault

Open **Vault** in the Agent Manager console. On first use, choose a separate passphrase of at least 12 UTF-8 bytes. Keep the passphrase available to the operator who reopens the vault. Manager stores credentials in encrypted age containers in the private `vault.db` state file.

Use **Add credential** to store an API secret or an SSH private key under an operator label. Paste a complete unencrypted SSH private key into the masked entry field. Manager parses the key locally, encrypts the value and displays its public fingerprint. A credential page shows the label, type, fingerprint where available, and last update. Use **Rotate** to replace the value under the same entry, or **Delete** to remove an entry after revoking its SSH approvals.

Access Vault through Manager's loopback console or the documented private SSH tunnel. Unlocking enables the current signed-in tab for up to 15 minutes. **Lock vault** or **Sign out** closes that access promptly when Manager is reachable. A lost connection leaves the session bounded by its original expiration. A new unlock replaces the previous unlock session. A restart begins locked. The access key and the vault passphrase serve separate purposes.

## Approve an SSH credential for a machine

1. Configure the [remote node helper and restricted authorized key](operations.md#additional-machines). Obtain the host public key from a trusted operator or trusted machine channel. The SSH key you add to Vault must have its corresponding public key authorized for the helper's restricted command.
2. In Manager's private `fleet.toml`, keep the machine's existing ID and SSH alias. Add its exact SSH connection settings and the trusted host public key to its machine entry. Replace the example values.

   ```toml
   [[machine]]
   id = "lab"
   ssh = "lab"

   [machine.vault_ssh]
   host = "lab.example.com"
   port = 22
   user = "manager"
   host_key = "ssh-ed25519 REPLACE_WITH_TRUSTED_PUBLIC_KEY_BLOB"
   ```

3. Run `check-inventory` and restart Manager to load the configuration. Open **Vault**, unlock it, and find **SSH bindings**. Review the machine, login and pinned host fingerprint. Choose the credential and approve the binding.
4. Check the machine in **Agent inventory** from that tab. Manager uses a temporary private OpenSSH agent and the configured host pin for calls to the existing restricted helper. The remote machine owner controls which resource operations the helper grants. Other enrolled vault credentials and the ordinary SSH identity files are outside this machine's vault connection.

For rotation, authorize the replacement public key on the remote node first. Rotate the stored private key and recheck the machine before removing the old public key from the node. **Revoke** removes Manager's approval and drops active vault-backed connections. A remote operation already received by the helper can still complete. Review Activity and the target before retrying an uncertain action. To remove the public key's remote access, update the remote authorized keys separately.

Changing the configured host, user, port or host key invalidates the previous approval. Revoke it and review the new settings before approving again. Removed targets remain visible for revocation. An opted-in machine stays unavailable to a tab with a locked vault or missing approval. Existing SSH machines outside `[machine.vault_ssh]` still use their configured SSH aliases.

Storage preserves the previous reading when Vault access prevents a check. A real connection or helper failure during an approved check is recorded separately. Service actions refused before dispatch leave Activity unchanged.

## Back up the encrypted store

Stop Manager before copying `vault.db` to a trusted private backup destination. Keep the passphrase separate from the backup copy. Restore to a private Manager state directory with mode `0600` on the database and start Manager to unlock and review the restored approvals. A backup captures the credentials that existed when the copy was made. Revoke or rotate a credential at its issuing service when its access needs to end.

The standard build includes Vault. A source build with `cargo build --release --locked --no-default-features` keeps the rest of Manager available and disables connections for vault-enrolled SSH targets. Switch back to a standard build to unlock the existing store and use those targets.
