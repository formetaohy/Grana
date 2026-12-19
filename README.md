<p align="center">
  <img src="assets/logo/grana-mark-badge.svg" width="88" alt="Grana">
</p>

<h1 align="center">Grana</h1>

<p align="center">
  <a href="LICENSE"><img src="https://img.shields.io/badge/license-MIT-blue.svg" alt="MIT licensed" /></a>
  <a href="https://github.com/formetaohy/Grana/actions"><img src="https://github.com/formetaohy/Grana/actions/workflows/ci.yml/badge.svg?branch=main" alt="CI" /></a>
</p>

**Microscopy visualization and analysis for AI agents**: inspect a dataset, render it, and run analysis pipelines from the shell.

## Features

- Major microscopy formats: OME-TIFF, OME-Zarr, CZI, ND2, LIF, IMS, MRC, DICOM and readout families
- Headless 3D and 4D rendering to images, figures, movies and frame sequences
- Batch analysis protocols with segmentation, tracking, measurements, colocalization and exports
- Concise, token-efficient output with JSON where machine parsing matters
- Stitching, multi-view deconvolution and synthetic dataset generation
- Plugin management and self-update from the command line

## Install

### Windows

```powershell
irm https://formetaohy.github.io/Grana/install.ps1 | iex
```

### macOS / Linux

```sh
curl -fsSL https://formetaohy.github.io/Grana/install.sh | sh
```

Verify:

```sh
grana help
```

## License

[MIT](LICENSE) · © 2026 taohy
