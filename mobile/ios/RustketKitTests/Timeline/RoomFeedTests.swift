import RustketCore
import XCTest

@testable import RustketKit

@MainActor
final class RoomFeedTests: XCTestCase {
    private var names: [String] = []
    private var ends: [RoomClosedReason] = []

    private func listen(_ feed: RoomFeed) {
        feed.listen(onTimeline: { self.names.append($0.header.name) }, onClosed: { self.ends.append($0) })
    }

    private func give(_ feed: RoomFeed, _ name: String) async throws {
        try await Task.detached { [relay = feed.relay] in
            try relay.onTimeline(timeline: Records.timeline(name: name))
        }.value
    }

    /// The version stays the same when only the header changes.
    func testEveryTimelineIsNewer() async throws {
        let feed = RoomFeed()
        defer { feed.close() }
        listen(feed)
        for name in ["one", "two"] {
            try await give(feed, name)
            try await waitUntil("given") { names.last == name }
        }
        XCTAssertEqual(names, ["one", "two"])
    }

    /// The main actor is held while they come.
    func testOfABurstTheNewestAndTheEndIsNotLost() async throws {
        let feed = RoomFeed()
        defer { feed.close() }
        listen(feed)
        let relay = feed.relay
        for number in 0..<100 { try relay.onTimeline(timeline: Records.timeline(name: "\(number)")) }
        try relay.onClosed(reason: .gone)
        try relay.onTimeline(timeline: Records.timeline(name: "last"))
        try await waitUntil("both") { names.last == "last" && ends == [.gone] }
        XCTAssertEqual(names, ["last"])
    }

    func testWhatComesBetweenTwoListeners() async throws {
        let feed = RoomFeed()
        defer { feed.close() }
        listen(feed)
        try await give(feed, "one")
        try await waitUntil("one") { names == ["one"] }
        feed.pause()
        try await give(feed, "two")
        try feed.relay.onClosed(reason: .signedOut)
        try await quietWindow(0.1)
        XCTAssertEqual(names, ["one"])
        XCTAssertEqual(ends, [])
        listen(feed)
        XCTAssertEqual(names, ["one", "two"])
        XCTAssertEqual(ends, [.signedOut])
    }

    func testNothingComesAfterTheEnd() async throws {
        let feed = RoomFeed()
        listen(feed)
        try feed.relay.onTimeline(timeline: Records.timeline(name: "late"))
        try feed.relay.onClosed(reason: .gone)
        feed.close()
        for consumer in feed.consumers { await consumer.value }
        listen(feed)
        XCTAssertEqual(names, [])
        XCTAssertEqual(ends, [])
    }

    /// Also what a stream still holds, since nobody could take it yet.
    func testNothingOfARoomIsPrinted() async throws {
        let feed = RoomFeed()
        defer { feed.close() }
        listen(feed)
        let secret = "Word-4kX"
        let timeline = Records.timeline([Records.message(secret, text: secret)], name: secret)
        var printed = ""
        func look() {
            for value in [feed, feed.relay] as [Any] {
                printed += "\(value)" + String(reflecting: value)
                dump(value, to: &printed)
            }
        }
        try feed.relay.onTimeline(timeline: timeline)
        look()
        try await waitUntil("given") { names == [secret] }
        look()
        XCTAssertFalse(printed.contains(secret))
    }

    func testItIsFreedWithoutItsEnd() async throws {
        var feed: RoomFeed? = RoomFeed()
        let seen = FakeLife.Weak(object: feed)
        listen(try XCTUnwrap(feed))
        feed = nil
        try await waitUntil("freed") { seen.object == nil }
    }
}
