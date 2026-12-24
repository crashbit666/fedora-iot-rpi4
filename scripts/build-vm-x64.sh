#!/usr/bin/bash
set -euo pipefail

REPO_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
IMAGE="localhost/tpv-x64:latest"
OUT_DIR="${1:-$HOME/vm-tpv-x64/output}"
CONFIG_FILE="$REPO_DIR/scripts/vm-config.toml"

mkdir -p "$OUT_DIR"

echo "==> Construint imatge bootc x86_64 localment: $IMAGE"
sudo podman build -f "$REPO_DIR/Containerfile" -t "$IMAGE" "$REPO_DIR"

echo "==> Generant disc qcow2 x86_64 a $OUT_DIR"
sudo podman run --rm -it --privileged --pull=newer \
    --security-opt label=type:unconfined_t \
    -v "$OUT_DIR:/output" \
    -v /var/lib/containers/storage:/var/lib/containers/storage \
    -v "$CONFIG_FILE:/config.toml:ro" \
    quay.io/centos-bootc/bootc-image-builder:latest \
    --type qcow2 \
    --rootfs ext4 \
    --config /config.toml \
    "$IMAGE"

echo ""
echo "Fet! Disc x86_64 generat a: $OUT_DIR/qcow2/disk.qcow2"
echo "Executa ara: ./scripts/create-vm-x64.sh"
