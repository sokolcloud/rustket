import XCTest

/// The steps around the card of a person and the sheet of a report. The people are the mock's invented ones; a failure
/// holds no text of a report.
extension Walk {
    static func inCrew(_ test: XCTestCase, _ place: Place = .desk) async throws -> (Walk, Mock.Server) {
        try await inTalk(test, place, scene: "people")
    }

    // The ways to a card

    /// Where a finger comes down in a message with its author's name.
    enum Spot {
        case picture, name
        /// In the first line of the text, behind the name and the time, and under the name.
        case text, underName

        /// From the upper left corner of the row: at the standard size the picture is 36 points wide, from 12, 10.
        fileprivate var place: CGVector {
            switch self {
            case .picture: CGVector(dx: 30, dy: 28)
            case .name: CGVector(dx: 76, dy: 19)
            case .text: CGVector(dx: 190, dy: 43)
            case .underName: CGVector(dx: 76, dy: 50)
            }
        }
    }

    func point(_ spot: Spot, of line: String) throws -> CGPoint {
        guard let shown = try frame.line(line), let free = try frame.free, shown.top >= free.lowerBound - 1 else {
            throw Stuck(what: "the head of \(line) is not on screen")
        }
        return CGPoint(x: spot.place.dx, y: shown.top + spot.place.dy)
    }

    /// One finger on a place, which opens at most a card: when none came down in the app there is another, with a line
    /// in `audit.txt`.
    func touchPlace(_ point: CGPoint, _ what: String) async throws {
        let before = fingers.count
        for _ in 1...3 {
            tapWindow(at: point)
            if try await wait(10, { fingers.count > before }) { return }
            try note(what, "lost tap", "no finger came down in the app")
        }
        try await need("no tap on \(what) comes to the app", timeout: 0) { false }
    }

    /// The head of the message by a slow finger, half as far each time it has gone past: at the largest text the list
    /// goes on by itself for longer than the head is high.
    func bringHead(_ line: String) async throws {
        var (most, last) = (CGFloat.infinity, CGFloat.zero)
        var (older, seen): (Bool, [FrameLog.Frame.Line]?) = (true, nil)
        for _ in 0..<40 {
            try await needRest()
            let now = try frame
            guard let free = now.free, let shown = now.line(line) else {
                // Upwards to the end, then down.
                if now.lines == seen { older.toggle() }
                seen = now.lines
                scroll(older: older)
                continue
            }
            if shown.top >= free.lowerBound - 1, shown.top + 70 <= free.upperBound { return }
            let away = free.lowerBound + 60 - shown.top
            if away * last < 0 { most = abs(last) / 2 }
            // Shorter ones are taps.
            let distance = max(min(abs(away), (free.upperBound - free.lowerBound) * 0.7, most), 30)
            last = away < 0 ? -distance : distance
            drag(by: last, in: self.free, velocity: .slow)
        }
        throw Stuck(what: "the head of \(line) cannot be brought into sight")
    }

    /// An answer of a question that was turned with the phone. The system then leaves it as low as it was, so that its
    /// last answer may have to be drawn into sight, and XCTest takes the alert for something over its own button.
    func touchAnswer(_ key: String) async throws {
        let button = app.alerts.buttons[try words(key)].firstMatch
        try await need("no answer \(key)") { button.exists && button.isEnabled }
        let alert = app.alerts.firstMatch.frame.insetBy(dx: 30, dy: 30)
        for _ in 1...4 where button.frame.maxY > alert.maxY + 25 {
            drag(by: -alert.height * 0.5, in: alert, velocity: .slow)
            try await restingFrame(of: button, key)
        }
        tapWindow(at: CGPoint(x: button.frame.midX, y: button.frame.midY))
        try await needNoAlert()
    }

    func openCard(_ spot: Spot = .picture, of line: String, _ name: String) async throws {
        try await touchPlace(point(spot, of: line), "\(spot) of \(line)")
        try await needCard(name)
    }

    /// Nothing about a person comes. What a tap does would come by now.
    func expectNoCard(after what: String, file: StaticString = #filePath, line: UInt = #line) async throws {
        if try await wait(1.5, { button("sheet.close").exists }) {
            _ = try await wait(5) { !element("card.ring").exists }
            XCTFail("\(what) opens a sheet: \((try? cardParts().prefix(2)) ?? [])", file: file, line: line)
            try await closeCard()
        }
    }

    // The card

    var card: XCUIElement { element("card.sheet") }

    /// It has been read and is that of `name`.
    func needCard(_ name: String) async throws {
        try await need(card, "card.sheet")
        try await need("the card of another person, or none") { card.staticTexts[name].firstMatch.exists }
        try await needRead()
        try await restingFrame(of: button("sheet.close"), "sheet.close")
    }

    /// From above, one picture after the other until `last` is in sight: `<name>-2`…
    func shootPages(_ name: String, to last: String) async throws {
        for number in 2...12 {
            let free = sheetFree
            guard button(last).frame.maxY > free.maxY + 1 else { return }
            drag(by: -free.height * 0.75, in: free, velocity: .slow)
            try await restingFrame(of: button(last), last)
            try await shootSystem("\(name)-\(number)")
        }
    }

    /// The card is up to date.
    func needRead() async throws { try await need("the card is still being read") { !element("card.ring").exists } }

    func closeCard() async throws {
        try await touch(button("sheet.close"), "sheet.close")
        try await needNoSheet()
    }

    /// The words of the sheet from top to bottom without those of its bar and its buttons, and the buttons by their
    /// identifiers.
    func cardParts() throws -> [String] {
        func all(_ element: any XCUIElementSnapshot) -> [String] {
            let (id, label) = (element.identifier, element.label)
            if [.navigationBar, .toolbar].contains(element.elementType) { return [] }
            if element.elementType == .button { return id.hasPrefix("card.") ? [id] : [] }
            let isPart = id.hasPrefix("card.") && id != "card.sheet"
            if isPart || [.staticText, .textView, .image].contains(element.elementType) {
                let words = element.elementType == .textView ? element.value as? String ?? "" : label
                return words.isEmpty ? [] : [words]
            }
            // Bars to scroll by are elements of their own.
            let inside = element.children.filter {
                !($0.elementType == .other && ($0.value as? String)?.hasSuffix("%") == true)
            }
            .flatMap(all)
            return inside.isEmpty && !label.isEmpty ? [label] : inside
        }
        return all(try card.snapshot())
    }

    /// What can be done, by the ends of the identifiers, in their order.
    func offers() throws -> [String] {
        try cardParts().compactMap { $0.hasPrefix("card.action.") ? String($0.dropFirst("card.action.".count)) : nil }
    }

    func expectOffers(_ offers: [String], _ what: String, file: StaticString = #filePath, line: UInt = #line) throws {
        XCTAssertEqual(try self.offers(), offers, "what can be done, \(what)", file: file, line: line)
    }

    /// `card.said` says exactly this; the card may be read anew after it.
    func needSaid(_ sentence: String, _ what: String) async throws {
        let said = element("card.said")
        try await need("\(what): nothing is said") { said.exists }
        try await need("\(what): \"\(said.label)\", not \"\(sentence)\"", timeout: 10) { said.label == sentence }
        try await needRead()
    }

    /// The end of what was done stands on screen, wholly.
    func expectSaidInSight(_ what: String, file: StaticString = #filePath, line: UInt = #line) async throws {
        let isSeen = try await wait(5) {
            guard element("card.said").exists else { return false }
            let frame = element("card.said").frame
            return frame.minY >= button("sheet.close").frame.maxY - 1 && frame.maxY <= window.maxY
        }
        XCTAssertTrue(isSeen, "\(what): its end is not in sight", file: file, line: line)
    }

    /// It may be higher than the screen: its first words stand right under the bar.
    func expectSaidBegins(_ what: String, file: StaticString = #filePath, line: UInt = #line) async throws {
        let isSeen = try await wait(5) {
            guard element("card.said").exists else { return false }
            let (top, bar) = (element("card.said").frame.minY, button("sheet.close").frame.maxY)
            return (bar - 1...bar + 60).contains(top)
        }
        XCTAssertTrue(isSeen, "\(what): its beginning is not in sight", file: file, line: line)
    }

    // Scrolling in a sheet

    /// Between its bar and the lower end of the screen, or the keyboard.
    var sheetFree: CGRect {
        let top = button("sheet.close").frame.maxY + 8
        let bottom = min(window.maxY - 34, keyboard?.minY ?? .infinity)
        return CGRect(x: 0, y: top, width: window.width, height: bottom - top)
    }

    /// The sheet has half the screen.
    var isHalfSheet: Bool { button("sheet.close").frame.minY > window.height * 0.3 }

    /// A sheet of half the screen gets all of it, by a finger on its bar.
    func raiseSheet() async throws {
        for round in 1...3 where isHalfSheet {
            if round > 1 { try note("sheet.close", "lost drag", "the sheet had half the screen still") }
            let y = button("sheet.close").frame.midY
            let origin = app.windows.firstMatch.coordinate(withNormalizedOffset: .zero)
            origin.withOffset(CGVector(dx: 60, dy: y)).press(
                forDuration: 0.05, thenDragTo: origin.withOffset(CGVector(dx: 60, dy: 60)), withVelocity: 1500,
                thenHoldForDuration: 0)
            try await restingFrame(of: button("sheet.close"), "sheet.close")
        }
        try await need("the sheet stays at half the screen", timeout: 0) { !isHalfSheet }
    }

    /// By a finger, slowly, until the element is wholly in the sheet's free part.
    func reachInSheet(_ element: XCUIElement, _ id: String) async throws {
        if isHalfSheet, element.frame.maxY > sheetFree.maxY + 1 { try await raiseSheet() }
        var (last, still) = (CGRect.null, 0)
        for _ in 0..<40 {
            let (free, frame) = (sheetFree, element.frame)
            if frame.minY >= free.minY - 1, frame.maxY <= free.maxY + 1 { return }
            // Higher than there is room: its beginning.
            if frame.height > free.height, (free.minY - 1...free.midY).contains(frame.minY) { return }
            still = frame == last ? still + 1 : 0
            if still == 3 { break }
            last = frame
            let isBelow = frame.midY > free.midY
            let rest = isBelow ? frame.maxY - free.maxY : free.minY - frame.minY
            let distance = min(max(rest + 24, 60), free.height * 0.6)
            drag(by: isBelow ? -distance : distance, in: free, velocity: .slow)
            try await restingFrame(of: element, id)
        }
        try await need("\(id) cannot be brought into sight in its sheet", timeout: 0) { false }
    }

    // What is done to a person

    /// One finger on a button that does something. It is lost now and then; there is another only when the server was
    /// asked for nothing more and no finger was lifted in the app.
    func deed(_ element: XCUIElement, _ id: String, _ server: Mock.Server) async throws {
        try await need("\(id) stays off") { element.exists && element.isEnabled }
        let (before, asked) = (fingers.count, try await asked(server))
        for _ in 1...3 {
            element.tap()
            var hasCome = try await wait(10) { fingers.count > before }
            if !hasCome {
                // The app's main thread may stand still, with the finger in its queue: a query waits for it.
                _ = element.exists
                hasCome = try await wait(2) { fingers.count > before }
            }
            if hasCome {
                _ = try await wait(2) { hasLifted }
                guard wasTakenAway else { return }
                // What it did all the same would show by now.
                try await Task.sleep(nanoseconds: 1_000_000_000)
            }
            let now = try await self.asked(server)
            guard now == asked, element.exists, element.isEnabled else { return }
            try note(id, "lost tap", "no finger was lifted in the app")
        }
        try await need("no tap on \(id) comes to the app", timeout: 0) { false }
    }

    /// How often the server was asked to do something to a person or to take a report.
    private func asked(_ server: Mock.Server) async throws -> Int {
        try await mock.deeds(server).count + mock.reports(server).count
    }

    func action(_ name: String) -> XCUIElement { button("card.action.\(name)") }

    /// A tap on what can be done, wherever in the card it stands.
    func act(_ name: String, _ server: Mock.Server) async throws {
        let button = action(name)
        try await need(button, "card.action.\(name)")
        try await reachInSheet(button, "card.action.\(name)")
        try await deed(button, "card.action.\(name)", server)
    }

    /// The question of a card with exactly these words, and its yes, by the key of the action.
    func needQuestion(_ sentence: String, _ what: String) async throws {
        let alert = app.alerts.firstMatch
        try await need("\(what): no question") { alert.exists }
        // Not by its words as an identifier: XCTest takes 128 characters.
        let words = alert.staticTexts.matching(NSPredicate(format: "label == %@", sentence)).firstMatch
        try await need("\(what): another question") { alert.label == sentence || words.exists }
    }

    func agree(to key: String, _ server: Mock.Server) async throws {
        try await deed(try await needYes(key), key, server)
        try await needNoAlert()
    }

    /// A ring stands at this action, no other one takes a tap, and "Close" does.
    func expectUnderWay(_ name: String, file: StaticString = #filePath, line: UInt = #line) async throws {
        let busy = try words("mobile.details.busy")
        try await need("\(name) is not under way") { action(name).exists && action(name).value as? String == busy }
        // All rest for a moment after any change: they stay off beyond that.
        let others = try offers().filter { $0 != name }
        _ = try await wait(2) { others.contains { action($0).isEnabled } }
        for offer in others {
            XCTAssertFalse(action(offer).isEnabled, "\(offer) is on beside \(name)", file: file, line: line)
        }
        XCTAssertFalse(button("card.report").isEnabled, "\"Report user\" is on beside \(name)", file: file, line: line)
        XCTAssertTrue(button("sheet.close").isEnabled, "\"Close\" is off beside \(name)", file: file, line: line)
    }

    /// The server was asked for exactly this, in this order, each once for each tap.
    func expectDeeds(
        _ server: Mock.Server, _ expected: [Deed], file: StaticString = #filePath, line: UInt = #line
    ) async throws {
        let end = Date().addingTimeInterval(20)
        while try await mock.deeds(server).count < expected.count, Date() < end {
            try await Task.sleep(nanoseconds: 50_000_000)
        }
        // One too many would come on the heels of what the walk did last.
        try await Task.sleep(nanoseconds: 1_000_000_000)
        let asked = try await mock.deeds(server).map(Deed.init)
        XCTAssertEqual(asked, expected, "what was done to people", file: file, line: line)
    }

    struct Deed: Equatable, CustomStringConvertible {
        let what: Mock.Deed.What
        let rid: String
        let user: String?
        let on: Bool?
        let done: Bool

        /// `user`: a user name.
        init(_ what: Mock.Deed.What, _ user: String?, in rid: String?, on: Bool? = nil, done: Bool = true) {
            (self.what, self.on, self.done) = (what, on, done)
            (self.rid, self.user) = (rid ?? "no room", user.map { "demo-\($0)" })
        }

        fileprivate init(_ came: Mock.Deed) {
            (what, rid, user) = (came.what, came.rid ?? "no room", came.user)
            (on, done) = (came.on, came.done)
        }

        var description: String {
            "\(what.rawValue)\(on.map { $0 ? " on" : " off" } ?? "") \(user ?? "nobody") in \(rid)"
                + (done ? "" : ", not done")
        }
    }

    // The sheet of a report

    var reportField: XCUIElement { app.textViews["report.field"].firstMatch }

    /// What stands in it.
    var reported: String { reportField.value as? String ?? "" }

    /// It is there, empty, and has not opened the keyboard.
    func needReport(_ title: String, file: StaticString = #filePath, line: UInt = #line) async throws {
        try await need(element("report.sheet"), "report.sheet")
        try await restingFrame(of: button("sheet.close"), "sheet.close")
        XCTAssertTrue(
            element("report.sheet").staticTexts[title].firstMatch.exists, "no title \"\(title)\"", file: file,
            line: line)
        XCTAssertTrue(reported.isEmpty, "a new report has a text", file: file, line: line)
        XCTAssertFalse(button("report.send").isEnabled, "\"Report\" is on without a text", file: file, line: line)
        try await expectNoKeyboard(after: "the report opened", file: file, line: line)
    }

    /// By a tap on the field and the keys, behind what stands there.
    func writeReport(_ text: String) async throws {
        try await openReportField()
        let whole = reported + text
        reportField.typeText(text)
        try await need("the field of the report does not hold what was typed", timeout: 10) { reported == whole }
    }

    func openReportField() async throws {
        guard keyboard == nil else { return }
        try await touch(reportField, "report.field")
        try await need("a tap on the field of the report opens no keyboard") { keyboard != nil }
        try await restingFrame(of: button("sheet.close"), "sheet.close")
    }

    /// From the system's menu, into the open field.
    func pasteIntoReport(until holds: () -> Bool) async throws {
        // The system's menu has the language of the app.
        let paste = app.menuItems.matching(NSPredicate(format: "label IN {'Paste', 'Вставить'}")).firstMatch
        for round in 1...2 {
            reportField.press(forDuration: 1.2)
            try await need(paste, "\"Paste\"")
            try await restingFrame(of: paste, "\"Paste\"")
            paste.tap()
            if try await wait(20, holds) { return }
            // Only what was not pasted at all is pasted once more.
            if round == 1 { try note("report.field", "chosen again", "nothing was pasted") }
        }
        try await need("nothing is pasted into the report", timeout: 0, holds)
    }

    /// `report.left` says so many; nil: it is not there.
    func needLeft(_ count: Int?) async throws {
        let left = element("report.left")
        guard let count else { return try await need("how many are left is said") { !left.exists } }
        let sentence = try words("mobile.report.left", ["n": "\(count)"])
        try await need("not \(count) characters are left: \(left.exists ? left.label : "nothing is said")") {
            left.exists && left.label == sentence
        }
    }

    func sendReport(_ server: Mock.Server) async throws {
        let send = button("report.send")
        try await need(send, "report.send")
        try await reachInSheet(send, "report.send")
        try await deed(send, "report.send", server)
    }

    func needReportSaid(_ sentence: String, _ what: String) async throws {
        let said = element("report.said")
        try await need("\(what): the report says nothing") { said.exists }
        try await need("\(what): \"\(said.label)\", not \"\(sentence)\"", timeout: 10) { said.label == sentence }
    }

    func needNoReport() async throws {
        try await need("the sheet of the report stays") { !element("report.sheet").exists }
        try await needPageRest()
    }

    /// The reports that came in, in this order: what each was about, how long it was, whether the server took it.
    func expectReports(
        _ server: Mock.Server, _ expected: [Reported], file: StaticString = #filePath, line: UInt = #line
    ) async throws {
        let end = Date().addingTimeInterval(20)
        while try await mock.reports(server).count < expected.count, Date() < end {
            try await Task.sleep(nanoseconds: 50_000_000)
        }
        try await Task.sleep(nanoseconds: 1_000_000_000)
        let came = try await mock.reports(server).map(Reported.init)
        XCTAssertEqual(came, expected, "the reports", file: file, line: line)
    }

    struct Reported: Equatable, CustomStringConvertible {
        let about: String
        let length: Int
        let done: Bool

        static func message(_ id: String, _ length: Int, done: Bool = true) -> Reported {
            Reported(about: "message \(id)", length: length, done: done)
        }
        /// `user`: a user name.
        static func person(_ user: String, _ length: Int, done: Bool = true) -> Reported {
            Reported(about: "user demo-\(user)", length: length, done: done)
        }

        var description: String { "\(about), \(length) characters\(done ? "" : ", not taken")" }
    }
}

extension Walk.Reported {
    fileprivate init(_ came: Mock.Report) {
        self.init(
            about: "\(came.what.rawValue) \(came.id ?? came.user ?? "unknown")", length: came.length, done: came.done)
    }
}

extension Walk {
    /// By the way back of the bar, to the room called `name` under the page.
    func goToPageBelow(_ name: String) async throws {
        let back = app.navigationBars.buttons.firstMatch
        try await need(back, "way back")
        try await touch(back, "way back")
        try await needPlace(name)
    }

    /// A finger draws the open sheet down by its bar, as one does to close it.
    func pullSheetDown() async throws {
        let bar = button("sheet.close").frame
        let origin = app.windows.firstMatch.coordinate(withNormalizedOffset: .zero)
        let (x, y) = (window.midX, bar.midY)
        origin.withOffset(CGVector(dx: x, dy: y)).press(
            forDuration: 0.05, thenDragTo: origin.withOffset(CGVector(dx: x, dy: window.maxY - 60)),
            withVelocity: 1500, thenHoldForDuration: 0)
        try await restingFrame(of: button("sheet.close"), "sheet.close")
    }
}
