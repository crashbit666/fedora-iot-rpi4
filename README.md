# TPV Ca l'Antònia · Fedora IoT / bootc (RPi 4 ARM64)

Imatge immutable i autoactualitzable basada en **Fedora `bootc` 45 ARM64** per al TPV d'Odoo 20 Enterprise de la merceria.

## Pila tecnològica
| Component | Tecnologia |
|---|---|
| Sistema operatiu | Fedora `bootc` 45 ARM64 (immutable, *rollback* atòmic) |
| Sistema gràfic | Wayland + Mesa VC4/V3D |
| Compositor | GNOME Kiosk (`gnome-kiosk-script-session`, minimalista Wayland) |
| Navegador / App | Chromium RPM + Odoo 20 PWA (`https://erp.calantonia.cat/pos/ui/1`) |
| Impressió | CUPS natiu + `POS-80.ppd` + `rastertozj` ARM64 |
| Administració remota | Tailscale + OpenSSH endurit (port 662) + RDP natiu (`gnome-remote-desktop`) per túnel SSH |
| Actualitzacions | `bootc` manual supervisat (`sudo bootc upgrade --apply`) + `greenboot` |
| Seguretat | SELinux Enforcing + usuari sense privilegis `tpv` |
| Emmagatzematge USB-NVMe | Quirk JMicron JMS583 (`152d:0583:u`) integrat a l'initramfs |

---

## 1. Preparació del repositori abans del `git push`

Aquest repositori necessita els dos fitxers del controlador de la impressora dins la carpeta `driver/`:

```bash
mkdir -p driver
cp ~/Documents/Codex/2026-12-16/new-chat/zj80-6nsum1ZI/rastertozj driver/
cp ~/Documents/Codex/2026-12-16/new-chat/zj80-6nsum1ZI/POS-80.ppd driver/
```

El `Containerfile` verifica automàticament les sumes SHA-256:
- `rastertozj`: `ba26908ac2b6d5a6083ef215efb5e473c24b731a0b36f92576642cf6d194f487`
- `POS-80.ppd`: `3b902318528f6cffc14163e968f708695604e2a6398f0ce6f78993a6ea559872`

---

## 2. Publicació automàtica a GitHub (GHCR)

1. Crea un repositori **públic** a GitHub i fes `git push` a la branca `main`.
2. GitHub Actions executarà [`.github/workflows/build.yml`](.github/workflows/build.yml) en un *runner* ARM64 natiu (`ubuntu-24.04-arm`) i publicarà la imatge a `ghcr.io/crashbit666/fedora-iot-rpi4:latest`.
3. A partir d'aquí, es reconstruirà automàticament cada diumenge a les 02:00 UTC i cada vegada que facis canvis al repositori.
4. *(Important la primera vegada)*: A GitHub, entra a **Packages → nom del paquet → Package settings** i assegura't que la visibilitat és **Public** perquè la Raspberry Pi pugui descarregar actualitzacions sense necessitat de tokens.

---

## 3. Primera instal·lació en un SSD de prova

> [!IMPORTANT]
> Mantén desconnectat l'SSD de producció actual. Fes totes les proves en un SSD secundari.

1. Grava una imatge base de **Fedora IoT 45 ARM64** (`.raw.xz`) a l'SSD de prova.
2. Arrenca la Raspberry Pi 4 amb Ethernet i entra per SSH.
3. Canvia a la teva imatge `bootc` i fixa el paràmetre del nucli per a l'adaptador JMicron:
   ```bash
   sudo bootc switch ghcr.io/crashbit666/fedora-iot-rpi4:latest
   sudo rpm-ostree kargs --append="usb-storage.quirks=152d:0583:u"
   sudo reboot
   ```
4. Després de reiniciar, com que el tallafoc tanca SSH a la LAN, prem **`Ctrl+Alt+F2`** a la consola local de la Pi i activa **Tailscale** un sol cop (amb MagicDNS actiu per resoldre `inventari.tailecf82c.ts.net`):
   ```bash
   sudo tailscale up --hostname=tpv-calantonia
   ```
   A partir d'aquí ja pots entrar per SSH al port `662` exclusivament via Tailscale (`ssh -p 662 -i ~/.ssh/id_ed25519.3 <USUARI>@tpv-calantonia`).

---

## 4. Configuració editable sense refer la imatge

- **URL d'Odoo, web d'inventari, idioma i teclat:** `/etc/kiosk.env`
  ```ini
  KIOSK_URL=https://erp.calantonia.cat/pos/ui/1
  KIOSK_EXTRA_URLS=https://inventari.tailecf82c.ts.net https://www.google.com
  KIOSK_LANG=ca
  XKB_DEFAULT_LAYOUT=es
  ```
  Per defecte s'obre **Odoo TPV** en primer pla (`Ctrl+1`); prem **`Ctrl+2`** per anar a l'Inventari, **`Ctrl+3`** per a Google (o `Ctrl+Tab`), i **`Ctrl+1`** per tornar a Odoo TPV.
  Després de modificar `/etc/kiosk.env`: `sudo systemctl restart tpv-kiosk.service`

- **Tauler TUI interactiu (proves de Vulkan / CPU / Nice / estat real):**
  ```bash
  tpv-ctl          # o 'tpv-ctl --status' per a sortida ràpida
  ```

- **Comprovar estat dels serveis i impressora:**
  ```bash
  sudo bootc status
  systemctl status tpv-kiosk.service cups.service tailscaled.service
  lpstat -d -p
  cat /sys/module/usb_storage/parameters/quirks
  ```

---

## 5. Escriptori remot segur (RDP natiu per túnel SSH)

Per màxima seguretat, el tallafoc bloqueja el port `3389` tant a la LAN com a Tailscale. L'única manera d'accedir a l'escriptori remot **RDP** és a través d'un túnel SSH pel port 662:

1. Obre un túnel SSH pel port 662:
   ```bash
   ssh -N -L 3389:127.0.0.1:3389 -p 662 -i ~/.ssh/id_ed25519.3 <USUARI>@<IP-TAILSCALE>
   ```
2. Obre **Connexions de GNOME** i connecta't a **`rdp://localhost:3389`** (usuari `tpv`, contrasenya configurada a `RDP_PASSWORD` dins `/etc/kiosk.env`).

---

## 6. Actualitzacions manuals supervisades i *rollback*

- GitHub Actions reconstrueix i publica la imatge automàticament cada dia amb els últims pegats de seguretat.
- El *timer* automàtic a la Pi està **desactivat** perquè no entri cap canvi de nucli o Mesa sense supervisió.
- Quan vulguis actualitzar (p. ex. cada 2–4 setmanes, fora d'horari comercial):
  ```bash
  sudo bootc upgrade --apply
  ```
- `greenboot` comprova amb [`01-tpv-health.sh`](rootfs/etc/greenboot/check/required.d/01-tpv-health.sh) que `cups.service` i `tpv-kiosk.service` arrenquin correctament. Si algun falla, fa ***rollback* automàtic** (i manualment pots tornar enrere en 20 segons amb `sudo bootc rollback && sudo reboot`).
