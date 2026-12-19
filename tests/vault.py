#!/usr/bin/env python3
"""Installed Vault acceptance in a private Linux network and PID namespace."""

from concurrent.futures import ThreadPoolExecutor
from pathlib import Path
import base64
import hashlib
import http.client
import json
import os
import secrets
import shlex
import socket
import sqlite3
import subprocess
import sys
import time
import uuid
from urllib import error, request

import ssh_fleet as fixture


ROOT = Path("/mnt/fixture")


def api(url, key, path="vault", body=None, *, status=200, session=None, origin=True):
    headers = {"Content-Type": "application/json", "Authorization": "Bearer " + key}
    if origin:
        headers["Origin"] = url if origin is True else origin
    if session:
        headers["X-Manager-Vault-Session"] = session
    call = request.Request(url + "/api/" + path, headers=headers,
                           data=None if body is None else json.dumps(body).encode())
    try:
        with fixture.OPENER.open(call, timeout=14) as response:
            assert response.status == status, f"unexpected success for {path}"
            assert response.headers["Cache-Control"] == "no-store"
            return json.load(response)
    except error.HTTPError as failure:
        assert failure.code == status, f"unexpected HTTP {failure.code} for {path}; expected {status}"
        assert failure.headers["Cache-Control"] == "no-store"
        assert not failure.read(), "error response included raw data"
        failure.close()
        return None


def change(url, key, session, op, *, status=200, **fields):
    return api(url, key, body={"op": op, **fields}, status=status, session=session)


def inventory(url, key, session, *, remote):
    machines = api(url, key, "fleet", session=session)
    assert [(row["id"], row["online"]) for row in machines] == [
        ("fixture-local", True), ("fixture-remote", remote),
    ], "local or scoped SSH inventory did not agree with expected authorization"
    return machines


def storage_report(url, access):
    return next(row for row in api(url, access, "storage") if row["id"] == "fixture-remote")


def intent(revision="0" * 64):
    return {"ticket": str(uuid.uuid4()), "node": "fixture-remote", "id": "synthetic-home",
            "revision": revision, "action": "check"}


def fields(row):
    return {name: row[name] for name in ("id", "revision")}


def approved_target(port, key):
    return f"""
[machine.vault_ssh]
host='127.0.0.1'
port={port}
user='{fixture.USER}'
host_key='{key}'
"""


def setup():
    assert [name for _, name in socket.if_nameindex()] == ["lo"]
    manager = fixture.binary("MANAGER_BIN")
    cli = fixture.binary("SOULSTEADS_BIN")
    port, access, correct_pin, _ = fixture.configure(ROOT, manager, cli)
    with (ROOT / "remote.toml").open("a") as policy:
        policy.write('\n[[storage]]\nid = "fixture-data"\npath = "/mnt/fixture"\n')
    correct_pin()
    fleet = ROOT / "fleet.toml"
    existing = fleet.read_text()
    host_key = " ".join((ROOT / "host.pub").read_text().split()[:2])
    fleet.write_text(existing + approved_target(port, host_key))
    for name in ("client-next", "client-unapproved"):
        fixture.run("synthetic client generation", [fixture.tool("ssh-keygen"), "-q", "-N", "", "-t", "ed25519",
                                                   "-C", "fixture", "-f", ROOT / name])

    authorized = ROOT / "home/authorized"
    forced = ROOT / "force-vault-test"
    forced.write_text(f"""#!/bin/sh
if [ -f /mnt/fixture/hold-peer ]; then
    : > /mnt/fixture/peer-started
    /usr/bin/sleep 3
fi
exec {shlex.quote(str(manager))} node /mnt/fixture/remote.toml
""")
    forced.chmod(0o700)
    lines = []
    for name in ("client", "client-next"):
        public = " ".join((ROOT / (name + ".pub")).read_text().split()[:2])
        lines.append(f'from="127.0.0.1",restrict,command="{forced}" {public}\n')
    authorized.write_text("".join(lines))
    return manager, port, access, existing, host_key


def encrypted_readback(values):
    db = ROOT / "vault.db"
    assert db.stat().st_mode & 0o777 == 0o600
    with sqlite3.connect(f"file:{db}?mode=ro", uri=True) as durable:
        containers = [row[0] for row in durable.execute("SELECT wrapped FROM identity")]
        containers.extend(row[0] for row in durable.execute("SELECT ciphertext FROM records"))
    assert len(containers) > 1 and all(blob.startswith(b"age-encryption.org/v1\n") for blob in containers)
    for inspected in (db, ROOT / "activity.db", ROOT / "manager.stdout"):
        if not inspected.is_file():
            continue
        payload = inspected.read_bytes()
        for value in values:
            assert not any(secret in payload for secret in (
                value.encode(), json.dumps(value)[1:-1].encode(), base64.b64encode(value.encode()),
            )), "persisted plaintext was found in a Manager-owned output"


def replace_ciphertext(url, access, session, bound, another):
    path = ROOT / "vault.db"
    with sqlite3.connect(path) as db:
        ciphertext = db.execute("SELECT ciphertext FROM records WHERE id=?", [bound]).fetchone()[0]
        substitute = db.execute("SELECT ciphertext FROM records WHERE id=?", [another]).fetchone()[0]
        db.execute("UPDATE records SET ciphertext=? WHERE id=?", [substitute, bound])
    try:
        inventory(url, access, session, remote=False)
        with sqlite3.connect(path) as db:
            db.execute("UPDATE records SET ciphertext=? WHERE id=?", [ciphertext[:-1] + bytes([ciphertext[-1] ^ 1]), bound])
        inventory(url, access, session, remote=False)
    finally:
        with sqlite3.connect(path) as db:
            db.execute("UPDATE records SET ciphertext=? WHERE id=?", [ciphertext, bound])
    inventory(url, access, session, remote=True)


def crash_with_live_agent(manager, access, password):
    marker = ROOT / "peer-started"
    marker.unlink(missing_ok=True)
    hold = ROOT / "hold-peer"
    hold.touch()
    log = ROOT / "crash-console.stdout"
    with log.open("w") as output, fixture.process([manager, "serve", ROOT, "--port", "0"], stdout=output) as process:
        url = fixture.wait_for("crash Manager", process, lambda: log.read_text().strip())
        session = change(url, access, None, "unlock", passphrase=password)["session"]
        with ThreadPoolExecutor(max_workers=1) as worker:
            active = worker.submit(api, url, access, "fleet", session=session)
            try:
                fixture.wait_for("real vault SSH before process loss", process, marker.exists)
                sockets = list(ROOT.glob(".vault-ssh-*/agent"))
                assert len(sockets) == 1 and sockets[0].is_socket(), "private SSH socket was not active before process loss"
            finally:
                process.kill()
                process.wait(timeout=5)
            try:
                active.result(timeout=5)
            except (OSError, http.client.HTTPException):
                pass
            else:
                raise AssertionError("request unexpectedly completed through process loss")
    hold.unlink()
    deadline = time.monotonic() + 4
    while list(ROOT.glob(".vault-ssh-*")) and time.monotonic() < deadline:
        time.sleep(0.025)
    assert not list(ROOT.glob(".vault-ssh-*")), "private socket or directory survived Manager process loss"
    assert not fixture.connects(int(url.rsplit(":", 1)[1]))
    print("PASS abrupt Manager process loss closed the private agent and deleted its runtime directory", flush=True)


def exercise(manager, access, port, existing, host_key):
    password = secrets.token_urlsafe(32)
    token_one, token_two = (secrets.token_urlsafe(4096) for _ in range(2))
    private = (ROOT / "client").read_text()
    rotated = (ROOT / "client-next").read_text()
    unapproved = (ROOT / "client-unapproved").read_text()
    with fixture.manager_server(manager, ROOT) as url:
        api(url, "bad", status=401)
        setup_body = {"op": "initialize", "passphrase": password}
        api(url, access, body=setup_body, status=403, origin=False)
        api(url, access, body=setup_body, status=403, origin="http://untrusted.example.test")
        assert not (ROOT / "vault.db").exists()
        assert api(url, access)["status"] == "uninitialized"
        assert not (ROOT / "vault.db").exists(), "status read creates durable state"
        assert api(url, access, "history") == []
        inventory(url, access, None, remote=False)
        created = api(url, access, body=setup_body)
        session = created["session"]
        assert created["status"] == "unlocked" and created["records"] == []
        assert created["targets"][0]["machine"] == "fixture-remote"
        pin = base64.b64encode(hashlib.sha256(base64.b64decode(host_key.split()[1])).digest()).decode().rstrip("=")
        assert created["targets"][0]["host_fingerprint"] == "SHA256:" + pin
        inventory(url, access, session, remote=False)
        isolated = api(url, access)
        assert isolated == {"status": "locked", "expires_in_seconds": None, "records": [], "targets": []}
        change(url, access, None, "add", kind="api_secret", label="Denied", secret=token_one, status=423)
        change(url, access, session, "initialize", passphrase=password, status=409)
        change(url, access, session, "add", kind="ssh_private_key", label="Bad key", secret="unsupported", status=400)
        change(url, access, session, "add", kind="api_secret", label="Oversize", secret="x" * (17 * 1024), status=400)
        api(url, access, body={"op": "lock", "unrecognized": token_one}, session=session, status=422)

        added = change(url, access, session, "add", kind="api_secret", label="Fixture API", secret=token_one)
        original = added["records"][0]
        assert original["kind"] == "api_secret" and original["fingerprint"] is None
        change(url, access, session, "bind_ssh", machine="fixture-remote", **fields(original), status=400)
        second = change(url, access, session, "rotate", **fields(original), secret=token_two)["records"][0]
        assert second["id"] == original["id"] and second["revision"] != original["revision"]
        change(url, access, session, "delete", **fields(original), status=409)

        value = change(url, access, session, "add", kind="ssh_private_key", label="Fixture SSH", secret=private)
        ssh = next(row for row in value["records"] if row["kind"] == "ssh_private_key")
        assert ssh["fingerprint"].startswith("SHA256:")
        change(url, access, session, "bind_ssh", machine="fixture-local", **fields(ssh), status=404)
        change(url, access, session, "bind_ssh", machine="fixture-remote", **fields(ssh))
        change(url, access, session, "bind_ssh", machine="fixture-remote", **fields(ssh), status=409)
        change(url, access, session, "delete", **fields(ssh), status=409)
        resource = inventory(url, access, session, remote=True)[1]["resources"][0]
        assert resource["id"] == "synthetic-home"
        inventory(url, access, None, remote=False)
        storage_path = "storage/fixture-remote"
        healthy = api(url, access, storage_path, {}, session=session)
        assert healthy["reachable"] and healthy["checked_at"] is not None and healthy["volumes"]
        api(url, access, storage_path, {}, status=423)
        api(url, access, "act", intent(resource["revision"]), status=423)
        api(url, access, "skillstore-install/fixture-remote/preview", status=423)
        assert storage_report(url, access) == healthy and api(url, access, "history") == []
        encrypted_readback([password, token_one, token_two, private, session])
        assert not list(ROOT.glob(".vault-ssh-*")), "private socket directory survived request"
        print("PASS isolated auth, exact pinned restricted SSH, sealed containers, private permissions and no plaintext readback", flush=True)

        invalid = change(url, access, session, "rotate", **fields(ssh), secret=unapproved)
        bad = next(row for row in invalid["records"] if row["id"] == ssh["id"])
        inventory(url, access, session, remote=False)
        auth_failure = api(url, access, storage_path, {}, session=session)
        assert not auth_failure["reachable"] and auth_failure["checked_at"] != healthy["checked_at"]
        assert storage_report(url, access) == auth_failure
        good = change(url, access, session, "rotate", **fields(bad), secret=rotated)
        next_key = next(row for row in good["records"] if row["id"] == ssh["id"])
        assert next_key["fingerprint"] not in (ssh["fingerprint"], bad["fingerprint"])
        inventory(url, access, session, remote=True)
        spare = change(url, access, session, "add", kind="ssh_private_key", label="Fixture spare", secret=private)
        other = next(row for row in spare["records"] if row["label"] == "Fixture spare")
        replace_ciphertext(url, access, session, next_key["id"], other["id"])
        change(url, access, session, "delete", **fields(other))
        print("PASS cross-reference substitution and modified encrypted payload refused by the real SSH adapter", flush=True)

        healthy_again = api(url, access, storage_path, {}, session=session)
        assert healthy_again["reachable"]
        (ROOT / "hold-peer").touch()
        with ThreadPoolExecutor(max_workers=1) as worker:
            pending = worker.submit(api, url, access, storage_path, {}, session=session, status=423)
            stop = time.monotonic() + 5
            while not (ROOT / "peer-started").exists() and time.monotonic() < stop:
                time.sleep(0.02)
            assert (ROOT / "peer-started").exists(), "actual remote connection did not reach helper"
            binding = good["targets"][0]
            since = time.monotonic()
            unbound = change(url, access, session, "unbind_ssh", machine="fixture-remote", revision=binding["revision"])
            assert unbound["targets"][0]["credential_id"] is None
            pending.result(timeout=2)
            assert time.monotonic() - since < 2, "in-flight SSH did not terminate on revocation"
        (ROOT / "hold-peer").unlink()
        (ROOT / "peer-started").unlink()
        assert not list(ROOT.glob(".vault-ssh-*"))
        assert storage_report(url, access) == healthy_again
        api(url, access, storage_path, {}, session=session, status=403)
        api(url, access, "act", intent(resource["revision"]), session=session, status=403)
        assert storage_report(url, access) == healthy_again and api(url, access, "history") == []
        inventory(url, access, session, remote=False)
        binding = change(url, access, session, "bind_ssh", machine="fixture-remote", **fields(next_key))["targets"][0]
        inventory(url, access, session, remote=True)

        (ROOT / "hold-peer").touch()
        dispatched = intent(resource["revision"])
        with ThreadPoolExecutor(max_workers=1) as worker:
            action = worker.submit(api, url, access, "act", dispatched, session=session)
            stop = time.monotonic() + 5
            while not (ROOT / "peer-started").exists() and time.monotonic() < stop:
                time.sleep(0.02)
            assert (ROOT / "peer-started").exists(), "the real action did not reach its restricted peer"
            change(url, access, session, "unbind_ssh", machine="fixture-remote", revision=binding["revision"])
            assert action.result(timeout=2) == {"ticket": dispatched["ticket"], "outcome": "unknown"}
        (ROOT / "hold-peer").unlink()
        history = api(url, access, "history")
        assert len(history) == 1 and history[0]["ticket"] == dispatched["ticket"] and history[0]["outcome"] == "unknown"
        change(url, access, session, "bind_ssh", machine="fixture-remote", **fields(next_key))
        print("PASS Vault refusals preserve Storage and Activity, real SSH loss records a failed probe, and post-dispatch cancellation records uncertainty", flush=True)
        change(url, access, session, "unlock", passphrase=secrets.token_urlsafe(32), status=422)
        assert api(url, access, session=session)["status"] == "unlocked"
        replacement = change(url, access, None, "unlock", passphrase=password)["session"]
        assert replacement != session
        inventory(url, access, session, remote=False)
        inventory(url, access, replacement, remote=True)
        change(url, access, session, "lock", status=423)
        assert change(url, access, replacement, "lock")["status"] == "locked"
        inventory(url, access, replacement, remote=False)
        change(url, access, None, "unlock", passphrase=password)
        assert api(url, access, "history") == history
        print("PASS real SSH rotation, no ambient fallback, live revocation, session replacement and explicit lock", flush=True)

    with fixture.manager_server(manager, ROOT) as url:
        assert api(url, access, session=replacement)["status"] == "locked"
        assert api(url, access, session=session)["status"] == "locked"
        inventory(url, access, None, remote=False)
        resumed = change(url, access, None, "unlock", passphrase=password)
        session = resumed["session"]
        inventory(url, access, session, remote=True)
        encrypted_readback([password, token_one, token_two, private, rotated, session])

    fleet = ROOT / "fleet.toml"
    crash_with_live_agent(manager, access, password)
    fleet.write_text(existing)
    with fixture.manager_server(manager, ROOT) as url:
        opened = change(url, access, None, "unlock", passphrase=password)
        stale = opened["targets"][0]
        assert stale["policy_changed"] and stale["host"] is None and stale["credential_id"] == next_key["id"]
        inventory(url, access, None, remote=True)
        change(url, access, opened["session"], "delete", **fields(next_key), status=409)
        after = change(url, access, opened["session"], "unbind_ssh", machine="fixture-remote", revision=stale["revision"])
        assert not after["targets"]
    fleet.write_text(existing + approved_target(port, host_key))
    with fixture.manager_server(manager, ROOT) as url:
        opened = change(url, access, None, "unlock", passphrase=password)
        inventory(url, access, opened["session"], remote=False)
        change(url, access, opened["session"], "bind_ssh", machine="fixture-remote", **fields(next_key))

    swapped = " ".join((ROOT / "client.pub").read_text().split()[:2])
    fleet.write_text(existing + approved_target(port, swapped))
    with fixture.manager_server(manager, ROOT) as url:
        opened = change(url, access, None, "unlock", passphrase=password)
        session = opened["session"]
        stale = opened["targets"][0]
        assert stale["policy_changed"]
        inventory(url, access, session, remote=False)
        change(url, access, session, "unbind_ssh", machine="fixture-remote", revision=stale["revision"])
        reapproved = change(url, access, session, "bind_ssh", machine="fixture-remote", **fields(next_key))
        inventory(url, access, session, remote=False)
        change(url, access, session, "unbind_ssh", machine="fixture-remote", revision=reapproved["targets"][0]["revision"])
        change(url, access, session, "delete", **fields(next_key))
        empty = change(url, access, session, "delete", **fields(second))
        assert not empty["records"] and empty["targets"][0]["credential_id"] is None
        change(url, access, session, "lock")
        assert api(url, access, "history") == history
    db = ROOT / "vault.db"
    db.chmod(0o644)
    try:
        with fixture.manager_server(manager, ROOT) as url:
            api(url, access, status=500)
            inventory(url, access, None, remote=False)
    finally:
        db.chmod(0o600)
    print("PASS restart locked, fresh session restores the same grant, changed target invalidated, bad pin refused, credentials deleted", flush=True)


def exercise_spawn_refusal(manager, access):
    executable = os.environ.get("VAULT_FAULT_EXECUTABLE", "ssh")
    assert executable in ("ssh", "ssh-agent", "ssh-add")
    assert not os.access(f"/usr/bin/{executable}", os.X_OK), "mount a non-executable file inside the fixture"
    with fixture.manager_server(manager, ROOT) as url:
        session = change(url, access, None, "initialize", passphrase=secrets.token_urlsafe(32))["session"]
        records = change(url, access, session, "add", kind="ssh_private_key", label="Fixture SSH",
                         secret=(ROOT / "client").read_text())["records"]
        change(url, access, session, "bind_ssh", machine="fixture-remote", **fields(records[0]))
        before = storage_report(url, access)
        assert before["checked_at"] is None and api(url, access, "history") == []
        (ROOT / "hold-peer").touch()
        api(url, access, "storage/fixture-remote", {}, session=session, status=503)
        api(url, access, "act", intent(), session=session, status=503)
        api(url, access, "skillstore-install/fixture-remote/preview", session=session, status=503)
        assert storage_report(url, access) == before and api(url, access, "history") == []
        assert not (ROOT / "peer-started").exists(), "undispatched request reached the restricted peer"
        assert not list(ROOT.glob(".vault-ssh-*")), "the private agent directory survived local launch failure"
    print(f"PASS {executable} spawn refusal returns 503 without dispatch, Storage change, Activity receipt or remaining agent socket", flush=True)


def main():
    mode = sys.argv[1] if len(sys.argv) > 1 else "api"
    manager, port, access, existing, host_key = setup()
    with fixture.ssh_server(fixture.tool("sshd"), ROOT, port):
        if mode in ("browser", "lean-browser", "baseline"):
            if mode != "browser":
                (ROOT / "fleet.toml").write_text(existing)
            with fixture.manager_server(manager, ROOT) as url:
                node = os.environ["VAULT_NODE"]
                args = [node, "/tools/baseline.cjs", url, ROOT / "key"] if mode == "baseline" else [
                    node, Path(__file__).with_suffix(".cjs"), url, ROOT / "key", ROOT / "client", ROOT / "client-next", "fixture-remote",
                ]
                child = subprocess.run(args, timeout=140)
                assert child.returncode == 0, "browser suite failed"
        elif mode == "lean":
            (ROOT / "fleet.toml").write_text(existing)
            with fixture.manager_server(manager, ROOT) as url:
                assert api(url, access)["status"] == "disabled"
                change(url, access, None, "initialize", passphrase=secrets.token_urlsafe(32), status=503)
                inventory(url, access, None, remote=True)
                assert not (ROOT / "vault.db").exists()
            (ROOT / "fleet.toml").write_text(existing + approved_target(port, host_key))
            with fixture.manager_server(manager, ROOT) as url:
                inventory(url, access, None, remote=False)
                api(url, access, "storage/fixture-remote", {}, status=503)
                api(url, access, "act", intent(), status=503)
                api(url, access, "skillstore-install/fixture-remote/preview", status=503)
                assert api(url, access, "history") == []
                assert storage_report(url, access)["checked_at"] is None
                assert not (ROOT / "vault.db").exists()
            print("PASS lean build preserves ordinary transport and refuses vault-elected transport without fallback", flush=True)
        elif mode == "spawn-fault":
            exercise_spawn_refusal(manager, access)
        else:
            exercise(manager, access, port, existing, host_key)
    fixture.verify_workers_stopped()
    print("PASS all private Manager and SSH listeners, agents and worker processes stopped", flush=True)


if __name__ == "__main__":
    main()
