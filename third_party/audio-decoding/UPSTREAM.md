# Audio decoder provenance

The headers and decoder source in this directory are unmodified upstream files.
`play` builds only the file decoder and sample conversion paths. The release
image carries the upstream notices under `/assets/legal/audio-runtime`.

- miniaudio 0.11.23 at commit `f40cf03f80cdb7e741d43e53b7e706e8c1394bcf`.
  `miniaudio.h` SHA-256 is
  `7e4f3f13c8fe66df2080ac3dd12a89193e3c2463cb7f067c798abd7331cd8ee6`.
  [Upstream source](https://github.com/mackron/miniaudio/tree/f40cf03f80cdb7e741d43e53b7e706e8c1394bcf)
- stb_vorbis 1.25 at commit `6b5799bae8a1fe3792691ef4b72ae26434c3e799`.
  `stb_vorbis.c` SHA-256 is
  `97a8febc738e6a29fafc8d8bc557c7f17ad3db7ba6544485f59395cc6008b764`.
  [Upstream source](https://github.com/nothings/stb/blob/6b5799bae8a1fe3792691ef4b72ae26434c3e799/stb_vorbis.c)
