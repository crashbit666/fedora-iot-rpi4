# Guia d'instal·lació i posada en marxa · TPV Ca l'Antònia (RPi 4)

> [!CAUTION]
> **Normes abans de començar:**
> - **Conserva intacte i desconnectat l'SSD de producció actual** com a còpia de seguretat. Fes la instal·lació en un **segon SSD**.
> - Fes el canvi **amb la botiga tancada**.
> - **NO facis mai cap venda de prova** al TPV (cada venda genera un registre VeriFactu a l'AEAT). Per provar el lector, afegeix i esborra línies sense cobrar; per provar la impressora i el calaix, **reimprimeix** un tiquet existent.

---

## 1. Preparació prèvia (a casa, abans d'anar a la botiga)

- [ ] **Comprovar paquet públic a GitHub:**
  A `github.com/crashbit666?tab=packages` → `fedora-iot-rpi4` → **Package settings** → assegurar que és **Public**.
- [ ] **Gravar Fedora IoT 45 ARM64 a l'SSD nou:**
  Descarrega la imatge oficial de **Fedora IoT 45 (`aarch64` `.raw.xz`)** i grava-la al segon SSD (sense microSD).
  *(Si la graves amb `arm-image-installer`, pots preconfigurar l'usuari `crashbit` i la clau `~/.ssh/id_ed25519.3.pub` directament abans d'anar a la botiga).*
- [ ] **Tenir a mà:**
  - L'SSD nou gravat + portàtil Fedora (amb `~/.ssh/id_ed25519.3`).

---

## 2. Connexió física a la merceria

- [ ] Tancar la caixa i apagar completament la Raspberry Pi 4 actual.
- [ ] Desconnectar l'**SSD de producció actual** i guardar-lo en un lloc segur.
- [ ] Comprovar que **no hi ha cap targeta microSD** posada a la Pi.
- [ ] Connectar:
  - L'SSD nou a l'adaptador USB 3.0 (port blau USB 3.0 de la Pi)
  - Cable Ethernet amb internet
  - Pantalla, teclat espanyol i lector de codis de barres
  - Impressora tèrmica **POS-80 encesa** (única impressora USB connectada)
- [ ] Encendre la Raspberry Pi 4 i esperar ~1 minut que arrenqui Fedora IoT base.

---

## 3. Canvi a la imatge del TPV (`bootc switch`)

1. Troba la IP local de la Pi (al router o pantalla) i entra-hi per SSH inicial (port 22, amb l'usuari que hagis creat a Fedora IoT base, p. ex. `crashbit`):
   ```bash
   ssh crashbit@<IP-LOCAL>
   ```
   *(Si encara no havies creat `crashbit` amb la teva clau pública, crea'l ara amb `sudo useradd -m -G wheel crashbit`, posa-hi `~/.ssh/id_ed25519.3.pub` a `/home/crashbit/.ssh/authorized_keys` i comprova que entra sense contrasenya).*

2. Executa el canvi a la imatge del TPV, fixa el paràmetre de l'adaptador JMicron i reinicia:
   ```bash
   sudo bootc switch ghcr.io/crashbit666/fedora-iot-rpi4:latest
   sudo rpm-ostree kargs --append="usb-storage.quirks=152d:0583:u"
   sudo reboot
   ```
   *(Espera ~1–2 minuts que reiniciï).*

---

## 4. Configuració única després del reinici

A partir d'aquest reinici, OpenSSH ja escolta només al **port 662** amb clau pública:

1. Entra per SSH al port **662**:
   ```bash
   ssh -p 662 -i ~/.ssh/id_ed25519.3 crashbit@<IP-LOCAL>
   ```

2. Activa **Tailscale** (sense `--accept-dns=false` perquè funcioni `inventari.tailecf82c.ts.net`):
   ```bash
   sudo tailscale up --hostname=tpv-calantonia
   ```
   *(Obre l'enllaç que sortirà per pantalla al mòbil o portàtil i autoritza el dispositiu. Si estàs fent una prova temporal i vols mantenir l'antiga `rpi4` a Tailscale, pots posar `--hostname=tpv-calantonia-prova`).*

3. *(Opcional)* Si vols canviar l'usuari/contrasenya d'RDP o ajustar la URL d'Odoo 20:
   ```bash
   sudo nano /etc/kiosk.env
   ```
   Pots editar `RDP_USER=tpv-remot`, `RDP_PASSWORD=...` o `KIOSK_URL=...` i reiniciar el quiosc:
   ```bash
   sudo systemctl restart tpv-kiosk.service
   ```

---

## 5. Verificació tècnica per SSH

Executa aquestes comprovacions abans de passar a la pantalla:

```bash
sudo bootc status
systemctl --failed
systemctl is-active tpv-kiosk.service cups.service firewalld.service tailscaled.service
lpstat -d -p
cat /sys/module/usb_storage/parameters/quirks
ps -eo pid,args | grep chromium-browser | head -n 2
```

**Què hi has de veure:**
- [ ] `systemctl --failed` → `0 loaded units listed`
- [ ] Tots 4 serveis en estat `active`
- [ ] `lpstat -d -p` → destinació predeterminada **`POS-80`**, habilitada i en repòs
- [ ] `quirks` → inclou `152d:0583:u`
- [ ] `chromium-browser` → inclou `--disable-gpu` i `--kiosk-printing`
- [ ] **Prova d'escriptori remot (RDP) des del portàtil:**
  ```bash
  ssh -N -L 3389:127.0.0.1:3389 -p 662 -i ~/.ssh/id_ed25519.3 crashbit@<IP-TAILSCALE>
  ```
  I obrir **Connexions de GNOME** a `rdp://localhost:3389`.

---

## 6. Validació presencial amb la Marta (a la pantalla del TPV)

- [ ] **Quiosc i pestanyes:**
  - En arrencar surt directament **Odoo 20** en català a pantalla completa (`Ctrl+1`).
  - `Ctrl+2` obre `https://inventari.tailecf82c.ts.net`.
  - `Ctrl+3` obre `https://www.google.com`.
  - `Ctrl+1` torna a Odoo TPV.
- [ ] **Sessió Odoo 20:**
  - Iniciar sessió amb el compte de la botiga i obrir la **Caixa 1**.
- [ ] **Lector de codis de barres:**
  - Escanejar un article → comprovar que fa una sola lectura correcta → **esborrar la línia sense cobrar**.
- [ ] **Impressora POS-80 i calaix (sense fer cap venda):**
  - **Reimprimir** un tiquet existent amb el calaix supervisat.
  - Verificar:
    - [ ] Surt **1 sola còpia** (sense diàleg d'impressió ni finestra emergent).
    - [ ] Sense bàners estranys (`Untitled`/`Guest`).
    - [ ] Accents catalans, símbol `€` i **QR VeriFactu** nítids i llegibles.
    - [ ] Tall automàtic del paper al final del tiquet.
    - [ ] Obertura correcta del calaix portamonedes.
- [ ] **Prova de robustesa:**
  - Apagar i tornar a encendre la impressora i comprovar que torna a imprimir.
  - Fer una arrencada en fred (`sudo poweroff`, esperar que s'apagui el led verd, desendollar/endollar) i verificar que obre **Odoo 20** tot sol sense demanar res.

---

## 7. Manteniment i Pla B (si res fallés)

- **Actualitzacions automàtiques:** Els **dimarts i divendres entre les 15:00 i les 16:30** (si la Pi és encesa), comprovarà i aplicarà actualitzacions automàticament amb *rollback* (`greenboot`) si res falla.
- **Tornar enrere en 1 minut (Pla B):**
  1. Apaga la Pi (`sudo poweroff`).
  2. Desconnecta l'SSD nou i torna a endollar l'**SSD original de producció**.
  3. Encén la Pi i tot torna a estar exactament com abans.
