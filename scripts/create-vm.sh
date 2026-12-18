#!/usr/bin/bash
set -euo pipefail

VM_NAME="tpv-calantonia-test"
DISK_PATH="${1:-$HOME/vm-tpv-test/output/qcow2/disk.qcow2}"
LIBVIRT_URI="${LIBVIRT_URI:-qemu:///system}"

if [ ! -f "$DISK_PATH" ]; then
    echo "Error: No s'ha trobat el disc a $DISK_PATH" >&2
    echo "Executa primer: ./scripts/build-vm-qcow2.sh" >&2
    exit 1
fi

XML_FILE="$(mktemp /tmp/tpv-vm-XXXXXX.xml)"
trap 'rm -f "$XML_FILE"' EXIT

cat > "$XML_FILE" <<EOF
<domain type='qemu'>
  <name>${VM_NAME}</name>
  <memory unit='MiB'>8192</memory>
  <vcpu placement='static'>4</vcpu>
  <os firmware='efi'>
    <type arch='aarch64' machine='virt'>hvm</type>
    <boot dev='hd'/>
  </os>
  <features>
    <gic version='3'/>
  </features>
  <cpu mode='custom' match='exact' check='none'>
    <model fallback='forbid'>cortex-a72</model>
  </cpu>
  <clock offset='utc'/>
  <devices>
    <emulator>/usr/bin/qemu-system-aarch64</emulator>
    <disk type='file' device='disk'>
      <driver name='qemu' type='qcow2'/>
      <source file='${DISK_PATH}'/>
      <target dev='vda' bus='virtio'/>
    </disk>
    <controller type='usb' model='qemu-xhci'/>
    <interface type='user'>
      <model type='virtio'/>
    </interface>
    <serial type='pty'/>
    <console type='pty'/>
    <input type='tablet' bus='usb'/>
    <input type='keyboard' bus='usb'/>
    <graphics type='spice' autoport='yes'/>
    <video>
      <model type='virtio' heads='1'/>
    </video>
  </devices>
</domain>
EOF

virsh --connect "$LIBVIRT_URI" define "$XML_FILE"
echo ""
echo "Màquina virtual '${VM_NAME}' creada (4x Cortex-A72, 8 GiB RAM, UEFI, Virtio, USB xHCI)."
echo "Obre 'virt-manager' i inicia '${VM_NAME}'!"
