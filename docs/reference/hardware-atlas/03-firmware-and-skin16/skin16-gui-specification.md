# Skin16 Declarative GUI Grammar Specification

> **Epistemic Taxonomy (`ADR-022`):** `[OBSERVED-FW-STATIC]` = `EP085_Main_R` `CsvSkinParser` & `rootfs2` assets | `[OBSERVED-HW-LIVE]` = Megasonda `D7` asset verification (`2,000` assets) | `[DERIVED]` = Clean-room parsing & preservation rules.

The user interface of the Pioneer DJ TORAIZ SP-16 (`v1.60`, `Rev.6550`) is defined in the declarative **`skin16`** layout system located under `/root/gui/Resource/skin16/` (`rootfs2.tar.gz`). Live inspection (`Megasonda D7`) and static analysis confirm exactly **`2,000` UI assets**: **`91` layout CSVs (`LS_L_*.csv`)**, **`2` auxiliary CSVs** (`LS_ColorList.csv`, `LS_TextList.csv`), and **`1,907` PNG sprites** (`picture/p*.png`) `[OBSERVED-FW-STATIC]`, `[OBSERVED-HW-LIVE]`.

---

## 1. Encoding & File Format Rules

> [!IMPORTANT]
> **MANDATORY UTF-16LE ENCODING WITH BOM (`0xFF 0xFE`):**
> All `93` CSV files in `/root/gui/Resource/skin16/` are encoded in **UTF-16 Little Endian with a Byte Order Mark (`0xFF 0xFE`)** `[OBSERVED-FW-STATIC]`. `CsvSkinParser::parseLine` in `EP085_Main_R` reads 16-bit wide character streams; saving a modified CSV in UTF-8 or ASCII causes screen parsing failure at boot `[OBSERVED-FW-STATIC]`.

---

## 2. Declarative CSV Grammar (`9-Slice` & Procedural Widgets)

Each layout CSV defines hierarchical widgets, 9-slice tiled buttons/frames, procedural drawing areas, and typography boxes inside the **`800 × 480` WVGA** display coordinate space `[OBSERVED-FW-STATIC]`.

### Standard Header

Every layout file starts with two fixed header rows `[OBSERVED-FW-STATIC]`:

```csv
 , ,座標値, ,サイズ, ,
パーツ名称,不透明度 [%],X,Y,X,Y,
```

*(Columns: Part Name, Opacity %, Origin X, Origin Y, Width, Height.)*

### Record Prefixes & `EP085_Main_R` Class Binding `[OBSERVED-FW-STATIC]`

| Prefix / Marker | Full Pattern | `EP085_Main_R` Class | Visual Role & Behavior |
| :--- | :--- | :--- | :--- |
| **`■ref_`** | `■ref_<id>_L_<layout>` | `SkinLoadableWidget::applyRefs` | **Sub-Layout Inclusion:** Embeds another CSV layout (e.g., `■ref_1_L_100` status bar; `■ref_1..16_L_261` in `LS_L_260` for 16 mixer strips). |
| **`■ft_`** | `■ft_<id>_p<png>_<name>` | `SkinLoadableImageComponent` | **Frame Tiled (9-Slice):** Stretches central area via 9 border sprites (`_tl`, `_tc`, `_tr`, `_cl`, `_cc`, `_cr`, `_bl`, `_bc`, `_br`). |
| **`■bt_`** | `■bt_<id>_p<png>_<name>` | `SkinLoadableButton` | **Button Tiled (Interactive 9-Slice):** Tactile button with hit-box `(X, Y, W, H)` and states `_1nrm`, `_2slc`, `_3fcs`. |
| **`■ot_`** | `■ot_<id>_p<png>_<name>` | `SkinLoadableImageComponent` | **Other Tiled (3-Slice):** Horizontal/vertical scalable bars (`_l`, `_c`, `_r`) for sliders and scrollbars. |
| **`■f_`** | `■f_<id>_p<png>_<name>` | `SkinLoadableImageComponent` | **Fixed Frame / Sprite:** Static PNG rendered at exact pixel dimensions without stretching. |
| **`■b_`** | `■b_<id>_p<png>_<name>` | `SkinLoadableButton` | **Fixed Button:** Single-sprite tactile button (e.g., `p0396_closebtn`). |
| **`■o_`** | `■o_<id>_p<png>_<name>` | `SkinLoadableImageComponent` | **Other Fixed Sprite:** Static status icons (MIDI CC, USB). |
| **`■da_`** | `■da_<id>_<desc>` | `SkinLoadableDrawing::applyDraw` | **Dynamic Draw Area (`da_`):** Real-time C++ procedural canvas (waveforms, peak meters, step playheads). |
| **`■ds_`** | `■ds_<id>_c<color>` | `SkinLoadableDrawing` | **Draw Static (`ds_`):** Solid rectangle/line using `LS_ColorList.csv` ID (`c004`, `c012`). |
| **`■df_`** | `■df_<id>_c<color>_t<w>` | `SkinLoadableDrawing` | **Draw Frame (`df_`):** Outlined rectangular stroke of width `t<w>` px using color `c<color>`. |
| **`●l_`** / **`●c_`** | `●l_<id>_<desc>` / `●c_<id>_<desc>` | `SkinLoadableLabel` | **Left / Center Text Label:** Styled via `LS_TextList.csv`. |
| **`●bl_`** / **`●bc_`** | `●bl_<id>_<desc>` / `●bc_<id>_<desc>` | `SkinLoadableLabel` | **Button Left / Center Text:** Label aligned inside interactive buttons. |

---

## 3. Master `800 × 480` WVGA Layout Rules

Operational screens follow a consistent 4-tier vertical grid aligned with physical hardware controls `[OBSERVED-FW-STATIC]`:

```text
0 px  +--------------------------------------------------------------------------+
      | 1. Top Status Bar (LS_L_100.csv): Title, Clock, Play/Rec, Link (800 x 26)|
26 px +--------------------------------------------------------------------------+
      | 2. Navigation Sub-Header (LS_L_110_1.csv): BPM, Bar, Mode Tabs (764 x 50)|
76 px +--------------------------------------------------------------------------+
      |                                                                          |
      | 3. Main Interactive Work Area (764 x 315)                                |
      |    - Home 16 Pads (LS_L_200) | Mixer 16 Channels (LS_L_260 / LS_L_261)   |
      |    - Step Sequencer (LS_L_630) | Live Sampling (LS_L_700 / LS_L_700_1)   |
      |                                                                          |
391 px+--------------------------------------------------------------------------+
      | 4. Bottom Dock: 6 Hardware Parameter Encoders (LS_L_120.csv + 6x L_121)  |
480 px+--------------------------------------------------------------------------+
      0 px                                                                      800 px
```

- **6-Encoder Physical Alignment (`LS_L_120.csv` + `LS_L_121.csv`):** Positioned at `Y = 391`, height `89 px`, with six `87 × 75 px` cells at $X \in \{11, 150, 288, 426, 564, 702\}$ directly above the 6 rotary encoders on `PARA ASSY (DWX3874)` `[OBSERVED-FW-STATIC]`.

---

## 4. Layout Inventory (`91` Screens), Palette & Typography

1. **Global Chrome (`LS_L_100`..`199`):** `100` status bar, `110_1`/`113` nav headers, `120`/`121` encoder dock, `180..185` modals & on-screen keyboards `[OBSERVED-FW-STATIC]`.
2. **Performance & Home (`LS_L_200`..`250`):** `200` + `201_1` 4×4 Track Grid (`170 × 64 px` per pad), `250`/`250_1` Pro DJ Link & Sync `[OBSERVED-FW-STATIC]`.
3. **Mixer & Output Routing (`LS_L_260`..`265`):** `260` + `16 × 261` (`33 × 283 px` strips), `264` + `16 × 265` bus assigner `[OBSERVED-FW-STATIC]`.
4. **Effects & Modulation (`LS_L_300`..`360`):** Insert/Master FX and Prophet-6 DSF screens (`310`, `600`, `610..618`, `664` Ribbon) `[OBSERVED-FW-STATIC]`.
5. **Browser & Files (`LS_L_400`..`450`):** Sample/project browser `[OBSERVED-FW-STATIC]`.
6. **Sequencer, Scenes & Sampling (`LS_L_500`..`700_1`):** `630` step sequencer, `700`/`700_1` waveform & slice editor `[OBSERVED-FW-STATIC]`.

- **Colors (`LS_ColorList.csv`) & Typography (`LS_TextList.csv`):** `74` color IDs (`c031` green, `c032` amber, `c033` red peak, `c051..c066` 16 pad colors) and `32` text styles rendered with `/root/gui/pdj/fontdata/decker.ttf` `[OBSERVED-FW-STATIC]`.

---

## 5. Touch Pro Deprecation Note (`EP-10..13` HTTP `410`)

> [!NOTE]
> **Touch Pro Retirement (`HTTP 410 DEPRECATED_ENDPOINT`):** Legacy studio Touch Pro routes **`EP-10..13`** (`/api/v1/skin16/catalog`, `/api/v1/skin16/layout`, `/api/v1/skin16/asset`, `/api/v1/skin16/touch-pro/build`) and the `build-touch-pro-kit` CLI command have been permanently deprecated (`HTTP 410 DEPRECATED_ENDPOINT` / exit code `1` `COMMAND_DEPRECATED`) `[OBSERVED-FW-STATIC]`. The `skin16` CSVs, PNG sprites, and `skin16-to-code-map.json` index are preserved **strictly as a read-only study corpus** for firmware architecture research and Atlas verification `[DERIVED]`.
