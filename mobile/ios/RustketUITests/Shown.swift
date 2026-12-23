import XCTest

/// What one snapshot of the app holds: its own controls, and the parts of the system's keyboard.
@MainActor
struct Shown {
    struct Part: Equatable {
        let type: XCUIElement.ElementType
        let id: String
        let label: String
        let frame: CGRect

        @MainActor
        init(_ element: any XCUIElementAttributes) {
            type = element.elementType
            id = element.identifier
            label = element.label
            frame = element.frame
        }

        /// For a message: the identifier, else the words.
        var name: String { id.isEmpty ? "\"\(label)\"" : id }
    }

    /// Buttons, links and text fields outside the keyboard and an open menu.
    private(set) var controls: [Part] = []
    /// The lines of an open menu, whose height the system decides.
    private(set) var menu: [Part] = []
    /// An alert is open: the system draws it and holds the rest back.
    private(set) var hasAlert = false
    private var keyboard: [Part] = []

    init(_ snapshot: any XCUIElementSnapshot) {
        add(snapshot, inKeyboard: false, inMenu: false)
    }

    func isKeyboard(_ part: Part) -> Bool {
        part.type == .keyboard || part.type == .key || keyboard.contains(part)
    }

    private mutating func add(_ element: any XCUIElementSnapshot, inKeyboard: Bool, inMenu: Bool) {
        let part = Part(element)
        // Beside the keyboard its window holds "Next keyboard" and "Dictate".
        let inKeyboard =
            inKeyboard || part.type == .keyboard || part.id == "inputView"
            || (part.type == .window && Self.holds(.keyboard, element) && !Self.holds(.textField, element))
        // The app itself has no collection view.
        let inMenu = inMenu || part.type == .collectionView
        if part.type == .alert { hasAlert = true }
        if inKeyboard {
            keyboard.append(part)
        } else if [.button, .link, .textField, .secureTextField].contains(part.type) {
            if inMenu { menu.append(part) } else { controls.append(part) }
        }
        for child in element.children { add(child, inKeyboard: inKeyboard, inMenu: inMenu) }
    }

    private static func holds(_ type: XCUIElement.ElementType, _ element: any XCUIElementSnapshot) -> Bool {
        element.elementType == type || element.children.contains { holds(type, $0) }
    }
}
