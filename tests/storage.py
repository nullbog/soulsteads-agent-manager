#!/usr/bin/env python3
"""Storage acceptance with real statvfs, OpenSSH and optional browser.

Run inside a private Linux namespace with writable synthetic mounts /volumes/data
and /volumes/remote, another mount /volumes/replacement, and a bind alias
/volumes/alias of data. The ordinary restricted SSH fixture supplies a forced
helper with a separate legacy executable selected by a fixture marker.
"""
from concurrent.futures import ThreadPoolExecutor
import json
import os
from pathlib import Path
import shlex
import socket
import subprocess
import sys
import tempfile
import time

import ssh_fleet as fixture

ROOT = Path("/mnt/fixture")
DATA = Path("/volumes/data")
REMOTE = Path("/volumes/remote")


def counters(path):
    s = os.statvfs(path)
    return {
        "total": s.f_blocks * s.f_frsize,
        "used": (s.f_blocks - s.f_bfree) * s.f_frsize,
        "available": s.f_bavail * s.f_frsize,
        "reserved": (s.f_bfree - s.f_bavail) * s.f_frsize,
    }


def validate_reading(sample, path):
    assert {name: int(sample[name]) for name in counters(path)} == counters(path)


def append(path, text):
    with path.open("a") as file:
        file.write("\n" + text)


def select(report, name):
    return next(volume for volume in report["volumes"] if volume["id"] == name)


def check(url, token, node):
    report = fixture.api(url, token, "storage/" + node, {})
    assert report["id"] == node
    assert not any(marker in json.dumps(report) for marker in ("/volumes/", "definition", "identity"))
    return report


def grow(path, amount):
    with path.open("xb") as output:
        block = b"X" * (1024 * 1024)
        for _ in range(amount):
            output.write(block)
        output.flush()
        os.fsync(output.fileno())


def exercise():
    assert [name for _, name in socket.if_nameindex()] == ["lo"]
    manager = fixture.binary("MANAGER_BIN")
    old = fixture.binary("OLD_MANAGER_BIN")
    cli = fixture.binary("SOULSTEADS_BIN")
    port, key, correct, wrong = fixture.configure(ROOT, manager, cli, old)
    local_policy = ROOT / "local.toml"
    remote_policy = ROOT / "remote.toml"
    prior_remote = remote_policy.read_bytes()
    append(local_policy, '''[[storage]]
id = "data"
label = "Agent workspaces"
path = "/volumes/data"

[[storage]]
id = "data-alias"
label = "Workspace alias"
path = "/volumes/alias"

[[storage]]
id = "root"
label = "System disk"
path = "/"

[[storage]]
id = "archive"
label = "Archive mount"
path = "/volumes/vanished"
''')
    append(remote_policy, '''[[storage]]
id = "application"
label = "Application data"
path = "/volumes/remote"
''')
    current_remote = remote_policy.read_bytes()
    reserve_case = os.environ.get("STORAGE_RESERVE_CASE") == "1"
    if reserve_case:
        append(local_policy, '''[[storage]]
id = "reserved"
label = "Reserve fixture"
path = "/volumes/reserve"
''')
    fleet_path = ROOT / "fleet.toml"
    fleet_path.write_text(fleet_path.read_text().replace("id = 'fixture-local'", "id = 'fixture-local'\ngroup = 'workstations'")
        .replace("id = 'fixture-remote'", "id = 'fixture-remote'\ngroup = 'servers'"))
    helper = ROOT / "test-helper"
    switched_mount = ROOT / "replacement"
    quote = shlex.quote
    target = shlex.join([str(manager), "node", str(remote_policy)])
    delay_probe = ROOT / "delay-storage"
    delayed = ROOT / "inside-storage"
    script = helper.read_text().replace(
        "#!/bin/sh\n",
        f"""#!/bin/sh
if [ -f {quote(str(delay_probe))} ]; then
    request=$(/bin/cat)
    case "$request" in
        *'"op":"storage"'*)
            : > {quote(str(delayed))}
            /bin/sleep 11 ;;
    esac
    printf '%s' "$request" | {target}
    exit $?
fi
""",
    )
    helper.write_text(script.replace(
        f"exec {target}\n",
        f'if [ -f {quote(str(switched_mount))} ]; then\n'
        f'    exec /usr/bin/bwrap --unshare-user --die-with-parent --ro-bind / / '
        f'--bind /volumes/replacement /volumes/remote --dev /dev --proc /proc -- {target}\n'
        f'fi\nexec {target}\n',
    ))
    grow(DATA / "workspaces", 4)
    grow(REMOTE / "application-log", 23)
    assert counters(DATA)["total"] != counters(REMOTE)["total"]
    with fixture.ssh_server(fixture.tool("sshd"), ROOT, port):
        correct()
        with fixture.manager_server(manager, ROOT) as url:
            fixture.api(url, "invalid", "storage", status=401)
            fixture.api(url, key, "storage/absent", {}, status=404)
            fixture.api(url, key, "storage/fixture-local", {"path": "/"}, status=422)
            cache = fixture.api(url, key, "storage")
            assert [row["id"] for row in cache] == ["fixture-local", "fixture-remote"]
            assert all(row["checked_at"] is None and not row["volumes"] for row in cache)
            if os.environ.get("STORAGE_FIRST_VISIT") == "1":
                browser_run(url)
                rows = fixture.api(url, key, "storage")
                assert all(row["reachable"] and row["checked_at"] for row in rows)
                assert len(fixture.api(url, key, "storage/fixture-local/data/history")) == 1
                assert len(fixture.api(url, key, "storage/fixture-remote/application/history")) == 1
                assert fixture.api(url, key, "history") == []
                return
            local = check(url, key, "fixture-local")
            remote = check(url, key, "fixture-remote")
            assert local["reachable"] and remote["reachable"]
            validate_reading(select(local, "root")["sample"], Path("/"))
            validate_reading(select(local, "data")["sample"], DATA)
            validate_reading(select(remote, "application")["sample"], REMOTE)
            if reserve_case:
                reading = select(local, "reserved")["sample"]
                expected = counters(Path("/volumes/reserve"))
                assert int(reading["total"]) == expected["total"]
                assert int(reading["reserved"]) == expected["reserved"] > 0
                assert sum(int(reading[key]) for key in ("used", "available", "reserved")) == int(reading["total"])
                print("PASS installed helper projected a real nonzero reservation on an isolated fixture mount")
            assert select(local, "data-alias")["alias_of"] == "data"
            assert select(local, "data-alias")["sample"] is None
            assert not select(local, "archive")["current"]
            assert select(local, "archive")["sample"] is None
            assert select(local, "data")["sample"]["series"] == 1
            assert not select(local, "data")["sample"]["connected"]

            grow(DATA / "growth", 2)
            newer = select(check(url, key, "fixture-local"), "data")["sample"]
            assert int(newer["used"]) - int(select(local, "data")["sample"]["used"]) == 2 * 1024 * 1024
            validate_reading(newer, DATA)
            assert newer["connected"]
            assert newer["at"] >= select(local, "data")["sample"]["at"]
            assert len(fixture.api(url, key, "storage/fixture-local/data/history")) == 2

            if os.environ.get("STORAGE_TIMEOUT_CASE") == "1":
                delay_probe.touch()
                begun = time.monotonic()
                with ThreadPoolExecutor(max_workers=1) as worker:
                    ongoing = worker.submit(check, url, key, "fixture-remote")
                    try:
                        while not delayed.exists() and time.monotonic() - begun < 5:
                            time.sleep(0.02)
                        assert delayed.exists(), "storage child did not reach the delayed helper"
                        fixture.api(url, key, "storage/fixture-remote", {}, status=429)
                        fixture.fleet(url, key, remote_online=True)
                        blocked = ongoing.result(timeout=12)
                        assert not blocked["reachable"]
                        assert select(blocked, "application")["sample"] == select(remote, "application")["sample"]
                        assert 8 <= time.monotonic() - begun < 14
                    finally:
                        delay_probe.unlink()
                print("PASS delayed SSH storage becomes unavailable within its budget; duplicate rejected and ordinary inventory stayed online")

            wrong()
            down = check(url, key, "fixture-remote")
            retained = select(down, "application")
            assert not down["reachable"] and not retained["current"]
            assert retained["sample"] == select(remote, "application")["sample"]
            assert fixture.api(url, key, "storage/fixture-remote/application/history") == [retained["sample"]]
            check(url, key, "fixture-local")
            fixture.fleet(url, key, remote_online=False)
            correct()

            switched_mount.touch()
            replacement = select(check(url, key, "fixture-remote"), "application")
            assert replacement["current"] and replacement["series_changed"]
            assert replacement["sample"]["series"] == 2 and not replacement["sample"]["connected"]
            validate_reading(replacement["sample"], Path("/volumes/replacement"))
            points = fixture.api(url, key, "storage/fixture-remote/application/history")
            assert [sample["series"] for sample in points] == [1, 2]
            switched_mount.unlink()
            restored = select(check(url, key, "fixture-remote"), "application")
            assert restored["sample"]["series"] == 3
            validate_reading(restored["sample"], REMOTE)

            # A forced helper that predates this operation still serves Inventory if
            # its owner removes the unsupported enrollment before the downgrade.
            legacy = ROOT / "legacy"
            legacy.touch()
            remote_policy.write_bytes(prior_remote)
            unsupported = check(url, key, "fixture-remote")
            assert not unsupported["reachable"] and not select(unsupported, "application")["current"]
            fixture.fleet(url, key, remote_online=True)
            remote_policy.write_bytes(current_remote)
            fixture.fleet(url, key, remote_online=False)
            legacy.unlink()
            fixture.fleet(url, key, remote_online=True)
            assert fixture.api(url, key, "history") == []

        # Durable observations remain distinct from Activity and reconstruct after restart.
        with fixture.manager_server(manager, ROOT) as url:
            rows = fixture.api(url, key, "storage")
            remote = next(item for item in rows if item["id"] == "fixture-remote")
            assert not remote["reachable"] and select(remote, "application")["sample"] == restored["sample"]
            assert len(fixture.api(url, key, "storage/fixture-local/data/history")) == 3
            check(url, key, "fixture-remote")
            if os.environ.get("STORAGE_NODE"):
                grow(DATA / "additional-work", 1)
                check(url, key, "fixture-local")
                browser_run(url)
            assert fixture.api(url, key, "history") == []

        # A successful empty enrollment removes previous active volumes.
        remote_policy.write_bytes(prior_remote)
        with fixture.manager_server(manager, ROOT) as url:
            remote = check(url, key, "fixture-remote")
            assert remote["reachable"] and not remote["volumes"]
            fixture.api(url, key, "storage/fixture-remote/application/history", status=404)
            assert fixture.api(url, key, "history") == []
    fixture.verify_workers_stopped()
    print("PASS real local and restricted SSH storage, independent statvfs byte parity, alias, growth, mount replacement, offline, legacy, and restart")


def browser_run(url):
    env = {**os.environ, "TMPDIR": str(ROOT / "tmp")}
    subprocess.run([os.environ["STORAGE_NODE"], Path(__file__).with_suffix(".cjs"), ROOT, url],
                   check=True, timeout=100, env=env)


def isolated():
    with tempfile.TemporaryDirectory(prefix="manager-disk-ssh-") as directory:
        root = Path(directory)
        for name in ("home", "tmp", "config", "cache", "data", "state"):
            (root / name).mkdir(mode=0o700)
        (root / "passwd").write_text(f"{fixture.USER}::{os.getuid()}:{os.getgid()}::/mnt/fixture/home:/bin/sh\n")
        (root / "group").write_text(f"{fixture.USER}:x:{os.getgid()}:\n")
        args = [fixture.tool("bwrap"), "--unshare-net", "--unshare-pid", "--die-with-parent",
                "--new-session", "--ro-bind", "/", "/", "--tmpfs", "/mnt", "--bind", root, ROOT,
                "--proc", "/proc", "--dev", "/dev", "--tmpfs", "/etc/ssh", "--tmpfs", "/run",
                "--dir", "/run/sshd", "--ro-bind", root / "passwd", "/etc/passwd",
                "--ro-bind", root / "group", "/etc/group", "--chdir", ROOT, "--clearenv"]
        for mount in (DATA, REMOTE):
            args.extend(["--bind", mount, mount])
        args.extend(["--ro-bind", DATA, "/volumes/alias"])
        if output := os.environ.get("STORAGE_OUTPUT"):
            args.extend(["--bind", output, output])
        env = {
            "HOME": ROOT / "home", "TMPDIR": ROOT / "tmp", "XDG_RUNTIME_DIR": ROOT / "tmp",
            "DBUS_SESSION_BUS_ADDRESS": "unix:path=/mnt/fixture/no-bus",
            "DBUS_SYSTEM_BUS_ADDRESS": "unix:path=/mnt/fixture/no-system-bus",
            "PATH": fixture.SYSTEM_PATH, "GIT_CONFIG_NOSYSTEM": "1", "LC_ALL": "C.UTF-8",
        }
        for name in ("MANAGER_BIN", "OLD_MANAGER_BIN", "SOULSTEADS_BIN", "STORAGE_NODE",
                     "STORAGE_BROWSER", "CHROMIUM", "NODE_PATH", "PLAYWRIGHT_BROWSERS_PATH", "STORAGE_OUTPUT",
                     "STORAGE_TIMEOUT_CASE", "STORAGE_RESERVE_CASE", "STORAGE_FIRST_VISIT"):
            if name in os.environ:
                env[name] = os.environ[name]
        for k, v in env.items():
            args.extend(["--setenv", k, str(v)])
        subprocess.run([*args, sys.executable, "-B", Path(__file__).resolve(), "--inside"],
                       check=True, timeout=145)


if __name__ == "__main__":
    os.umask(0o077)
    if sys.argv[1:] == ["--inside"]:
        exercise()
    else:
        isolated()
