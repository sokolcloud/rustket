import Network
import XCTest

/// Passes 15 and 16: real fingers on a quote and on what lies in it. The outer quote, the link in its last line and the
/// inner quote each lead to another message; what a tap reaches shows which of them took it.
final class RoomQuotesWalk: XCTestCase {
    private static let row = "quotes"

    @MainActor
    override func setUp() async throws {
        continueAfterFailure = true
        XCUIDevice.shared.orientation = .portrait
    }

    override func tearDown() { Walk.end() }

    private enum End: String {
        case outer = "m:demo-long-h380"
        case link = "m:demo-long-h200"
        case inner = "m:demo-quiet-h003"

        var room: String { self == .inner ? "quiet-corner" : "release-planning" }
        var path: String { "/channel/\(room)?msg=\(rawValue.dropFirst(2))" }
    }

    private struct Login: Decodable {
        struct Data: Decodable { let userId, authToken: String }
        let data: Data
    }

    /// What no control of the mock does: a message whose quotes are made here.
    private func post(_ server: Mock.Server, _ path: String, _ body: [String: Any], _ login: Login? = nil) async throws
        -> Data
    {
        let address = try XCTUnwrap(URLComponents(string: server.address))
        let port = try XCTUnwrap(address.port.flatMap { NWEndpoint.Port(rawValue: UInt16($0)) })
        let connection = NWConnection(host: NWEndpoint.Host(address.host ?? ""), port: port, using: .tcp)
        defer { connection.cancel() }
        connection.start(queue: .global())
        let data = try JSONSerialization.data(withJSONObject: body)
        var head = ["POST /api/v1/\(path) HTTP/1.1", "Host: 127.0.0.1", "Content-Type: application/json"]
        if let login { head += ["X-Auth-Token: \(login.data.authToken)", "X-User-Id: \(login.data.userId)"] }
        head += ["Content-Length: \(data.count)", "Connection: close", "\r\n"]
        connection.send(
            content: Data(head.joined(separator: "\r\n").utf8) + data, completion: .contentProcessed { _ in })
        var answer = Data()
        while true {
            let part: (Data?, Bool) = try await withCheckedThrowingContinuation { done in
                connection.receive(minimumIncompleteLength: 1, maximumLength: 65_536) { data, _, isEnd, error in
                    if let error { done.resume(throwing: error) } else { done.resume(returning: (data, isEnd)) }
                }
            }
            answer.append(part.0 ?? Data())
            if part.1 || part.0 == nil { break }
        }
        let end = try XCTUnwrap(answer.range(of: Data("\r\n\r\n".utf8)))
        return answer[end.upperBound...]
    }

    private func line(_ text: String, link: String? = nil) -> [String: Any] {
        let words: [String: Any] = ["type": "PLAIN_TEXT", "value": text]
        guard let link else { return ["type": "PARAGRAPH", "value": [words]] }
        let source: [String: Any] = ["type": "PLAIN_TEXT", "value": link]
        return ["type": "PARAGRAPH", "value": [["type": "LINK", "value": ["src": source, "label": [words]]]]]
    }

    /// A message with the quote of "Sam", `last` as its last line, and `within` in it, above everything else.
    @MainActor
    private func atQuotes(
        last: (Mock.Server) -> [String: Any], within: (Mock.Server) -> [[String: Any]]
    ) async throws -> (
        Walk, Mock.Server
    ) {
        let walk = try Walk(self)
        let server = try await walk.enterReading()
        try await send(
            quote(.outer, of: server, "Sam", [line("one"), last(server)], within(server)), as: Self.row, server)
        try await walk.openRoom("demo-blocks", "formatting")
        try await walk.need("the quotes are not there") { self.place(walk, "Sam") != nil }
        try await walk.needRest()
        return (walk, server)
    }

    /// The last message of the room is one with this quote.
    private func send(_ quote: [String: Any], as id: String, _ server: Mock.Server) async throws {
        let login = try JSONDecoder().decode(
            Login.self, from: await post(server, "login", ["user": "maya", "password": Mock.password]))
        let message: [String: Any] = ["_id": id, "rid": "demo-blocks", "msg": "yes", "attachments": [quote]]
        _ = try await post(server, "chat.sendMessage", ["message": message], login)
    }

    private func quote(
        _ end: End, of server: Mock.Server, _ author: String, _ lines: [[String: Any]], _ within: [[String: Any]] = []
    ) -> [String: Any] {
        [
            "message_link": server.address + end.path, "author_name": author, "text": "words", "md": lines,
            "attachments": within, "ts": "2026-12-21T10:00:00.000Z",
        ]
    }

    /// Of the lowest thing in the row that has these words.
    @MainActor
    private func place(_ walk: Walk, _ words: String, in row: String = RoomQuotesWalk.row) -> CGRect? {
        walk.element("row.\(row)").descendants(matching: .any)
            .matching(NSPredicate(format: "label CONTAINS %@", words)).allElementsBoundByIndex.map(\.frame)
            .min { $0.height < $1.height }
    }

    /// Where the finger goes, once nothing lies over it: at the largest text the composer leaves the list a few lines,
    /// and what is asked for can be under the bar.
    @MainActor
    private func reach(
        _ what: String, _ walk: Walk, _ point: @MainActor () throws -> CGPoint
    ) async throws -> XCUICoordinate {
        // The list goes on by itself when the finger leaves it, also after a pause: by some 160 points at the usual
        // speed. So it goes slowly, and half as far each time it has gone past the point.
        var (most, last) = (CGFloat.infinity, CGFloat.zero)
        for _ in 0..<10 {
            let (point, free) = (try point(), walk.free)
            if free.insetBy(dx: 0, dy: 4).contains(point) {
                return walk.app.windows.firstMatch.coordinate(withNormalizedOffset: .zero)
                    .withOffset(CGVector(dx: point.x, dy: point.y))
            }
            let away = free.midY - point.y
            if away * last < 0 { most = abs(last) / 2 }
            // Shorter ones are taps.
            let distance = max(min(abs(away), free.height * 0.7, most), 24)
            last = away < 0 ? -distance : distance
            walk.drag(by: last, in: free, velocity: .slow)
            try await walk.needRest()
        }
        throw Walk.Stuck(what: "\(what): cannot be reached")
    }

    /// Taps there, finds the message, and goes back.
    /// False: a touch that `mayBeLong` was a long press on a slow Mac and shows the menu of the message. It leads nowhere
    /// then, and the menu is closed again.
    @MainActor
    @discardableResult
    private func expect(
        _ end: End, _ what: String, _ walk: Walk, _ server: Mock.Server, mayBeLong: Bool = false, line: UInt = #line,
        at point: @MainActor () throws -> CGPoint, by touch: @MainActor (XCUICoordinate) -> Void = { $0.tap() }
    ) async throws -> Bool {
        let asked = try await lookedFor(walk, server)
        touch(try await reach(what, walk, point))
        let title = walk.element("room.title")
        var isLong = false
        try await walk.need("\(what): no other room") {
            isLong = mayBeLong && (try? walk.choices().isEmpty) == false
            return isLong || title.exists && title.label != "formatting"
        }
        if isLong {
            XCTAssertEqual(title.label, "formatting", what, line: line)
            try await walk.closeMenu()
            return false
        }
        XCTAssertEqual(walk.element("room.title").label, end.room, what, line: line)
        try await walk.need("\(what): its message is not there") { (try? walk.frame.line(end.rawValue)) != nil }
        try await walk.needRest()
        let more = try await lookedFor(walk, server) - asked
        XCTAssertLessThanOrEqual(more, 1, "\(what): \(more) answers to one tap", line: line)
        walk.app.navigationBars.buttons.firstMatch.tap()
        // One page has come, not two.
        try await walk.need("\(what): not back by one step") { walk.element("room.title").label == "formatting" }
        try await walk.needRest()
        return true
    }

    @MainActor
    private func lookedFor(_ walk: Walk, _ server: Mock.Server) async throws -> Int {
        try await walk.mock.asked(server).filter { $0.path == "/api/v1/chat.getMessage" }.count
    }

    @MainActor
    func testTheOuterQuoteAndTheOneInIt() async throws {
        let (walk, server) = try await atQuotes(
            last: { _ in self.line("the last line") },
            within: { [self.quote(.inner, of: $0, "Leo", [self.line("inner")])] })
        func at(_ words: String) throws -> CGRect { try XCTUnwrap(place(walk, words), "not there") }
        for above in [2, 8, 14] as [CGFloat] {
            try await expect(.outer, "\(above) above its end", walk, server) {
                let last = try at("the last line")
                return CGPoint(x: last.minX + 24, y: last.maxY - above)
            }
        }
        try await expect(.outer, "its first line", walk, server) {
            let first = try at("one")
            return CGPoint(x: first.minX + 12, y: first.minY + 6)
        }
        try await expect(.outer, "its bar beside the inner one", walk, server) {
            CGPoint(x: try at("the last line").minX - 9, y: try at("Leo").midY)
        }
        try await expect(.outer, "right of its words", walk, server) {
            let last = try at("the last line")
            return CGPoint(x: last.maxX + 12, y: last.midY)
        }

        for below in [4, 20] as [CGFloat] {
            try await expect(.inner, "the inner one, \(below) below its beginning", walk, server) {
                let leo = try at("Leo")
                return CGPoint(x: leo.minX + 12, y: leo.minY + below)
            }
        }
        try await expect(.inner, "right of its words", walk, server) {
            let words = try at("inner")
            return CGPoint(x: words.maxX + 12, y: words.midY)
        }
        // Last: its audit changes the text size, and the place of the scroll with it.
        try await walk.shoot("quotes-01")
    }

    @MainActor
    func testALinkRightAboveTheInnerQuote() async throws {
        let (walk, server) = try await atQuotes(
            last: { self.line("a link here", link: $0.address + End.link.path) },
            within: { [self.quote(.inner, of: $0, "Leo", [self.line("inner")])] })
        for share in [0.3, 0.9] as [CGFloat] {
            try await expect(.link, "\(share) of the link", walk, server) {
                let link = try walk.link(in: "row.\(Self.row)", to: "msg=demo-long-h200").frame
                return CGPoint(x: link.minX + min(40, link.width / 2), y: link.minY + link.height * share)
            }
        }
        try await expect(.inner, "the one below it", walk, server) {
            let leo = try XCTUnwrap(place(walk, "Leo"))
            return CGPoint(x: leo.minX + 12, y: leo.minY + 6)
        }
    }

    /// At the end of a room each message that comes moves the row up. The quote counts on which the finger came down.
    /// (A link that moves away under the finger opens nothing: so does the system.)
    @MainActor
    func testANewMessageWhileTheFingerIsDown() async throws {
        let last: (Mock.Server) -> [String: Any] = { _ in self.line("the last line") }
        let within: (Mock.Server) -> [[String: Any]] = { [self.quote(.inner, of: $0, "Leo", [self.line("inner")])] }
        let (walk, server) = try await atQuotes(last: last, within: within)
        var (long, unseen) = (0, 0)
        for round in 1...8 {
            let what = "a message under the finger, \(round)"
            let row = round == 1 ? Self.row : "\(Self.row)-\(round)"
            if round > 1 {
                // At the largest text the list has room for little else: only quotes that are its last row can move.
                try await send(quote(.outer, of: server, "Sam", [last(server)], within(server)), as: row, server)
                let newest = walk.button("button.newest")
                try await walk.need("\(what): not there") { newest.exists || self.place(walk, "inner", in: row) != nil }
                if newest.exists { newest.tap() }
                try await walk.need("\(what): not at the end") { self.place(walk, "inner", in: row) != nil }
            }
            func inner() throws -> CGPoint {
                let words = try XCTUnwrap(place(walk, "inner", in: row), "not there")
                return CGPoint(x: words.minX + 12, y: words.midY)
            }
            // The way there takes a finger too.
            _ = try await reach(what, walk, inner)
            let (mark, mock) = (try await walk.needRest(), walk.mock)
            // Sent when the app has the finger: on a slow machine seconds go by before that.
            let watch = try XCTUnwrap(walk.frames).watch
            let new = Task.detached {
                do { try await watch.needFinger(timeout: 10) } catch is Walk.Stuck { return false }
                try await mock.message(server, in: "demo-blocks", from: "leo", "one more")
                return true
            }
            // After half a second the menu opens.
            let leads = try await expect(.inner, what, walk, server, mayBeLong: true, at: inner) {
                $0.press(forDuration: 0.35)
            }
            // On a slow Mac it can come and go between two frames.
            guard try await new.value else {
                unseen += 1
                continue
            }
            guard leads else {
                long += 1
                continue
            }
            // Within one press: another finger may have scrolled to the quote.
            let presses = try walk.seen(since: mark).split { $0.finger == nil || $0.movement != "none" }
            for press in presses {
                let tops = press.compactMap { $0.line("m:\(row)")?.top }
                if let low = tops.min(), let high = tops.max(), high - low > 12 { return }
            }
        }
        XCTFail("the row never moved under the finger: \(long) long presses, \(unseen) fingers not seen")
    }

    /// The first tap shows it and leads nowhere.
    @MainActor
    func testAQuoteWithSomethingCovered() async throws {
        let words = ["type": "PLAIN_TEXT", "value": "under the mat"]
        let spoiler: [String: Any] = ["type": "SPOILER", "value": [words]]
        let covered: [String: Any] = ["type": "PARAGRAPH", "value": [spoiler]]
        let (walk, server) = try await atQuotes(last: { _ in covered }, within: { _ in [] })
        XCTAssertNil(place(walk, "under the mat"), "it is not covered")
        let asked = try await lookedFor(walk, server)
        func point() throws -> CGPoint {
            let first = try XCTUnwrap(place(walk, "one"), "not there")
            return CGPoint(x: first.minX + 12, y: first.midY)
        }
        try await reach("its first line", walk, point).tap()
        try await walk.need("the tap does not show it") { self.place(walk, "under the mat") != nil }
        try await walk.needRest()
        XCTAssertEqual(walk.element("room.title").label, "formatting")
        let now = try await lookedFor(walk, server)
        XCTAssertEqual(now, asked, "it leads elsewhere too")
        try await expect(.outer, "the second tap", walk, server, at: point)
    }

    /// What does nothing by itself is a part of the quote.
    @MainActor
    func testWhatLiesInAQuote() async throws {
        let picture = [
            "title": "photo.png", "title_link": "/file-upload/x/photo.png", "image_url": "/file-upload/x/photo.png",
            "image_type": "image/png", "type": "file",
        ]
        let sound = ["title": "song.mp3", "title_link": "/file-upload/x/song.mp3", "type": "file"]
        let card = ["title": "a card", "text": "words of it"]
        let bare = ["author_name": "Mia", "text": "no message", "message_link": "https://elsewhere.example/channel/x"]
        let (walk, server) = try await atQuotes(
            last: { _ in self.line("look at this") }, within: { _ in [picture, sound, card, bare] })
        for words in ["no message", "words of it", "a card", "song.mp3", "photo.png", "look at this"] {
            try await expect(.outer, words, walk, server) {
                let place = try XCTUnwrap(place(walk, words), "\(words): not there")
                return CGPoint(x: place.minX + 20, y: place.midY)
            }
        }
        try await walk.shoot("quotes-02-parts")
    }
}
