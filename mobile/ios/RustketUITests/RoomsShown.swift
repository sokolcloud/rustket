import XCTest

/// The list of the rooms in one snapshot of the app.
@MainActor
struct RoomsShown {
    /// A header or a room, as VoiceOver has it.
    struct Line: Equatable {
        let id: String
        let label: String
        let value: String
        let frame: CGRect
        /// Of the number at its end.
        let badge: CGRect?
    }

    /// From top to bottom, also those that are partly behind the bar.
    private(set) var lines: [Line] = []
    /// The navigation bar.
    private(set) var bar: CGRect?
    /// The strip while it lies over the rooms. With the largest texts it scrolls with them.
    private(set) var stripOverRooms: CGRect?
    /// What is wrong with the elements of a line: it has to be one.
    private(set) var faults: [String] = []
    /// The strip's lines and its button, wherever it stands.
    private var strip: [(id: String, frame: CGRect)] = []

    /// Of the strip's ground around its words.
    private static let stripPadding: CGFloat = 6

    init(_ snapshot: any XCUIElementSnapshot) {
        add(snapshot, scrolls: false)
        lines.sort { $0.frame.minY < $1.frame.minY }
        for (line, next) in zip(lines, lines.dropFirst()) where next.frame.minY < line.frame.maxY - 1 {
            faults.append("\(next.id) lies over \(line.id)")
        }
        for (number, part) in strip.enumerated() {
            if part.frame.minX < snapshot.frame.minX - 1 || part.frame.maxX > snapshot.frame.maxX + 1 {
                faults.append("\(part.id) stands out of the window")
            }
            for other in strip[..<number] where other.frame.insetBy(dx: 1, dy: 1).intersects(part.frame) {
                faults.append("\(part.id) lies over \(other.id)")
            }
        }
        if let strip = stripOverRooms {
            stripOverRooms = strip.insetBy(dx: 0, dy: -Self.stripPadding)
            if let bar, strip.minY < bar.maxY - 1 { faults.append("the strip lies under the bar") }
        }
    }

    /// Where the rooms begin to be seen.
    var top: CGFloat { max(bar?.maxY ?? 0, stripOverRooms?.maxY ?? 0) }

    /// The first line that is wholly seen.
    var first: Line? { lines.first { $0.frame.minY >= top - 1 } }

    /// Of the page of a room, which is no line of the list.
    private static let ofThePage = [
        "room.title", "room.opening", "room.typing", "room.bottom", "room.note", "room.attach",
    ]

    static func isRoom(_ id: String) -> Bool { id.hasPrefix("room.") && !ofThePage.contains(id) }

    private static func isLine(_ id: String) -> Bool { isRoom(id) || id.hasPrefix("section.") }

    static func hasLines(_ element: any XCUIElementSnapshot) -> Bool {
        isLine(element.identifier) || element.children.contains(where: hasLines)
    }

    private mutating func add(_ element: any XCUIElementSnapshot, scrolls: Bool) {
        let id = element.identifier
        if element.elementType == .navigationBar, bar == nil { bar = element.frame }
        if element.elementType == .cell, Self.hasLines(element) { return addLine(element) }
        // Outside a cell too, should the system leave the cells out.
        if Self.isLine(id) { return addLine(element) }
        if id.hasPrefix("strip.") {
            if !strip.contains(where: { $0.id == id }) { strip.append((id, element.frame)) }
            if !scrolls { stripOverRooms = stripOverRooms.map { $0.union(element.frame) } ?? element.frame }
        }
        let scrolls = scrolls || [.collectionView, .scrollView].contains(element.elementType)
        for child in element.children { add(child, scrolls: scrolls) }
    }

    /// The outermost elements with words are those that VoiceOver has: it does not go into a button, though
    /// the tree shows the texts in it.
    private mutating func addLine(_ cell: any XCUIElementSnapshot) {
        let named = Self.named(cell)
        guard let line = named.first(where: { Self.isLine($0.identifier) }) else {
            faults.append("a line without words")
            return
        }
        let id = line.identifier
        if named.count > 1 { faults.append("\(id) is more than one element") }
        if lines.contains(where: { $0.id == id }) { faults.append("\(id) is there twice") }
        lines.append(
            Line(
                id: id, label: line.label, value: line.value as? String ?? "",
                frame: Self.rounded(line.frame), badge: Self.badge(in: line).map(Self.rounded)))
    }

    /// To a hundredth of a point: one place on the screen comes back as -126 and as -125.99999999999989.
    private static func rounded(_ frame: CGRect) -> CGRect {
        func round(_ length: CGFloat) -> CGFloat { (length * 100).rounded() / 100 }
        return CGRect(
            x: round(frame.minX), y: round(frame.minY), width: round(frame.width), height: round(frame.height))
    }

    /// The letter of an avatar stands at the other end.
    private static func badge(in line: any XCUIElementSnapshot) -> CGRect? {
        func find(_ element: any XCUIElementSnapshot) -> CGRect? {
            if element.elementType == .staticText, Int(element.label) != nil, element.frame.midX > line.frame.midX {
                return element.frame
            }
            return element.children.lazy.compactMap(find).first
        }
        return find(line)
    }

    private static func named(_ element: any XCUIElementSnapshot) -> [any XCUIElementSnapshot] {
        element.label.isEmpty && !isLine(element.identifier) ? element.children.flatMap(named) : [element]
    }
}
