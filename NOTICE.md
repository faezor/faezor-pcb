# Third-party software

faezor-pcb is licensed under the Apache License 2.0 ([LICENSE](LICENSE)). It uses, and its image contains:

| | Licence | |
|---|---|---|
| KiCad 10.0.6 (the image: Debian's packages) | GPL-3.0-or-later | the workbench's tools run it (pcbnew, kicad-cli); the source of every Debian package in the image is at snapshot.debian.org (the snapshot is named in the Dockerfile) |
| KiCad's symbol, footprint and 3D-model libraries | CC-BY-SA-4.0 with the KiCad libraries exception | |
| Deno | MIT | the server's runtime |
| Python packages (`requirements.txt`, Dockerfile) | their own (MIT, BSD, Apache-2.0, MPL-2.0) | numpy, scipy, shapely, pillow, pyyaml, openpyxl, mcp, easyeda2kicad, kicad-sch-api, pdfplumber, pypdf |
| Rust crates (`pcbr/Cargo.lock`, `placer/Cargo.lock`) | MIT / Apache-2.0 | rayon, serde, serde_json, libc |

Part data and 3D models fetched at run time (JLC, LCSC, EasyEDA, vendors' datasheets) belong to their owners and are
not part of this repository. JLC's 3D models are for prototypes; clear their use for production with JLC.

The name faezor and its logo (`docs/img/logo.png`) are trademarks of faezor and are not licensed under the Apache License
(section 6); a fork must use its own name and logo.
