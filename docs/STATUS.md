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
- View tree, layout, hit testing, buttons, labels (wrapped to width), scrolling tables.
- SDL2 window, text rendering, typed characters and Backspace (`butterfly-sdl`).
- C ABI and Swift SDK: `UIView`, `UILabel`, `UIButton`, `UITableView`,
  `UIViewController`, `Butterfly.run`, plus the AppKit-style `NSView`, `NSTextField`,
  `NSButton`, `NSWindow`, and `NSApplication`.
- Seven example apps build: hello, tables, pages, raycast, tictactoe, webkit, appkit-hello.

**`.ipa` path**
- `butterfly ipa inspect` (with `--imports`), `butterfly ipa load`.
- Loader: classic dyld opcodes and chained fixups (decoded and applied), import stubs,
  export trie decoding, and a clear rejection of FairPlay-encrypted binaries.
- `butterfly ipa run` launches the app under Unicorn and prints the Objective-C message log.
- Taps: a button's target and action are recorded, and a tap runs the app's own
  method. A presented controller replaces the screen until it is dismissed.
- Frames: each view's `setFrame:` or `initWithFrame:` rectangle is read from the float
  registers and applied to the window layout.
- Text input: the window sends typed characters to the first text field, and the
  app reads them back through `UITextField text`.
- `--show` opens the app's screen in a window. `--tap "<title>"` and `--type "<text>"`
  drive the app from the command line, which is how the flows above were checked.

**Sample app** (`BitbarIOSSample`, public sample, unencrypted)
- Launches end to end (229 Objective-C messages, returns from the entry point).
- Tapping "Ask mom for help" or "Answer" runs the app's code. Typing a name and
  pressing Answer shows the app's reply. Back returns to the main screen.

## What is stubbed or approximate

- **Objective-C runtime:** class and method metadata is read from the image.
  Host code answers the UIKit and Core Animation messages the sample sends. Most of
  UIKit is a no-op beyond what the screen needs.
- **Layers:** a view stands in for its layer. Layer properties are set, never drawn.
- **Radio buttons:** drawn as plain buttons with a "○" marker, not as radio controls.
- **Text fields:** single-line typing with a click-to-focus and a cursor. No selection,
  and no text-entry keyboard beyond characters and Backspace.
- **Layout:** the app's frames are used as constraints. Views the app doesn't frame
  stack vertically.
- **Variadic factories:** `arrayWithObjects:` reads its extra arguments from the stack
  (Apple's arm64 convention). Not covered by a test.
- **Stub modules:** `CoreMedia` (time values), `CoreMIDI`, `CoreServices` (status
  codes), and `CoreVideo` (pixel buffer sizes) compile and return safe defaults. No
  playback, MIDI devices, or video decoding.
- **Stub addresses:** import stubs live at `0x7000_0000_0000`. The emulator stack is at
  `0x7FFF_0000_0000`, so the requested `0x7FFF_0000_0000+` range is not used.

## Not built yet

- **Frameworks.** `ipa load` and `ipa run` find embedded `Frameworks/` binaries, map them,
  and bind the app's matching imports to their exports, so the app's calls run framework
  code. Checked with `build/frameworks-test/Sample-with-Frameworks.ipa`, a sample copy with
  a hand-built dylib. Real frameworks from Xcode have not been tested.
- **Chained fixups and export trie on a real binary.** Both are tested with synthetic
  data only. Real iOS 15+ binaries have not been available here.
- **arm64e and newer pointer formats** in chained fixups return explicit errors.

## Next steps

1. Load embedded frameworks, then resolve their exports and binds.
2. Test chained fixups and the variadic factory against real binaries.
3. Draw radio buttons and text fields as their own controls, with cursor and focus.

## Tools

- `butterfly ipa inspect <file.ipa> [--imports]`
- `butterfly ipa load <file.ipa>`
- `butterfly ipa run <file.ipa> [--show] [--type "<text>"] [--tap "<title>" ...]`
- `butterfly build | run | check | preview <app-dir>`
- `butterfly doctor`

Tests: `cargo test --workspace` (58 tests at the time of writing).

## Swift runtime (in progress)

Feather.ipa (a SwiftUI app) loads and runs through its Objective-C setup. The Swift runtime
entry points it calls are being implemented in `crates/butterfly-emu/src/swift.rs`:

- Done: heap allocation (`swift_allocObject`, `swift_slowAlloc`), reference counting
  (`swift_retain`/`release` and variants, without freeing memory yet), uniqueness checks,
  `swift_once`, access and throw hooks, singleton metadata and witness tables (stable
  blocks, not yet filled in).
- Stops at: SwiftUI's `App.main()`. SwiftUI is not in the app bundle, so reaching a
  SwiftUI window needs a SwiftUI layer of our own.
- Also done: boxes, buffers, dynamic object type, weak and unowned references (no clearing
  on free, since memory is never freed), and `swift_stdlib_random` (fixed seed, not secure).
- Coverage: 52 of the 142 Swift runtime functions Feather imports. Also done: error
  retain and release, static and stack objects, task and coroutine allocation,
  default-actor hooks, and traps for unexpected states that report a clear fault.
- Metadata reading: `butterfly ipa load` decodes the image's nominal type descriptors
  (`__swift5_types`). On Feather it finds 2,449 types, with their kinds and names (for
  example `DownloadManager`, `CGSize`). This is checked against real data, not synthetic
  bytes.
- Not done (90): metadata layout and generic metadata, dynamic casts, key paths, async
  tasks and task groups, array element operations, and typed errors. These need the
  metadata layout first, so they stop with a clear "unimplemented import" message.

## Modules

- **CoreMedia:** time values (`CMTime`) and `CMAudioPlayer`, which plays 16-bit PCM WAV
  files through SDL's audio queue. Other audio formats are rejected with a reason.
- **CoreVideo:** pixel buffers with real BGRA storage. They can be filled and read back.
  No decoding or drawing from video sources yet.
- **CoreMIDI:** stub. It reports zero devices, because this layer has no MIDI backend.
- **CoreServices:** status codes only.
