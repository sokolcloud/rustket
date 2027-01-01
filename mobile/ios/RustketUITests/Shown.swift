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

        /// For a message: the identifier, else the words, else what there is.
        var name: String {
            // The identifier of a link in a text is its address.
            if type == .link { return "a link" }
            if id.isEmpty, label.isEmpty { return "\"\" (type \(type.rawValue), \(frame))" }
            return id.isEmpty ? "\"\(label)\"" : id
        }

        /// As an empty place for a suggestion is: a button on iOS 27, none on 26.5.
        var isWordless: Bool { [.button, .other].contains(type) && id.isEmpty && label.isEmpty }

        func isEmptySuggestion(in bar: CGRect) -> Bool {
            isWordless && !bar.isEmpty && bar.insetBy(dx: -0.5, dy: -0.5).contains(frame)
        }
    }

    /// Buttons, links, text fields and the field for a message outside the keyboard and an open menu.
    private(set) var controls: [Part] = []
    /// The lines of an open menu, whose height the system decides.
    private(set) var menu: [Part] = []
    /// The part of it that shows: at a large text its list and the lines reach beyond the box around them.
    private(set) var menuPlace = CGRect.zero
    /// The system's search field, its "Clear text" and "close", whose sizes the system decides.
    private(set) var search: [Part] = []
    /// The lines of the strip over the rooms or a room.
    private var strip: [CGRect] = []
    /// The line over the field of a room and the one over its unread messages.
    private var lines: [CGRect] = []
    /// Of the display's sheet, the page of a text and the sheets over a message: "Close" in its bar, and the system's
    /// handle above it.
    private(set) var sheet: [Part] = []
    /// Links in the text of a message, as high as its lines. The message is one element, and each of them an action
    /// of it.
    private(set) var textLinks: [Part] = []
    /// The menu of a message as a sheet, its emoji or who reacted.
    private(set) var hasMessageSheet = false
    /// The card of a person or a report is open.
    private(set) var hasPersonSheet = false
    /// The page of a file that cannot be shown or the files to send are open.
    private(set) var hasFileSheet = false
    /// An alert is open: the system draws it and holds the rest back.
    private(set) var hasAlert = false
    /// The list of the rooms shows.
    private(set) var hasRooms = false
    /// The messages of a room show.
    private(set) var hasTimeline = false
    /// The list of a room's threads shows.
    private(set) var hasThreads = false
    /// The field for a message shows.
    private var hasField = false
    private var keyboard: [Part] = []
    /// The bar of suggestions over the keyboard's keys, whatever window it is in.
    private(set) var suggestions: [CGRect] = []
    static let idOfSuggestions = "SystemInputAssistantView"
    /// What was copied last, in that bar.
    private static let idOfPaste = "RecentPaste"
    static let idsOfClose = [
        "display.close", "text.close", "sheet.close", "file.close", "send.cancel", "unlock.later", "save.close",
    ]
    private static let idsOfLines = ["composer.line", "composer.agree", "bar.jump", "bar.words"]

    init(_ snapshot: any XCUIElementSnapshot) {
        add(snapshot, within: snapshot.frame, inKeyboard: false, inMenu: false, inSearch: false, inRow: false)
        takeCloseOfSearch()
        guard let close = controls.first(where: { Self.idsOfClose.contains($0.id) }) else { return }
        func isOfBar(_ part: Part) -> Bool {
            // iOS 27.3 names the handle, 27.2 does not.
            part == close
                || part.type == .button && ["", "SheetGrabber"].contains(part.id)
                    && part.frame.midY < close.frame.minY
        }
        sheet = controls.filter(isOfBar)
        controls.removeAll(where: isOfBar)
    }

    /// "close" stands beside the field. What is around the two differs from one iOS to the next, and on 26.5 from
    /// one moment to the next: only the field itself tells it.
    private mutating func takeCloseOfSearch() {
        guard let field = search.first(where: { $0.type == .searchField })?.frame else { return }
        func isBeside(_ part: Part) -> Bool {
            part.type == .button && part.id.isEmpty && (0...40).contains(part.frame.minX - field.maxX)
                && (field.minY...field.maxY).contains(part.frame.midY)
        }
        search += controls.filter(isBeside)
        controls.removeAll(where: isBeside)
    }

    func isKeyboard(_ part: Part) -> Bool {
        part.type == .keyboard || part.type == .key || part.id == Self.idOfPaste || keyboard.contains(part)
            || suggestions.contains(where: part.isEmptySuggestion)
    }

    /// Its button, or a text by its place in a line: the audit names the text inside, which has no identifier.
    func isInStrip(_ part: Part) -> Bool {
        part.id.hasPrefix("strip.")
            || part.id.isEmpty && part.type == .staticText
                && strip.contains { $0.insetBy(dx: -1, dy: -1).contains(part.frame) }
    }

    /// The number in the button to the newest message, by its place: the audit names the text inside.
    func isNumberToNewest(_ part: Part) -> Bool {
        part.id.isEmpty && part.type == .staticText && !part.label.isEmpty && part.label.allSatisfy(\.isNumber)
            && controls.contains { $0.id == "button.newest" && $0.frame.insetBy(dx: -1, dy: -1).contains(part.frame) }
    }

    /// Between the open keyboard and the bar the field has left the list no place, as at the largest text on a turned
    /// phone. A room that loads or is empty has no list either: there the keyboard is closed.
    var hasListWithoutPlace: Bool { hasField && !hasTimeline && !keyboard.isEmpty }

    /// The field for a message, also where its text is only kept, the line over it, the one over unread messages, the
    /// question in the field's place and its button, or the text in one of the `lines`, by its place.
    func isFieldOrLine(_ part: Part) -> Bool {
        ["composer.field", "composer.kept", "composer.question"].contains(part.id) || Self.idsOfLines.contains(part.id)
            || part.id.isEmpty && part.type == .staticText
                && lines.contains { $0.insetBy(dx: -1, dy: -1).contains(part.frame) }
    }

    private mutating func add(
        _ element: any XCUIElementSnapshot, within box: CGRect, inKeyboard: Bool, inMenu: Bool, inSearch: Bool,
        inRow: Bool
    ) {
        let part = Part(element)
        // Beside the keyboard its window holds "Next keyboard" and "Dictate".
        let inKeyboard =
            inKeyboard || part.type == .keyboard || part.id == "inputView"
            || (part.type == .window && Self.holds(.keyboard, element) && !Self.holds(.textField, element)
                && !Self.holds(.textView, element))
        // The app's own collection views hold the rooms, a room's messages, its threads, the display's choices and the entries of a
        // message's sheet, an open menu is one of the system's.
        let isOurs = part.type == .collectionView && ["rooms.list", "timeline", "threads.list"].contains(part.id)
        if isOurs {
            if part.id == "timeline" { hasTimeline = true }
            if part.id == "rooms.list" { hasRooms = true }
            if part.id == "threads.list" { hasThreads = true }
        }
        let isMenu = !inMenu && part.type == .collectionView && !isOurs && !Self.holdsChoices(element)
        if isMenu { menuPlace = part.frame.intersection(box) }
        let inMenu = inMenu || isMenu
        // A field of ours has an identifier, and so has every button of ours.
        let inSearch = inSearch || part.type == .searchField && part.id.isEmpty
        let inRow = inRow || hasTimeline && part.id.hasPrefix("row.")
        if part.type == .alert { hasAlert = true }
        if part.id == "composer.field" { hasField = true }
        if ["sheet.menu", "sheet.picker", "sheet.reacted"].contains(part.id) { hasMessageSheet = true }
        if ["card.sheet", "report.sheet"].contains(part.id) { hasPersonSheet = true }
        if ["file.close", "send.sheet"].contains(part.id) { hasFileSheet = true }
        if part.id.hasPrefix("strip.") { strip.append(part.frame) }
        if Self.idsOfLines.contains(part.id) { lines.append(part.frame) }
        if part.id == Self.idOfSuggestions { suggestions.append(part.frame) }
        if inKeyboard {
            keyboard.append(part)
        } else if inRow, part.type == .link {
            textLinks.append(part)
        } else if inSearch, part.id.isEmpty, [.button, .searchField].contains(part.type) {
            search.append(part)
        } else if [.button, .link, .textField, .secureTextField, .searchField].contains(part.type)
            || part.id == "composer.field"
        {
            if inMenu { menu.append(part) } else { controls.append(part) }
        }
        for child in element.children {
            add(child, within: part.frame, inKeyboard: inKeyboard, inMenu: inMenu, inSearch: inSearch, inRow: inRow)
        }
    }

    /// The system's menu keeps no identifier but those of the files to share.
    private static func holdsChoices(_ element: any XCUIElementSnapshot) -> Bool {
        ["display.", "menu.", "quick."].contains(where: element.identifier.hasPrefix)
            && !element.identifier.hasPrefix("menu.shareFile.")
            || element.children.contains(where: holdsChoices)
    }

    private static func holds(_ type: XCUIElement.ElementType, _ element: any XCUIElementSnapshot) -> Bool {
        element.elementType == type || element.children.contains { holds(type, $0) }
    }
}
