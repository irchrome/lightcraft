# What's new in LightCraft IR

## LightCraft IR 0.22.0-ir (Beta)

### Rebased on upstream LightCraft v0.22.0
- **Optics ▸ AI Defringe:** optional model-driven colour-fringe removal (configure a user-supplied model in Settings ▸ AI Defringe).
- **WB-balanced RAW demosaicing:** removes thin yellow/green/cyan/magenta outlines along high-contrast branches, foliage, and highlights against bright skies.
- **Process V13/V14 & colour fidelity:** log-space Heal without rings on sky gradients, refined Shadows / Texture / Global wheel response, Film Grain V7, Colour NR V6, and preserved negative channels for extreme matrices.
- **UI & workflow polish:** `Shift+Tab` hides and restores all panels, `Space` opens Detail from Grid, Crop displays pixel dimensions while dragging, Export uses dropdowns and Lanczos-3 downscaling, SAM 3 runs on GPU, and GPU surface reconfiguration errors no longer fall back to CPU.

### Streamlined IR workflow in Edit
- Dedicated `IR-FALSE-COLOR`, `IR-MONO`, and `AEROCHROME` sections live directly at the top of `Edit` (the duplicate legacy Infrared tab was removed).
- `1300 K` lower Kelvin floor for deep-red IR RAWs and post-WB application of imported DCP `HueSatMap` / `LookTable` tables so large infrared WB shifts stay colour-accurate.
- Kelvin white balance and DCP camera-matrix rebalancing for Fujifilm `GFX50S II` `.RAF` files (via `0xf00c`) and for any proprietary RAW when an imported matrix-bearing `.dcp` profile is active.
- About dialog displays the fork version and Nikon HE build capability, NEF libraries re-probe automatically when switching between pure-Rust and Nikon HE builds, and `IR-FALSE-COLOR` / `AEROCHROME` warn inline when a RAW only has an embedded JPEG preview.
- 46 clean-room sRGB infrared mixes with live hover preview, `ir_gamut` soft highlight compression (CPU + GPU), and single-step Undo swap reset on profile switch.

## LightCraft IR 0.21.1-ir

### Dedicated Infrared sections in Edit
- Edit now groups IR workflows into dedicated IR-FALSE-COLOR (camera-bound IR DCP profile selector, WB & neutral pickers, 46 sRGB false-color mixes, vibrance/saturation), IR-MONO (infrared monochrome mixes + tone & contrast), and AEROCHROME (Chrome/Aerochrome DCPs, Foliage & Sky HSL, Primary Calibration).

### Automatic channel swap reset on profile switch
- Choosing a different camera profile automatically clears any active Channel Mixer IR swap or neutral-point pick calibrated for the previous profile, recorded in one Undo step.

### Extended sRGB IR mix catalog & hover preview
- Includes 46 clean-room sRGB infrared channel mixes with family filters, live hover preview across Edit and Infrared tabs, ir_gamut spectral highlight compression, and CPU/GPU parity.

### Camera-bound DCP profiles & RAW decoders
- Camera DCP profiles are filtered to each photo's camera model (UniqueCameraModel) and copied or pasted safely across different cameras.
- Includes measured compressed 12-bit Olympus E-M1 Mark II ORF decoding (ir_olympus12) and optional Nikon High Efficiency NEF decoding (--features nikon-he).

### Rebased on upstream LightCraft v0.21.1
- Rebuilt atop upstream LightCraft v0.21.1 with a distinct infrared praying mantis app icon and clearer Library upgraded catalog migration notices.
