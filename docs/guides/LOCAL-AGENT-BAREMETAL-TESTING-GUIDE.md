# SP16:LIVE v3 (Linux 6.12 LTS) — Instructivo Completo de Testeo Bare-Metal para Agente Local

> **Objetivo:** Ejecutar la batería completa **Fase III (`P0` → `P6`)** sobre una **Pioneer DJ TORAIZ SP-16** física corriendo **Mainline Linux 6.12 LTS (`PimpMySP16/newkernel`)**, lanzada con el bootmenu oficial **`PimpMySP16/sp16-bootloader` v5** y el binario certificado **`sp16live` Rust (`main @ f12da92`, CI 5/5, 2/2 Convergencia Cero-Defectos)**, operando por **SSH directo** desde tu PC local.

---

## 0. Reglas de Supervivencia de Hardware (NO NEGOCIABLES para el Agente Local)

Antes de ejecutar **cualquier** comando por SSH en la SP-16, el agente local DEBE obedecer estas invariantes físicas:

1. **`ZERO-FLASH`:** JAMÁS escribir, formatear o abrir en escritura `/dev/mtd*`, `/dev/mtdblock*`, `/dev/ubi*`, `/dev/mmcblk0` (raw), `boot0`, `boot1`, `rpmb`, `/dev/subucom_spi0.0`, `/dev/ttymxc1` ni `/dev/mem`. Todo corre en DDR3 volátil (`tmpfs` / `kexec_ram`).
2. **`H-05` (`GPIO3_IO29`, pin 93):** JAMÁS leer ni conmutar el pin 93 (`SABRESD_POWER_OFF` corta la alimentación de la unidad al instante).
3. **`ERR-11` (`GPIO5_IO05`, pin 133):** Mantener `SEL_xDSF_THRU` en `0` siempre (bypass digital en DSP).
4. **`INV-MS-BL`:** JAMÁS escribir en `/sys/class/backlight/backlight*` (provoca Oops `do_DataAbort`). Usar únicamente `/sys/class/backlight/pwm-backlight*/brightness` con pasos `{0x13, 0x2c, 0x5b, 0x9e, 0xf8}`.
5. **`INV-MS-WDG`:** JAMÁS abrir `/dev/watchdog` (el único dueño en 6.12 es el daemon `sp16-wdog`).
6. **`RED-09` & `PLL4`:** JAMÁS ejecutar `alsactl restore`, `snd_pcm_link()` ni cambiar la frecuencia de `PLL4` (`45.1584 MHz`).
7. **Apagado seguro:** Señalizar salida limpia vía `/run/sp16-next` (`menu` o `poweroff`) o botón `POWER` físico (`>= 50 ms`). Nunca desenchufar el USB mientras haya escrituras activas.

---

## 1. Preparación en tu PC Local (Clonado + USB + Llave SSH)

### 1.1 Clonar el repositorio `sp16live`

```bash
git clone https://github.com/labestiaroot/sp16live.git
cd sp16live
git checkout main
git pull --ff-only origin main
# Verificar commit certificado (>= f12da92)
git rev-parse --short HEAD
```

Herramientas requeridas en tu PC local: `ssh`, `scp`, `curl`, `python3`, `jq`, `bash` (en Windows: Git Bash o WSL2).

### 1.2 Formatear el pendrive USB (obligatorio para `sp16-bootloader` v5)

El pendrive **DEBE** tener **1 sola partición FAT32** con tabla **MBR (DOS)** — *NO GPT*:
- **Windows:** Rufus → *Non bootable*, *MBR*, *FAT32*.
- **macOS:** Disk Utility → *View > Show All Devices* → disco raíz → *Erase* → *Master Boot Record* + *MS-DOS (FAT)*.
- **Linux:** `lsblk` debe mostrar 1 sola partición bajo el disco, MBR/DOS + FAT32.

### 1.3 Descomprimir el ZIP en la raíz del pendrive

Extrae el contenido de **`sp16live-baremetal-hil-ready-f12da92.zip`** directamente en la **raíz** del pendrive FAT32. Debe quedar exactamente así:

```text
<USB_ROOT>/
├── autoexec.bin                  # Oficial PimpMySP16/sp16-bootloader v5 (747,520 B)
├── kernel/
│   ├── zImage-sp16-dtb           # Mainline Linux 6.12 LTS (PREEMPT_RT + etnaviv)
│   ├── zImage-sp16-dtb.sha256    # Requerido por sp16-bootloader v5
│   ├── kexec_ram.ko              # Loader kexec Zero-Flash
│   ├── kexec_ram.ko.sha256       # Requerido por sp16-bootloader v5
│   ├── imx6q-toraiz-sp16.dtb
│   └── imx6q-toraiz-sp16.dtb.sha256
├── apps/
│   └── sp16live/
│       ├── app.ini               # kernel=6.12 + cmdline=sp16_dev=ssh,http sp16_dev_http_port=8080
│       ├── launch.sh
│       ├── splash.bmp
│       ├── bin/sp16live          # Binario Rust armhf (f12da92)
│       ├── lib/*                 # Runtime Bookworm armhf
│       ├── share/alsa/alsa.conf
│       ├── SBOM.spdx.json
│       └── SHA256SUMS.txt
├── ssh/
│   └── authorized_keys           # <-- PASO 1.4: COPIAR TU LLAVE PÚBLICA AQUÍ
├── data/sp16live/
├── sp16live/{config,projects,samples}/
├── Plugins/
├── devaccess.conf
└── LOCAL-AGENT-BAREMETAL-TESTING-GUIDE.md
```

### 1.4 Instalar tu llave pública SSH en el pendrive (1 comando)

`newkernel` inicia Dropbear con `-R -s -g -j -k` (solo autenticación por llave pública, sin contraseña) y carga automáticamente `<USB>/ssh/authorized_keys`.

Si aún no tienes llave Ed25519 en tu PC:
```bash
ssh-keygen -t ed25519 -f ~/.ssh/id_ed25519 -N ""
```

Copia **únicamente tu llave pública `.pub`** (NUNCA la privada) al pendrive:
- **Linux / macOS:**
  ```bash
  cp ~/.ssh/id_ed25519.pub /ruta/al/usb/ssh/authorized_keys
  sync
  ```
- **Windows (PowerShell):**
  ```powershell
  Copy-Item "$env:USERPROFILE\.ssh\id_ed25519.pub" "E:\ssh\authorized_keys"
  ```
  *(Reemplazá `E:` por la letra de tu pendrive; `sp16-app-init.sh` limpia `\r` automáticamente.)*

Expulsá el pendrive de forma segura.

---

## 2. Arranque en la TORAIZ SP-16 y Conexión SSH

1. Conectá la SP-16 por **Ethernet** a tu router/switch (DHCP automático; si la conectás directo a la PC sin DHCP, toma `169.254.16.16/16`).
2. **Primera vez con `sp16-bootloader` v5:** Encendé la SP-16 **sin** el pendrive; una vez encendida, enchufá el pendrive. El bootloader prepara el stick (~1 s) y muestra el menú. (A partir de la segunda vez, el pendrive puede quedar puesto al encender.)
3. En el menú, elegí **`SP16:LIVE v3`** (girá el encoder y presioná o tocá `PLAY`).
4. `sp16-bootloader` v5 verifica los `.sha256` de `kernel/`, salta a Linux `6.12 LTS` en RAM y levanta automáticamente:
   - **Dropbear SSH** en puerto `22` (llave de host efímera en RAM).
   - **Monitor HTTP** en `http://<SP16_IP>:8080/cgi-bin/status`.
   - **`sp16live`** con splash y UI en `800×480`.

### 2.1 Descubrir la IP de la SP-16 y validar SSH

```bash
# Opción A: ver tabla ARP / vecinos en tu LAN
ip neigh show   # o en macOS/Windows: arp -a

# Exportar IP detectada (ejemplo; reemplazá por la IP real de tu DHCP o 169.254.16.16)
export SP16_IP="<IP_DE_LA_SP16>"

# Verificar HTTP status monitor (sin credenciales)
curl -fsS "http://${SP16_IP}:8080/cgi-bin/status" | head -n 40

# Probar SSH (clave de host efímera en RAM -> desactivar known_hosts)
ssh -o StrictHostKeyChecking=no -o UserKnownHostsFile=/dev/null -o ConnectTimeout=5 \
  "root@${SP16_IP}" "uname -a; cat /proc/cmdline; ps"
```

**Criterio de éxito de conexión:**
- `uname -r` muestra `6.12.*`
- `/proc/cmdline` contiene `nohz_full=3 rcu_nocbs=3`, `sp16_app=sp16live`, `sp16_dev=ssh,http`
- `ps` muestra `sp16-wdog`, `dropbear`, `httpd` y `sp16live`.

---

## 3. Protocolo Completo de Pruebas Bare-Metal (`P0` → `P6`) para el Agente Local

> **Instrucción para el agente local:** Ejecutar cada fase en orden, guardar toda la salida en `hil-reports/<timestamp>/`, y NO saltear validaciones de seguridad.

### Fase P0 — Runner HIL Automatizado + Self-Check On-Target

Desde la raíz del repo `sp16live` en tu PC local:

```bash
mkdir -p hil-reports
export SP16_IP="<IP_DE_LA_SP16>"

# 1. Ejecutar el runner HIL oficial del repo (recoge kernel, IRQs, ALSA, DRM/GC320, SPI, thermal y self-check)
bash scripts/baremetal-hil-runner.sh --host "${SP16_IP}" --out "hil-reports/p0-hil-$(date +%Y%m%d-%H%M%S)"
```

Si querés también correr el `--self-check` directo por SSH:
```bash
ssh -o StrictHostKeyChecking=no -o UserKnownHostsFile=/dev/null "root@${SP16_IP}" \
  "/mnt/usb/apps/sp16live/lib/ld-linux-armhf.so.3 --library-path /mnt/usb/apps/sp16live/lib /mnt/usb/apps/sp16live/bin/sp16live --self-check"
```
**Gate P0:** `12/12 PASS`, `uname` `6.12`, `sp16-wdog` activo, `Core 1` asignado a IRQs de audio/SDMA (`cat /proc/interrupts`), `Core 3` aislado (`nohz_full=3`).

---

### Fase P1 — Display `800×480`, Backlight PWM, GC320 `etnaviv` y Touch (`DSX1128` + `AD7147`)

Ejecutar inspección por SSH:
```bash
ssh -o StrictHostKeyChecking=no -o UserKnownHostsFile=/dev/null "root@${SP16_IP}" '
  echo "=== DRM / GC320 ==="
  ls -la /dev/dri/ /sys/class/drm/
  cat /sys/kernel/debug/dri/*/gpu 2>/dev/null || true
  echo "=== Backlight (SOLO LECTURA) ==="
  ls -la /sys/class/backlight/
  cat /sys/class/backlight/pwm-backlight*/brightness /sys/class/backlight/pwm-backlight*/max_brightness 2>/dev/null || true
  echo "=== Thermal ==="
  cat /sys/class/thermal/thermal_zone*/temp 2>/dev/null || true
  echo "=== SPI & GPIO ==="
  ls -la /dev/spidev* /dev/gpiochip*
'
```
**Verificación visual/táctil con el usuario:**
- Confirmar `800×480` nítido sin tearing ni artefactos de color (barra superior fija de contexto visible en todas las pantallas).
- Tocar las 4 esquinas y el centro de la pantalla (`DSX1128`) y deslizar el **Touch Strip** (`AD7147`) → verificar respuesta suave sin saltos (`jumpMax=48`).
- Cambiar brillo en *Utility → Display* (pasos `1..5`) → verificar transición suave sin Oops en `dmesg`.

---

### Fase P2 — Audio Triple-SSI, Latencia RT (Core 3), XRUNs y Prophet-6 DSF

Ejecutar inspección por SSH:
```bash
ssh -o StrictHostKeyChecking=no -o UserKnownHostsFile=/dev/null "root@${SP16_IP}" '
  echo "=== ALSA Cards ==="
  cat /proc/asound/cards
  cat /proc/asound/pcm
  echo "=== RT Threads & Affinity ==="
  ps -eLo pid,tid,psr,cls,rtprio,comm | grep -E "sp16|audio|panel|strip|midi|dac|disk"
  echo "=== dmesg audio/spi/drm errors ==="
  dmesg | grep -iE "xrun|oops|bug|warn|error|fail|etnaviv|ak445|ssi|sdma|spi" | tail -n 50
'
```
**Pruebas funcionales con el usuario (escucha en salidas Main / Headphones):**
1. Disparar pads en Tracks 1–16 (samples + synth + FX) durante `>= 5 min` con carga simultánea de UI y encoders.
2. Verificar **0 clicks/pops**, **0 XRUNs** sostenidos, y que si se provoca un pico extremo de carga, la recuperación XRUN (`C46`, `hw_ptr`-relative `appl_ptr`) recupere audio limpio sin silencio permanente.
3. Probar **Prophet-6 Analog Filter (DSF)**: mover Cutoff/Resonance (`DAC7811` slew `>= 50 ms`) y Drive; verificar que el bypass digital (`ERR-11`, `GPIO5_IO05=0`) no produzca clics ni inversión de fase anómala.

---

### Fase P3 — Estrés MIDI USB-B (`usb_b_midi_stress.py`)

Conectá un cable USB-B desde la SP-16 a tu PC local y corré desde el repo `sp16live`:
```bash
python3 scripts/usb_b_midi_stress.py --help
python3 scripts/usb_b_midi_stress.py --duration 60 --rate 500
```
**Gate P3:** `0` mensajes perdidos/corruptos, `0` XRUNs de audio durante la tormenta MIDI, `0` stalls en Core 2/Core 3.

---

### Fase P4 — Persistencia `.sixteen` CBOR v2, FAT32 WAL (`B.commit`) y `MemoryBudget` (`832 MiB`)

1. Crear/editar un proyecto en `sp16live`, guardar (`.sixteen/`), recargar, verificar que `manifest.cbor`, `project.cbor`, `scene-01..16.cbor` existen intactos y sin archivos `.orphan-*` ni temporales huérfanos en el USB.
2. Revisar memoria residente y ausencia de OOM por SSH:
   ```bash
   ssh -o StrictHostKeyChecking=no -o UserKnownHostsFile=/dev/null "root@${SP16_IP}" '
     free -m
     cat /proc/$(pidof sp16live)/status | grep -E "VmRSS|VmPeak|VmLck|Threads"
   '
   ```
**Gate P4:** `VmRSS < 832 MiB`, `VmLck > 0` (`mlockall(MCL_CURRENT)` activo), `0` OOM kills en `dmesg`.

---

### Fase P5 — Recolección y Análisis de Telemetría JSONL (`analyze-telemetry.py`)

Descargar logs y telemetría desde la SP-16 a tu PC local y correr el analizador oficial:
```bash
OUT_DIR="hil-reports/p5-telemetry-$(date +%Y%m%d-%H%M%S)"
mkdir -p "${OUT_DIR}"

scp -o StrictHostKeyChecking=no -o UserKnownHostsFile=/dev/null \
  "root@${SP16_IP}:/tmp/sp16live*.jsonl" "${OUT_DIR}/" 2>/dev/null || true
scp -o StrictHostKeyChecking=no -o UserKnownHostsFile=/dev/null \
  "root@${SP16_IP}:/mnt/usb/data/bootmenu/log.txt" "${OUT_DIR}/bootmenu-log.txt" 2>/dev/null || true
ssh -o StrictHostKeyChecking=no -o UserKnownHostsFile=/dev/null \
  "root@${SP16_IP}" "dmesg" > "${OUT_DIR}/dmesg.txt"

# Analizar telemetría (p99 audio block time, XRUNs, frame times, syscalls/block, thermal)
for f in "${OUT_DIR}"/*.jsonl; do
  [ -f "$f" ] && python3 scripts/analyze-telemetry.py "$f"
done
```
**Gate P5:** Audio block `p99 < 2.0 ms`, `0` allocs RT, temperatura SoC estable (`< 80 °C`), `0` kernel Oops/BUG en `dmesg.txt`.

---

### Fase P6 — Salida Limpia, Handoff a Bootmenu y Apagado Seguro (`RED-09` + `DRM_IOCTL_DROP_MASTER`)

1. Probar retorno al menú (escribiendo `menu` o desde *Utility → System → Exit to Menu*):
   - Verificar que `sp16live` cierra ALSA en orden `RED-09` (slave-first), suelta DRM master y regresa limpio al bootmenu sin pop en salidas.
2. Probar botón físico `POWER` (`>= 50 ms`):
   - Verificar guardado/desmontaje limpio del USB y apagado ordenado sin corrupción de FAT32 (`fsck.fat` en PC sin errores).

---

## 4. Reporte de Retorno (si aparece cualquier anomalía en bare-metal)

El agente local debe empaquetar `hil-reports/` con:
1. `dmesg.txt` y `bootmenu-log.txt`
2. Salida de `scripts/baremetal-hil-runner.sh` y `scripts/analyze-telemetry.py`
3. Estado exacto de `cat /proc/asound/cards`, `cat /proc/interrupts`, `free -m`, y síntomas observados (audio/UI/touch/MIDI).

Con ese paquete volvemos a `sp16live` para parchar cualquier hallazgo bare-metal en minutos.
