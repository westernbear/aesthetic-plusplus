Test fixtures shared by several crates.

- `fonts/NotoSansKR-Bold-subset.ttf`: Noto Sans KR (SIL OFL 1.1, `fonts/OFL.txt`) from
  `google/fonts` `ofl/notosanskr`, pinned to weight 700 and cut down to printable ASCII and
  the Hangul the tests set:
  `fonttools varLib.instancer NotoSansKR[wght].ttf wght=700`, then
  `pyftsubset --text-file=... --unicodes=U+0020-007E`.
