import RustketCore
import SwiftUI
import UIKit
import XCTest

@testable import RustketApp
@testable import RustketKit

/// A room that is only looked at, and the thin line while a link is followed. No failure names a room.
final class RoomPreviewTests: RoomReadingTestCase {
    private typealias R = RowRecords

    private static let link = "https://a.example.com/channel/guests?msg=3"

    /// The room "outside" by a link in the last message; it shows this once the gate is open.
    private func follow(_ timeline: TimelineSnapshot, _ size: UIContentSizeCategory = .large, at gate: Gate? = nil)
        async throws
    {
        let row = R.row(R.rich(R.block(.paragraph, R.span("guests", link: Self.link)))).named("30", atMs: 30_000)
        try await open(Records.timeline(rows(0..<30) + [row]), size)
        stage.account.onLink { _ in LinkTarget(target: .name(name: "guests"), messageId: "3") }
        stage.account.onTarget { _ in
            await gate?.pass()
            return timeline
        }
        try XCTUnwrap(Ear.element("row.30", in: stage.window)?.own.first).act()
    }

    /// Until the other room is there.
    private func arrive() async throws {
        try await waitUntil("the other room") { self.stage.model?.rid == "outside" && self.stage.model?.header != nil }
        room = try XCTUnwrap(stage.account.opened.last)
    }

    private func outside(
        _ rows: [MessageRow] = [], loaded: Bool = false, send: SendAvailability = .notJoined, version: UInt64 = 1
    ) -> TimelineSnapshot {
        Records.timeline(
            rows, rid: "outside", name: "guests", loaded: loaded, reading: .firstUnread, first: rows.last?.id,
            version: version, send: send)
    }

    private func label(_ id: String) -> String? { Ear.element(id, in: stage.window)?.label }

    func testARoomThatOnlyMembersCanRead() async throws {
        for size in [UIContentSizeCategory.large, .accessibilityExtraExtraExtraLarge] {
            try await follow(outside(), size)
            try await arrive()
            let texts = stage.shown.texts
            try await waitUntil("the sentence") {
                self.label("timeline.state") == texts.resolve(L10n.mobile_join_cannot_read)
            }
            try await waitUntil("the name, \(size.rawValue)") { self.label("room.title") == "guests" }
            // While it slides in, the other room's is there too.
            try await waitUntil("the last line, \(size.rawValue)") {
                self.label("room.bottom")?.contains(texts.resolve(L10n.room_composer_block_not_subscribed)) ?? false
            }
            for id in ["bar.unread", "bar.read", "button.newest", "room.opening", "timeline"] {
                XCTAssertNil(Ear.element(id, in: stage.window), id)
            }
            XCTAssertFalse(Ear.elements(stage.window).contains { $0.id == "room.outside" }, "a row in the list")
            // Longer than the page waits between two looks at itself.
            try await Task.sleep(for: .milliseconds(700))
            XCTAssertFalse(room.calls.contains { $0 == "visible" || $0.hasPrefix("shown") }, "told as read")
            // A member meanwhile.
            try await stage.publish(outside(rows(0..<20), loaded: true, send: .allowed, version: 2), in: room)
            // The one that the link names.
            try await waitUntil("the messages, \(size.rawValue)") { Ear.element("row.3", in: self.stage.window) != nil }
            XCTAssertNil(label("timeline.state"))
            stage.app.setPath(stage.app.places.dropLast(), for: "a")
            XCTAssertEqual(stage.app.places, [.room(rid: RoomStage.rid)], "back leads elsewhere")
            try await stage.close()
            stage = nil
        }
    }

    /// With what a person who may write has to be told of, whatever the core says.
    func testAPreviewOffersNothingToMark() async throws {
        for size in [UIContentSizeCategory.large, .accessibilityExtraExtraExtraLarge] {
            try await follow(outside(rows(0..<60, lines: 1), loaded: true), size)
            try await arrive()
            try await waitUntil("the messages") { self.stage.controller != nil && self.stage.model?.content == .lines }
            try await stage.list()
            try await rest()
            XCTAssertNil(Ear.element("bar.unread", in: stage.window))
            XCTAssertNil(Ear.element("bar.read", in: stage.window))
            // Under the last line, however high it is, the newest message is found.
            try XCTUnwrap(stage.model).reading.goToNewest()
            try await rest()
            XCTAssertTrue(try seen().contains("59"), "the newest message is not seen")
            XCTAssertEqual(tellings, 0)
            try await stage.close()
            stage = nil
        }
    }

    /// The link that led to a preview, tapped in the preview, and a quote there.
    func testTheSameLinkInThePreview() async throws {
        let linked = R.row(
            R.rich(R.block(.paragraph, R.span("guests", link: Self.link))),
            attachments: [R.quote(author: "Sam", id: "5")])
        try await follow(outside(rows(0..<60) + [linked.named("60", atMs: 60_000)], loaded: true))
        try await arrive()
        let first = room
        func reading() throws -> ReadingModel { try XCTUnwrap(stage.model).reading }
        for (name, id) in [("guests", "3"), ("guests", "3"), ("Sam", "5")] {
            if (try? reading().lit) ?? nil == nil, stage.account.links.count == 1 {
                try await waitUntil("the first light") { (try? reading().lit) == "m:3" }
            }
            try await stage.list()
            try reading().goToNewest()
            try await waitUntil("the last") { Ear.element("row.60", in: self.stage.window) != nil }
            try await rest()
            try await waitUntil("the end of the light", timeout: 8) { (try? reading().lit) ?? nil == nil }
            let actions = try XCTUnwrap(Ear.element("row.60", in: stage.window)).own
            try XCTUnwrap(actions.first { $0.name.contains(name) }).act()
            try await waitUntil("the light") { (try? reading().lit) == "m:\(id)" }
            XCTAssertEqual(stage.app.places, [.room(rid: RoomStage.rid), .room(rid: "outside")])
            XCTAssertFalse(stage.app.isOnTheWay)
        }
        XCTAssertEqual(first?.count("detach"), 0)
        XCTAssertEqual(
            stage.account.opened.dropFirst(2).filter { $0.count("detach") != 1 }.count, 0, "one more stays open")
        XCTAssertFalse(room.calls.contains { $0 == "visible" || $0.hasPrefix("shown") }, "told as read")
    }

    // The thin line

    private func lines() -> [Ear.Element] { Ear.elements(stage.window).filter { $0.id == "way" } }

    func testTheThinLineMovesNothingAndIsSaidOnce() async throws {
        var said: [LocalizedText] = []
        Say.said = { said.append($0) }
        let gate = Gate()
        let clock = stopRests()
        try await follow(outside(rows(0..<20), loaded: true), at: gate)
        let before = try stage.now()
        try await waitUntil("the line") { !self.lines().isEmpty }
        XCTAssertEqual(lines().count, 1)
        let frame = try XCTUnwrap(lines().first).object.accessibilityFrame
        XCTAssertTrue((2...3).contains(frame.height), "\(frame.height) points")
        XCTAssertEqual(frame.minY, before.free.lowerBound, accuracy: 1)
        XCTAssertEqual(frame.width, stage.window.bounds.width, accuracy: 1)
        XCTAssertEqual(try stage.now().lines, before.lines, "a line has moved")
        XCTAssertEqual(try stage.now().free, before.free)
        XCTAssertEqual(said.count, 0, "said at once")
        clock.advance(by: .seconds(1))
        try await waitUntil("the word") { said.count == 1 }
        XCTAssertEqual(said, [L10n.room_timeline_loading])
        try await Task.sleep(for: .milliseconds(1200))
        XCTAssertEqual(said.count, 1)
        XCTAssertEqual(lines().count, 1)
        let hit = stage.window.hitTest(CGPoint(x: frame.midX, y: frame.midY), with: nil)
        var holder = hit
        while let next = holder, next !== list { holder = next.superview }
        XCTAssertTrue(holder === list, "it takes the tap")
        gate.open()
        try await arrive()
        try await waitUntil("no line") { self.lines().isEmpty }
    }

    /// A link from outside, while the rooms are on screen.
    func testTheThinLineStandsOverTheRooms() async throws {
        var said: [LocalizedText] = []
        Say.said = { said.append($0) }
        // However long the way takes here, the app's clock has it as a short one.
        _ = stopRests()
        stage = try await RoomStage()
        let gate = Gate()
        let timeline = outside(rows(0..<20), loaded: true)
        stage.account.onTarget { _ in
            await gate.pass()
            return timeline
        }
        stage.core.onLink { _ in
            .openRoom(serverId: "a", rid: nil, path: "channel/guests", messageId: "3")
        }
        stage.app.handleLink("rocketchat://room?host=a.example.com&path=channel/guests")
        try await waitUntil("the line") { self.lines().count == 1 }
        XCTAssertEqual(stage.app.places, [])
        gate.open()
        try await arrive()
        try await waitUntil("no line") { self.lines().isEmpty }
        XCTAssertEqual(said, [], "a short way is told")
    }
}
