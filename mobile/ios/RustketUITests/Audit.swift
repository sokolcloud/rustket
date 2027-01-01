import XCTest

/// The system's accessibility audit, and what is known of its findings.
extension Walk {
    /// The audit without a picture, for a state that does not last: `shoot` it `audited`, then once more.
    func auditAlone(_ name: String, file: StaticString = #filePath, line: UInt = #line) throws {
        try audit(name, Shown(try app.snapshot()), file: file, line: line)
    }

    /// Whether a text of the standard size has several lines at the largest one, which is about three
    /// times as large, and a word that may be divided between them. No single line is higher than a
    /// large title, 41 points.
    private static func hyphenates(_ text: Shown.Part) -> Bool {
        (text.frame.height > 41.5 || text.frame.width > 120)
            && text.label.split(whereSeparator: { !$0.isLetter }).contains { $0.count >= 8 }
    }

    private typealias Issue = (type: XCUIAccessibilityAuditType, words: String, more: String, place: Shown.Part?)

    /// Often the only trace of what the audit gives no element for.
    private static func more(_ issue: XCUIAccessibilityAuditIssue) -> String { " (\(issue.detailedDescription))" }

    private static func isNameless(_ issue: Issue) -> Bool {
        issue.type == .sufficientElementDescription && issue.place == nil
    }

    /// Of this kind alone the audit leaves the text size as it is.
    private func isNamelessAtThisSize() throws -> Bool {
        var isFound = false
        try app.performAccessibilityAudit(for: .sufficientElementDescription) { _ in
            isFound = true
            return true
        }
        return isFound
    }

    /// From one snapshot: what the audit names can be gone before the next question about it.
    private static func part(_ issue: XCUIAccessibilityAuditIssue) -> Shown.Part? {
        guard let element = issue.element, element.exists else { return nil }
        return (try? element.snapshot()).map { Shown.Part($0) }
    }

    /// Whether the audit says twice more of the same element that it ignores the text size, or in the same words of one
    /// that is gone. What a view does it says each time; before iOS 27 it also says so now and then of one that grows.
    private func isDoubtedAgain(_ issue: Issue) -> Bool {
        for _ in 1...2 {
            var isNamed = false
            do {
                try app.performAccessibilityAudit(for: .dynamicType) { found in
                    switch (issue.place, Self.part(found)) {
                    case (let old?, let new?):
                        // Its place may be another one by now.
                        if (new.id, new.type, new.label) == (old.id, old.type, old.label) { isNamed = true }
                    case (nil, nil):
                        if Self.more(found) == issue.more { isNamed = true }
                    default: break
                    }
                    return true
                }
            } catch {
                return true
            }
            if !isNamed { return false }
        }
        return true
    }

    /// A program of the simulator counts the contrast for all tests of a pass (`testmanagerd`). Where that does not
    /// end it goes on for ever, on one more core each time. On GitHub's Mac, with three, the third left nobody an
    /// answer any more: so after the first one no test of the pass asks for the contrast.
    private static var isContrastLost = false

    func audit(_ name: String, _ shown: Shown, file: StaticString, line: UInt) throws {
        let failing: XCUIAccessibilityAuditType = [
            .textClipped, .hitRegion, .sufficientElementDescription, .dynamicType,
        ]
        var issues: [Issue] = []
        var kinds = XCUIAccessibilityAuditType.all
        if Self.isContrastLost {
            kinds.remove(.contrast)
            try note(name, "contrast", "not checked: an audit before this one did not end")
        }
        var bar: CGRect?
        var isLate = false
        for attempt in 1...3 {
            issues = []
            do {
                try app.performAccessibilityAudit(for: kinds) { issue in
                    let place = Self.part(issue)
                    if bar == nil, place?.isWordless == true { bar = self.suggestions }
                    let more = place == nil ? Self.more(issue) : ""
                    issues.append((issue.auditType, issue.compactDescription, more, place))
                    return true
                }
                break
            } catch {
                let failure = error as NSError
                // "Audit failed to complete in time": the contrast sometimes does not end, in some runs and not in
                // others. That kind is only noted anyway; the others must run.
                if attempt < 3, failure.code == -56 {
                    kinds.remove(.contrast)
                    Self.isContrastLost = true
                    try note(name, "contrast", "not checked: the audit did not end")
                    continue
                }
                // "Timed out while running accessibility audit", after 80 seconds: XCTest had no answer at all. On a
                // Mac under load the app draws its frames all the while. Once only: an app that hangs has to fail.
                if attempt < 3, !isLate, failure.domain == "com.apple.dt.XCTest.XCTFuture", failure.code == 1000 {
                    isLate = true
                    try note(name, "audit", "a second try: the first one had no answer in time")
                    continue
                }
                XCTFail("\(name): the audit did not run: \(error)", file: file, line: line)
                break
            }
        }
        if shown.hasTimeline || shown.hasListWithoutPlace, issues.contains(where: Self.isNameless),
            try !isNamelessAtThisSize()
        {
            // The button to the newest message comes and goes with the text size, which the audit changes.
            issues.removeAll(where: Self.isNameless)
            try note(name, "sufficientElementDescription", "only while the audit changed the text size", "no element")
        }
        let typing = keyboard == nil ? nil : typedInto
        func isTyping(_ part: Shown.Part) -> Bool {
            [.textField, .secureTextField].contains(part.type) && !part.id.isEmpty && part.id == typing
        }
        // The audit takes seconds, and may name what came or changed after the picture.
        lazy var later = (try? app.snapshot()).map(Shown.init)
        func isEither(_ holds: (Shown) -> Bool) -> Bool { holds(shown) || later.map(holds) == true }
        func text(_ frames: [CGRect]) -> String {
            frames.isEmpty ? "none" : frames.map { "\($0)" }.joined(separator: " ")
        }
        lazy var bars =
            "the bar of suggestions: \(text([bar].compactMap { $0 })), in the picture's snapshot: "
            + "\(text(shown.suggestions)), in a later one: \(later.map { text($0.suggestions) } ?? "no snapshot")"
        let doubtsTyping = issues.contains { $0.type == .dynamicType && $0.place.map(isTyping) == true }
        for issue in issues {
            let type = Self.name(of: issue.type)
            let place = issue.place?.name ?? "no element"
            if issue.type.isDisjoint(with: failing) {
                try note(name, type, issue.words, place)
            } else if issue.type == .textClipped,
                [.textField, .searchField].contains(issue.place?.type)
            {
                // It says so of every field of the system: one line, which scrolls to the cursor.
                try note(name, type, issue.words, "\(place) (a field of one line)")
            } else if issue.type == .textClipped, language == "ru", let place = issue.place, place.type == .staticText,
                Self.hyphenates(place)
            {
                // It counts the lines at larger sizes without the hyphens the system sets in Russian, and
                // misses the ones they save. The other passes hold the same views to it.
                try note(name, type, issue.words, "\(place.name) (hyphenated)")
            } else if issue.type == .sufficientElementDescription, let part = issue.place,
                part.label.hasPrefix("http://"),
                ["workspace.name", "BackButton"].contains(part.id) || shown.menu.contains(part)
            {
                // Two workspaces of one name are told apart by their addresses, in the title, on the way back to
                // it and in the menu.
                try note(name, type, issue.words, "\(place) (a workspace called by its address)")
            } else if issue.type == .sufficientElementDescription, issue.place?.id == "viewer.title" {
                try note(name, type, issue.words, "\(place) (the name of a file)")
            } else if issue.type == .textClipped, let part = issue.place, Self.scrollsInViewer.contains(part.id) {
                // Its words get no more than their part of the page, and scroll there. At the usual size they are whole in
                // the pictures, and `ViewerPageTests` holds their places at every size.
                try note(name, type, issue.words, "\(place) (the viewer's words, which scroll)")
            } else if issue.type == .textClipped, let part = issue.place, RoomsShown.isRoom(part.id) {
                // A long name or preview ends after its lines: what a list of rooms means.
                try note(name, type, issue.words, "\(place) (cut after its lines)")
            } else if [.textClipped, .dynamicType].contains(issue.type), let part = issue.place, isInRoomTitle(part) {
                // It grows with the bar as far as that goes, and a long name ends after its lines.
                try note(name, type, issue.words, "\(place) (the title of a room in the bar)")
            } else if [.textClipped, .dynamicType].contains(issue.type), issue.place == nil,
                shown.hasRooms || shown.hasTimeline || shown.hasThreads
            {
                // Likely, not proven: the audit changes the text size, the list gives its cells to other lines
                // meanwhile, and the element that it noted is gone. A hosted test stands in for it: at each text
                // size every line looks as one made anew at that size, and its cell is as high as it wants.
                try note(name, type, issue.words, "\(place) \(Self.ofTheList)")
            } else if [.textClipped, .dynamicType].contains(issue.type), issue.place == nil, shown.hasListWithoutPlace {
                // The same: at a smaller text size, which the audit sets, the list has its place again.
                try note(name, type, issue.words, "\(place) \(Self.ofAListWithoutPlace)")
            } else if issue.type == .textClipped, hasSheet {
                // Whole in the pictures. `expectWholeChoices` holds the rows to the height of their words.
                try note(name, type, issue.words, "\(place) (the display's sheet, whole in the picture)")
            } else if issue.type == .textClipped, let part = issue.place, Shown.idsOfClose.contains(part.id) {
                try note(name, type, issue.words, "\(place) (the sheet's bar, whole in the picture)")
            } else if issue.type == .textClipped, issue.place?.id == "unlock.field" {
                // One line, which goes on to the side, as the system's own field for a password.
                try note(name, type, issue.words, "\(place) (the dots of the password)")
            } else if issue.type == .textClipped, shown.hasMessageSheet {
                // Whole in the pictures, as in the display's sheet: names, an emoji, the titles of the groups.
                try note(name, type, issue.words, "\(place) (a message's sheet, whole in the picture)")
            } else if issue.type == .textClipped, shown.hasPersonSheet {
                // Whole in the pictures, as in a message's sheet: over half the screen nearly every text there.
                try note(name, type, issue.words, "\(place) (a person's sheet, whole in the picture)")
            } else if issue.type == .textClipped, shown.hasFileSheet {
                // Whole in the pictures, as in a person's sheet.
                try note(name, type, issue.words, "\(place) (a sheet with files, whole in the picture)")
            } else if issue.type == .sufficientElementDescription, shown.hasFileSheet, let part = issue.place,
                part.type == .staticText, part.label.contains(".")
            {
                try note(name, type, issue.words, "\(place) (the name of a file)")
            } else if issue.type == .textClipped, language == "th", let part = issue.place, isWholeInThai(part) {
                // Whole in the pictures. Likely the audit breaks Thai lines elsewhere than the system does.
                try note(name, type, issue.words, "\(place) (Thai, whole in the picture)")
            } else if issue.type == .dynamicType, let part = issue.place, isOfThreadsButton(part) {
                // `ThreadListMarks` ends at a size: the bar does not grow. A long press shows the button large.
                try note(name, type, issue.words, "\(place) (the number of the button to the threads)")
            } else if issue.type == .dynamicType, let part = issue.place, Self.keepsItsSize(part) {
                try note(name, type, issue.words, "\(place) (the bar and the avatar do not grow)")
            } else if issue.type == .dynamicType, hasSheet, !pass.hasPrefix("10"), let part = issue.place,
                part.id.isEmpty, part.type == .staticText
            {
                // A header of the form: it grows, and at the largest text, where pass 10 looks, no issue is left.
                try note(name, type, issue.words, "\(place) (the display's sheet at half height)")
            } else if issue.type == .dynamicType, Self.isBefore27, let part = issue.place,
                isEither({ $0.isInStrip(part) })
            {
                // Its countdown draws it anew each second. iOS 26 says so of its texts in some audits and not in others,
                // iOS 27 in none of 100, also of a slowed app. They do grow: `StripTextSizeTests`.
                try note(name, type, issue.words, "\(place) (the strip, before iOS 27)")
            } else if issue.type == .dynamicType, Self.isBefore27, let part = issue.place,
                isEither({ $0.isNumberToNewest(part) })
            {
                // Said three times, by iOS 26.5. The button comes and goes with the text size, which the audit changes.
                // The number does grow: `NewestTextSizeTests`.
                try note(name, type, issue.words, "\(place) (the button to the newest message, before iOS 27)")
            } else if issue.type == .dynamicType, Self.isBefore27, issue.place?.id == "room.typing" {
                // Said by iOS 26.5 in some audits and not in others: the line comes and goes with who is typing. Its words
                // do grow: `TypingTextSizeTests`.
                try note(name, type, issue.words, "\(place) (who is typing, before iOS 27)")
            } else if issue.type == .dynamicType, Self.isBefore27, issue.words.contains("partially"),
                let part = issue.place, isEither({ $0.isFieldOrLine(part) })
            {
                // iOS 26.5 on a slow Mac said so in 9 pictures and not in the others with the same views. They do grow: in
                // the pictures of the largest text, and `ComposerTextSizeTests`. "Unsupported" goes on failing.
                try note(name, type, issue.words, "\(place) (the field or a line of a room, before iOS 27)")
            } else if issue.type == .dynamicType, shown.hasAlert {
                // Its words grow, but not at every size.
                try note(name, type, issue.words, "\(place) (the system's alert)")
            } else if issue.type == .dynamicType, Self.isBefore27, issue.place.map(isTyping) ?? doubtsTyping {
                // Of a field with the keyboard and text in it, which does grow: 68 points high at the standard size,
                // 171.7 at the largest. iOS 26 leaves the dots and the keyboard of a password out of a picture; why
                // it says so of the code too is not known. `expectGrown` holds the heights.
                try note(name, type, issue.words, "\(place) (the field with the keyboard, before iOS 27)")
            } else if let part = issue.place, shown.search.contains(part) {
                try note(name, type, issue.words, "\(place) (the system's search)")
            } else if let part = issue.place, isEither({ $0.isKeyboard(part) }) {
                try note(name, type, issue.words, "\(place) (keyboard)")
            } else if let part = issue.place, let bar, part.isEmptySuggestion(in: bar) {
                // Over the turned keyboard of iOS 26.5 the snapshots do not tell it, though the printed tree has the
                // bar and its places where they are. Why is not known: the line says what each of them gave.
                try note(name, type, issue.words, "\(place) (keyboard, \(bars))")
            } else if issue.type == .sufficientElementDescription, let part = issue.place,
                behindSheet?.isKeyboard(part) == true
            {
                // The field behind the sheet keeps the cursor, and the audit at times sees its keyboard.
                try note(name, type, issue.words, "\(place) (keyboard, behind the sheet)")
            } else if issue.type == .dynamicType, Self.isBefore27, issue.words.contains("partially"),
                !isDoubtedAgain(issue)
            {
                try note(name, type, issue.words, "\(place) (not said again of the same view, before iOS 27)")
            } else {
                let more = issue.place?.isWordless == true ? "; \(bars)" : issue.more
                XCTFail("\(name): \(type): \(issue.words): \(place)\(more)", file: file, line: line)
            }
        }
        if issues.contains(where: { $0.place == nil }) { try checkCeilings(name, file: file, line: line) }
    }

    private static let ofTheList = "(a cell of the list, no element)"
    private static let ofAListWithoutPlace = "(a cell of the list, which has no place now)"

    /// How many clipped texts of them one pass may have. The counts differ from run to run: the greatest one seen and a
    /// fifth more, but at least nine, since one picture brings three to nine at once. The same numbers stand in the
    /// README, and why text that ignores the text size has no limit in these passes. Any other pass may have none.
    private static let ceilings = [
        "8": 108,
        "9": 92,
        "10": 107,
        "11": 104,
        "12": 51,
        "13": 114,
        "14": 9,
        "15": 45,
        "16": 9,
        "17": 17,
        "18": 123,
        "19": 201,
        "20": 12,
        "21": 74,
        "22": 28,
        "23": 9,
        "26": 16,
        "27": 20,
        "28": 9,
        "29": 56,
        "30": 9,
        "31": 18,
        "32": 20,
        "33": 9,
        "34": 9,
        "35": 9,
        "36": 9,
        "37": 9,
        "38": 9,
        "39": 71,
        "40": 9,
        "41": 9,
        "42": 36, "43": 9,
        "44": 9, "45": 9,
        "46": 20, "47": 32,
    ]

    /// Over all tests of the pass so far: `audit.txt` outlives each of them, and `walks.sh` empties the folder.
    /// Only the picture that goes beyond fails, not each one after it.
    private func checkCeilings(_ name: String, file: StaticString, line: UInt) throws {
        let notes = (try? String(contentsOf: folder.appendingPathComponent("audit.txt"), encoding: .utf8)) ?? ""
        let lines = notes.split(whereSeparator: \.isNewline).filter {
            $0.hasSuffix(Self.ofTheList) || $0.hasSuffix(Self.ofAListWithoutPlace)
        }
        let ceiling = Self.ceilings[String(pass.prefix(while: \.isNumber))]
        for (kind, most) in [("textClipped", ceiling ?? 0), ("dynamicType", ceiling == nil ? 0 : .max)] {
            let all = lines.filter { $0.contains(" | \(kind) | ") }
            guard all.filter({ !$0.hasPrefix("\(name) | ") }).count <= most else { continue }
            XCTAssertLessThanOrEqual(
                all.count, most,
                "\(name): more of \(kind) without an element than this pass may have", file: file, line: line)
        }
    }

    private static let scrollsInViewer = ["viewer.title", "viewer.position", "viewer.said", "viewer.older"]

    /// The two lines whose pictures were looked at. The audit names the text inside, which has no identifier.
    private func isWholeInThai(_ part: Shown.Part) -> Bool {
        ["rooms.loading", "rooms.secrets"].contains { id in
            part.id == id || part.id.isEmpty && !part.label.isEmpty && words(under: id).contains(part.label)
        }
    }

    /// Of the element `id` and what is in it.
    private func words(under id: String) -> [String] {
        func all(_ element: any XCUIElementSnapshot) -> [String] { [element.label] + element.children.flatMap(all) }
        let element = element(id)
        guard element.exists, let snapshot = try? element.snapshot() else { return [] }
        return all(snapshot)
    }

    /// The bar has one height at every text size, and its buttons show themselves large under a long press.
    /// The letter of an avatar fills a picture of a fixed size.
    private static func keepsItsSize(_ part: Shown.Part) -> Bool {
        [
            "rooms.title", "room.title", "thread.bar", "thread.bell", "room.threads", "workspaces.menu",
            "rooms.display", "rooms.account", "display.close", "sheet.close", "file.close", "send.cancel",
            "unlock.later", "save.close",
        ].contains(part.id)
            || part.id.isEmpty && part.type == .staticText && part.label.count == 1
                && part.label.allSatisfy(\.isLetter)
    }

    /// The bar draws what it was given once more: the audit names the copy and the texts in it, which have no
    /// identifier. By their place, since a message can have the same words.
    private func isInRoomTitle(_ part: Shown.Part) -> Bool {
        let title = ["room.title", "thread.bar"].map(element).first(where: \.exists)
        guard ["", "room.title", "thread.bar"].contains(part.id), part.type == .staticText, let bar, let title
        else { return false }
        // With a status under it the name begins a little above the bar.
        return bar.insetBy(dx: 0, dy: -6).contains(part.frame)
            && title.frame.insetBy(dx: -4, dy: -6).contains(part.frame)
            && (part.label == title.label || (title.value as? String)?.contains(part.label) == true)
    }

    /// The number in the button to the list of threads, which has no identifier of its own.
    private func isOfThreadsButton(_ part: Shown.Part) -> Bool {
        let button = element("room.threads")
        guard part.id.isEmpty, part.type == .staticText, button.exists else { return false }
        return button.frame.insetBy(dx: -1, dy: -1).contains(part.frame)
    }

    /// The keyboard's bar of suggestions by its live element, as the audit gives its own.
    private var suggestions: CGRect? {
        let bar = app.otherElements[Shown.idOfSuggestions].firstMatch
        return bar.exists ? bar.frame : nil
    }

    static var isBefore27: Bool {
        if #available(iOS 27, *) { return false }
        return true
    }

    private static func name(of type: XCUIAccessibilityAuditType) -> String {
        let names: [(XCUIAccessibilityAuditType, String)] = [
            (.contrast, "contrast"), (.elementDetection, "elementDetection"), (.hitRegion, "hitRegion"),
            (.sufficientElementDescription, "sufficientElementDescription"), (.dynamicType, "dynamicType"),
            (.textClipped, "textClipped"), (.trait, "trait"),
        ]
        let known = names.filter { type.contains($0.0) }.map(\.1)
        return known.isEmpty ? "type \(type.rawValue)" : known.joined(separator: "+")
    }
}

extension Walk {
    /// Buttons, links and fields are at least 44 points wide and high, by their own frame also where they
    /// are partly scrolled out. The lines of a menu are only noted: 42 points on iOS 27.
    func checkSizes(_ name: String, _ shown: Shown, file: StaticString, line: UInt) throws {
        let window = window
        func isSmall(_ part: Shown.Part) -> Bool {
            part.frame.intersects(window) && (part.frame.width < 43.5 || part.frame.height < 43.5)
        }
        for item in shown.menu where isSmall(item) {
            try note(name, "size", "\(item.frame.width) x \(item.frame.height)", "\(item.name) (the system's menu)")
        }
        for item in shown.textLinks where isSmall(item) {
            let size = "\(item.frame.width) x \(item.frame.height)"
            try note(name, "size", size, "\(item.name) (in the text of a message)")
        }
        for item in shown.search where isSmall(item) {
            try note(name, "size", "\(item.frame.width) x \(item.frame.height)", "\(item.name) (the system's search)")
        }
        for item in shown.sheet where isSmall(item) {
            // `FindWalk` taps the edges of "Close".
            try note(name, "size", "\(item.frame.width) x \(item.frame.height)", "\(item.name) (the sheet's bar)")
        }
        // The tree has the symbol, and the round button around it is the system's: `ThreadWalk` taps its edges.
        for item in shown.controls where item.id == "thread.bell" && isSmall(item) {
            try note(name, "size", "\(item.frame.width) x \(item.frame.height)", "\(item.name) (the bar's button)")
        }
        // The tree has its text alone. `writeWithFiles` taps beside that, in what is drawn as the field.
        for item in shown.controls where item.id == "send.words" && isSmall(item) {
            try note(name, "size", "\(item.frame.width) x \(item.frame.height)", "\(item.name) (the text in its field)")
        }
        let known = ["thread.bell", "send.words"]
        for control in shown.controls where !known.contains(control.id) && isSmall(control) {
            let size = control.frame.size
            XCTFail("\(name): \(control.name) is only \(size.width) x \(size.height)", file: file, line: line)
        }
    }
}
