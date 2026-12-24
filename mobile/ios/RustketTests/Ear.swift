import UIKit
import XCTest

/// What VoiceOver meets on a window, in its order. SwiftUI makes its elements only for somebody who asks for them.
@MainActor
enum Ear {
    @MainActor
    struct Element {
        let object: NSObject
        let id: String

        var label: String { object.accessibilityLabel ?? "" }
        /// Not their names alone: these can be done.
        var actions: [UIAccessibilityCustomAction] { object.accessibilityCustomActions ?? [] }

        /// The double tap.
        @discardableResult
        func activate() -> Bool { object.accessibilityActivate() }
    }

    /// To be called before the view is made.
    static func listen() throws {
        let library = dlopen("/usr/lib/libAccessibility.dylib", RTLD_NOW)
        let enable = try XCTUnwrap(dlsym(library, "_AXSApplicationAccessibilitySetEnabled"), "nobody can listen")
        unsafeBitCast(enable, to: (@convention(c) (Int32) -> Void).self)(1)
    }

    static func elements(_ object: NSObject) -> [Element] {
        if let view = object as? UIView, view.isHidden || view.accessibilityElementsHidden { return [] }
        if object.isAccessibilityElement { return [Element(object: object, id: id(object))] }
        if let list = object as? UICollectionView {
            // A list is read by its places, whatever cell was made first.
            return list.visibleCells.sorted { $0.frame.minY < $1.frame.minY }.flatMap(elements)
        }
        let children = object.accessibilityElements as? [NSObject] ?? (object as? UIView)?.subviews ?? []
        return children.flatMap(elements)
    }

    static func element(_ id: String, in object: NSObject) -> Element? { elements(object).first { $0.id == id } }

    private static func id(_ object: NSObject) -> String {
        guard object.responds(to: NSSelectorFromString("accessibilityIdentifier")) else { return "" }
        return object.value(forKey: "accessibilityIdentifier") as? String ?? ""
    }
}

extension UIAccessibilityCustomAction {
    @MainActor
    func act() {
        if let actionHandler {
            _ = actionHandler(self)
        } else {
            _ = target?.perform(selector, with: self)
        }
    }
}
