#!/bin/bash
# Install the opt-in runtime separately from model snapshots and Nova.app.
set -eu
if [[ $(uname -s) != Darwin || $(uname -m) != arm64 ]]; then
    echo "Apple silicon macOS required" >&2
    exit 1
fi
command -v uv >/dev/null || { echo "Install uv first" >&2; exit 1; }
base="$HOME/.nova/inference"
mkdir -p "$base"
for env in dexter venv; do
    if [[ ! -x "$base/$env/bin/python" ]]; then
        uv venv --python 3.13 "$base/$env"
    fi
done
upstream="https://codeload.github.com/Steelman-Labs/dexter/tar.gz/959f53a545d23359ad28ee374ba9b7fcd1718692"
uv pip install --python "$base/dexter/bin/python" \
    "dexter-interfaces @ $upstream#subdirectory=interfaces" \
    "dexter-server @ $upstream#subdirectory=server" \
    torch==2.10.0 torchvision==0.25.0 mlx==0.32.5
uv pip install --python "$base/venv/bin/python" \
    torch==2.10.0 torchvision==0.25.0 transformers==5.17.0 numpy==2.2.6 \
    pillow==12.1.1 accelerate==1.16.0 mlx-vlm==0.8.5 mlx==0.32.5
