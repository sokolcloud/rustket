import Foundation

/// The JSON files beside the sources (`Strings`, the tests' `Generated`): read from the source
/// tree in the package, from the bundle in Xcode, where `Bundle.module` does not exist.
public enum KitFiles {
    private final class InThisBundle {}

    /// `<root>/<name>`; in Xcode the folder of that name in the resources of `type`'s bundle.
    public static func folder(_ name: String, root: URL, bundleOf type: AnyClass) -> URL {
        #if SWIFT_PACKAGE
            return root.appendingPathComponent(name, isDirectory: true)
        #else
            let bundle = Bundle(for: type)
            return (bundle.resourceURL ?? bundle.bundleURL).appendingPathComponent(name, isDirectory: true)
        #endif
    }

    /// The language files.
    public static var strings: URL {
        // <package>/RustketKit/Strings/KitFiles.swift
        let package = URL(fileURLWithPath: #filePath)
            .deletingLastPathComponent().deletingLastPathComponent().deletingLastPathComponent()
        return folder("Strings", root: package, bundleOf: InThisBundle.self)
    }
}
