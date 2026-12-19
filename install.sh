#!/usr/bin/env bash
# First installation only. Keep the call at EOF so incomplete downloads cannot start setup.
install_manager() (
    set -euo pipefail
    umask 077
    unset CDPATH
    fail() { printf 'install.sh: %s\n' "$*" >&2; exit 1; }
    usage() {
        cat <<'HELP'
Usage: bash install.sh [--port PORT] [--binary /absolute/path/to/soulsteads-agent-manager]

Build this checkout with Cargo or copy an explicitly selected Manager binary.
Create private state in ~/.soulsteads-agent-manager and start a per-user service
on Linux (systemd) or macOS (LaunchAgent). Listens on 127.0.0.1:7810 by default.
No sudo, agent discovery, remote registration or service control grants.
Existing installations are never overwritten. See docs/service.md for maintenance.
HELP
    }
    name=soulsteads-agent-manager
    port=7810
    binary=''
    while (( $# )); do
        case $1 in
            -h|--help) usage; exit 0 ;;
            --port) port=${2:?missing port}; shift 2 ;;
            --binary) binary=${2:?missing binary path}; shift 2 ;;
            *) fail "Unknown argument: $1" ;;
        esac
    done
    (( EUID != 0 )) || fail 'Run as your normal user, not with sudo.'
    if [[ ! $port =~ ^[1-9][0-9]{0,4}$ ]] || (( port < 1024 || port > 65535 )); then
        fail 'Use a port from 1024 to 65535.'
    fi
    # These paths are also literals in TOML, systemd or XML. Never expand arbitrary syntax.
    [[ ${HOME:-} =~ ^/[a-zA-Z0-9_./-]+$ && -O $HOME && $(cd "$HOME" && pwd -P) == "$HOME" ]] ||
        fail 'Use an owned, physical HOME path with simple directory names.'
    state=$HOME/.$name
    exe=$state/bin/$name
    [[ ! -e $state && ! -L $state ]] || fail "Refusing to replace $state; see docs/service.md."
    for tool in openssl curl; do command -v "$tool" >/dev/null || fail "Install $tool first."; done
    platform=$(uname -s)
    case $platform in
        Linux)
            unit=$name.service
            dir=${XDG_CONFIG_HOME:-$HOME/.config}/systemd/user
            [[ $dir = /* ]] || fail 'Use an absolute XDG_CONFIG_HOME.'
            file=$dir/$unit
            load=$(systemctl --user show -p LoadState --value "$unit") || fail 'A running systemd user session is required.'
            [[ $load == not-found ]] || fail "Existing unit: $unit"
            unit_paths=$(systemctl --user show -p UnitPath --value && printf '|') ||
                fail 'Could not read UnitPath from the running systemd user manager.'
            # Keep the line ending until validated; do not interpret shell-quoted paths.
            unit_paths=${unit_paths%$'\n|'}
            unit_path_list='^/[a-zA-Z0-9_./-]*( /[a-zA-Z0-9_./-]*)*$'
            [[ $unit_paths =~ $unit_path_list ]] || fail 'Missing or ambiguous systemd user UnitPath.'
            [[ $dir != *' '* && " $unit_paths " == *" $dir "* ]] ||
                fail "$dir is not in the running systemd user manager's UnitPath; align XDG_CONFIG_HOME with that session."
            ;;
        Darwin)
            label=com.soulsteads.agent-manager
            domain=gui/$UID
            dir=$HOME/Library/LaunchAgents
            file=$dir/$label.plist
            launchctl print "$domain" >/dev/null || fail 'Run from a logged-in macOS desktop session.'
            if launchctl print "$domain/$label" >/dev/null 2>&1; then fail "Existing job: $label"; fi
            ;;
        *) fail 'Supported platforms: Linux with systemd and macOS with launchd.' ;;
    esac
    [[ ! -e $file && ! -L $file ]] || fail "Refusing to replace $file"
    if ( : >/dev/tcp/127.0.0.1/"$port" ) 2>/dev/null; then fail "Port $port is in use; choose --port PORT."; fi

    if [[ -z $binary ]]; then
        command -v cargo >/dev/null || fail 'Install stable Rust or use --binary.'
        source_dir=$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd -P)
        [[ -f $source_dir/Cargo.lock ]] || fail 'Run install.sh from a complete checkout.'
        build=$(mktemp -d "${TMPDIR:-/tmp}/manager-build.XXXXXXXX")
        trap 'rm -rf -- "$build"' EXIT
        (cd "$source_dir" && cargo build --release --locked --target-dir "$build" --bin "$name")
        binary=$build/release/$name
    fi
    [[ $binary = /* && -f $binary && -x $binary ]] || fail 'Choose an absolute executable path.'
    [[ $("$binary" --version) == "$name "* ]] || fail 'Expected an Agent Manager binary.'

    mkdir -m 700 "$state"
    trap 'printf "Setup incomplete. Inspect %s and %s before retrying. See docs/service.md.\n" "$state" "$file" >&2' ERR
    mkdir "$state/bin"
    install -m 700 "$binary" "$exe"
    openssl rand -hex 32 > "$state/key"
    printf '[[machine]]\nid = "local"\nlocal = "%s/node.toml"\n' "$state" > "$state/fleet.toml"
    printf 'id = "local"\n[[resource]]\nid = "console"\nkind = "manager"\nport = %s\n' "$port" > "$state/node.toml"
    printf '%s\n' '{"op":"inventory","node":"local"}' | "$exe" node "$state/node.toml" >/dev/null
    mkdir -p "$dir"
    # Exclusive creation: even a concurrent first install must not replace a unit.
    set -C
    if [[ $platform == Linux ]]; then
        cat > "$file" <<UNIT
[Unit]
Description=Soulsteads Agent Manager

[Service]
Type=exec
ExecStart=$exe serve $state --port $port
UMask=0077
Restart=on-failure
RestartSec=3

[Install]
WantedBy=default.target
UNIT
        systemctl --user daemon-reload
        fragment=$(systemctl --user show -p FragmentPath --value "$unit") || fail "Could not read FragmentPath for $unit; not starting."
        [[ $fragment == "$file" ]] || fail 'Unit path mismatch; not starting.'
        # A missing unit can still have drop-ins that change the new definition.
        if ! drop_ins=$(systemctl --user show --all -p DropInPaths "$unit") || [[ $drop_ins != 'DropInPaths=' ]]; then
            fail "DropInPaths for $unit was not verified empty; not starting. Inspect with 'systemctl --user cat $unit' and check $file and $state before retrying; see docs/service.md."
        fi
        systemctl --user enable --now "$unit"
        systemctl --user is-enabled --quiet "$unit"
        job_pid() { systemctl --user show -p MainPID --value "$unit"; }
    else
        cat > "$file" <<PLIST
<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0"><dict>
  <key>Label</key><string>$label</string>
  <key>ProgramArguments</key><array>
    <string>$exe</string><string>serve</string><string>$state</string>
    <string>--port</string><string>$port</string>
  </array>
  <key>RunAtLoad</key><true/>
  <key>Umask</key><integer>63</integer>
  <key>KeepAlive</key><dict><key>SuccessfulExit</key><false/></dict>
</dict></plist>
PLIST
        launchctl bootstrap "$domain" "$file"
        # With pipefail, a failed launchctl query stays failed even if awk finds a PID.
        job_pid() { launchctl print "$domain/$label" | awk '$1 == "pid" && $2 == "=" {print $3}'; }
    fi
    set +C
    url=http://127.0.0.1:$port
    status_is() {
        local actual
        actual=$(curl -q --noproxy '*' -s --max-time 2 -o /dev/null -w '%{http_code}' "$url$1") &&
            [[ $actual == "$2" ]]
    }
    for ((i=0; i<15; i++)); do
        if pid=$(job_pid) && [[ $pid =~ ^[1-9][0-9]*$ ]] &&
            status_is / 200 && status_is /api/fleet 401; then
            sleep 4
            if final_pid=$(job_pid) && [[ $final_pid == "$pid" ]] &&
                status_is / 200 && status_is /api/fleet 401; then
                printf 'Open %s/\nSign in with the key stored in %s/key. Keep it private.\n' "$url" "$state"
                printf 'Installed %s\nService: %s\n' "$exe" "$file"
                exit 0
            fi
        fi
        sleep 1
    done
    fail "Service not verified. Inspect $file and $state before retrying; see docs/service.md."
)
install_manager "$@"
