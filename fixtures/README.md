Test fixtures shared by several crates.

- `fonts/NotoSansKR-Bold-subset.ttf`: Noto Sans KR (SIL OFL 1.1, `fonts/OFL.txt`) from
  `google/fonts` `ofl/notosanskr`, pinned to weight 700 and cut down to printable ASCII and
  the Hangul the tests set:
  `fonttools varLib.instancer NotoSansKR[wght].ttf wght=700`, then
  `pyftsubset --text-file=... --unicodes=U+0020-007E`.
- `meshes/quads.glb`: two textured quads, one image a PNG in the binary chunk and one a JPEG
  data URI. Written by `python3 meshes/quads.py meshes/quads.glb`, which needs ffmpeg.
- `comp/`: scenes in Keepframe's `scene.json`, one feature each, and in `chromium/` what Chromium
  draws of them through Keepframe's own page, with every element's box. `aes-comp` draws them
  without a browser and its tests compare; nothing here runs Chromium. To change a scene, edit
  `comp/reference.py` and run it with Keepframe (`f897b18`) on `PYTHONPATH`, Playwright's
  Chromium and ffmpeg: `python3 reference.py [scene...]`. `comp/fonts` is laid out like
  Keepframe's own font set, with Josefin Slab (SIL OFL 1.1, `JosefinSlab-OFL.txt`) alone;
  `comp/uploads` like a project's uploads, with the Noto Sans KR subset above.
