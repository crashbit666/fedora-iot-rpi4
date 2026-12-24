# Guia d'instal·lació a la merceria · TPV Ca l'Antònia (RPi 4)

> [!IMPORTANT]
> **Per què gravem primer Fedora IoT oficial i després fem `bootc switch`?**
> La imatge que hem creat a GitHub (`ghcr.io/crashbit666/fedora-iot-rpi4:latest`) conté tot el sistema del TPV (Odoo 20, GNOME Kiosk, Chromium, CUPS, driver ZJ-80, Tailscale), però **no porta els fitxers d'arrencada físics de la placa Raspberry Pi 4**.
>
> Per això el procés té **2 passos molt senzills**:
> 1. Gravar **Fedora IoT 45 oficial** a l'SSD nou (només fa de "pont" perquè la RPi 4 pugui arrencar).
> 2. Executar **1 ordre** (`sudo bootc switch ...`) que substitueix aquell sistema base per **la nostra imatge del TPV**. A partir d'aquí, ja s'actualitzarà sempre tota sola des del nostre GitHub.

> [!CAUTION]
> **Normes de seguretat:**
> - **No toquis l'SSD de producció actual:** desconnecta'l i guarda'l intacte per poder tornar enrere en 1 minut.
> - Treballa sempre **amb la botiga tancada**.
> - **NO facis mai cap venda de prova** (VeriFactu l'envia a l'AEAT). Per provar la impressora, **reimprimeix** un tiquet existent; per provar el lector, afegeix i esborra línies sense cobrar.

---

## 1. A casa (abans d'anar a la botiga)

1. A GitHub (`github.com/crashbit666?tab=packages` → `fedora-iot-rpi4` → **Package settings**), comprova que el paquet és **Public**.
2. Descarrega **Fedora IoT 45 ARM64 (`.raw.xz`)** i grava-la en un **segon SSD** (sense microSD).
   - *Consell:* Si la graves amb `arm-image-installer`, hi pots deixar creat l'usuari `crashbit` i la teva clau pública `~/.ssh/id_ed25519.3.pub` per estalviar-te feina a la botiga.

---

## 2. A la botiga: connectar i canviar a la nostra imatge

1. Apaga la Raspberry Pi 4, **desconnecta l'SSD actual de producció** i guarda'l.
2. Connecta l'**SSD nou** (al port USB 3.0 blau), el cable de xarxa, la pantalla, el teclat, el lector i la impressora **POS-80 encesa**.
3. Encén la Pi i espera ~1 minut.
4. Entra per SSH (port 22) des del portàtil a l'usuari que hagis creat (p. ex. `ssh crashbit@<IP-LOCAL>`), i executa aquestes **3 ordres** per instal·lar la nostra imatge del TPV:
   ```bash
   sudo bootc switch ghcr.io/crashbit666/fedora-iot-rpi4:latest
   sudo rpm-ostree kargs --append="usb-storage.quirks=152d:0583:u"
   sudo reboot
   ```

---

## 3. Configuració única després del reinici

Un cop reiniciada, la Pi ja té **la nostra imatge del TPV** (amb el tallafoc tancat a la LAN, només accessible per Tailscale):

1. A la mateixa pantalla de la Pi (amb el teclat físic), prem **`Ctrl+Alt+F2`** (`tty2`), entra amb el teu usuari (`crashbit`) i activa **Tailscale**:
   ```bash
   sudo tailscale up --hostname=tpv-calantonia
   ```
   *(Obre l'enllaç que surti per pantalla al mòbil/portàtil per autoritzar-la, i torna a la pantalla gràfica amb **`Ctrl+Alt+F1`**. Si és una prova temporal, posa `--hostname=tpv-calantonia-prova`).*
2. A partir d'aquest moment ja hi pots entrar des del portàtil per SSH **exclusivament per Tailscale** (port **662**):
   ```bash
   ssh -p 662 -i ~/.ssh/id_ed25519.3 crashbit@tpv-calantonia
   ```
3. *(Opcional)* Si vols canviar l'usuari/contrasenya d'RDP o la URL d'Odoo:
   ```bash
   sudo nano /etc/kiosk.env
   sudo systemctl restart tpv-kiosk.service
   ```

---

## 4. Comprovació ràpida (abans de donar-ho per bo)

**Per SSH:**
- [ ] `systemctl --failed` → ha de dir `0 loaded units listed`
- [ ] `lpstat -d -p` → `POS-80` com a predeterminada i en repòs
- [ ] `cat /sys/module/usb_storage/parameters/quirks` → ha de contenir `152d:0583:u`

**A la pantalla del TPV (amb la Marta):**
- [ ] S'obre **Odoo 20** en català a pantalla completa (`Ctrl+1`).
- [ ] `Ctrl+2` obre Inventari (`inventari.tailecf82c.ts.net`) i `Ctrl+3` obre Google.
- [ ] Obrir sessió a Odoo 20 (Caixa 1).
- [ ] Escanejar un producte i esborrar-lo **sense cobrar**.
- [ ] **Reimprimir** un tiquet existent: surt **1 sola còpia**, sense diàleg d'impressió, amb QR VeriFactu llegible, tall de paper i obertura del calaix.
- [ ] **Apagat net en tancar la botiga:** prémer **`Ctrl+Alt+Q`**, confirmar *"Sí, apaga"*, esperar que s'apagui el led verd i llavors ja es pot tallar el corrent.
- [ ] **Prova de robustesa:** tornar a encendre la Pi i comprovar que arrenca sola fins a Odoo 20.

---

## 5. Si alguna cosa falla (Pla B en 1 minut)

1. Apaga la Pi (`sudo poweroff`).
2. Desconnecta l'SSD nou i torna a connectar l'**SSD original de producció**.
3. Encén la Pi i tot torna a funcionar com abans.
