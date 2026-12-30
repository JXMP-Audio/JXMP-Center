# JXMP Center

Everything from JXMP Audio in one place: the website (`web/`), the manuals of our programs and plugins, and
**JXMP Center**, an app that downloads, installs, updates, sets up and uninstalls them (Linux AppImage and
Windows installer in [Releases](https://github.com/JXMP-Audio/JXMP-Center/releases/latest)). Each product lives in its own repository; the plugins are included here as git
submodules, always pointing at their latest version.

## Plugins

| Plugin | Type | Description | Repository |
| --- | --- | --- | --- |
| [JX808](JX808/) | Instrument (HISE) | Rhythm Machine JX-808, an analogue-modelled vintage drum machine: hardware-style panel, DAW sync, MIDI programming and drag & drop, preset cartridges, 808-bass pitch mode. | [JXMP-Audio/JX808](https://github.com/JXMP-Audio/JX808) |
| [PatchCore](PatchCore/) | Modular synthesizer | A modular synthesizer laid out like a studio rack: basic modules on the front, 40+ JXMP modules on the back, a song Editor with .mid import / export, 20 presets with macros and a demo song, 34 interactive lessons; standalone and VST3 for Linux and Windows. | [JXMP-Audio/PatchCore](https://github.com/JXMP-Audio/PatchCore) |

## Programs

Not submodules here; JXMP Center installs them from their own releases.

| Program | Type | Description | Repository |
| --- | --- | --- | --- |
| Jxmpose | DAW | Our DAW for Linux and Windows, built on Ardour: recording, editing and mixing of audio and MIDI, piano roll, drum editor, notation and Chord Pads, per-note vocal editing, ten bundled plugins. | [JXMP-Audio/Jxmpose](https://github.com/JXMP-Audio/Jxmpose) |
| StudioWine | Utility | Cubase and other Windows music software on Linux: one AppImage that sets up Wine with WineASIO and JACK. | [JXMP-Audio/StudioWine](https://github.com/JXMP-Audio/StudioWine) |

## Getting the code

```sh
git clone --recurse-submodules git@github.com:JXMP-Audio/JXMP-Center.git
```

Already cloned without submodules:

```sh
git submodule update --init --recursive
```

How to build and use each plugin is in that plugin's own README.
