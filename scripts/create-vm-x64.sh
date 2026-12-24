#!/usr/bin/bash
set -euo pipefail

VM_NAME="tpv-calantonia-x64"
DISK_PATH="${1:-$HOME/vm-tpv-x64/output/qcow2/disk.qcow2}"
LIBVIRT_URI="${LIBVIRT_URI:-qemu:///system}"

if [ ! -f "$DISK_PATH" ]; then
    echo "Error: No s'ha trobat el disc a $DISK_PATH" >&2
    echo "Executa primer: ./scripts/build-vm-x64.sh" >&2
    exit 1
fi

XML_FILE="$(mktemp /tmp/tpv-vm-x64-XXXXXX.xml)"
trap 'rm -f "$XML_FILE"' EXIT

cat > "$XML_FILE" <<EOF
<domain type='kvm'>
  <name>${VM_NAME}</name>
  <memory unit='MiB'>4096</memory>
  <vcpu placement='static'>4</vcpu>
  <os firmware='efi'>
    <type arch='x86_64' machine='q35'>hvm</type>
    <boot dev='hd'/>
  </os>
  <features>
    <acpi/>
    <apic/>
  </features>
  <cpu mode='host-passthrough'/>
  <clock offset='utc'/>
  <devices>
    <emulator>/usr/bin/qemu-system-x86_64</emulator>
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
echo "Màquina virtual '${VM_NAME}' creada amb KVM natiu (x86_64, 4 vCPU, 4 GiB RAM, UEFI)."
echo "Obre 'virt-manager' i inicia '${VM_NAME}'!"
