# Butterfly status

Butterfly runs iOS-style apps on Linux. It handles two kinds of input:

- **Source apps** (Swift or C plus a `butterfly.toml`): built with `butterfly build`
  against the ButterflyKit SDK and run in an SDL2 window.
- **Unencrypted `.ipa` files** (`cryptid == 0`): read, mapped, and run on a Unicorn
  arm64 CPU emulator, with Objective-C messages handled by the host.

FairPlay-encrypted App Store binaries are rejected up front. This project does not
decrypt them.

## What works

**Source path**
- View tree, layout, hit testing, buttons, labels, scrolling tables (`butterfly-core`).
- SDL2 window and text backend (`butterfly-sdl`).
- C ABI and Swift SDK: `UIView`, `UILabel`, `UIButton`, `UITableView`,
  `UIViewController`, `Butterfly.run`.
- Seven example apps build and launch: hello, pages, raycast, tables, tictactoe, webkit.

**`.ipa` path**
- `butterfly ipa inspect`: architecture, encryption, dylibs, imports (`--imports`
  marks classes ButterflyKit declares).
- `butterfly ipa load`: maps segments, applies classic dyld opcodes and chained
  fixups, creates import stubs, reports entry point, rebase count, and bind count.
- Chained fixups: decodes the header, imports, and pointer chains, then applies
  rebases and binds. Tested with synthetic data only.
- Export trie: decoded into names, addresses, and re-exports. Tested with synthetic
  data only.
- Taps: a button's `addTarget:action:` is recorded, and a tap runs the app's action on
  the emulator. A presented controller replaces the screen until it is dismissed.
- `butterfly ipa run`: runs the entry point under Unicorn. Imports are trapped
  and handled by host code. Prints the stop reason and the Objective-C message log.
- `butterfly ipa run --show`: also opens a window with the app's view tree (labels,
  buttons, containers, stacked layout).

**Sample app result** (`BitbarIOSSample`, public sample, unencrypted)
- Launches end to end: 229 Objective-C messages, then returns from the entry point.
- Screen tree: 3 radio groups, 4 buttons, a question label, an image view, a text
  field.

## What is stubbed or approximate

- **Objective-C runtime:** class and method metadata is read from the image.
  `objc_msgSend` dispatches to app-defined methods, and host code answers UIKit and
  Core Animation messages. Most UIKit behavior is a no-op.
- **Layers:** a view stands in for its layer, and `CGColor` returns the color object.
  Layer properties are set but never drawn.
- **Frames:** `setFrame:` and other CGRect arguments are ignored. Layout stacks views
  vertically.
- **Strings:** `setText:` and `setTitle:forState:` read CoreFoundation strings. Other
  string types are not read.
- **Variadic factories:** `arrayWithObjects:` reads its extra arguments from the stack,
  following Apple's arm64 convention. Not yet covered by a test.
- **Stub addresses:** import stubs live at `0x7000_0000_0000`. The emulator stack is at
  `0x7FFF_0000_0000`, so the requested `0x7FFF_0000_0000+` range is not used.
- **Data imports:** class and runtime-variable imports point at zeroed objects.

## Not built yet

- **Multi-image loading.** Embedded `Frameworks/*.framework` and `.dylib` files are not
  loaded, so their exports are not resolved. The sample has none, so this can't be
  tested with it.
- **Drawing from app state.** The window shows the view tree as built, not the app's
  real frames, colors, or images.
- **arm64e and newer pointer formats** in chained fixups. These return explicit
  "unsupported" errors.

## Next steps, in order

1. Record frames (`setFrame:`) from the CGRect registers and use them in the window.
2. Load embedded frameworks, then resolve their exports and binds.
3. Test the variadic factory and the chained-fixup path on a real binary.

## Tools

- `butterfly ipa inspect <file.ipa> [--imports]`
- `butterfly ipa load <file.ipa>`
- `butterfly ipa run <file.ipa> [--show] [--tap "<title>" ...]`
- `butterfly build | run | check | preview <app-dir>`
- `butterfly doctor`

Tests: `cargo test --workspace` (56 tests at the time of writing).

## Modules

- `CoreMedia` (time values), `CoreMIDI`, `CoreServices` (status codes), and `CoreVideo`
  (pixel buffer sizes) are stub modules: they compile and give safe default values.
  Playback, MIDI devices, and video decoding are not implemented.
