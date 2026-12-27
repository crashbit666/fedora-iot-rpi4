ARG FEDORA_VERSION=45

# Etapa de compilació de tpv-ctl (Rust + Ratatui)
FROM quay.io/fedora/fedora:${FEDORA_VERSION} AS tpv-ctl-builder
ENV CARGO_HOME=/tmp/cargo
RUN dnf -y install cargo rust gcc && dnf clean all
WORKDIR /build
COPY tpv-ctl/Cargo.toml tpv-ctl/Cargo.lock ./
COPY tpv-ctl/src ./src
RUN cargo build --release --locked

FROM quay.io/fedora/fedora-bootc:${FEDORA_VERSION}

LABEL org.opencontainers.image.title="TPV Ca l'Antònia - Fedora IoT bootc (RPi 4 ARM64)"
LABEL org.opencontainers.image.description="Imatge immutable bootc per a TPV Odoo 20 PWA amb Wayland, GNOME Kiosk, Chromium, CUPS (Zijiang ZJ-80) i Tailscale."

# Repo oficial de Tailscale per a Fedora (amb fallback a versions anteriors o paquet natiu de Fedora)
ARG FEDORA_VERSION
RUN curl -fsSL "https://pkgs.tailscale.com/stable/fedora/${FEDORA_VERSION}/tailscale.repo" -o /etc/yum.repos.d/tailscale.repo \
    || curl -fsSL "https://pkgs.tailscale.com/stable/fedora/44/tailscale.repo" -o /etc/yum.repos.d/tailscale.repo \
    || curl -fsSL "https://pkgs.tailscale.com/stable/fedora/43/tailscale.repo" -o /etc/yum.repos.d/tailscale.repo \
    || true

# Capa 1 (molt estable): Gràfics Mesa, idiomes, impressió, seguretat i utilitats base
# Nota: no fem 'dnf upgrade' per conservar el rechunking ostree de la imatge base diària de Fedora.
RUN dnf -y install \
    mesa-dri-drivers \
    mesa-vulkan-drivers \
    mesa-libEGL \
    mesa-libGLES \
    google-noto-sans-fonts \
    glibc-langpack-ca \
    glibc-langpack-es \
    kbd \
    kitty-terminfo \
    cups \
    cups-filters \
    ghostscript \
    usbutils \
    smartmontools \
    firewalld \
    openssh-server \
    policycoreutils-python-utils \
    greenboot \
    greenboot-default-health-checks \
    jq \
    openssl \
    pipewire \
    wireplumber \
    && dnf clean all \
    && rm -rf /var/cache/dnf /var/log/dnf*

# Capa 2 (estable): Compositor quiosc i RDP natiu
RUN dnf -y install \
    gnome-kiosk \
    gnome-kiosk-script-session \
    gnome-remote-desktop \
    gnome-keyring \
    plymouth \
    plymouth-theme-spinner \
    zenity \
    && dnf clean all \
    && rm -rf /var/cache/dnf /var/log/dnf*

# Capa 3 (actualitzacions freqüents): Navegador i Tailscale
RUN dnf -y install \
    chromium \
    tailscale \
    && dnf clean all \
    && rm -rf /var/cache/dnf /var/log/dnf*

# Controlador Zijiang ZJ-80 / Xprinter POS-80 (filtre ARM64 + PPD)
COPY driver/rastertozj /usr/lib/cups/filter/rastertozj
COPY driver/POS-80.ppd /usr/share/ppd/zijiang/POS-80.ppd
RUN chmod 0755 /usr/lib/cups/filter/rastertozj \
    && chmod 0644 /usr/share/ppd/zijiang/POS-80.ppd \
    && echo "ba26908ac2b6d5a6083ef215efb5e473c24b731a0b36f92576642cf6d194f487  /usr/lib/cups/filter/rastertozj" | sha256sum -c - \
    && echo "3b902318528f6cffc14163e968f708695604e2a6398f0ce6f78993a6ea559872  /usr/share/ppd/zijiang/POS-80.ppd" | sha256sum -c -

# Configuració del sistema (usuari quiosc, directoris persistents, idioma, teclat, JMicron quirk)
COPY rootfs/ /
COPY --from=tpv-ctl-builder /build/target/release/tpv-ctl /usr/local/bin/tpv-ctl

RUN chmod 0755 /usr/local/bin/tpv-kiosk-launch /usr/local/bin/tpv-printer-setup /usr/local/bin/tpv-poweroff-prompt /usr/local/bin/tpv-ctl \
    && chmod 0755 /etc/greenboot/check/required.d/01-tpv-health.sh \
    && chmod 0440 /etc/sudoers.d/tpv-tailscale \
    && plymouth-set-default-theme spinner \
    && dconf update \
    && ln -sf /usr/share/zoneinfo/Europe/Madrid /etc/localtime

# Reconstruir initramfs dins /usr/lib/modules per incloure el quirk de l'adaptador USB-NVMe JMicron JMS583 (152d:0583)
RUN kver="$(ls -1 /lib/modules | head -n1)" \
    && dracut --force "/usr/lib/modules/${kver}/initramfs.img" "${kver}" \
    && rm -f /boot/initramfs-*.img

# SELinux i tallafoc estricte: només SSH 662 per tailscale0 i Tailscale 41641/udp a la xarxa física
RUN semanage port -a -t ssh_port_t -p tcp 662 \
    && firewall-offline-cmd --zone=public \
        --remove-service-from-zone=ssh \
        --remove-service-from-zone=mdns \
        --remove-service-from-zone=dhcpv6-client \
    && firewall-offline-cmd --zone=public --add-port=41641/udp \
    && firewall-offline-cmd --new-zone=tpv-tailscale \
    && firewall-offline-cmd --zone=tpv-tailscale --set-target=DROP \
    && firewall-offline-cmd --zone=tpv-tailscale --add-interface=tailscale0 \
    && firewall-offline-cmd --zone=tpv-tailscale --add-port=662/tcp \
    && ! firewall-offline-cmd --zone=public --list-services | grep -qw ssh

# Habilitar serveis del TPV (actualitzacions manuals supervisades amb 'sudo bootc upgrade --apply')
RUN systemctl enable \
    cups.service \
    firewalld.service \
    greenboot-healthcheck.service \
    sshd.service \
    tailscaled.service \
    tpv-printer-setup.service \
    tpv-kiosk.service \
    && systemctl --global enable gnome-remote-desktop.service \
    && systemctl disable bootc-fetch-apply-updates.timer \
    && systemctl mask rpm-ostree-countme.timer rpm-ostree-countme.service \
        sleep.target suspend.target hibernate.target hybrid-sleep.target suspend-then-hibernate.target

# Verificació d'integritat bootc / SELinux
RUN bootc container lint
