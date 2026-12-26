# SP16:LIVE v3 — Complete Screen, Popup, Parameter & Groovebox Workflow Catalog

Self-contained functional capability atlas for **Antigravity Cloud Remote Agents** implementing `sp16-ui`, `sp16-model`, `sp16-seq`, and `sp16-sim`.
Preserves 100% of the SP-16's established instrument depth (**45 unique screens / 53 corpus records**, **42 popups**, **196 parameters** + **33-type studio FX catalogue**) refactored cleanly into the **`16×16×16` multi-rack v3 10-surface Chrome** (`52 px` Header + `364 px` Body + `64 px` Footer, strictly `<= 1` modifier 1-hand ergonomics).

> **SSOT Alignment:** Whenever legacy screen/param names (`scene`, `IMPORT RACK`) collide with v3 canonical terminology, enforce **Rack** (`R01..R16`), **`.sixteen` CBOR v2** (`manifest.cbor`, `project.cbor`, `scene-01.cbor..scene-16.cbor`), and **10-surface v3 navigation** defined in [`PRD-SP16LIVE-V3-RUST.md`](../../00-inception/PRD-SP16LIVE-V3-RUST.md).

---

## 1. v3 10-Surface Consolidation Map (45+ Legacy Views -> Zero-Clutter Pro UI)

| # | v3 Primary Surface / Sheet | Physical Shortcut / Navigation | Legacy Screens Subsumed (`id`) |
| :---: | :--- | :--- | :--- |
| 1 | **Home / Perform** | `HOME` (<= 1 frame, 0 ms delay) / `[PERF]` | `home`, `bpmQuantize` |
| 2 | **Track View** (6-node horizontal strip `[SRC]->[ADSR]->[LFO]->[FX1]->[FX2]->[FX3]`) | `[TRK]` / `SHIFT + TRACK` | `track.menu`, `track.playback`, `track.playback.setSlice`, `track.playback.setScale`, `track.ampEnvelope`, `track.lfo`, `track.plugin`, `track.note`, `track.cc1`, `track.cc2`, `track.setScaleMidi` |
| 3 | **Unified `FxPickerSheet`** | Tap `FX1/2/3`, `Send FX`, `Master FX` | `fx.select`, `fx.pluginSelect` |
| 4 | **Unified `SampleBrowser` (Live Kit-Build)** | `[BROWSE]` / `SAMPLING -> BROWSE` | `track.browse` (stays open across `PAD 1..16`) |
| 5 | **2-Level Mixer (`[RACKS 1-16]` & `[Rxx · TRACKS]`)** | `[MIX]` / `SHIFT + SCENE` | `mixer`, `mixer.afs` (integrated P6 card + arbitration modal) |
| 6 | **FX & Buses (`Send A`, `Send B`, `Master`, `Rack Chain`)** | `[FX]` | `device.fx`, `device.matrix`, `xyfx` |
| 7 | **Sequencer + Length/Polymeter** | `PATTERN` / `SHIFT + PATTERN` / `[SEQ]` | `track.sequence`, `track.motion` |
| 8 | **Arranger (Visual `4×4` Rack Mask)** | `[SONG]` | `arranger` (replaces raw `uint16` mask w/ visual `R01..R16` toggles) |
| 9 | **Sampling (Live / Wave Edit / Resample)** | `SAMPLING` | `sampling.live`, `sampling.edit` |
| 10 | **Utility, Project & 5-Point Touch Cal** | `[⚙]` / `SHIFT + HOME` | `project*`, `utility.*` (`audio`, `midi`, `midiPorts`, `channelMap*`, `controllers`, `display`, `touchCalibration`, `pads`, `touchStrip.user1/2`, `playback`, `sync`, `library`, `system`, `keyboardMap`, `info`) |

---

## 2. Complete Screen Inventory (45 Unique Screens / 53 Corpus Records)

| Screen ID | Display Title | Parent | Body Layout & Component | Bound Parameters |
| :--- | :--- | :--- | :--- | :--- |
| `arranger` | ARRANGER | `home` | `RailContentMeter` (`DataTable`) | `arrangement.row.bpm`, `arrangement.row.pattern`, `arrangement.row.repeat`, `arrangement.row.scene`, `project.headphoneVolume`, `project.masterVolume` |
| `device.fx` | DEVICE CHAIN FX | `home` | `Full` (`EffectPanel`) | - |
| `device.matrix` | BUSES | `home` | `Full` (`DeviceMatrix`) | - |
| `home` | HOME | `-` | `Full` (`TrackTile`) | - |
| `mixer` | MIXER | `home` | `Full` (`ChannelStrip`) | - |
| `mixer.afs` | ANALOG FILTER | `mixer` | `Full` (`AfsProcessorPage`) | - |
| `project` | PROJECT | `home` | `Full` (`ProjectList`) | `project.open` |
| `project.delete` | DELETE PROJECT | `project` | `Full` (`ProjectTable`) | `project.importScene` |
| `project.importScene` | IMPORT RACK | `project` | `Full` (`ProjectTable`) | - |
| `project.open` | OPEN PROJECT | `project` | `Full` (`ProjectTable`) | `project.delete` |
| `project.renderAudio` | RENDER AUDIO | `project` | `Grid` (`RenderAudio`) | `render.bitDepth`, `render.normalize`, `render.repeats` |
| `sampling.edit` | SAMPLING/EDIT | `track.menu` | `RailMeterContent` (`SamplingEditor`) | `sampling.length`, `sampling.quantize`, `sampling.selEnd`, `sampling.selStart`, `sampling.source`, `sampling.threshold` |
| `sampling.live` | LIVE SAMPLING | `track.menu` | `RailMeterContent` (`RingView`) | `live.length`, `live.loopAfterRec`, `live.nudge`, `live.saveTo`, `live.track`, `project.monitorVolume` |
| `track.ampEnvelope` | AMP ENVELOPE | `track.menu` | `RailContent` (`EnvelopeEditor`) | `env.attack`, `env.decay`, `env.release`, `env.sustain`, `env.velocity`, `track.triggerMode` |
| `track.browse` | BROWSE | `track.menu` | `RailContent` (`ListTable`) | `browse.filterType`, `browse.info`, `browse.loadTo`, `browse.preview`, `browse.previewVolume`, `browse.sort` |
| `track.cc1` | MIDI CC1 | `track.menu` | `Full` (`CcCards`) | `track.cc2` |
| `track.cc2` | MIDI CC2 | `track.menu` | `Full` (`CcCards`) | - |
| `track.lfo` | LFO | `track.menu` | `RailContent` (`LfoGraph`) | `lfo.depth`, `lfo.destination`, `lfo.phase`, `lfo.shape`, `lfo.speed` |
| `track.menu` | TRACK MENU | `home` | `Full` (`TrackPanel`) | - |
| `track.motion` | MOTION | `track.menu` | `Full` (`MotionEditor`) | `motion.step` |
| `track.note` | MIDI NOTE | `track.menu` | `Full` (`PianoKeyboard`) | `track.cc1` |
| `track.playback` | PLAYBACK | `track.menu` | `RailContent` (`WaveformEditor`) | `playback.length`, `playback.loop`, `playback.loopStart`, `playback.pitch`, `playback.start`, `track.triggerMode` |
| `track.playback.setScale` | SET SCALE | `track.playback` | `RailContent` (`ScaleMap`) | `playback.stretch`, `scale.key`, `scale.window`, `track.menu`, `track.setScaleMidi` |
| `track.playback.setSlice` | SET SLICE | `track.playback` | `RailContent` (`SliceEditor`) | `slice.area`, `slice.colour`, `slice.end`, `slice.position`, `slice.selected`, `slice.start` |
| `track.plugin` | PLUGIN | `track.menu` | `Full` (`PluginPage`) | `plugin.k1`, `plugin.k2`, `plugin.k3`, `plugin.k4`, `plugin.k5`, `plugin.k6` |
| `track.sequence` | SEQUENCE | `track.menu` | `Grid` (`StepGrid`) | `seq.offset`, `seq.retriggerCount`, `seq.retriggerSpeed`, `seq.shift`, `seq.shiftArea`, `seq.transpose` |
| `track.setScaleMidi` | SET SCALE | `track.menu` | `RailContent` (`ScaleMap`) | `midi.scale.area`, `midi.scale.root` |
| `utility.audio` | AUDIO | `utility` | `Full` (`SettingsList`) | - |
| `utility.audio` | AUDIO | `utility` | `Full` (`SettingsList`) | - |
| `utility.channelMapIn` | CHANNEL MAPPING (MIDI IN) | `utility.midi` | `Full` (`SettingsList`) | - |
| `utility.channelMapOut` | CHANNEL MAPPING (MIDI OUT) | `utility.midi` | `Full` (`SettingsList`) | - |
| `utility.controllers` | CONTROLLERS | `utility.midi` | `Full` (`ControllersPage`) | `utility.keyboardMap`, `utility.system` |
| `utility.display` | DISPLAY | `utility` | `Full` (`SettingsList`) | - |
| `utility.display` | DISPLAY | `utility` | `Full` (`SettingsList`) | - |
| `utility.info` | INFO | `utility` | `Full` (`SettingsList`) | - |
| `utility.info` | INFO | `utility` | `Full` (`SettingsList`) | - |
| `utility.keyboardMap` | KEYBOARD MAP | `utility.system` | `Full` (`KeyboardMapPage`) | - |
| `utility.library` | LIBRARY LOCATIONS | `utility.system` | `Full` (`SettingsList`) | - |
| `utility.midi` | MIDI | `utility` | `Full` (`SettingsList`) | - |
| `utility.midi` | MIDI | `utility` | `Full` (`SettingsList`) | - |
| `utility.midiPorts` | MIDI PORTS | `utility.midi` | `Full` (`SettingsList`) | - |
| `utility.pads` | PADS | `utility` | `Full` (`SettingsList`) | - |
| `utility.pads` | PADS | `utility` | `Full` (`SettingsList`) | - |
| `utility.playback` | PLAYBACK | `utility` | `Full` (`SettingsList`) | - |
| `utility.playback` | PLAYBACK | `utility` | `Full` (`SettingsList`) | - |
| `utility.sync` | SYNC | `utility` | `Full` (`SettingsList`) | - |
| `utility.sync` | SYNC | `utility` | `Full` (`SettingsList`) | - |
| `utility.system` | SYSTEM | `utility` | `Full` (`SettingsList`) | - |
| `utility.system` | SYSTEM | `utility` | `Full` (`SettingsList`) | - |
| `utility.touchCalibration` | TOUCH PANEL CALIBRATION | `utility.display` | `Full` (`TouchCalibration`) | - |
| `utility.touchStrip.user1` | TOUCH STRIP SETTING (USER1) | `utility.pads` | `RailContent` (`TouchStripSetting`) | `ribbon.userBottom`, `ribbon.userTop`, `utility.touchStrip.user2` |
| `utility.touchStrip.user2` | TOUCH STRIP SETTING (USER2) | `utility.pads` | `RailContent` (`TouchStripSetting`) | `ribbon.userBottom`, `ribbon.userTop` |
| `xyfx` | XY FX | `home` | `Full` (`XyFx`) | - |

---

## 3. Complete Modal Popup & Sheet Inventory (42 Popups)

| Popup ID | Title | Logical Surface Category |
| :--- | :--- | :--- |
| `as1.bankSelect` | BANK SELECT | `popups/TrackPopups` |
| `as1.progChange` | PROG CHANGE | `popups/TrackPopups` |
| `bpmQuantize` | BPM/QUANTIZE | `screens/bpmquantize/BpmQuantizeScreen` |
| `browse.filterType` | FILTER TYPE | `popups/TrackScreenPopups` |
| `confirm.deleteScene` | DELETE RACK | `popups/CopyTargetPopup` |
| `confirm.deleteTrack` | DELETE TRACK | `popups/CopyTargetPopup` |
| `env.setting` | SETTING | `popups/TrackScreenPopups` |
| `fx.pluginSelect` | SELECT EFFECT PLUGIN | `popups/FxSelect` |
| `fx.select` | SELECT FX | `popups/FxSelect` |
| `lfo.destination` | DESTINATION | `popups/TrackScreenPopups` |
| `lfo.setting` | SETTING | `popups/TrackScreenPopups` |
| `lfo.shape` | SHAPE | `popups/TrackScreenPopups` |
| `midi.bankSelect` | BANK SELECT | `popups/TrackPopups` |
| `midi.progChange` | PROG CHANGE | `popups/TrackPopups` |
| `midi.scale.type` | SCALE | `popups/TrackScreenPopups` |
| `motion.addParameter` | ADD PARAMETER | `popups/TrackScreenPopups` |
| `playback.sampleEdit` | EDIT SAMPLE | `popups/TrackScreenPopups` |
| `plugin.presets` | PRESETS | `screens/plugin/PluginPresets` |
| `plugin.select` | SELECT PLUGIN | `popups/TrackPopups` |
| `sampling.editList` | SETTING | `popups/TrackScreenPopups` |
| `sampling.editList` | Unsaved recording | `popups/TrackScreenPopups` |
| `sampling.editList` | EDIT | `popups/TrackScreenPopups` |
| `sampling.saveSelection` | SAVE SELECTION | `popups/TrackScreenPopups` |
| `sampling.source` | SAMPLING SOURCE | `popups/SourcePopup` |
| `scale.type` | SCALE | `popups/TrackScreenPopups` |
| `scene.copyToScene` | COPY RACK TO | `popups/CopyTargetPopup` |
| `slice.grid` | GRID SLICE | `popups/TrackScreenPopups` |
| `track.copyToScene` | COPY TRACK TO RACKS | `popups/CopyTargetPopup` |
| `track.copyToTrack` | COPY TRACK TO | `popups/CopyTargetPopup` |
| `track.midiChannel` | SELECT CH | `popups/TrackPopups` |
| `track.source` | THRU SOURCE | `popups/SourcePopup` |
| `track.type` | TRACK TYPE | `popups/TrackPopups` |
| `utility.channelMapReset.in` | CHANNEL MAPPING RESET | `popups/UtilityPopups` |
| `utility.channelMapReset.out` | CHANNEL MAPPING RESET | `popups/UtilityPopups` |
| `utility.confirm.massStorage` | USB MASS STORAGE MODE | `popups/UtilityPopups` |
| `utility.controllers.learnControl` | LOGICAL CONTROL | `popups/UtilityPopups` |
| `utility.controllers.profile` | PROFILE | `popups/UtilityPopups` |
| `utility.library.add` | ADD LOCATION | `popups/UtilityPopups` |
| `utility.library.remove` | LIBRARY LOCATIONS | `popups/UtilityPopups` |
| `utility.touchStrip.delete` | DELETE | `popups/UtilityPopups` |
| `utility.touchStrip.pitchRange` | TOUCH STRIP SETTING (PITCH RANGE) | `popups/PitchRange` |
| `utility.touchStrip.select` | SELECT PARAMETER | `popups/UtilityPopups` |

---

## 4. Complete Parameter Catalogue (196 Named Parameters + `kLockable`/`LFO`/`Strip` Flags)

| Param ID | Canonical Key | Label | Group | Type | Range | MIDI CC | Scope | Flags |
| :--- | :--- | :--- | :--- | :--- | :--- | :---: | :--- | :--- |
| `TrackType` | `track.type` | TRACK TYPE | TRACK | `Enum` | `0..4` | - | `Track` | `-` |
| `TrackTriggerMode` | `track.triggerMode` | TRIGGER MODE | TRACK | `Enum` | `0..2` | 16 | `Track` | `kLockable` |
| `TrackChoke` | `track.choke` | CHOKE | TRACK | `Integer` | `0..8` | - | `Track` | `-` |
| `TrackVolume` | `track.volume` | VOLUME | MIXER | `Integer` | `0..127` | 7 | `Track` | `kLockable | kLfoTarget | kStripTarget` |
| `TrackPan` | `track.pan` | PAN | MIXER | `Integer` | `-64..64` | 10 | `Track` | `kLockable | kLfoTarget | kStripTarget | kBipolar` |
| `TrackMute` | `track.mute` | MUTE | MIXER | `Bool` | `0..1` | 18 | `Track` | `kLockable` |
| `TrackSolo` | `track.solo` | SOLO | MIXER | `Bool` | `0..1` | - | `Track` | `-` |
| `TrackMuteMode` | `track.muteMode` | MUTE MODE | MIXER | `Enum` | `0..1` | - | `Track` | `-` |
| `TrackColour` | `track.colour` | PAD COLOR | TRACK | `Integer` | `0..15` | - | `Track` | `-` |
| `TrackInput` | `track.input` | SOURCE | THRU | `Integer` | `0..51` | - | `Track` | `-` |
| `TrackThruBypass` | `track.thruBypass` | BYPASS | THRU | `Bool` | `0..1` | - | `Track` | `-` |
| `TrackMotionRec` | `track.motionRec` | MOTION REC | TRACK | `Bool` | `0..1` | - | `Track` | `-` |
| `TrackOutput` | `track.output` | OUT ASSIGN | ROUTING | `Enum` | `0..12` | - | `Track` | `-` |
| `PlaybackStart` | `playback.start` | START | PLAYBACK | `Frames` | `0..2.0e9` | 21 | `Track` | `kLockable` |
| `PlaybackLoopStart` | `playback.loopStart` | LOOP START | PLAYBACK | `Frames` | `0..2.0e9` | 22 | `Track` | `kLockable` |
| `PlaybackLength` | `playback.length` | LENGTH | PLAYBACK | `Frames` | `0..2.0e9` | 23 | `Track` | `kLockable` |
| `PlaybackPitch` | `playback.pitch` | PITCH | PLAYBACK | `Continuous` | `-24..24` | 20 | `Track` | `kLockable | kLfoTarget | kStripTarget | kBipolar` |
| `PlaybackStretch` | `playback.stretch` | TIME STRETCH | PLAYBACK | `Enum` | `0..2` | 14 | `Track` | `kLockable` |
| `PlaybackLoop` | `playback.loop` | LOOP | PLAYBACK | `Bool` | `0..1` | 15 | `Track` | `kLockable` |
| `PlaybackReverse` | `playback.reverse` | REVERSE | PLAYBACK | `Bool` | `0..1` | - | `Track` | `kLockable` |
| `PlaybackBypass` | `playback.bypass` | BYPASS | PLAYBACK | `Bool` | `0..1` | - | `Track` | `-` |
| `SliceNumber` | `slice.number` | SLICE | SLICE | `Integer` | `0..63` | - | `Track` | `kLockable | kLockOnly` |
| `EnvAttack` | `env.attack` | ATTACK | AMP ENV | `Integer` | `0..127` | 27 | `Track` | `kLockable | kLfoTarget` |
| `EnvHold` | `env.hold` | HOLD | AMP ENV | `Integer` | `0..128` | 28 | `Track` | `kLockable | kLfoTarget` |
| `EnvRelease` | `env.release` | RELEASE | AMP ENV | `Integer` | `0..128` | 29 | `Track` | `kLockable | kLfoTarget` |
| `EnvVelocity` | `env.velocity` | VELOCITY | AMP ENV | `Integer` | `0..127` | 26 | `Track` | `kLockable | kLfoTarget | kStripTarget` |
| `EnvVelocitySensitive` | `env.velocitySensitive` | VELOCITY | AMP ENV | `Bool` | `0..1` | - | `Track` | `-` |
| `EnvSync` | `env.sync` | SYNC | AMP ENV | `Bool` | `0..1` | - | `Track` | `-` |
| `EnvRetrigger` | `env.retrigger` | RETRIGGER | AMP ENV | `Bool` | `0..1` | - | `Track` | `-` |
| `EnvAttackCurve` | `env.attackCurve` | ATTACK CURVE | AMP ENV | `Enum` | `0..1` | - | `Track` | `-` |
| `EnvReleaseCurve` | `env.releaseCurve` | RELEASE CURVE | AMP ENV | `Enum` | `0..1` | - | `Track` | `-` |
| `EnvBypass` | `env.bypass` | BYPASS | AMP ENV | `Bool` | `0..1` | - | `Track` | `-` |
| `EnvDecay` | `env.decay` | DECAY | AMP ENV | `Integer` | `0..127` | - | `Track` | `kLfoTarget` |
| `EnvSustain` | `env.sustain` | SUSTAIN | AMP ENV | `Integer` | `0..127` | - | `Track` | `kLfoTarget` |
| `SeqRetriggerCount` | `seq.retriggerCount` | RETRIGGER CNT | SEQUENCE | `Integer` | `1..16` | 55 | `Track` | `kLockable` |
| `SeqRetriggerSpeed` | `seq.retriggerSpeed` | RETRIGGER SPD | SEQUENCE | `Enum` | `0..5` | 56 | `Track` | `kLockable` |
| `SeqOffset` | `seq.offset` | OFF SET | SEQUENCE | `Integer` | `-24..24` | 54 | `Track` | `kLockable | kBipolar` |
| `SeqShiftArea` | `seq.shiftArea` | SHIFT AREA | SEQUENCE | `Enum` | `0..1` | - | `Track` | `-` |
| `SeqTranspose` | `seq.transpose` | TRANSPOSE | SEQUENCE | `Integer` | `-24..24` | - | `Track` | `kBipolar` |
| `SeqStepProb` | `seq.stepProb` | STEP PROB | SEQUENCE | `Integer` | `0..100` | - | `Track` | `kLfoTarget` |
| `SeqStepMute` | `seq.stepMute` | STEP MUTE | SEQUENCE | `Bool` | `0..1` | - | `Track` | `kLfoTarget` |
| `ScaleType` | `scale.type` | SCALE | SCALE | `Enum` | `0..21` | - | `Track` | `-` |
| `ScaleKey` | `scale.key` | KEY SHIFT | SCALE | `Integer` | `-12..12` | - | `Track` | `kBipolar` |
| `ScaleWindow` | `scale.window` | AREA | SCALE | `Integer` | `-24..12` | - | `Track` | `kBipolar` |
| `MidiScaleType` | `midi.scale.type` | SCALE | SCALE | `Enum` | `0..21` | - | `Track` | `-` |
| `MidiScaleArea` | `midi.scale.area` | AREA | SCALE | `Integer` | `-24..12` | - | `Track` | `kBipolar` |
| `MidiScaleRoot` | `midi.scale.root` | ROOT NOTE | SCALE | `Note` | `0..119` | - | `Track` | `-` |
| `SendChannel` | `send.channel` | SEND TO | MIXER | `Integer` | `0..1` | - | `Track` | `-` |
| `SendAmount` | `send.amount` | SEND AMOUNT | MIXER | `Integer` | `0..127` | 17 | `Track` | `kLockable | kLfoTarget | kStripTarget` |
| `SendAmountB` | `send.amountB` | SEND B | MIXER | `Integer` | `0..127` | - | `Track` | `kLfoTarget | kStripTarget` |
| `LfoSpeed` | `lfo.speed` | SPEED | LFO | `Continuous` | `0..127` | 60 | `Track` | `kLockable` |
| `LfoDepth` | `lfo.depth` | DEPTH | LFO | `Integer` | `0..127` | 61 | `Track` | `kLockable` |
| `LfoPhase` | `lfo.phase` | PHASE OFFSET | LFO | `Integer` | `0..127` | 62 | `Track` | `kLockable` |
| `LfoShape` | `lfo.shape` | SHAPE | LFO | `Enum` | `0..7` | - | `Track` | `-` |
| `LfoTriggerMode` | `lfo.triggerMode` | MODE | LFO | `Enum` | `0..2` | - | `Track` | `-` |
| `LfoTriggerOn` | `lfo.triggerOn` | TRIGGER ON | LFO | `Enum` | `0..2` | - | `Track` | `-` |
| `LfoSync` | `lfo.sync` | SYNC | LFO | `Bool` | `0..1` | - | `Track` | `-` |
| `LfoRandomSeeds` | `lfo.randomSeeds` | RANDOM START | LFO | `Integer` | `0..127` | - | `Track` | `-` |
| `LfoBypass` | `lfo.bypass` | BYPASS | LFO | `Bool` | `0..1` | - | `Track` | `-` |
| `MidiNote` | `midi.note` | NOTE | MIDI NOTE | `Note` | `0..119` | - | `Track` | `kLockable | kLfoTarget` |
| `MidiNote2` | `midi.note2` | NOTE2 | MIDI NOTE | `Integer` | `-127..127` | - | `Track` | `kLockable | kBipolar` |
| `MidiNote3` | `midi.note3` | NOTE3 | MIDI NOTE | `Integer` | `-127..127` | - | `Track` | `kLockable | kBipolar` |
| `MidiNote4` | `midi.note4` | NOTE4 | MIDI NOTE | `Integer` | `-127..127` | - | `Track` | `kLockable | kBipolar` |
| `MidiVelocity` | `midi.velocity` | VELOCITY | MIDI NOTE | `Integer` | `0..127` | - | `Track` | `kLockable | kLfoTarget | kStripTarget` |
| `MidiLength` | `midi.length` | LENGTH | MIDI NOTE | `Continuous` | `0.25..64` | - | `Track` | `kLockable | kLfoTarget | kStripTarget` |
| `MidiNoteBypass` | `midi.noteBypass` | NOTE BYPASS | MIDI NOTE | `Bool` | `0..1` | - | `Track` | `-` |
| `MidiPitchBend` | `midi.pitchBend` | PITCH BEND | MIDI CC1 | `Integer` | `-8192..8191` | - | `Track` | `kLockable | kLfoTarget | kStripTarget | kBipolar` |
| `MidiPitchBendActive` | `midi.pitchBendActive` | ACTIVE | MIDI CC1 | `Bool` | `0..1` | - | `Track` | `-` |
| `MidiAftertouch` | `midi.aftertouch` | AFTER TOUCH | MIDI CC1 | `Integer` | `0..127` | - | `Track` | `kLockable | kLfoTarget | kStripTarget` |
| `MidiAftertouchActive` | `midi.aftertouchActive` | ACTIVE | MIDI CC1 | `Bool` | `0..1` | - | `Track` | `-` |
| `MidiCc1Bypass` | `midi.cc1Bypass` | CC1 BYPASS | MIDI CC1 | `Bool` | `0..1` | - | `Track` | `-` |
| `MidiCc2Bypass` | `midi.cc2Bypass` | CC2 BYPASS | MIDI CC2 | `Bool` | `0..1` | - | `Track` | `-` |
| `MidiBankMsb` | `midi.bankMsb` | BANK MSB | BANK/PROG | `Integer` | `0..127` | - | `Track` | `-` |
| `MidiBankLsb` | `midi.bankLsb` | BANK LSB | BANK/PROG | `Integer` | `0..127` | - | `Track` | `-` |
| `MidiProgram` | `midi.program` | PROG CHANGE | BANK/PROG | `Integer` | `0..127` | - | `Track` | `-` |
| `SceneColour` | `scene.colour` | COLOR | SCENE | `Integer` | `-1..15` | - | `Scene` | `-` |
| `SceneBpm` | `scene.bpm` | SCENE BPM | SCENE | `Continuous` | `0..300` | - | `Scene` | `-` |
| `RoutingHeadphone` | `routing.headphone` | HP CUE | ROUTING | `Enum` | `0..12` | - | `Project` | `-` |
| `RoutingFxMode` | `routing.fxMode` | FX MODE | ROUTING | `Enum` | `0..2` | - | `Project` | `-` |
| `ProjectMasterVolume` | `project.masterVolume` | MASTER | MIXER | `Integer` | `0..127` | - | `Project` | `-` |
| `ProjectHeadphoneVolume` | `project.headphoneVolume` | HEADPHONES | MIXER | `Integer` | `0..127` | - | `Project` | `-` |
| `ProjectSendVolume` | `project.sendVolume` | SEND | MIXER | `Integer` | `0..127` | - | `Project` | `kStripTarget` |
| `ProjectSendBVolume` | `project.sendBVolume` | SEND B | MIXER | `Integer` | `0..127` | - | `Project` | `kStripTarget` |
| `ProjectMonitorVolume` | `project.monitorVolume` | MONITOR LEVEL | MIXER | `Integer` | `0..127` | - | `Project` | `-` |
| `ProjectSoftLimiter` | `project.softLimiter` | SOFT LIMIT | MIXER | `Bool` | `0..1` | - | `Project` | `-` |
| `ProjectPlayArrangement` | `project.playArrangement` | ARRANGEMENT | TRANSPORT | `Bool` | `0..1` | - | `Project` | `-` |
| `ProjectSwing` | `project.swing` | SWING | TRANSPORT | `Integer` | `0..75` | - | `Project` | `-` |
| `ProjectTempo` | `project.tempo` | BPM | TRANSPORT | `Continuous` | `40..300` | - | `Project` | `-` |
| `ProjectPatternQuantize` | `project.patternQuantize` | PATTERN QUANTIZE | COMMON | `Enum` | `0..4` | - | `Project` | `-` |
| `ProjectPadQuantize` | `project.padQuantize` | PAD QUANTIZE | COMMON | `Enum` | `0..4` | - | `Project` | `-` |
| `ProjectRecQuantize` | `project.recQuantize` | REC QUANTIZE | COMMON | `Enum` | `0..4` | - | `Project` | `-` |
| `ProjectPadStartsSequence` | `project.padStartsSequence` | PAD STARTS SEQ | COMMON | `Bool` | `0..1` | - | `Project` | `-` |
| `RibbonPitchTop` | `ribbon.pitchTop` | PITCH TOP | TOUCH STRIP | `Integer` | `-2400..2400` | - | `Project` | `kBipolar` |
| `RibbonPitchBottom` | `ribbon.pitchBottom` | PITCH BOTTOM | TOUCH STRIP | `Integer` | `-2400..2400` | - | `Project` | `kBipolar` |
| `PluginBypass` | `plugin.bypass` | BYPASS | PLUGIN | `Bool` | `0..1` | - | `Track` | `-` |
| `LfoSyncTable` | `lfo.syncTable` | SYNC TABLE | LFO | `Enum` | `0..1` | - | `Track` | `-` |
| `TrackSendAPreFader` | `send.preFader` | SEND A PRE | MIXER | `Bool` | `0..1` | - | `Track` | `-` |
| `TrackSendBPreFader` | `send.preFaderB` | SEND B PRE | MIXER | `Bool` | `0..1` | - | `Track` | `-` |
| `RackSendAPreFader` | `rack.sendAPreFader` | RACK SEND A PRE | MIXER | `Bool` | `0..1` | - | `Scene` | `-` |
| `RackSendBPreFader` | `rack.sendBPreFader` | RACK SEND B PRE | MIXER | `Bool` | `0..1` | - | `Scene` | `-` |
| `ProjectSendAOutput` | `project.sendAOutput` | SEND A OUT | ROUTING | `Enum` | `0..4` | - | `Project` | `-` |
| `ProjectSendBOutput` | `project.sendBOutput` | SEND B OUT | ROUTING | `Enum` | `0..4` | - | `Project` | `-` |
| `RackVolume` | `rack.volume` | RACK VOLUME | RACK | `Integer` | `0..127` | - | `Scene` | `kStripTarget` |
| `RackPan` | `rack.pan` | RACK PAN | RACK | `Integer` | `-64..64` | - | `Scene` | `kStripTarget | kBipolar` |
| `RackSendA` | `rack.send` | RACK SEND A | RACK | `Integer` | `0..127` | - | `Scene` | `kStripTarget` |
| `RackSendB` | `rack.sendB` | RACK SEND B | RACK | `Integer` | `0..127` | - | `Scene` | `kStripTarget` |
| `Fx1P1` | `fx1.p1` | FX PARAM | FX | `Continuous` | `0..1` | - | `Track` | `kLockable|kLfoTarget|kStripTarget` |
| `Fx1P2` | `fx1.p2` | FX PARAM | FX | `Continuous` | `0..1` | - | `Track` | `kLockable|kLfoTarget|kStripTarget` |
| `Fx1P3` | `fx1.p3` | FX PARAM | FX | `Continuous` | `0..1` | - | `Track` | `kLockable|kLfoTarget|kStripTarget` |
| `Fx1P4` | `fx1.p4` | FX PARAM | FX | `Continuous` | `0..1` | - | `Track` | `kLockable|kLfoTarget|kStripTarget` |
| `Fx1P5` | `fx1.p5` | FX PARAM | FX | `Continuous` | `0..1` | - | `Track` | `kLockable|kLfoTarget|kStripTarget` |
| `Fx1P6` | `fx1.p6` | FX PARAM | FX | `Continuous` | `0..1` | - | `Track` | `kLockable|kLfoTarget|kStripTarget` |
| `Fx2P1` | `fx2.p1` | FX PARAM | FX | `Continuous` | `0..1` | - | `Track` | `kLockable|kLfoTarget|kStripTarget` |
| `Fx2P2` | `fx2.p2` | FX PARAM | FX | `Continuous` | `0..1` | - | `Track` | `kLockable|kLfoTarget|kStripTarget` |
| `Fx2P3` | `fx2.p3` | FX PARAM | FX | `Continuous` | `0..1` | - | `Track` | `kLockable|kLfoTarget|kStripTarget` |
| `Fx2P4` | `fx2.p4` | FX PARAM | FX | `Continuous` | `0..1` | - | `Track` | `kLockable|kLfoTarget|kStripTarget` |
| `Fx2P5` | `fx2.p5` | FX PARAM | FX | `Continuous` | `0..1` | - | `Track` | `kLockable|kLfoTarget|kStripTarget` |
| `Fx2P6` | `fx2.p6` | FX PARAM | FX | `Continuous` | `0..1` | - | `Track` | `kLockable|kLfoTarget|kStripTarget` |
| `Cc1P3Value` | `midi.cc1.p3` | PARAM3 | MIDI | `Integer` | `0..127` | - | `Track` | `kLockable|kLfoTarget|kStripTarget` |
| `Cc1P3Number` | `midi.cc1.p3.cc` | CC NO | MIDI | `Integer` | `0..127 (def 7)` | - | `Track` | `-` |
| `Cc1P3Active` | `midi.cc1.p3.active` | ACTIVE | MIDI | `Bool` | `0..1` | - | `Track` | `-` |
| `Cc1P4Value` | `midi.cc1.p4` | PARAM4 | MIDI | `Integer` | `0..127` | - | `Track` | `kLockable|kLfoTarget|kStripTarget` |
| `Cc1P4Number` | `midi.cc1.p4.cc` | CC NO | MIDI | `Integer` | `0..127 (def 1)` | - | `Track` | `-` |
| `Cc1P4Active` | `midi.cc1.p4.active` | ACTIVE | MIDI | `Bool` | `0..1` | - | `Track` | `-` |
| `Cc1P5Value` | `midi.cc1.p5` | PARAM5 | MIDI | `Integer` | `0..127` | - | `Track` | `kLockable|kLfoTarget|kStripTarget` |
| `Cc1P5Number` | `midi.cc1.p5.cc` | CC NO | MIDI | `Integer` | `0..127 (def 2)` | - | `Track` | `-` |
| `Cc1P5Active` | `midi.cc1.p5.active` | ACTIVE | MIDI | `Bool` | `0..1` | - | `Track` | `-` |
| `Cc1P6Value` | `midi.cc1.p6` | PARAM6 | MIDI | `Integer` | `0..127` | - | `Track` | `kLockable|kLfoTarget|kStripTarget` |
| `Cc1P6Number` | `midi.cc1.p6.cc` | CC NO | MIDI | `Integer` | `0..127 (def 10)` | - | `Track` | `-` |
| `Cc1P6Active` | `midi.cc1.p6.active` | ACTIVE | MIDI | `Bool` | `0..1` | - | `Track` | `-` |
| `Cc2P1Value` | `midi.cc2.p1` | PARAM1 | MIDI | `Integer` | `0..127` | - | `Track` | `kLockable|kLfoTarget|kStripTarget` |
| `Cc2P1Number` | `midi.cc2.p1.cc` | CC NO | MIDI | `Integer` | `0..127 (def 71)` | - | `Track` | `-` |
| `Cc2P1Active` | `midi.cc2.p1.active` | ACTIVE | MIDI | `Bool` | `0..1` | - | `Track` | `-` |
| `Cc2P2Value` | `midi.cc2.p2` | PARAM2 | MIDI | `Integer` | `0..127` | - | `Track` | `kLockable|kLfoTarget|kStripTarget` |
| `Cc2P2Number` | `midi.cc2.p2.cc` | CC NO | MIDI | `Integer` | `0..127 (def 72)` | - | `Track` | `-` |
| `Cc2P2Active` | `midi.cc2.p2.active` | ACTIVE | MIDI | `Bool` | `0..1` | - | `Track` | `-` |
| `Cc2P3Value` | `midi.cc2.p3` | PARAM3 | MIDI | `Integer` | `0..127` | - | `Track` | `kLockable|kLfoTarget|kStripTarget` |
| `Cc2P3Number` | `midi.cc2.p3.cc` | CC NO | MIDI | `Integer` | `0..127 (def 73)` | - | `Track` | `-` |
| `Cc2P3Active` | `midi.cc2.p3.active` | ACTIVE | MIDI | `Bool` | `0..1` | - | `Track` | `-` |
| `Cc2P4Value` | `midi.cc2.p4` | PARAM4 | MIDI | `Integer` | `0..127` | - | `Track` | `kLockable|kLfoTarget|kStripTarget` |
| `Cc2P4Number` | `midi.cc2.p4.cc` | CC NO | MIDI | `Integer` | `0..127 (def 74)` | - | `Track` | `-` |
| `Cc2P4Active` | `midi.cc2.p4.active` | ACTIVE | MIDI | `Bool` | `0..1` | - | `Track` | `-` |
| `Cc2P5Value` | `midi.cc2.p5` | PARAM5 | MIDI | `Integer` | `0..127` | - | `Track` | `kLockable|kLfoTarget|kStripTarget` |
| `Cc2P5Number` | `midi.cc2.p5.cc` | CC NO | MIDI | `Integer` | `0..127 (def 75)` | - | `Track` | `-` |
| `Cc2P5Active` | `midi.cc2.p5.active` | ACTIVE | MIDI | `Bool` | `0..1` | - | `Track` | `-` |
| `Cc2P6Value` | `midi.cc2.p6` | PARAM6 | MIDI | `Integer` | `0..127` | - | `Track` | `kLockable|kLfoTarget|kStripTarget` |
| `Cc2P6Number` | `midi.cc2.p6.cc` | CC NO | MIDI | `Integer` | `0..127 (def 76)` | - | `Track` | `-` |
| `Cc2P6Active` | `midi.cc2.p6.active` | ACTIVE | MIDI | `Bool` | `0..1` | - | `Track` | `-` |
| `Fx3P1` | `fx3.p1` | FX3 PARAM | FX | `Continuous` | `0..1` | - | `Track` | `kLfoTarget|kStripTarget` |
| `Fx3P2` | `fx3.p2` | FX3 PARAM | FX | `Continuous` | `0..1` | - | `Track` | `kLfoTarget|kStripTarget` |
| `Fx3P3` | `fx3.p3` | FX3 PARAM | FX | `Continuous` | `0..1` | - | `Track` | `kLfoTarget|kStripTarget` |
| `Fx3P4` | `fx3.p4` | FX3 PARAM | FX | `Continuous` | `0..1` | - | `Track` | `kLfoTarget|kStripTarget` |
| `Fx3P5` | `fx3.p5` | FX3 PARAM | FX | `Continuous` | `0..1` | - | `Track` | `kLfoTarget|kStripTarget` |
| `Fx3P6` | `fx3.p6` | FX3 PARAM | FX | `Continuous` | `0..1` | - | `Track` | `kLfoTarget|kStripTarget` |
| `RackFx1P1` | `rack.fx1.p1` | RACK FX PARAM | RACK FX | `Continuous` | `0..1` | - | `Scene` | `kStripTarget` |
| `RackFx1P2` | `rack.fx1.p2` | RACK FX PARAM | RACK FX | `Continuous` | `0..1` | - | `Scene` | `kStripTarget` |
| `RackFx1P3` | `rack.fx1.p3` | RACK FX PARAM | RACK FX | `Continuous` | `0..1` | - | `Scene` | `kStripTarget` |
| `RackFx1P4` | `rack.fx1.p4` | RACK FX PARAM | RACK FX | `Continuous` | `0..1` | - | `Scene` | `kStripTarget` |
| `RackFx1P5` | `rack.fx1.p5` | RACK FX PARAM | RACK FX | `Continuous` | `0..1` | - | `Scene` | `kStripTarget` |
| `RackFx1P6` | `rack.fx1.p6` | RACK FX PARAM | RACK FX | `Continuous` | `0..1` | - | `Scene` | `kStripTarget` |
| `RackFx2P1` | `rack.fx2.p1` | RACK FX PARAM | RACK FX | `Continuous` | `0..1` | - | `Scene` | `kStripTarget` |
| `RackFx2P2` | `rack.fx2.p2` | RACK FX PARAM | RACK FX | `Continuous` | `0..1` | - | `Scene` | `kStripTarget` |
| `RackFx2P3` | `rack.fx2.p3` | RACK FX PARAM | RACK FX | `Continuous` | `0..1` | - | `Scene` | `kStripTarget` |
| `RackFx2P4` | `rack.fx2.p4` | RACK FX PARAM | RACK FX | `Continuous` | `0..1` | - | `Scene` | `kStripTarget` |
| `RackFx2P5` | `rack.fx2.p5` | RACK FX PARAM | RACK FX | `Continuous` | `0..1` | - | `Scene` | `kStripTarget` |
| `RackFx2P6` | `rack.fx2.p6` | RACK FX PARAM | RACK FX | `Continuous` | `0..1` | - | `Scene` | `kStripTarget` |
| `RackFx3P1` | `rack.fx3.p1` | RACK FX PARAM | RACK FX | `Continuous` | `0..1` | - | `Scene` | `kStripTarget` |
| `RackFx3P2` | `rack.fx3.p2` | RACK FX PARAM | RACK FX | `Continuous` | `0..1` | - | `Scene` | `kStripTarget` |
| `RackFx3P3` | `rack.fx3.p3` | RACK FX PARAM | RACK FX | `Continuous` | `0..1` | - | `Scene` | `kStripTarget` |
| `RackFx3P4` | `rack.fx3.p4` | RACK FX PARAM | RACK FX | `Continuous` | `0..1` | - | `Scene` | `kStripTarget` |
| `RackFx3P5` | `rack.fx3.p5` | RACK FX PARAM | RACK FX | `Continuous` | `0..1` | - | `Scene` | `kStripTarget` |
| `RackFx3P6` | `rack.fx3.p6` | RACK FX PARAM | RACK FX | `Continuous` | `0..1` | - | `Scene` | `kStripTarget` |
| `SendAFx1P1` | `sendA.fx1.p1` | SEND FX PARAM | SEND FX | `Continuous` | `0..1` | - | `Project` | `kStripTarget` |
| `SendAFx1P2` | `sendA.fx1.p2` | SEND FX PARAM | SEND FX | `Continuous` | `0..1` | - | `Project` | `kStripTarget` |
| `SendAFx1P3` | `sendA.fx1.p3` | SEND FX PARAM | SEND FX | `Continuous` | `0..1` | - | `Project` | `kStripTarget` |
| `SendAFx1P4` | `sendA.fx1.p4` | SEND FX PARAM | SEND FX | `Continuous` | `0..1` | - | `Project` | `kStripTarget` |
| `SendAFx1P5` | `sendA.fx1.p5` | SEND FX PARAM | SEND FX | `Continuous` | `0..1` | - | `Project` | `kStripTarget` |
| `SendAFx1P6` | `sendA.fx1.p6` | SEND FX PARAM | SEND FX | `Continuous` | `0..1` | - | `Project` | `kStripTarget` |
| `SendAFx2P1` | `sendA.fx2.p1` | SEND FX PARAM | SEND FX | `Continuous` | `0..1` | - | `Project` | `kStripTarget` |
| `SendAFx2P2` | `sendA.fx2.p2` | SEND FX PARAM | SEND FX | `Continuous` | `0..1` | - | `Project` | `kStripTarget` |
| `SendAFx2P3` | `sendA.fx2.p3` | SEND FX PARAM | SEND FX | `Continuous` | `0..1` | - | `Project` | `kStripTarget` |
| `SendAFx2P4` | `sendA.fx2.p4` | SEND FX PARAM | SEND FX | `Continuous` | `0..1` | - | `Project` | `kStripTarget` |
| `SendAFx2P5` | `sendA.fx2.p5` | SEND FX PARAM | SEND FX | `Continuous` | `0..1` | - | `Project` | `kStripTarget` |
| `SendAFx2P6` | `sendA.fx2.p6` | SEND FX PARAM | SEND FX | `Continuous` | `0..1` | - | `Project` | `kStripTarget` |
| `SendBFx1P1` | `sendB.fx1.p1` | SEND FX PARAM | SEND FX | `Continuous` | `0..1` | - | `Project` | `kStripTarget` |
| `SendBFx1P2` | `sendB.fx1.p2` | SEND FX PARAM | SEND FX | `Continuous` | `0..1` | - | `Project` | `kStripTarget` |
| `SendBFx1P3` | `sendB.fx1.p3` | SEND FX PARAM | SEND FX | `Continuous` | `0..1` | - | `Project` | `kStripTarget` |
| `SendBFx1P4` | `sendB.fx1.p4` | SEND FX PARAM | SEND FX | `Continuous` | `0..1` | - | `Project` | `kStripTarget` |
| `SendBFx1P5` | `sendB.fx1.p5` | SEND FX PARAM | SEND FX | `Continuous` | `0..1` | - | `Project` | `kStripTarget` |
| `SendBFx1P6` | `sendB.fx1.p6` | SEND FX PARAM | SEND FX | `Continuous` | `0..1` | - | `Project` | `kStripTarget` |
| `SendBFx2P1` | `sendB.fx2.p1` | SEND FX PARAM | SEND FX | `Continuous` | `0..1` | - | `Project` | `kStripTarget` |
| `SendBFx2P2` | `sendB.fx2.p2` | SEND FX PARAM | SEND FX | `Continuous` | `0..1` | - | `Project` | `kStripTarget` |
| `SendBFx2P3` | `sendB.fx2.p3` | SEND FX PARAM | SEND FX | `Continuous` | `0..1` | - | `Project` | `kStripTarget` |
| `SendBFx2P4` | `sendB.fx2.p4` | SEND FX PARAM | SEND FX | `Continuous` | `0..1` | - | `Project` | `kStripTarget` |
| `SendBFx2P5` | `sendB.fx2.p5` | SEND FX PARAM | SEND FX | `Continuous` | `0..1` | - | `Project` | `kStripTarget` |
| `SendBFx2P6` | `sendB.fx2.p6` | SEND FX PARAM | SEND FX | `Continuous` | `0..1` | - | `Project` | `kStripTarget` |

---

## 5. Built-In DSP Effect Units & 18 Canonical E2E Workflows (`WF-01` .. `WF-18`)

### 5.1 Stock & Studio Insert/Send/Master Effect Catalogue (Minimum Required Parity + v3 Studio Upgrades)
- **Filters & EQ:** Resonant Ladder LP/HP/BP Filter, Parametric 4-Band EQ + live FFT spectrum overlay (`sp16-dsp`), Dynamic EQ / Tilt.
- **Dynamics:** Studio Compressor (RMS/Peak + external Sidechain DAG w/ cycle guard), Gate/Expander, Transient Shaper, Brickwall Limiter.
- **Time & Space:** Stereo Tape Delay, Ping-Pong / Multi-Tap Synced Delay, Algorithmic Plate/Hall/Shimmer Reverb, Chorus, Flanger, Phaser.
- **Color & Lo-Fi:** Analog Tape Saturator, Bitcrusher / Downsampler, Ring Modulator, Stereo Width / Mid-Side Utility.
- **External Plugins & Analog:** `armhf` CLAP Instruments (Audio/Note Track targets) & inline CLAP FX (via `FxPickerSheet [PLUGIN]`), plus exclusive **Prophet-6 Analog Filter (AFS)** bus (`SSI3` `AK4452,1` Send/Return + `DAC7811` Cutoff/Resonance).

### 5.2 18 Measurable End-to-End Workflows (`WF-01` .. `WF-18`)

| Workflow | Milestone | Capability Summary |
| :--- | :---: | :--- |
| **`WF-01`** | `M0` | Zero-Flash boot via `BOOT-CONTRACT v0.2` (`<= 6.0 s`) & clean `/run/sp16-next = menu` return to `sp16boot` (`RED-09` close). |
| **`WF-02`** | `M0` | 5-point `DSX1128` resistive touch calibration (`|det| >= 1e-6`, `<= 4 px` error, saved to `config/sp16live.cbor`). |
| **`WF-03`** | `M0` | Persistent `52 px` Header + 1-hand modifier ergonomics (`HOME` `<= 1` frame, `SHIFT + Tap K1..K6` param reset, `0` 3-finger chords). |
| **`WF-04`** | `M1` | Concurrent `16×16` multi-Rack phase-locked playback (`0` drift, instant Rack focus jump w/ `0 XRUNs`). |
| **`WF-05`** | `M1` | Muted-Rack Zero-Cost Gate (`-90 dBFS` `4`-block decay -> bit clear -> `0%` voice/FX CPU) & beat-accurate unmute. |
| **`WF-06`** | `M1` | Live Kit-Build in unified `SampleBrowser` (stays open across `PAD 1..16`, `0 XRUNs` while transport runs). |
| **`WF-07`** | `M1` | Silent Track Select (`HOLD TRACK + Pad` momentary or `TRACK` tap toggle -> `0` audio note-ons emitted). |
| **`WF-08`** | `M1` | Track View `3` independent FX slots (`FX1..FX3`), `Selector` 6-node strip navigation, drag-reorder w/ clickless `~10 ms` crossfade. |
| **`WF-09`** | `M1` | Unified `FxPickerSheet` across Track, Rack, Send A/B, and Master slots (`[STOCK]` / `[STUDIO]` / `[PLUGIN]`). |
| **`WF-10`** | `M1` | 3-scope quantized Pattern Launch (`ALL | RACK | TRK`) & `SHIFT + PATTERN` Length/Polymeter editing (`1..64` per track). |
| **`WF-11`** | `M1` | `SHIFT + MUTE` Arm Mute Latch atomic multi-Rack drop on bar boundary + `HOLD MUTE + Pad` Solo isolation. |
| **`WF-12`** | `M1` | 2-level Mixer (`[RACKS 1-16]` & `[Rxx · TRACKS]` w/ `>= 44×40 px` targets & live VUs) + atomic `.sixteen` CBOR v2 save (`B.commit` WAL). |
| **`WF-13`** | `M2` | Out-of-process `armhf` CLAP probe/quarantine, Instrument + FX hosting, `clap.remote-controls` -> `K1–K6`, opaque state round-trip. |
| **`WF-14`** | `M2` | Arranger Song playback with visual `4×4` Rack Mask (`R01..R16` tiles, per-row patterns & repeats, zero `uint16` strings). |
| **`WF-15`** | `M2` | 1-hand Context Action Sheet (`SHIFT + SelectorPush`: Copy/Paste/Dup/Clear/Rename) + Global Undo (`SHIFT + BACK`, `>= 64` steps). |
| **`WF-16`** | `M2` | Live Sampling (`LINE IN` / Resample), Wave Edit (`TRIM`/`NORM`/`SLICE`), Prophet-6 AFS exclusive arbitration, and `SHIFT + STOP` Panic. |
| **`WF-17`** | `M2` | Non-destructive read-only `.sixteen` v1 migration import + DAG Sidechain Cycle Guard (cyclic routing rejected cleanly). |
| **`WF-18`** | `M3` | Bidirectional Pioneer `.prj` import/export (`LaunchMode::Exclusive` preserved), safe `USB STOP` unmount, and 30-min HIL soak (`0 XRUNs`, `RSS <= 700 MiB`). |
