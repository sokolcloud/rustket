import ImageIO
import XCTest

extension Walk.Place {
    /// Of the scene `files`: documents, a sound and a film.
    static let files = Self(rid: "demo-files", name: "files")
    /// To send into.
    static let inbox = Self(rid: "demo-inbox", name: "inbox")
    /// A direct message that takes no file.
    static let noUploads = Self(rid: "demo-no-uploads", name: "Sam Okafor")
}

/// The steps of the walks that send files. The pages on which files are chosen are the system's and of another process:
/// they are found by what iOS 26.5 and 27.3 both have, the bars' identifiers and the places in them, and no finger on them is in the
/// app's record, so a tap counts by what comes of it.
extension Walk {
    enum Chooser: String { case photos, files }

    // The system's pages

    private var photos: XCUIElementQuery { app.images.matching(identifier: "PXGGridLayout-Info") }
    private var photosBar: XCUIElement { app.navigationBars["Photos"].firstMatch }
    /// "Add", which only iOS 27 gives an identifier.
    private var add: XCUIElement { photosBar.buttons["Done"].firstMatch }
    private var filesBar: XCUIElement {
        app.navigationBars["FullDocumentManagerViewControllerNavigationBar"].firstMatch
    }

    func isThere(_ page: Chooser) -> Bool { page == .photos ? photosBar.exists : filesBar.exists }

    /// A tap in one of these pages, once more when nothing came of it.
    private func tapSystem(
        _ element: XCUIElement, _ what: String, at height: CGFloat = 0.5, until holds: () -> Bool
    ) async throws {
        try await need(element, what)
        for round in 1...3 {
            // iOS 26 calls the photos not hittable.
            if element.exists { element.coordinate(withNormalizedOffset: CGVector(dx: 0.5, dy: height)).tap() }
            if try await wait(10, holds) { return }
            if round < 3 { try note(what, "lost tap", "nothing came of it") }
        }
        throw stuck("a tap on \(what) does nothing")
    }

    /// By the button beside the field and its menu.
    func openChooser(_ page: Chooser) async throws {
        try await touch(button("room.attach"), "room.attach")
        let entry = button("attach.\(page.rawValue)")
        try await need(entry, "attach.\(page.rawValue)")
        try await restingFrame(of: entry, "attach.\(page.rawValue)")
        try await touch(entry, "attach.\(page.rawValue)")
        // The first one after a start of the phone reads the library.
        try await need("the page \(page) does not come", timeout: 90) { isThere(page) }
    }

    func needNoChooser(_ page: Chooser, _ what: String) async throws {
        try await need("the page \(page) stays, \(what)") { !isThere(page) }
    }

    func cancelChooser(_ page: Chooser) async throws {
        let cancel = page == .photos ? photosBar.buttons["Cancel"].firstMatch : lastOfFiles
        try await tapSystem(cancel, "\"Cancel\" of \(page)") { !isThere(page) }
    }

    /// A finger draws the page down by its head.
    func pullChooserDown(_ page: Chooser) async throws {
        let bar = page == .photos ? photosBar : filesBar
        let origin = app.windows.firstMatch.coordinate(withNormalizedOffset: .zero)
        for _ in 1...3 {
            guard bar.exists else { break }
            let top = bar.frame.minY
            origin.withOffset(CGVector(dx: window.midX, dy: top + 4)).press(
                forDuration: 0.1, thenDragTo: origin.withOffset(CGVector(dx: window.midX, dy: window.maxY - 5)),
                withVelocity: 1200, thenHoldForDuration: 0)
            if try await wait(8, { !isThere(page) }) { return }
            try note("the page \(page)", "lost drag", "it still lies there")
        }
        throw stuck("the page \(page) is not drawn away")
    }

    /// The newest photos of the phone, which come first.
    func choosePhotos(_ count: Int) async throws {
        try await need("the phone has too few photos", timeout: 90) { photos.count >= count }
        for number in 0..<count {
            let photo = photos.element(boundBy: number)
            try await tapSystem(photo, "photo \(number + 1)") { photo.isSelected }
        }
        try await tapSystem(add, "\"Add\"") { !isThere(.photos) }
    }

    /// Of "On My iPhone", by names with an extension. Once more when the page went with the first of several.
    func chooseFiles(_ names: [String]) async throws {
        for round in 1...3 {
            if try await chooseOnce(names) { return }
            try note("the page files", "took one", "a tap on one of \(names.count) files was the whole choice")
            guard round < 3 else { break }
            try await need("no sheet with the file that was taken") { chosen(1).exists }
            try await touch(button("send.cancel"), "send.cancel")
            try await needNoSendSheet("after \"Cancel\"")
            try await openChooser(.files)
        }
        throw stuck("\"Files\" never takes more than one file")
    }

    /// False: the page has gone before all of them were chosen.
    private func chooseOnce(_ names: [String]) async throws -> Bool {
        let cells = try names.map { name in
            let parts = name.split(separator: ".")
            guard parts.count == 2 else { throw stuck("a name without an extension") }
            // The page shows some extensions and leaves others out.
            let ids = ["\(parts[0]), \(parts[1])", "\(name), \(parts[1])"]
            return app.cells.matching(NSPredicate(format: "identifier IN %@", ids)).firstMatch
        }
        if try await !wait(3, { cells[0].exists }) { try await goToPhone(cells[0]) }
        for (name, cell) in zip(names, cells) {
            guard isThere(.files) else { return false }
            try await reachFile(cell, name)
            // A tap can be the whole choice: the page goes with it.
            try await tapSystem(cell, name, at: Self.signOfFile) { !isThere(.files) || cell.isSelected }
        }
        guard isThere(.files) else { return names.count == 1 }
        try await tapSystem(lastOfFiles, "\"Open\"") { !isThere(.files) }
        return true
    }

    /// Where the sign of a file is in its cell. At a large text a tap on the words under it does nothing.
    private static let signOfFile = 0.25

    /// At a large text they do not all have room between the bars.
    private func reachFile(_ cell: XCUIElement, _ name: String) async throws {
        for _ in 1...8 {
            // By snapshots: the page may go meanwhile, and a look at the frame of nothing ends the test.
            guard let bar = Self.place(filesBar), let file = Self.place(cell) else { return }
            let (top, bottom) = (bar.maxY, window.maxY - 130)
            let middle = file.minY + file.height * Self.signOfFile
            if (top...bottom).contains(middle) { return }
            let way = (bottom - top) * (middle > bottom ? -0.4 : 0.4)
            let origin = app.windows.firstMatch.coordinate(withNormalizedOffset: .zero)
            let from = CGVector(dx: window.midX, dy: (top + bottom) / 2 - way / 2)
            origin.withOffset(from).press(
                forDuration: 0.05, thenDragTo: origin.withOffset(CGVector(dx: from.dx, dy: from.dy + way)),
                withVelocity: 300, thenHoldForDuration: 0.3)
        }
        throw stuck("\(name) cannot be reached in \"Files\"")
    }

    private func goToPhone(_ cell: XCUIElement) async throws {
        let tabs = app.tabBars["DOC.browsingModeTabBar"].buttons
        try await need("no \"Browse\"") { tabs.count > 1 }
        let phone = app.cells.matching(
            NSPredicate(format: "identifier CONTAINS 'LocalStorage' OR label == %@", onPhone)
        ).firstMatch
        for _ in 1...4 where !cell.exists {
            if phone.exists { phone.tap() } else { tabs.element(boundBy: tabs.count - 1).tap() }
            _ = try await wait(8) { cell.exists }
        }
        try await need(cell, "a file on the phone")
    }

    private var onPhone: String { language == "ru" ? "На iPhone" : "On My iPhone" }

    /// "Cancel", and "Open" in its place once a file is chosen.
    private var lastOfFiles: XCUIElement {
        let buttons = filesBar.buttons
        return buttons.element(boundBy: max(0, buttons.count - 1))
    }

    // The sheet

    var sendSheet: XCUIElement { element("send.sheet") }

    func chosen(_ number: Int) -> XCUIElement { element("send.file.\(number)") }

    /// The sheet with these names, in this order.
    func needChosen(_ names: [String], _ what: String = "") async throws {
        try await need("the sheet does not have the \(names.count) files\(what.isEmpty ? "" : ", \(what)")") {
            guard button("send.go").exists, !chosen(names.count + 1).exists else { return false }
            return names.enumerated().allSatisfy { index, name in
                chosen(index + 1).exists && chosen(index + 1).label.contains(name)
            }
        }
    }

    func needNoSendSheet(_ what: String) async throws {
        try await need("the sheet with the files stays, \(what)") { !button("send.go").exists }
    }

    func writeWithFiles(_ text: String) async throws {
        let field = element("send.words")
        try await need(field, "send.words")
        let words = try await restingFrame(of: field, "send.words")
        // Not on the text, which is only 22 points high.
        try await touchPlace(CGPoint(x: words.minX + 100, y: words.minY - 8), "beside send.words")
        try await need("a finger beside the words does not open their field", timeout: 15) { keyboard != nil }
        field.typeText(text)
        try await need("the field of the sheet does not hold what was typed", timeout: 10) {
            field.value as? String == text
        }
    }

    func tapSend() async throws {
        try await need("\"Send\" of the sheet stays off") { button("send.go").isEnabled }
        try await touch(button("send.go"), "send.go")
    }

    // The strip

    func upload(_ number: Int) -> XCUIElement { element("upload.\(number)") }

    func needStrip(_ names: [String], _ what: String) async throws {
        try await need("the strip does not have \(names.count) files, \(what)") {
            !upload(names.count + 1).exists
                && names.enumerated().allSatisfy { index, name in
                    upload(index + 1).exists && upload(index + 1).label.contains(name)
                }
        }
    }

    func needFailedUpload(_ number: Int, _ sentence: String? = nil) async throws {
        try await need("file \(number) of the strip has not failed so", timeout: 90) {
            button("upload.\(number).discard").exists && (sentence.map { upload(number).label.contains($0) } ?? true)
        }
    }

    // What the server has

    /// So many files came and are messages.
    @discardableResult
    func needArrived(
        _ server: Mock.Server, _ count: Int, _ what: String, file: StaticString = #filePath, line: UInt = #line
    ) async throws -> [Mock.Upload] {
        let end = Date().addingTimeInterval(60)
        while try await mock.uploads(server).count(where: \.confirmed) < count {
            if Date() >= end { throw stuck("\(count) files do not arrive, \(what)") }
            try await Task.sleep(nanoseconds: 50_000_000)
        }
        // One too many would come on the heels of the last.
        try await Task.sleep(nanoseconds: 1_000_000_000)
        let all = try await mock.uploads(server).filter(\.confirmed)
        XCTAssertEqual(all.count, count, "files that arrived, \(what)", file: file, line: line)
        XCTAssertTrue(all.allSatisfy { $0.confirms == 1 }, "one was confirmed twice, \(what)", file: file, line: line)
        return all
    }
}

/// Whether a picture says where it was taken.
enum PhotoFacts {
    static func hasPlace(_ bytes: Data) -> Bool {
        guard let source = CGImageSourceCreateWithData(bytes as CFData, nil) else { return false }
        let facts = CGImageSourceCopyPropertiesAtIndex(source, 0, nil) as? [CFString: Any]
        if facts?[kCGImagePropertyGPSDictionary] != nil { return true }
        // And as XMP has it.
        return ["GPSLatitude", "GPSLongitude"].contains { bytes.range(of: Data($0.utf8)) != nil }
    }

    static func isPicture(_ bytes: Data) -> Bool {
        CGImageSourceCreateWithData(bytes as CFData, nil).map { CGImageSourceGetCount($0) > 0 } ?? false
    }
}
