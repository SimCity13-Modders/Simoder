# Region-map city icon artwork provenance

`region_engine::map_icon_art` embeds these original 1000x562 PNGs in the host-owned map-icon
overlay (`2F7D0004:0:fnv1_lower(name)`), mounted in RAM with the custom region packages:

| Resource name (`Graphics/RegionMaps/<name>.png`) | PNG file | SHA-256 | Bytes |
| --- | --- | --- | --- |
| `simoder-map-icon-city-claimed-8k` | `region_map_icon_city_claimed_upscaled.png` | `146870bbb74225779841dd8352ccd815ea524f0d02c80aecca3389aaa209414d` | 160,599 |
| `simoder-map-icon-city-claimed-4x4` | `region_map_icon_city_claimed_4x4.png` | `dad2a0f98bd9acb4dab89d04d1c6a1ece504fbe85dbf4ae8bb75e3ce0cec6045` | 135,552 |
| `simoder-map-icon-city-new-upscaled` | `region_map_icon_city_new_upscaled.png` | `1a44da481e0343cb50ba912769948994a5e955f953fc3ad3940128bdeb48cd9f` | 98,783 |

Vector sources: `region_map_icon_city_claimed_upscaled.svg` (dense 8 km: 45 isometric tower
blocks on a 7x7 grid minus corners), `region_map_icon_city_claimed_4x4.svg` (compact 4x4: 21
blocks on a 5x5 grid minus corners), and `region_map_icon_city_new_upscaled.svg` (vanilla-style
empty plate for unclaimed cities), all on the same blue slab with soft shadow. The SVG files are
the committed vector art source (SHA-256: 8k
`73e364f3eb42b38406b6626741d3f807e3ea0b7c4a2518e846bf50f1dc455c46`, 4x4
`b8885d57f698cb67a4b09b574fa7f1bf61c48c74be3bab85c464b80271d98d84`, new
`71e1c18f8bf231497c9dd3653e327e28fa336118a30b277a2d88112e14b06b61`); the PNGs are the committed
raster outputs pinned by the hashes above.

## Production record (offline authoring, not part of the build)

The artwork was authored offline as vector scenes and rasterised with **ArtCraft VectorCraft
0.26.0** (`vectorcraft-cli`, `C:\Program Files\ArtCraft\VectorCraft`) headless at 2000x1124. The
raster was then downsampled with Lanczos to 1000x562, its RGB channels posterised to 64 colours
(median cut, no dither) and the original 8-bit alpha kept. Those SVG/raster steps were one-off
authoring work; no build step, test or runtime path in this repository reads the SVG files or
runs any image tooling, and the DLL embeds only the final PNG bytes.

Temporary offline helper scripts used during authoring were removed on 2026-12-20 at the
Product Owner's request. No Python authoring/helper source is kept in `assets/` or used by the
build, tests or runtime; unrelated pre-existing Python tooling elsewhere in the repository (for
example under `tools/`) is not part of this artwork or its build path. To re-create the raster from the committed SVG manually: convert the
SVG with VectorCraft at 2000 px width, resize to 1000x562, posterise RGB to 64 colours keeping
alpha, and compare the PNG SHA-256 with the table above.

## Originality

Original Simoder artwork; no EA/retail image bytes are included. Palette and isometric-block
style are inspired by the retail `map-icon-city-claimed.png` (140x90, TGI
`2F7D0004:0:78968BEF`) and `map-icon-city-new.png` references, extracted only for reference.
