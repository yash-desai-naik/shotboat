# Third-party notices

Shotboat's own code is MIT-licensed (see [LICENSE](LICENSE)). It includes or links the following
third-party material, which keeps its own license.

## Ocrs text recognition models

`assets/models/text-detection.onnx` and `assets/models/text-recognition.onnx` are built into the
Shotboat executable unmodified.

> Ocrs models (https://github.com/robertknight/ocrs-models), trained on the
> HierText dataset by Google Research. Licensed under CC BY-SA 4.0.

License text: https://creativecommons.org/licenses/by-sa/4.0/

These models are **not** covered by Shotboat's MIT license. If you change and redistribute them,
the changed models must be shared under CC BY-SA 4.0.

## Rust crates

Shotboat is built from Rust crates listed in `Cargo.lock`, among them
[ocrs](https://github.com/robertknight/ocrs) and [rten](https://github.com/robertknight/rten)
(MIT or Apache-2.0), [egui/eframe](https://github.com/emilk/egui) (MIT or Apache-2.0),
[tiny-skia](https://github.com/linebender/tiny-skia) (BSD-3-Clause),
[ab_glyph](https://github.com/alexheretic/ab-glyph) (Apache-2.0),
[resvg](https://github.com/linebender/resvg) (Apache-2.0 or MIT),
[image](https://github.com/image-rs/image) (MIT or Apache-2.0),
[rqrr](https://github.com/WanzenBug/rqrr) (MIT or Apache-2.0) and
[windows-rs](https://github.com/microsoft/windows-rs) (MIT or Apache-2.0). Each crate's license
is in its source, as published on [crates.io](https://crates.io).

## Fonts

Shotboat draws text with fonts already installed in Windows (Segoe UI); it doesn't ship any.
