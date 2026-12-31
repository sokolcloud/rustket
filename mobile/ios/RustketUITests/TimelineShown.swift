import XCTest

/// The page of a room in one snapshot of the app.
@MainActor
struct TimelineShown {
    /// As VoiceOver has it. `id`: "row." and the message's id, "day." and the day, "divider", "timeline.top"
    /// or what a thread has in its place.
    struct Line: Equatable {
        let id: String
        let label: String
        let frame: CGRect
    }

    /// The lines of the list from top to bottom, also those that are behind the bars.
    private(set) var lines: [Line] = []
    /// What is wrong with a line's elements or with the places of what lies over the list.
    private(set) var faults: [String] = []
    /// The bar, the strip's lines, the bar over unread messages, the note on encryption, the button to the newest
    /// message, who is typing, the last line.
    private var over: [(id: String, frame: CGRect)] = []

    /// `free`: what the app says is covered by nothing.
    init(_ snapshot: any XCUIElementSnapshot, free: ClosedRange<CGFloat>?) {
        add(snapshot, inList: false)
        // Where the bar over unread messages has no room it is not drawn. VoiceOver does not have it then either, but
        // a snapshot does.
        if let free { over.removeAll { $0.id == "bar.unread" && $0.frame.maxY > free.lowerBound + 1 } }
        for (line, next) in zip(lines, lines.dropFirst()) where next.frame.minY < line.frame.maxY - 1 {
            faults.append("\(next.id) stands over or above \(line.id)")
        }
        let numbers = messages.compactMap(Self.number)
        if numbers != numbers.sorted() { faults.append("the messages are not in their order") }
        over.sort { $0.frame.minY < $1.frame.minY }
        for (part, next) in zip(over, over.dropFirst()) where next.frame.minY < part.frame.maxY - 1 {
            faults.append("\(next.id) \(Self.span(next.frame)) lies over \(part.id) \(Self.span(part.frame))")
        }
        let window = snapshot.frame.insetBy(dx: -1, dy: -1)
        for part in over where part.id != "bar" && !window.contains(part.frame) {
            faults.append("\(part.id) stands out of the window")
        }
        for line in lines where line.frame.minX < window.minX || line.frame.maxX > window.maxX {
            faults.append("\(line.id) is wider than the window")
        }
    }

    /// The ids of the messages without "row.".
    var messages: [String] { lines.filter { $0.id.hasPrefix("row.") }.map { String($0.id.dropFirst(4)) } }

    /// Of a message that the mock counts: "demo-long-h351" is 351.
    static func number(_ id: String) -> Int? {
        id.firstMatch(of: /-h(\d+)$/).flatMap { Int($0.1) }
    }

    private static func span(_ frame: CGRect) -> String { "(\(frame.minY) to \(frame.maxY))" }

    private static let lone = ["timeline.top", "divider"]
    /// Of a thread: how many replies there are, with what the page above them says, and what stands for its first message.
    private static let ofThread = ["thread.replies", "thread.parent.loading", "thread.parent.retry"]
    private static let above = [
        "timeline.state", "room.typing", "room.bottom", "room.note", "bar.unread", "button.newest",
        "composer.line", "composer.also", "composer.field", "composer.kept", "composer.question", "composer.agree",
    ]

    private static func isLine(_ id: String) -> Bool {
        id.hasPrefix("row.") || id.hasPrefix("day.") || lone.contains(id) || ofThread.contains(id)
    }

    private mutating func add(_ element: any XCUIElementSnapshot, inList: Bool) {
        let id = element.identifier
        if element.elementType == .navigationBar { return over.append(("bar", element.frame)) }
        if inList, element.elementType == .cell { return addLine(element) }
        let isOver = id.hasPrefix("strip.") || Self.above.contains(id)
        if !inList, isOver, !over.contains(where: { $0.id == id }) {
            // The strip has its button beside or below its words.
            if id != "strip.retry" { over.append((id, element.frame)) }
        }
        let inList = inList || element.elementType == .collectionView && id == "timeline"
        for child in element.children { add(child, inList: inList) }
    }

    /// A message is one element and has words. The line above all has a button of its own.
    private mutating func addLine(_ cell: any XCUIElementSnapshot) {
        // The page's last lines, at large text: the note on encryption, the reason or both, and what goes with them.
        if ["room.bottom", "timeline.state", "room.note"].contains(where: { Self.holds($0, cell) }) { return }
        guard let line = Self.first(cell) else {
            faults.append("a line without an identifier")
            return
        }
        let id = line.identifier
        if lines.contains(where: { $0.id == id }) { faults.append("\(id) is there twice") }
        if id != "timeline.top", !Self.ofThread.contains(id) {
            if line.label.isEmpty { faults.append("\(id) has no words") }
            // The player of a sound is one more for VoiceOver, with a value that it changes.
            let parts = Self.named(cell).filter { !$0.identifier.hasSuffix(".player") }
            if parts.count > 1 { faults.append("\(id) is more than one element") }
        }
        lines.append(Line(id: id, label: line.label, frame: line.frame))
    }

    private static func holds(_ id: String, _ element: any XCUIElementSnapshot) -> Bool {
        element.identifier == id || element.children.contains { holds(id, $0) }
    }

    private static func first(_ element: any XCUIElementSnapshot) -> (any XCUIElementSnapshot)? {
        isLine(element.identifier) ? element : element.children.lazy.compactMap(first).first
    }

    /// The outermost elements with words, which are those that VoiceOver has.
    private static func named(_ element: any XCUIElementSnapshot) -> [any XCUIElementSnapshot] {
        element.label.isEmpty && !isLine(element.identifier) ? element.children.flatMap(named) : [element]
    }
}
