import UIKit
import XCTest

/// The steps of the walks through the picture viewer. A failure names a picture by the end of its message's id.
extension Walk {
    /// A picture as the viewer has it.
    struct Viewed {
        /// The end of its message's id in `demo-pictures`, or a whole one.
        let word: String
        /// Of its attachment.
        var number = 0
        /// The name of the file.
        let title: String

        /// Of the room `demo-pictures`, oldest first. The quote's picture is not in the row.
        static let all = [
            Self(word: "landscape", title: "workbench.jpg"), Self(word: "tall", title: "ladder.jpg"),
            Self(word: "wide", title: "shelf.jpg"), Self(word: "tiny", title: "dot.png"),
            Self(word: "no-sides", title: "cup.jpg"), Self(word: "wrong-sides", title: "red cup.jpg"),
            Self(word: "two", title: "blue.jpg"), Self(word: "two", number: 1, title: "red.jpg"),
            Self(word: "caption", title: "my cup.jpg"), Self(word: "gif", title: "clock.gif"),
            Self(word: "webp", title: "clock.webp"), Self(word: "broken", title: "door.jpg"),
            Self(word: "svg", title: "table.png"), Self(word: "large", title: "scan.jpg"),
            Self(word: "missing", title: "lamp.jpg"),
        ]

        static func of(_ word: String, _ number: Int = 0) -> Viewed {
            all.first { $0.word == word && $0.number == number } ?? Viewed(word: word, number: number, title: word)
        }

        /// The first is 1.
        var place: Int { (Self.all.firstIndex { $0.word == word && $0.number == number } ?? -1) + 1 }
        var name: String { number == 0 ? word : "\(word), \(number + 1)" }
    }

    var viewer: XCUIElement { element("viewer.page") }
    private var viewed: XCUIElement { element("viewer.picture") }
    var sentence: XCUIElement { element("viewer.said") }

    // The way in

    /// The place of a picture in its row; `id`: of the message.
    func placeOfPicture(_ id: String, _ number: Int = 0) -> XCUIElement { element("row.\(id).picture.\(number)") }

    /// A gesture whose finger comes to the app. The simulator loses one now and then: only then it is made again, with a
    /// line in `audit.txt`.
    func finger(_ what: String, _ move: () -> Void) async throws {
        let before = fingers.count
        for _ in 1...3 {
            move()
            if try await wait(12, { fingers.count > before }) { return }
            try note(what, "lost touch", "no finger came down in the app")
        }
        throw Stuck(what: "\(what): no finger comes to the app")
    }

    /// One tap in the middle of the picture, which has to be where nothing covers it.
    func tapPicture(_ id: String, _ number: Int = 0) async throws {
        let place = placeOfPicture(id, number)
        try await need("no place of the picture in \(id)") { place.exists }
        let frame = place.frame
        try await finger("the picture in \(id)") { tapWindow(at: frame.center) }
    }

    /// Brings the message into view and opens the viewer with a tap.
    func view(_ picture: Viewed) async throws {
        try await bringPicture(picture.word)
        try await tapPicture(Place.pictures.id(picture.word), picture.number)
        try await needViewer(picture)
    }

    // What it shows

    /// "3 of 15"
    func position(_ number: Int, of all: Int) throws -> String {
        try words("room_timeline.image_place", ["n": "\(number)", "all": "\(all)"])
    }

    /// The viewer with this picture.
    func needViewer(_ picture: Viewed, _ what: String = "") async throws {
        let label = ", \(picture.title)"
        try await need("the viewer does not show \(picture.name)\(what.isEmpty ? "" : ", \(what)")") {
            guard viewer.exists, viewed.exists else { return false }
            return viewed.label.contains(label)
        }
    }

    /// The picture is there, and nothing but its place, when all are known, and its zoom is said of it.
    func needThere(
        _ picture: Viewed, _ position: String? = nil, zoom: String = "1", _ what: String = ""
    ) async throws {
        try await needViewer(picture, what)
        let value = [position, try words("mobile.viewer.scale", ["times": zoom])].compactMap { $0 }
            .joined(separator: ", ")
        try await need("\(picture.name) is not there as it should be\(what.isEmpty ? "" : ", \(what)")") {
            viewed.value as? String == value && !sentence.exists
        }
    }

    /// These words, by their key, stand under the picture, with a button to try again or without.
    func needSaid(_ picture: Viewed, _ key: String, retry: Bool = false, _ what: String = "") async throws {
        try await needViewer(picture, what)
        let text = try words(key)
        try await need("\(picture.name) does not say \(key)\(what.isEmpty ? "" : ", \(what)")") {
            sentence.exists && sentence.label == text && button("viewer.retry").exists == retry
                && (viewed.value as? String)?.contains(text) == true
        }
    }

    /// It is on its way, and that is said.
    func needLoading(_ picture: Viewed) async throws {
        try await needViewer(picture)
        let starts = [try words("mobile.viewer.loading"), try beginning("mobile.files.downloading")]
        let isLoading = { self.sentence.exists && starts.contains(where: self.sentence.label.hasPrefix) }
        try await need("\(picture.name) does not say that it loads", isLoading)
    }

    func needNoViewer(_ what: String) async throws { try await need("the viewer stays, \(what)") { !viewer.exists } }

    /// It is not there, and does not come within `seconds`.
    func expectNoViewer(
        _ what: String, for seconds: TimeInterval = 2, file: StaticString = #filePath, line: UInt = #line
    ) async throws {
        if try await wait(seconds, { viewer.exists }) {
            XCTFail("the viewer opens after \(what)", file: file, line: line)
        }
    }

    /// Where a picture of this shape lies whole in the viewer.
    func fitted(_ size: CGSize) -> CGRect {
        let window = window
        let scale = min(window.width / size.width, window.height / size.height)
        let (width, height) = (size.width * scale, size.height * scale)
        return CGRect(x: window.midX - width / 2, y: window.midY - height / 2, width: width, height: height)
    }

    /// The colour that `ScenePicture` knows of the picture, and where that point is while the picture is whole.
    private func mark(of picture: Viewed) throws -> (place: CGPoint, colour: Pixels.Colour) {
        let known = ScenePicture.of([picture.word])
        guard known.indices.contains(picture.number), case .comes(let x, let y, let colour) = known[picture.number].end
        else { throw Stuck(what: "no colour of \(picture.name) is known") }
        let frame = fitted(known[picture.number].size)
        return (CGPoint(x: frame.minX + frame.width * x, y: frame.minY + frame.height * y), colour)
    }

    func markedPoint(of picture: Viewed) throws -> CGPoint { try mark(of: picture).place }

    /// It is drawn whole in the middle of the screen: its point has its colour, at rest.
    func expectWhole(
        _ picture: Viewed, _ what: String, file: StaticString = #filePath, line: UInt = #line
    ) async throws {
        let (place, colour) = try mark(of: picture)
        var there: Pixels.Colour = []
        let isDrawn = try await wait(10) {
            guard let pixels = try? Pixels(png: self.picture(), width: window.width) else { return false }
            there = pixels.at(place)
            return Self.isLike(there, colour)
        }
        XCTAssertTrue(isDrawn, "\(what): \(picture.name) is not drawn: \(there) at \(place)", file: file, line: line)
    }

    static func isLike(_ one: Pixels.Colour, _ other: Pixels.Colour, by most: Int = 40) -> Bool {
        zip(one, other).allSatisfy { abs(Int($0) - Int($1)) <= most }
    }

    // What the fingers do

    enum Turn { case older, newer }

    /// A finger across the picture, by so much of the width.
    func swipe(_ way: Turn, by part: CGFloat = 0.6, velocity: XCUIGestureVelocity = 900) async throws {
        let window = window
        let half = window.width * part / 2 * (way == .older ? 1 : -1)
        try await drag(
            "a finger across the picture", from: CGPoint(x: window.midX - half, y: window.height * 0.42),
            to: CGPoint(x: window.midX + half, y: window.height * 0.42), velocity)
    }

    /// Down over the picture, by so much of the height. Slow: only the way counts.
    func swipeDown(by part: CGFloat, velocity: XCUIGestureVelocity = 300) async throws {
        let window = window
        let start = CGPoint(x: window.midX, y: window.height * 0.35)
        try await drag(
            "a finger down the picture", from: start,
            to: CGPoint(x: start.x, y: start.y + window.height * part), velocity)
    }

    func drag(
        _ what: String, from start: CGPoint, to end: CGPoint, _ velocity: XCUIGestureVelocity,
        holding: TimeInterval = 0.1
    ) async throws {
        let origin = app.windows.firstMatch.coordinate(withNormalizedOffset: .zero)
        try await finger(what) {
            origin.withOffset(CGVector(dx: start.x, dy: start.y)).press(
                forDuration: 0.05, thenDragTo: origin.withOffset(CGVector(dx: end.x, dy: end.y)),
                withVelocity: velocity, thenHoldForDuration: holding)
        }
    }

    /// To the next picture that way.
    func swipe(_ way: Turn, to picture: Viewed) async throws {
        try await swipe(way)
        try await needViewer(picture, "after a finger across")
    }

    /// The bars come or go with one tap on the picture.
    func setBars(_ shown: Bool, at point: CGPoint? = nil) async throws {
        let window = window
        let place = point ?? CGPoint(x: window.midX, y: window.height * 0.42)
        try await finger("a tap on the picture") { tapWindow(at: place) }
        try await need("the bars \(shown ? "do not come" : "stay")") {
            // The tree has them all the while.
            ["viewer.close", "viewer.share"].allSatisfy { button($0).isHittable == shown } && areBarsDrawn() == shown
        }
    }

    /// The cross of "Close" and the sign of "Share" are in the picture, or neither is.
    private func areBarsDrawn() -> Bool? {
        guard let pixels = try? Pixels(png: picture(), width: window.width) else { return nil }
        let drawn = ["viewer.close", "viewer.share"].map { id in
            // The edge of a picture may cross a button beside its sign.
            let frame = button(id).frame
            return pixels.contrast(in: frame.insetBy(dx: frame.width / 4, dy: frame.height / 4)) >= 3
        }
        return drawn[0] == drawn[1] ? drawn[0] : nil
    }

    /// A button that has just come takes nothing for 0.8 seconds.
    func tapRested(_ id: String) async throws {
        try await need(button(id), id)
        try await Task.sleep(nanoseconds: 1_000_000_000)
        try await touch(button(id), id)
    }

    func closeViewer() async throws {
        try await touch(button("viewer.close"), "viewer.close")
        try await needNoViewer("after \"Close\"")
        try await needPageRest()
    }

    // "Share"

    /// The system's sheet.
    var shareSheet: XCUIElement { app.otherElements["ActivityListView"].firstMatch }

    func needSheet(_ what: String) async throws {
        try await need("no sheet, \(what)") { shareSheet.exists && shareSheet.frame.minY < window.maxY - 100 }
    }

    /// It has gone, and no other one comes after it.
    func needNoSheet(_ what: String, file: StaticString = #filePath, line: UInt = #line) async throws {
        try await need("the sheet stays, \(what)") { !shareSheet.exists }
        if try await wait(3, { shareSheet.exists }) {
            XCTFail("another sheet comes, \(what)", file: file, line: line)
        }
        XCTAssertTrue(viewer.exists, "the viewer goes with the sheet, \(what)", file: file, line: line)
    }
}

extension Walk {
    /// The place of the picture is where nothing covers it; one that is higher than that begins there.
    func reachPicture(_ id: String, _ number: Int = 0) async throws {
        try await reachPlace(placeOfPicture(id, number), "the picture in \(id)")
    }

    /// The same of any part of a row.
    func reachPlace(_ place: XCUIElement, _ what: String) async throws {
        var (last, isOlder, ends) = ([FrameLog.Frame.Line](), true, 0)
        // A list that swings past the place and back again is led ever more gently.
        var (before, part) = (CGFloat(0), CGFloat(1))
        for _ in 0..<60 {
            try await needRest()
            let free = free
            if place.exists {
                let frame = place.frame
                if free.contains(frame) || frame.height > free.height && abs(frame.minY - free.minY) <= 40 { return }
                let way = frame.height > free.height ? free.minY + 20 - frame.minY : free.midY - frame.midY
                if way * before < 0 { part = max(part / 2, 0.25) }
                before = way
                let distance = min(max(abs(way) * part, 24), free.height * 0.6)
                let isGentle = distance < 100 || part < 1
                drag(by: way < 0 ? -distance : distance, in: free, velocity: isGentle ? .slow : .default)
                continue
            }
            let lines = try frame.lines ?? []
            if lines == last {
                ends += 1
                guard ends < 3 else { break }
                isOlder.toggle()
            }
            last = lines
            scroll(older: isOlder)
        }
        throw stuck("\(what) cannot be brought to where nothing covers it")
    }

    func doubleTap(at point: CGPoint) async throws {
        try await finger("two taps on the picture") {
            app.windows.firstMatch.coordinate(withNormalizedOffset: .zero)
                .withOffset(CGVector(dx: point.x, dy: point.y)).doubleTap()
        }
    }

    /// As VoiceOver is told; nil: nothing is said of it.
    func zoom() -> Double? {
        guard viewed.exists, let value = viewed.value as? String, let found = value.firstMatch(of: /([\d.,]+)×$/)
        else { return nil }
        return Double(found.1.replacingOccurrences(of: ",", with: "."))
    }

    /// The file was asked for so many times.
    func needAsked(_ server: Mock.Server, _ file: String, _ times: Int) async throws {
        let end = Date().addingTimeInterval(40)
        while try await filesAsked(server)[file] != times {
            if Date() >= end { throw Stuck(what: "\(file) was not asked for \(times) times") }
            try await Task.sleep(nanoseconds: 50_000_000)
        }
    }

    // A moving picture

    /// Colours all over the place of a picture that is 4 to 3.
    private func colours() throws -> [Pixels.Colour] {
        let pixels = try Pixels(png: picture(), width: window.width)
        let frame = fitted(CGSize(width: 4, height: 3))
        return (1..<20).flatMap { x in
            (1..<16).map { y in
                let (x, y) = (frame.width * CGFloat(x) / 20, frame.height * CGFloat(y) / 16)
                return pixels.at(CGPoint(x: frame.minX + x, y: frame.minY + y))
            }
        }
    }

    /// Another frame follows.
    func needMoving(_ what: String) async throws {
        let first = try colours()
        try await need("no frame follows another, \(what)") { (try? colours()).map { $0 != first } == true }
    }

    /// None follows for two seconds, in which the mock's clocks go round.
    func expectStands(_ what: String, file: StaticString = #filePath, line: UInt = #line) async throws {
        let first = try colours()
        if try await wait(2, { (try? colours()).map { $0 != first } == true }) {
            XCTFail("another frame follows, \(what)", file: file, line: line)
        }
    }

    // The sheet

    /// By a tap above it.
    func dismissShare() async throws {
        for _ in 1...3 {
            tapWindow(at: CGPoint(x: window.midX, y: window.height * 0.12))
            if try await wait(8, { !shareSheet.exists }) { return }
            try note("the sheet", "lost tap", "it still lies there")
        }
        throw Stuck(what: "the sheet does not go")
    }

    /// A finger draws the sheet down by its head. A quick one, or one that begins at the very edge, moves nothing.
    func drawShareAway() async throws {
        let origin = app.windows.firstMatch.coordinate(withNormalizedOffset: .zero)
        for _ in 1...3 {
            let (x, top) = (window.midX, shareSheet.frame.minY)
            origin.withOffset(CGVector(dx: x, dy: top + 60)).press(
                forDuration: 0.3, thenDragTo: origin.withOffset(CGVector(dx: x, dy: window.maxY - 5)),
                withVelocity: 400, thenHoldForDuration: 0)
            if try await wait(8, { !shareSheet.exists }) { return }
            try note("the sheet", "lost drag", "it still lies there")
        }
        throw Stuck(what: "the sheet is not drawn away")
    }

    // What the mock's scene does not have

    /// A picture under words with a link.
    func pictureBesideALink(_ id: String, _ server: Mock.Server) -> [String: Any] {
        let words: [String: Any] = ["type": "PLAIN_TEXT", "value": "the handbook"]
        let source: [String: Any] = ["type": "PLAIN_TEXT", "value": "\(server.address)/handbook"]
        let link: [String: Any] = ["type": "LINK", "value": ["src": source, "label": [words]]]
        let file = "/file-upload/\(Place.pictures.id("caption"))-file/cup.jpg"
        return [
            "_id": id, "rid": Place.pictures.rid, "msg": "the handbook",
            "md": [["type": "PARAGRAPH", "value": [link]]],
            "attachments": [Self.attachment("cup.jpg", file, file, bytes: 9000, CGSize(width: 400, height: 300))],
        ]
    }

    /// A picture that says to have 70 MiB, with a small one.
    func hugePicture(_ id: String) -> [String: Any] {
        let file = "/file-upload/\(Place.pictures.id("large"))-file"
        return [
            "_id": id, "rid": Place.pictures.rid, "msg": "",
            "attachments": [
                Self.attachment(
                    "hall.jpg", "\(file)/hall.jpg", "\(file)-thumb/hall.jpg", bytes: 70 << 20,
                    CGSize(width: 480, height: 300))
            ],
        ]
    }

    private static func attachment(
        _ name: String, _ whole: String, _ small: String, bytes: Int, _ size: CGSize
    ) -> [String: Any] {
        [
            "title": name, "title_link": whole, "title_link_download": true, "type": "file", "image_url": small,
            "image_type": "image/jpeg", "image_size": bytes,
            "image_dimensions": ["width": size.width, "height": size.height],
        ]
    }
}

/// Pictures that a walk makes itself.
enum Drawn {
    /// Of one colour, with a thin frame in grey, so that its edges are seen on a ground of the same colour.
    static func plain(_ colour: UIColor, _ width: CGFloat, _ height: CGFloat) -> Data {
        let format = UIGraphicsImageRendererFormat()
        (format.scale, format.opaque) = (1, true)
        let whole = CGRect(x: 0, y: 0, width: width, height: height)
        return UIGraphicsImageRenderer(size: whole.size, format: format).pngData { context in
            UIColor.gray.setFill()
            context.fill(whole)
            colour.setFill()
            context.fill(whole.insetBy(dx: 2, dy: 2))
        }
    }
}
