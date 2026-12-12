// swift-tools-version:5.9
import PackageDescription

// ButterflyKit links against the Rust runtime built by `cargo build -p butterfly-abi`.
// The linker search path is relative to this package: sdk/ButterflyKit -> target/debug.
let package = Package(
    name: "ButterflyKit",
    products: [
        .library(name: "ButterflyKit", targets: ["ButterflyKit"]),
        .library(name: "UIKit", targets: ["UIKit"]),
        .library(name: "AppKit", targets: ["AppKit"]),
        .library(name: "CoreMedia", targets: ["CoreMedia"]),
        .library(name: "CoreMIDI", targets: ["CoreMIDI"]),
        .library(name: "CoreServices", targets: ["CoreServices"]),
        .library(name: "CoreVideo", targets: ["CoreVideo"]),
        .library(name: "WebKit", targets: ["WebKit"]),
        .library(name: "CoreGraphics", targets: ["CoreGraphics"]),
        .library(name: "CoreFoundation", targets: ["CoreFoundation"]),
        .library(name: "CoreText", targets: ["CoreText"]),
        .library(name: "QuartzCore", targets: ["QuartzCore"]),
        .library(name: "ImageIO", targets: ["ImageIO"]),
        .library(name: "AVFoundation", targets: ["AVFoundation"]),
        .library(name: "AudioToolbox", targets: ["AudioToolbox"]),
        .library(name: "CoreMotion", targets: ["CoreMotion"]),
        .library(name: "CoreLocation", targets: ["CoreLocation"]),
        .library(name: "Metal", targets: ["Metal"]),
        .library(name: "OpenGLES", targets: ["OpenGLES"]),
    ],
    targets: [
        .target(
            name: "CButterfly",
            path: "Sources/CButterfly",
            publicHeadersPath: "include"
        ),
        .target(
            name: "ButterflyKit",
            dependencies: ["CButterfly"],
            path: "Sources/ButterflyKit",
            linkerSettings: [
                .unsafeFlags(["-L", "../../target/debug"]),
                .linkedLibrary("butterfly_abi"),
                .linkedLibrary("dl"),
                .linkedLibrary("pthread"),
                .linkedLibrary("m"),
            ]
        ),
        .target(
            name: "UIKit",
            dependencies: ["ButterflyKit"],
            path: "Sources/UIKit"
        ),
        .target(
            name: "AppKit",
            dependencies: ["ButterflyKit"],
            path: "Sources/AppKit"
        ),
        .target(
            name: "WebKit",
            dependencies: ["ButterflyKit"],
            path: "Sources/WebKit"
        ),
        .target(name: "CoreGraphics", dependencies: ["ButterflyKit"], path: "Sources/CoreGraphics"),
        .target(name: "CoreFoundation", dependencies: ["ButterflyKit"], path: "Sources/CoreFoundation"),
        .target(name: "CoreText", dependencies: ["ButterflyKit"], path: "Sources/CoreText"),
        .target(name: "QuartzCore", dependencies: ["ButterflyKit", "CoreGraphics"], path: "Sources/QuartzCore"),
        .target(name: "ImageIO", dependencies: ["ButterflyKit"], path: "Sources/ImageIO"),
        .target(name: "AVFoundation", dependencies: ["ButterflyKit"], path: "Sources/AVFoundation"),
        .target(name: "AudioToolbox", dependencies: ["ButterflyKit"], path: "Sources/AudioToolbox"),
        .target(name: "CoreMotion", dependencies: ["ButterflyKit"], path: "Sources/CoreMotion"),
        .target(name: "CoreLocation", dependencies: ["ButterflyKit"], path: "Sources/CoreLocation"),
        .target(name: "Metal", dependencies: ["ButterflyKit"], path: "Sources/Metal"),
        .target(name: "OpenGLES", dependencies: ["ButterflyKit"], path: "Sources/OpenGLES"),
        .target(
            name: "CoreMedia",
            dependencies: ["ButterflyKit"],
            path: "Sources/CoreMedia"
        ),
        .target(
            name: "CoreMIDI",
            path: "Sources/CoreMIDI"
        ),
        .target(
            name: "CoreServices",
            path: "Sources/CoreServices"
        ),
        .target(
            name: "CoreVideo",
            path: "Sources/CoreVideo"
        ),
    ]
)