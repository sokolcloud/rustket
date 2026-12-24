import XCTest

/// An element of a tree that a test makes up, to hold the walks' own rules without an app.
final class Made: NSObject, XCUIElementSnapshot {
    let elementType: XCUIElement.ElementType
    let identifier: String
    let label: String
    let frame: CGRect
    let children: [any XCUIElementSnapshot]

    let value: Any? = nil
    let title = ""
    let isEnabled = true
    let horizontalSizeClass = XCUIElement.SizeClass.unspecified
    let verticalSizeClass = XCUIElement.SizeClass.unspecified
    let placeholderValue: String? = nil
    let isSelected = false
    let hasFocus = false
    let dictionaryRepresentation: [XCUIElement.AttributeName: Any] = [:]

    init(
        _ type: XCUIElement.ElementType, _ label: String = "", id: String = "", _ frame: CGRect = .zero,
        holds children: [Made] = []
    ) {
        elementType = type
        self.label = label
        identifier = id
        self.frame = frame
        self.children = children
    }
}
