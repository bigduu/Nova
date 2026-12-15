#!/bin/bash
# Local developer preview. Use an interactive Bash so session credentials stay
# in one terminal. Only the three child processes receive them.
set +x +a
if [[ $- != *i* ]]; then
    exec /bin/bash --noprofile --rcfile "$0" -i
fi

unset HISTFILE BAMBOO_MINILM_KEY BAMBOO_MINILM_PORT bamboo_pid minilm_key
set +o history
zenith_root=$(cd "$(dirname "${BASH_SOURCE[0]}")/../.." && pwd)
nova_bin=${NOVA_BIN:-"$zenith_root/nova/target/release/nova"}
jiandu_bin=${JIANDU_BIN:-"$zenith_root/jiandu/target/debug/jiandu"}
bamboo_bin=${BAMBOO_BIN:-"$zenith_root/bamboo/target/debug/bamboo"}
model_dir="$HOME/.bamboo/models/minilm-zh-en-v1"
if [[ ! -x "$nova_bin" || ! -x "$bamboo_bin" || ! -x "$jiandu_bin" ||
      ! -f "$model_dir/model.onnx" || ! -f "$model_dir/tokenizer.json" ]]; then
    echo 'Build Bamboo, Nova and Jiandu with local-semantic and install the minilm-zh-en-v1 pack first.' >&2
    exit 1
fi

if ! "$nova_bin" live --help | grep -q -- '--shared'; then
    echo 'Build Nova with shared MiniLM support before starting this session.' >&2
    exit 1
fi

session_home=$(mktemp -d /tmp/bamboo-minilm.XXXXXXXX) || exit 1
cleanup_minilm_preview() {
    if [[ -n "${bamboo_pid:-}" ]] && jobs -p | grep -Fxq -- "$bamboo_pid"; then
        kill "$bamboo_pid" 2>/dev/null || true
        wait "$bamboo_pid" 2>/dev/null || true
    fi
    rm -rf -- "$session_home"
}
readonly session_home
trap cleanup_minilm_preview EXIT
trap 'exit 130' HUP TERM
mkdir -p "$session_home/.bamboo/models" || exit 1
ln -s "$model_dir" "$session_home/.bamboo/models/minilm-zh-en-v1" || exit 1
# The key is never exported globally, written to a file or passed as an argument.
minilm_key=$(/usr/bin/openssl rand -hex 32) || exit 1
minilm_port=$(( 20000 + RANDOM ))
readonly minilm_key minilm_port nova_bin jiandu_bin bamboo_bin
HOME="$session_home" BAMBOO_MINILM_KEY="$minilm_key" RUST_LOG=warn \
    "$bamboo_bin" serve --bind 127.0.0.1 --port "$minilm_port" --workers 2 \
    --data-dir "$session_home/data" </dev/null >"$session_home/server.log" 2>&1 &
bamboo_pid=$!
readonly bamboo_pid
nova() {
    BAMBOO_MINILM_KEY="$minilm_key" BAMBOO_MINILM_PORT="$minilm_port" "$nova_bin" "$@"
}
jiandu() {
    BAMBOO_MINILM_KEY="$minilm_key" BAMBOO_MINILM_PORT="$minilm_port" "$jiandu_bin" "$@"
}
nonce=$(/usr/bin/openssl rand -hex 32) || exit 1
proof=$(printf '%s' "minilm-l12-v2-e8f8c211-zh-en-106185-int8-384-v1$nonce$minilm_key" | /usr/bin/shasum -a 256)
ready=false
for attempt in {1..150}; do
    kill -0 "$bamboo_pid" 2>/dev/null || break
    reply=$(/usr/bin/curl -q -fs --max-time 1 --noproxy '*' -H "x-bamboo-minilm-nonce: $nonce" \
        "http://127.0.0.1:$minilm_port/api/v1/local/minilm")
    if [[ "$reply" == "${proof%% *}" ]]; then ready=true; break; fi
    sleep 0.1
done
if [[ "$ready" != true ]]; then
    echo 'Unable to start the compatible local Bamboo server.' >&2
    exit 1
fi

# Warm with no client-side assets. An older Jiandu that ignores the session
# must not report success by loading a private copy from the user's home.
mkdir "$session_home/client" || exit 1
minilm_demo() {
    printf '%s\n' '{"action":"replace","semantic":true,"sources":[{"id":"train","steps":[{"text":"The train leaves the station at noon."}]}]}' \
        '{"action":"query","query":"火车几点离站？","limit":1,"chars":200}' | HOME="$session_home/client" jiandu passages
}
if ! minilm_demo | grep '"semantic":true' >/dev/null; then
    echo 'The shared MiniLM pack failed verification or Jiandu lacks local-semantic.' >&2
    exit 1
fi
echo "Bamboo MiniLM 已就绪 · 127.0.0.1:$minilm_port"
echo '在此终端运行 nova live --window "窗口名" --match 安排会议，或输入 minilm_demo 试用 Jiandu。'
echo '输入 exit 关闭本次会话及临时 Bamboo 服务。'
PS1='MiniLM % '
