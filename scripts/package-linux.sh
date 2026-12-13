#!/usr/bin/env bash
set -euo pipefail

script_dir=$(cd -- "$(dirname -- "${BASH_SOURCE[0]}")" && pwd)
app_id=io.github.AdityaKrishnamurthy.AgentLedger

if [[ -f "$script_dir/agent-ledger" && -f "$script_dir/$app_id.desktop" ]]; then
    if (( $# != 0 )); then
        echo 'Usage: ./install.sh' >&2
        exit 2
    fi
    bin_dir="$HOME/.local/bin"
    data_dir=${XDG_DATA_HOME:-"$HOME/.local/share"}
    if [[ $data_dir != /* ]]; then
        data_dir="$HOME/.local/share"
    fi

    install -Dm755 "$script_dir/agent-ledger" "$bin_dir/agent-ledger"
    install -Dm644 "$script_dir/$app_id.png" "$data_dir/icons/hicolor/64x64/apps/$app_id.png"

    # Desktop Entry string escaping runs before Exec argument unquoting.
    exec_path="$bin_dir/agent-ledger"
    exec_path=${exec_path//\\/\\\\\\\\}
    exec_path=${exec_path//\"/\\\\\"}
    exec_path=${exec_path//\$/\\\\\$}
    exec_path=${exec_path//\`/\\\\\`}
    exec_path=${exec_path//%/%%}
    exec_path=${exec_path//$'\n'/\\n}
    exec_path=${exec_path//$'\r'/\\r}
    exec_path=${exec_path//$'\t'/\\t}
    desktop="$data_dir/applications/$app_id.desktop"
    install -d -- "$(dirname -- "$desktop")"
    while IFS= read -r line; do
        if [[ $line == Exec=* ]]; then
            printf 'Exec="%s"\n' "$exec_path"
        else
            printf '%s\n' "$line"
        fi
    done <"$script_dir/$app_id.desktop" >"$desktop"
    printf 'Installed %s and its desktop entry.\n' "$bin_dir/agent-ledger"
    exit
fi

cd -- "$script_dir/.."
if [[ $(uname -s) != Linux ]] || (( $# != 0 )); then
    echo 'Run scripts/package-linux.sh on Linux to build a native tarball.' >&2
    exit 2
fi

build_dir=${CARGO_TARGET_DIR:-target}
cargo build --locked --release --target-dir "$build_dir"

package="agent-ledger-linux-$(uname -m)"
stage=$(mktemp -d)
trap 'rm -rf -- "$stage"' EXIT
mkdir -p -- "$stage/$package" dist
install -m755 "$build_dir/release/agent-ledger" "$stage/$package/agent-ledger"
install -m755 "$script_dir/package-linux.sh" "$stage/$package/install.sh"
install -m644 "$script_dir/linux/$app_id.desktop" "$script_dir/linux/$app_id.png" README.md LICENSE "$stage/$package"
tar -czf "$stage/$package.tar.gz" -C "$stage" "$package"
mv -- "$stage/$package.tar.gz" "dist/$package.tar.gz"
printf 'Created dist/%s.tar.gz\n' "$package"
