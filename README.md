# Butterfly

A Linux-first compatibility layer for **source-based** iOS-style apps. You write or
obtain an app as a folder of Swift or C sources with a `butterfly.toml` manifest,
and Butterfly builds it against a UIKit-style API implemented in Rust.

Butterfly builds Swift source apps for Linux. It does not yet execute iOS binaries
from `.ipa` archives; IPA inspection and Mach-O metadata parsing are the first
steps toward evaluating binary compatibility. The Mach-O loader currently maps
unencrypted arm64 application images and applies classic dyld pointer fixups into
a non-executable buffer; it does not run the app.

## Layout

```
crates/
  butterfly-core/   Rust: view tree, layout, backend trait
  butterfly-abi/    Rust: C ABI (cdylib/staticlib) + include/butterfly.h
  butterfly-macho/  Rust: safe 64-bit Mach-O/FAT parser and static arm64 mapper
  butterfly-cli/    Rust: `butterfly` command (check, preview, build, run)
sdk/
  ButterflyKit/     Swift package: ButterflyKit API, `UIKit`, and `WebKit` compatibility modules
apps/
  hello/            Example app: butterfly.toml + src/main.swift
  tables/           Table-view demo
  tictactoe/        Playable button-based game demo
  webkit/           Embedded WebKitGTK demo
  foundation/       Foundation run-loop, timer, GCD, notification, and sandbox demo
```

## Build and test

Requires Rust (cargo) and the Swift 6.3 toolchain on `PATH`.

If the Swift toolchain is installed outside `PATH`, or `swiftc` fails with a missing
`libncurses.so.6`, point the shell at it and at a directory that contains that library:

```sh
export PATH=/path/to/swift/usr/bin:$PATH
export LD_LIBRARY_PATH=/path/to/lib-with-libncurses:$LD_LIBRARY_PATH
```

`cargo test --workspace` includes a headless test that drives a table through the C ABI,
taps a row, and checks the selection in the text dump. It opens no window.


```sh
cargo test --workspace
cargo run -p butterfly-cli -- check apps/hello
cargo run -p butterfly-cli -- preview apps/hello
cargo run -p butterfly-cli -- run apps/hello
cargo run -p butterfly-cli -- run apps/tictactoe
cargo run -p butterfly-cli -- run apps/webkit
cargo run -p butterfly-cli -- ipa inspect path/to/App.ipa
cargo run -p butterfly-cli -- ipa load path/to/App.ipa
```

`butterfly run <app-dir>` builds and launches the app. Add `--build-only` to
compile without opening a window. `butterfly build <app-dir>` builds without
launching it. Both commands compile the Swift app, ButterflyKit, and Rust runtime.

System requirements: `sdl2`, `sdl2_ttf`, and `webkit2gtk-4.1` (pkg-config must find them), and
DejaVu Sans at `/usr/share/fonts/TTF/DejaVuSans.ttf`.

## App manifest

```toml
[app]
name = "Hello Butterfly"
bundle_id = "dev.example.hello"
version = "0.1.0"
entry = "src/main.swift"
```

## Status

- Done: view tree, stacking layout, hit testing, text backend, SDL2 window
  backend (`butterfly-sdl`), C ABI with `bf_run` event loop, manifest validation,
  `UIKit` import compatibility via a re-export of `ButterflyKit`, which provides
  `UIView`, `UILabel`, `UIButton` (with `onTap`), basic vertical/horizontal
  `UIStackView` layout, parent/sibling-edge/center/fixed-size `NSLayoutConstraint`s,
  `WKWebView` URL/HTML rendering through WebKitGTK, `UIViewController`, `Butterfly.run`,
  and `UITableView` with `UITableViewCell` title/detail text,
  accessories, sections, selection, scrolling, and data source and delegate
  protocols (demos in `apps/tables`, `apps/tictactoe`, and `apps/webkit`).
- Limited: WebKit pages render into the SDL view; pointer forwarding, navigation
  delegates, and JavaScript message handlers are not implemented.
- Added: NSRunLoop-backed NSTimer delivery, notification center, JSON-backed
  NSUserDefaults, sandbox-mapped NSFileManager, and main/global dispatch queues.
- Compatibility shims: UIKit controls and view controllers; Foundation/CoreFoundation
  data types and run-loop-style APIs; CoreGraphics/CoreText geometry and drawing
  types; QuartzCore layers/animations/display-link types; ImageIO/AVFoundation;
  CoreMotion/CoreLocation; and Metal/OpenGLES API declarations. These are source
  compatibility surfaces, not binary-compatible Apple framework implementations.
- Done: `butterfly ipa inspect <file.ipa>` reads bundle identity and executable
  metadata from XML or binary plists, then reports architectures, file types,
  linked dylibs, and encryption markers using the safe `butterfly-macho` parser.
  Inspection is read-only and does not extract or execute the app.
- In progress: `butterfly ipa load <file.ipa>` statically maps an unencrypted
  arm64 `MH_EXECUTE` image into a bounded, non-executable buffer, applies classic
  pointer rebase/bind streams, and reports unresolved imports. Chained fixups,
  encrypted images, and non-pointer fixup types are explicitly unsupported; this
  command does not execute the app or provide callable import stubs.
- Not implemented: Objective-C ABI binaries, `libobjc.A.dylib`, Swift `.dylib`
  binaries, iOS `.ipa` execution, nib/storyboard archive decoding,
  real Metal/OpenGLES GPU execution, and hardware sensor/media backends.
- Verified: core tests pass (`cargo test --workspace`). Building Swift apps requires
  `swiftc` on `PATH`.
- Next: constraint priorities/multipliers, stack alignment/distribution, app lifecycle, text input,
  custom table-cell subviews, cell reuse, and broader Foundation coverage.


## License

MIT OR Apache-2.0.

## Detailed status

What works, what is stubbed, and what is next are in [docs/STATUS.md](docs/STATUS.md).
