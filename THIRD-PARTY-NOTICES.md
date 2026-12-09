# Third-party notices

Parts of Catchlight's model semantics and rendering behaviour were derived
from the projects listed here. Except for the explicitly listed LivLiv
schemas and pose evaluator, Catchlight is not a port: it was written against
their observable behaviour, informed by reading these permissively licensed
implementations. Catchlight has since diverged from them and no longer
tracks their behaviour; only `catchlight-importer` reads their formats. This
file retains their notices — as their licences ask where they reach, and as
credit everywhere else.

Face tracking is a separate case: `catchlight-tracking` runs Google's
MediaPipe face landmarker, models and method both, as listed under
[MediaPipe](#mediapipe--apache-license-20).

## Where the derivation shows

- `catchlight-core`'s `weld.rs` — welding derives from nijilive's.
- `catchlight-core`'s `interpolate.rs` — cubic interpolation matches
  inmath's `cubic`, as inochi2d uses it.
- `catchlight-core`'s `meshgroup.rs` and `fill.rs` — mesh-group descent and
  cell fill derive from inochi2d's `isComposite`, `postProcessFilter` and
  `axisPoint()`.
- `catchlight-core`'s `puppet/mod.rs` and `catchlight-extension-animations`'
  `player.rs` and `sample.rs` — tick order and keyframe timing derive from
  inochi2d's.
- `catchlight-auto-rig`'s `ops` — image and numeric operations written to give
  the results of OpenCV, SciPy, NumPy and Pillow, and informed by their
  implementations.
- `catchlight-importer`'s `to_clm.rs` — the reader is pinned to
  inochi2d v0.8.6 and v0.8.7 behaviour and cites its source files.

Catchlight itself is licensed `MIT OR Apache-2.0`; see [LICENSE-APACHE] and
[LICENSE-MIT]. Nothing below changes that.

[LICENSE-APACHE]: LICENSE-APACHE
[LICENSE-MIT]: LICENSE-MIT

## inochi2d — BSD 2-Clause License

<https://github.com/Inochi2D/inochi2d>.

```
BSD 2-Clause License

Copyright (c) 2020-2026, Inochi2D Project
Copyright (c) 2020-2026, Kitsunebi Games
All rights reserved.

Redistribution and use in source and binary forms, with or without
modification, are permitted provided that the following conditions are met:

1. Redistributions of source code must retain the above copyright notice, this
   list of conditions and the following disclaimer.

2. Redistributions in binary form must reproduce the above copyright notice,
   this list of conditions and the following disclaimer in the documentation
   and/or other materials provided with the distribution.

THIS SOFTWARE IS PROVIDED BY THE COPYRIGHT HOLDERS AND CONTRIBUTORS "AS IS"
AND ANY EXPRESS OR IMPLIED WARRANTIES, INCLUDING, BUT NOT LIMITED TO, THE
IMPLIED WARRANTIES OF MERCHANTABILITY AND FITNESS FOR A PARTICULAR PURPOSE ARE
DISCLAIMED. IN NO EVENT SHALL THE COPYRIGHT HOLDER OR CONTRIBUTORS BE LIABLE
FOR ANY DIRECT, INDIRECT, INCIDENTAL, SPECIAL, EXEMPLARY, OR CONSEQUENTIAL
DAMAGES (INCLUDING, BUT NOT LIMITED TO, PROCUREMENT OF SUBSTITUTE GOODS OR
SERVICES; LOSS OF USE, DATA, OR PROFITS; OR BUSINESS INTERRUPTION) HOWEVER
CAUSED AND ON ANY THEORY OF LIABILITY, WHETHER IN CONTRACT, STRICT LIABILITY,
OR TORT (INCLUDING NEGLIGENCE OR OTHERWISE) ARISING IN ANY WAY OUT OF THE USE
OF THIS SOFTWARE, EVEN IF ADVISED OF THE POSSIBILITY OF SUCH DAMAGE.
```

## nijilive — BSD 2-Clause License

<https://github.com/nijigenerate/nijilive>, a fork of inochi2d.

```
BSD 2-Clause License

Copyright (c) 2020, Inochi2D Project
Copyright (c) 2024, nijigenerate Project
All rights reserved.

Redistribution and use in source and binary forms, with or without
modification, are permitted provided that the following conditions are met:

1. Redistributions of source code must retain the above copyright notice, this
   list of conditions and the following disclaimer.

2. Redistributions in binary form must reproduce the above copyright notice,
   this list of conditions and the following disclaimer in the documentation
   and/or other materials provided with the distribution.

THIS SOFTWARE IS PROVIDED BY THE COPYRIGHT HOLDERS AND CONTRIBUTORS "AS IS"
AND ANY EXPRESS OR IMPLIED WARRANTIES, INCLUDING, BUT NOT LIMITED TO, THE
IMPLIED WARRANTIES OF MERCHANTABILITY AND FITNESS FOR A PARTICULAR PURPOSE ARE
DISCLAIMED. IN NO EVENT SHALL THE COPYRIGHT HOLDER OR CONTRIBUTORS BE LIABLE
FOR ANY DIRECT, INDIRECT, INCIDENTAL, SPECIAL, EXEMPLARY, OR CONSEQUENTIAL
DAMAGES (INCLUDING, BUT NOT LIMITED TO, PROCUREMENT OF SUBSTITUTE GOODS OR
SERVICES; LOSS OF USE, DATA, OR PROFITS; OR BUSINESS INTERRUPTION) HOWEVER
CAUSED AND ON ANY THEORY OF LIABILITY, WHETHER IN CONTRACT, STRICT LIABILITY,
OR TORT (INCLUDING NEGLIGENCE OR OTHERWISE) ARISING IN ANY WAY OUT OF THE USE
OF THIS SOFTWARE, EVEN IF ADVISED OF THE POSSIBILITY OF SUCH DAMAGE.
```

## inox2d — BSD 2-Clause License

<https://github.com/Inochi2D/inox2d>, which ships its own wording of the
same licence.

```
Copyright (c) 2022 Speykious <speykious@gmail.com> and Inochi2D Project

Redistribution and use in source and binary forms, with or without
modification, are permitted provided that the following conditions
are met:
1. Redistributions of source code must retain the above copyright
   notice, this list of conditions and the following disclaimer.
2. Redistributions in binary form must reproduce the above copyright
   notice, this list of conditions and the following disclaimer in the
   documentation and/or other materials provided with the distribution.

THIS SOFTWARE IS PROVIDED BY THE AUTHOR AND CONTRIBUTORS "AS IS" AND
ANY EXPRESS OR IMPLIED WARRANTIES, INCLUDING, BUT NOT LIMITED TO, THE
IMPLIED WARRANTIES OF MERCHANTABILITY AND FITNESS FOR A PARTICULAR PURPOSE
ARE DISCLAIMED.  IN NO EVENT SHALL THE AUTHOR OR CONTRIBUTORS BE LIABLE
FOR ANY DIRECT, INDIRECT, INCIDENTAL, SPECIAL, EXEMPLARY, OR CONSEQUENTIAL
DAMAGES (INCLUDING, BUT NOT LIMITED TO, PROCUREMENT OF SUBSTITUTE GOODS
OR SERVICES; LOSS OF USE, DATA, OR PROFITS; OR BUSINESS INTERRUPTION)
HOWEVER CAUSED AND ON ANY THEORY OF LIABILITY, WHETHER IN CONTRACT, STRICT
LIABILITY, OR TORT (INCLUDING NEGLIGENCE OR OTHERWISE) ARISING IN ANY WAY
OUT OF THE USE OF THIS SOFTWARE, EVEN IF ADVISED OF THE POSSIBILITY OF
SUCH DAMAGE.
```

## inmath — MIT License

<https://github.com/Inochi2D/inmath>, a fork of
[gl3n](https://github.com/Dav1dde/gl3n).

```
Copyright:
   David Herberth, 2011-2021, 
   Inochi2D Project, 2021-2024

License: MIT
 
 Copyright (c) 2011, David Herberth.
               2021, Inochi2D Project.

 Permission is hereby granted, free of charge, to any person obtaining a copy
 of this software and associated documentation files (the "Software"), to deal
 in the Software without restriction, including without limitation the rights
 to use, copy, modify, merge, publish, distribute, sublicense, and/or sell
 copies of the Software, and to permit persons to whom the Software is
 furnished to do so, subject to the following conditions:

 The above copyright notice and this permission notice shall be included in
 all copies or substantial portions of the Software.

 THE SOFTWARE IS PROVIDED "AS IS", WITHOUT WARRANTY OF ANY KIND, EXPRESS OR
 IMPLIED, INCLUDING BUT NOT LIMITED TO THE WARRANTIES OF MERCHANTABILITY,
 FITNESS FOR A PARTICULAR PURPOSE AND NONINFRINGEMENT. IN NO EVENT SHALL THE
 AUTHORS OR COPYRIGHT HOLDERS BE LIABLE FOR ANY CLAIM, DAMAGES OR OTHER
 LIABILITY, WHETHER IN AN ACTION OF CONTRACT, TORT OR OTHERWISE, ARISING FROM,
 OUT OF OR IN CONNECTION WITH THE SOFTWARE OR THE USE OR OTHER DEALINGS IN
 THE SOFTWARE.
```



## LivLiv Player — Apache License 2.0

`crates/catchlight-importer/src/livliv/model-v4.json` and
`keyforms-v1.json` are unmodified schemas from
[LivLiv Player](https://github.com/livliv-dev/player), revision
`d999dea88981124168f9e9ab948eda8d2f23c453`. These files remain licensed under
Apache-2.0; see [LICENSE-APACHE]. The importer is informed by that revision's
`FORMAT.md` and `src/runtime/puppet.ts`. The import-time evaluator in
`crates/catchlight-importer/src/livliv/runtime.rs` ports that file's settled
pose calculations and keyform interpolation; those derived portions remain
Apache-2.0. It runs only during conversion and is not embedded in model files.

Upstream NOTICE:

> LivLiv Player
> Copyright 2026 LivLiv
>
> This product includes software developed by LivLiv (https://livliv.ai).
>
> The featured characters in characters/ are not licensed under the Apache
> License 2.0. Their own terms are in characters/LICENSE.md and
> characters/CREDITS.md. Three of them (Kujira, Kujira Q, Pen) come from
> other people's work.

No LivLiv character assets are distributed with Catchlight. Official samples
used locally for testing retain their own attribution, non-commercial-use,
watermark and redistribution conditions. Conversion does not grant additional
rights to a model or its textures.

## MediaPipe — Apache License 2.0

`crates/catchlight-tracking/models/` holds the three models of
[MediaPipe](https://github.com/google-ai-edge/mediapipe)'s face landmarker
(`face_landmarker.task`, float16, version 1), converted from TensorFlow Lite
to ONNX with `tf2onnx` and otherwise unmodified. They remain licensed under
Apache-2.0; see [LICENSE-APACHE].

The rest of that crate follows MediaPipe's face landmarker and face geometry
graphs: how frames are cropped for the models and their outputs read back,
the landmark smoothing, and the head-pose fit in `pose.rs`, whose canonical
face in `canonical.rs` is taken from MediaPipe's
`geometry_pipeline_metadata_landmarks`. Those derived portions remain
Apache-2.0.

> Copyright 2023 The MediaPipe Authors.

## HRNetV2 and mmpose — MIT License and Apache License 2.0

`catchlight-auto-rig`'s `face_landmarks` runs the HRNetV2-W18 network of
[HRNet-Facial-Landmark-Detection](https://github.com/HRNet/HRNet-Facial-Landmark-Detection)
(MIT) as [mmpose](https://github.com/open-mmlab/mmpose) v0.29.0 builds it,
and follows that version's top-down pipeline: the face crop, the flip test
(which mmpose adapted from Microsoft's MIT-licensed
[deep-high-resolution-net.pytorch](https://github.com/leoxiaobin/deep-high-resolution-net.pytorch))
and the unbiased heatmap decoding. Those derived portions remain Apache-2.0;
see [LICENSE-APACHE].

> Copyright 2018-2020 Open-MMLab.

The weights it reads are hysts' anime-face HRNetV2 checkpoint from
[anime-face-detector](https://github.com/hysts/anime-face-detector) (MIT),
published at <https://huggingface.co/hysts/anime-face-detector-hrnetv2>.
Catchlight does not distribute them.

## OpenCV — Apache License 2.0

<https://github.com/opencv/opencv>. The derived operations remain
Apache-2.0; see [LICENSE-APACHE].

## SciPy — BSD 3-Clause License

<https://github.com/scipy/scipy>.

```
Copyright (c) 2001-2002 Enthought, Inc. 2003, SciPy Developers.
All rights reserved.

Redistribution and use in source and binary forms, with or without
modification, are permitted provided that the following conditions
are met:

1. Redistributions of source code must retain the above copyright
   notice, this list of conditions and the following disclaimer.

2. Redistributions in binary form must reproduce the above
   copyright notice, this list of conditions and the following
   disclaimer in the documentation and/or other materials provided
   with the distribution.

3. Neither the name of the copyright holder nor the names of its
   contributors may be used to endorse or promote products derived
   from this software without specific prior written permission.

THIS SOFTWARE IS PROVIDED BY THE COPYRIGHT HOLDERS AND CONTRIBUTORS
"AS IS" AND ANY EXPRESS OR IMPLIED WARRANTIES, INCLUDING, BUT NOT
LIMITED TO, THE IMPLIED WARRANTIES OF MERCHANTABILITY AND FITNESS FOR
A PARTICULAR PURPOSE ARE DISCLAIMED. IN NO EVENT SHALL THE COPYRIGHT
OWNER OR CONTRIBUTORS BE LIABLE FOR ANY DIRECT, INDIRECT, INCIDENTAL,
SPECIAL, EXEMPLARY, OR CONSEQUENTIAL DAMAGES (INCLUDING, BUT NOT
LIMITED TO, PROCUREMENT OF SUBSTITUTE GOODS OR SERVICES; LOSS OF USE,
DATA, OR PROFITS; OR BUSINESS INTERRUPTION) HOWEVER CAUSED AND ON ANY
THEORY OF LIABILITY, WHETHER IN CONTRACT, STRICT LIABILITY, OR TORT
(INCLUDING NEGLIGENCE OR OTHERWISE) ARISING IN ANY WAY OUT OF THE USE
OF THIS SOFTWARE, EVEN IF ADVISED OF THE POSSIBILITY OF SUCH DAMAGE.
```

## NumPy — BSD 3-Clause License

<https://github.com/numpy/numpy>.

```
Copyright (c) 2005-2025, NumPy Developers.
All rights reserved.

Redistribution and use in source and binary forms, with or without
modification, are permitted provided that the following conditions are
met:

    * Redistributions of source code must retain the above copyright
       notice, this list of conditions and the following disclaimer.

    * Redistributions in binary form must reproduce the above
       copyright notice, this list of conditions and the following
       disclaimer in the documentation and/or other materials provided
       with the distribution.

    * Neither the name of the NumPy Developers nor the names of any
       contributors may be used to endorse or promote products derived
       from this software without specific prior written permission.

THIS SOFTWARE IS PROVIDED BY THE COPYRIGHT HOLDERS AND CONTRIBUTORS
"AS IS" AND ANY EXPRESS OR IMPLIED WARRANTIES, INCLUDING, BUT NOT
LIMITED TO, THE IMPLIED WARRANTIES OF MERCHANTABILITY AND FITNESS FOR
A PARTICULAR PURPOSE ARE DISCLAIMED. IN NO EVENT SHALL THE COPYRIGHT
OWNER OR CONTRIBUTORS BE LIABLE FOR ANY DIRECT, INDIRECT, INCIDENTAL,
SPECIAL, EXEMPLARY, OR CONSEQUENTIAL DAMAGES (INCLUDING, BUT NOT
LIMITED TO, PROCUREMENT OF SUBSTITUTE GOODS OR SERVICES; LOSS OF USE,
DATA, OR PROFITS; OR BUSINESS INTERRUPTION) HOWEVER CAUSED AND ON ANY
THEORY OF LIABILITY, WHETHER IN CONTRACT, STRICT LIABILITY, OR TORT
(INCLUDING NEGLIGENCE OR OTHERWISE) ARISING IN ANY WAY OUT OF THE USE
OF THIS SOFTWARE, EVEN IF ADVISED OF THE POSSIBILITY OF SUCH DAMAGE.
```

## Pillow — MIT-CMU License

<https://github.com/python-pillow/Pillow>.

```
The Python Imaging Library (PIL) is

    Copyright © 1997-2011 by Secret Labs AB
    Copyright © 1995-2011 by Fredrik Lundh and contributors

Pillow is the friendly PIL fork. It is

    Copyright © 2010 by Jeffrey 'Alex' Clark and contributors

Like PIL, Pillow is licensed under the open source MIT-CMU License:

By obtaining, using, and/or copying this software and/or its associated
documentation, you agree that you have read, understood, and will comply
with the following terms and conditions:

Permission to use, copy, modify and distribute this software and its
documentation for any purpose and without fee is hereby granted,
provided that the above copyright notice appears in all copies, and that
both that copyright notice and this permission notice appear in supporting
documentation, and that the name of Secret Labs AB or the author not be
used in advertising or publicity pertaining to distribution of the software
without specific, written prior permission.

SECRET LABS AB AND THE AUTHOR DISCLAIMS ALL WARRANTIES WITH REGARD TO THIS
SOFTWARE, INCLUDING ALL IMPLIED WARRANTIES OF MERCHANTABILITY AND FITNESS.
IN NO EVENT SHALL SECRET LABS AB OR THE AUTHOR BE LIABLE FOR ANY SPECIAL,
INDIRECT OR CONSEQUENTIAL DAMAGES OR ANY DAMAGES WHATSOEVER RESULTING FROM
LOSS OF USE, DATA OR PROFITS, WHETHER IN AN ACTION OF CONTRACT, NEGLIGENCE
OR OTHER TORTIOUS ACTION, ARISING OUT OF OR IN CONNECTION WITH THE USE OR
PERFORMANCE OF THIS SOFTWARE.
```
