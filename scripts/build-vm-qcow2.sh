#!/usr/bin/bash
set -euo pipefail

REPO_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
IMAGE="${1:-ghcr.io/crashbit666/fedora-iot-rpi4:latest}"
OUT_DIR="${2:-$HOME/vm-tpv-test/output}"
CONFIG_FILE="$REPO_DIR/scripts/vm-config.toml"

mkdir -p "$OUT_DIR"

echo "==> Descarregant imatge ARM64: $IMAGE"
sudo podman pull --arch=arm64 "$IMAGE"

echo "==> Generant disc qcow2 per a virt-manager (ARM64) a $OUT_DIR"
sudo podman run --rm -it --privileged --pull=newer \
    --security-opt label=type:unconfined_t \
    -v "$OUT_DIR:/output" \
    -v /var/lib/containers/storage:/var/lib/containers/storage \
    -v "$CONFIG_FILE:/config.toml:ro" \
    quay.io/centos-bootc/bootc-image-builder:latest \
    --type qcow2 \
    --rootfs ext4 \
    --target-arch arm64 \
    --config /config.toml \
    "$IMAGE"

echo ""
echo "Fet! Disc generat a: $OUT_DIR/qcow2/disk.qcow2"
echo "Obre'l a virt-manager (aarch64, màquina virt, firmware UEFI AAVMF, vídeo Virtio)."
