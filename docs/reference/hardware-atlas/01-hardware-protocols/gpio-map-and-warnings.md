# GPIO Memory Map & Safety Warnings (`/dev/gpiodrv`)

> **Epistemic Taxonomy (`ADR-022`):** `[OBSERVED-SCHEMATIC]` = Pioneer DJ Service Manual `QRT1001` | `[OBSERVED-FW-STATIC]` = `gpiodrv.c` / kernel static analysis | `[OBSERVED-HW-LIVE]` = Megasonda `v4.0.0` on physical hardware | `[DERIVED]` = Clean-room implementation guidance.

The Pioneer DJ TORAIZ SP-16 (`v1.60`, `Rev.6550`) exposes `/dev/gpiodrv` to control board-level power rails, audio codec resets, analog filter relays, and MIDI routing, alongside dedicated kernel IRQs and `debugfs` inspection interfaces `[OBSERVED-SCHEMATIC]`, `[OBSERVED-FW-STATIC]`.

---

## 1. GPIO Pin Numbering Formula & Userspace Access

Linux GPIO pin IDs on `i.MX6Quad` (`IC2000 MCIMX6Q5EYM10AD`) follow `[OBSERVED-FW-STATIC]`:

$$\text{Pin ID} = (\text{Bank} - 1) \times 32 + \text{Pin Number}$$

For example:
- `GPIO3_IO29`: $(3 - 1) \times 32 + 29 = \mathbf{93}$ (`POWER_OFF` / `SABRESD_POWER_OFF`)
- `GPIO5_IO05`: $(5 - 1) \times 32 + 5 = \mathbf{133}$ (`SEL_xDSF/THRU`)
- `GPIO7_IO13`: $(7 - 1) \times 32 + 13 = \mathbf{205}$ (`PMIC_xINT`, IRQ `461`)

---

## 2. Complete Verified GPIO Allocation Map (`QRT1001` + Kernel)

| Pin ID | SoC Pad / Ball | Schematic / Kernel Label | Direction | Verified Hardware Function & Description |
| :---: | :--- | :--- | :---: | :--- |
| **`5`** | `GPIO1_IO05` (`R4`) | `MIDI_PASS` | **Output (`H-05`)** | DIN MIDI THRU multiplexer switch (`IC3201`); set via `/proc/midi_through`. **DO NOT READ!** `[OBSERVED-SCHEMATIC]`, `[OBSERVED-HW-LIVE]` |
| **`17`** | `GPIO1_IO17` (`C20`) | `iMX_IDAC_xCS` | Output | `ECSPI5 CS0` chip select for `IC6400 DAC7811IDGS` (`/dev/dac_spi4.0`). `[OBSERVED-SCHEMATIC]` |
| **`45`** | `GPIO2_IO13` (`C19`) | `ENET_ETHER_INT` | Input (IRQ) | Interrupt from `IC2602 LAN8720A-CP` `100Base-TX` RMII Ethernet PHY (`PHYAD=1`). `[OBSERVED-SCHEMATIC]` |
| **`46`** | `GPIO2_IO14` (`B20`) | `ENET_xRST` (`ETH_PHY_RST`) | Output | Hardware reset for `IC2602 LAN8720A-CP` PHY (released at `Ton4` `1.2 s`; toggled by `apl_start`). `[OBSERVED-SCHEMATIC]` |
| **`93`** | `GPIO3_IO29` | `SABRESD_POWER_OFF` | **Output (`H-05`)** | Main power rail latch. **CRITICAL: calling `read()` immediately cuts unit power!** `[OBSERVED-FW-STATIC]`, `[OBSERVED-HW-LIVE]` |
| **`110`** | `GPIO4_IO14` (`T6`) | `USBPWR_OC` | Input (Fault) | USB-A Host over-current flag from `IC502 TPS2557DRB` (`5 V / 500 mA` switch, enabled by `USBPWR_EN` ball `V5` at `Ton5`). `[OBSERVED-SCHEMATIC]` |
| **`121`** | `GPIO4_IO25` (`P20`) | `iMX_CDC_Pcon` | Output | Power switch (`Q8043`) supplying `V+3R3D` to `IC7700 AD7147` Touch Strip (`CDC ASSY`). `[OBSERVED-SCHEMATIC]` |
| **`124`** | `GPIO4_IO28` (`R24`) | `iMX_CDC_xINT` | Input (IRQ) | Touch Strip interrupt from `IC7700 AD7147` (`Obs Point 1`, LOW when touched). `[OBSERVED-SCHEMATIC]` |
| **`126`** | `GPIO4_IO30` (`T25`) | `ADDA_xRST` (`CODECS_RST`) | **Output (`H-05`)** | Hardware reset for `IC5400 AK4458VN`, `IC6600`/`IC6000 AK4452`, and `IC5203`/`IC6001 AK5386VT` (`Ton5 + 92 ms`). **DO NOT READ!** `[OBSERVED-SCHEMATIC]`, `[OBSERVED-HW-LIVE]` |
| **`133`** | `GPIO5_IO05` (`T23`) | `SEL_xDSF/THRU` | **Output (`H-05`)** | Prophet-6 dual-relay switch (`RY6200` + `RY5400 VSR1008`): `0` = Filter Active, `1` = `THRU` Bypass. **DO NOT READ!** `[OBSERVED-SCHEMATIC]`, `[OBSERVED-HW-LIVE]` |
| **`134`** | `GPIO5_IO06` (`T24`) | `LMT_xOFF/ON` (`LMT_CONT`) | **Output (`H-05`)** | Analog limiter switch (`IC5202`): `1` = Active, `0` = Off. **DO NOT READ!** `[OBSERVED-SCHEMATIC]`, `[OBSERVED-HW-LIVE]` |
| **`146`** | `GPIO5_IO18` | `V+5R1D_CONT` | Output | Controls `IC201 MM3543BH` (`V+12SW -> V+5R1D` at `Ton3` `165 ms` for LCD bias/backlight). `[OBSERVED-SCHEMATIC]` |
| **`158`** | `GPIO5_IO30` (`L1/M2`) | `XREADY1` / `M1_UD_RST` | Output / Handshake | `M1 uCOM (IC8005)` updater reset/boot control (`/dev/subucom_spi0.0`). `[OBSERVED-SCHEMATIC]` |
| **`159`** | `GPIO5_IO31` (`T22`) | `XREADY2` | Input (Exclusive) | `M2 uCOM (IC8008)` `P8_2` SPI handshake (`subucom_spi.c`). Reading via `/dev/gpiodrv` returns **`-EFAULT` (`errno 14`)** `[OBSERVED-HW-LIVE]`. |
| **`160/161`** | `GPIO6_IO00/01` (`M4/M5`) | `debug 6_0` / `debug 6_1` | Debug Pads | Hidden factory debugging LED / check-needle pads on `DWX3864` (`MAIN ASSY`) `[OBSERVED-SCHEMATIC]`. |
| **`204`** | `GPIO7_IO12` (`R1`) | `CLK_CONT` | Output | Enables `IC3500 NJM2831F33` (`V+3R3D_CLK`) and `IC3502 CY2302SXI-1` audio clock (`22.5792 -> 45.1584 MHz`) at `Ton5` `[OBSERVED-SCHEMATIC]`. |
| **`205`** | `GPIO7_IO13` (`P6`) | `PMIC_xINT` | Input (**IRQ `461`**) | Interrupt line from `IC800 MMPF0100F0AEP` (`PFUZE100`, `i2c-1 0x08` `mc_pfuze`) `[OBSERVED-SCHEMATIC]`, `[OBSERVED-HW-LIVE]`. |

### Hardware Rail Fault Supervisor (`FAULT_DET`) & Hidden Debug Pads

- **`FAULT_DET` (`8`-Rail Supervisor, `400 ms` Protection Shutdown):** On `DWX3865` (`IO ASSY`), `Q5000`/`Q5001`/`Q5002`/`D5014`/`D5000`/`D5001` monitor `5` analog rails (`V+OPA`, `V-OPA`, `V+5A`, `V+5A_REF`, `V+3R3A`) and assert `A_FDET` (`CN5001/CN4 pin 13`). On `DWX3864` (`MAIN ASSY`), `Q200..Q202`/`D200..D202` monitor `3` digital rails (`V+5R1D`, `V+4R2D`, `V+3R3D`) and drive `Q207` (`FAULT_DET` $\rightarrow$ `IC8005` pin `26`). Any fault pulling `FAULT_DET` LOW for `400 ms` causes `IC8005` (`M1 uCOM`) to drop `V+12SW_CONT` (`Q209`) and blink `D9201` (`WAKE UP` LED) red `[OBSERVED-SCHEMATIC]`.
- **Hidden Factory Debug Pads (`DWX3864`):** Besides `GPIO6_IO00/01` (`M4`/`M5`), `DWX3864` carries unpopulated test pads for `uSDHC2` (`T1/R6/F19/C21/A22/E20/A23/B22`), `JTAG` (`H6/H5/G5/G6/C3/C2`), and `UART1` (`M1/M3`) `[OBSERVED-SCHEMATIC]`.

---

## 3. Critical Kernel Bug: `gpiodrv.c:151-178` Direction-Flipping on `read()` (`H-05`)

In Pioneer's kernel driver `linux-3.0.101/arch/arm/mach-mx6/gpiodrv.c:151-178`, `chardev_read()` unconditionally calls `gpio_request(gpio, "gpiodrv")` followed by `gpio_direction_input(gpio)` before sampling `gpio_get_value(gpio)` `[OBSERVED-FW-STATIC]`:

```c
/* linux-3.0.101/arch/arm/mach-mx6/gpiodrv.c:151-178 */
static ssize_t chardev_read(struct file *file, char __user *buf, size_t count, loff_t *ppos) {
    int gpio = (int)*ppos;
    ...
    gpio_request(gpio, "gpiodrv");
    gpio_direction_input(gpio);  /* <-- FORCES OUTPUT PIN TO FLOATING INPUT! */
    val = gpio_get_value(gpio);
    ...
}
```

### The `H-05` Protected Write-Only Pin Set: `{5, 93, 126, 133, 134}`

Calling `read()` on any of these `5` pins breaks hardware control `[OBSERVED-FW-STATIC]`, `[OBSERVED-HW-LIVE]`:
- **`93` (`GPIO3_IO29 POWER_OFF`):** Releasing the output latch drops regulator hold voltage and **abruptly cuts electrical power** to the SP-16.
- **`126` (`GPIO4_IO30 ADDA_xRST`):** Floating the codec reset line resets `AK4458VN` / `AK4452` / `AK5386VT`.
- **`133` (`GPIO5_IO05 SEL_xDSF/THRU`):** Floats `RY6200` + `RY5400`, causing filter relay chatter or audio dropouts.
- **`134` (`GPIO5_IO06 LMT_xOFF/ON`):** Floats the analog limiter control line.
- **`5` (`GPIO1_IO05 MIDI_PASS`):** Floats the `IC3201` DIN MIDI THRU gate.

> [!NOTE]
> **Pin `159` (`XREADY2`):** Because `subucom_spi.c` claims GPIO `159` (`0x9f`) exclusively in `live_sampler_spi_device_init`, `gpiodrv` `read()` on pin `159` returns `-EFAULT` (`errno 14`) `[OBSERVED-HW-LIVE]`. For passive read-only inspection of all GPIOs without mutating pad directions, mount `debugfs` (`mount -t debugfs none /sys/kernel/debug`) and read `/sys/kernel/debug/gpio` `[OBSERVED-HW-LIVE]`.

---

## 4. Safe Userspace Write-Only Shadowing Wrapper (`H-05`)

```c
#include <fcntl.h>
#include <stdint.h>
#include <stdbool.h>
#include <unistd.h>

#define GPIO_PIN_MIDI_PASS  5
#define GPIO_PIN_POWER_OFF  93
#define GPIO_PIN_CODECS_RST 126
#define GPIO_PIN_SEL_DSF    133
#define GPIO_PIN_LIMITER    134

typedef struct {
    int  fd;
    bool dsf_inserted;
    bool limiter_enabled;
    bool midi_pass;
} sp16_gpio_manager_t;

static bool sp16_gpio_is_h05_protected(int pin) {
    return (pin == GPIO_PIN_MIDI_PASS  ||
            pin == GPIO_PIN_POWER_OFF  ||
            pin == GPIO_PIN_CODECS_RST ||
            pin == GPIO_PIN_SEL_DSF    ||
            pin == GPIO_PIN_LIMITER);
}

int sp16_gpio_init(sp16_gpio_manager_t *mgr) {
    mgr->fd = open("/dev/gpiodrv", O_RDWR | O_CLOEXEC);
    if (mgr->fd < 0) return -1;
    mgr->dsf_inserted = false;
    mgr->limiter_enabled = false;
    mgr->midi_pass = false;
    return 0;
}

int sp16_gpio_set_pin(sp16_gpio_manager_t *mgr, int pin, bool high) {
    if (mgr->fd < 0) return -1;
    if (lseek(mgr->fd, (off_t)pin, SEEK_SET) == (off_t)-1) return -1;
    uint8_t val = high ? 1u : 0u;
    return (write(mgr->fd, &val, 1) == 1) ? 0 : -1;
}

int sp16_gpio_read_input_only(sp16_gpio_manager_t *mgr, int pin) {
    if (sp16_gpio_is_h05_protected(pin)) {
        return -1; /* H-05 Safety Guard: REFUSED */
    }
    if (mgr->fd < 0) return -1;
    if (lseek(mgr->fd, (off_t)pin, SEEK_SET) == (off_t)-1) return -1;
    uint8_t val = 0;
    if (read(mgr->fd, &val, 1) != 1) return -1;
    return val;
}

void sp16_gpio_close(sp16_gpio_manager_t *mgr) {
    if (mgr->fd >= 0) close(mgr->fd);
}
```
