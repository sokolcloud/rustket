// swift-tools-version: 6.2
// Everything of the iOS app that is not a view, built and tested with `dev/ios-kit.sh` on macOS
// (and Linux). The script writes the two targets under build/kit first: the bindings that UniFFI
// generates from the host's library and a module map for their C header.
import PackageDescription

let checked: [SwiftSetting] = [
    .swiftLanguageMode(.v5),
    .enableUpcomingFeature("StrictConcurrency"),
]

let package = Package(
    name: "RustketKit",
    platforms: [.macOS(.v14), .iOS(.v17)],
    products: [
        .library(name: "RustketKit", targets: ["RustketKit"])
    ],
    targets: [
        .systemLibrary(name: "RustketCoreFFI", path: "build/kit/RustketCoreFFI"),
        .target(
            name: "RustketCore",
            dependencies: ["RustketCoreFFI"],
            path: "build/kit/RustketCore",
            swiftSettings: [.swiftLanguageMode(.v5)]
        ),
        // Warnings are errors here: a second run does not compile an unchanged module again and
        // would hide them.
        .target(
            name: "RustketKit",
            dependencies: ["RustketCore"],
            path: "RustketKit",
            swiftSettings: checked + [.treatAllWarnings(as: .error)]
        ),
        .testTarget(
            name: "RustketKitTests",
            dependencies: ["RustketKit"],
            path: "RustketKitTests",
            exclude: ["Generated"],
            swiftSettings: checked
        ),
    ]
)
