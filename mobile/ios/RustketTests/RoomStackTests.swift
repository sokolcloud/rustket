import RustketCore
import SwiftUI
import UIKit
import XCTest

@testable import RustketApp
@testable import RustketKit

/// The pages that UIKit shows are those of the app's path, also while the way to a message begins or ends in the same
/// moment. No failure names a room or a message.
final class RoomStackTests: RoomReadingTestCase {
    private typealias R = RowRecords

    private nonisolated static let slow = "https://a.example.com/channel/slow?msg=1"
    private static let near = "https://a.example.com/channel/random?msg=3"

    private var reading: ReadingModel { get throws { try XCTUnwrap(stage.model).reading } }

    /// With the list of the rooms.
    private func pages() -> Int {
        func find(_ controller: UIViewController?) -> UINavigationController? {
            guard let controller else { return nil }
            return controller as? UINavigationController ?? controller.children.lazy.compactMap(find).first
        }
        return find(stage.window.rootViewController)?.viewControllers.count ?? -1
    }

    private func expect(pages count: Int, _ what: String, line: UInt = #line) async throws {
        XCTAssertEqual(stage.app.places.count + 1, count, "\(what): the path", line: line)
        for _ in 0..<40 where pages() != count { try await Task.sleep(for: .milliseconds(100)) }
        XCTAssertEqual(pages(), count, "\(what): the pages on screen", line: line)
    }

    private func close() async throws {
        try await stage.close()
        (stage, room) = (nil, nil)
    }

    private func linked(_ id: Int, _ link: String) -> MessageRow {
        R.row(R.rich(R.block(.paragraph, R.span("a", link: link)))).named("\(id)", atMs: Int64(id) * 1000)
    }

    private func tapLink(_ row: String) throws {
        try XCTUnwrap(Ear.element(row, in: stage.window)?.actions.first).act()
    }

    private func look(for message: String, until gate: Gate) async throws {
        room.onReveal { _ in
            await gate.pass()
            return .shown
        }
        try reading.show(message)
        try await waitUntil("the way") { self.stage.app.isOnTheWay }
    }

    func testThePageGoesAMomentAfterAWayBegins() async throws {
        for (isHeld, wait) in [(true, 0), (false, 0), (true, 30), (false, 30), (true, 300), (false, 300)] {
            for _ in 0..<5 {
                try await open(Records.timeline(rows(0..<200)))
                if isHeld { controller.witness.finger = { 400 } }
                try reading.show("100")
                try await waitUntil("the target") {
                    (try? self.reading.target) ?? nil != nil || (try? self.reading.lit) ?? nil != nil
                }
                if wait > 0 { try await Task.sleep(for: .milliseconds(wait)) }
                stage.stopRecording()
                stage.app.setPath([], for: "a")
                try await expect(pages: 1, "finger \(isHeld), \(wait) ms")
                try await close()
            }
        }
    }

    func testARoomThatEndsWhileItsMessageIsLookedFor() async throws {
        for wait in [0, 4, 8, 12, 0, 4, 8, 12] {
            try await open(Records.timeline(rows(0..<200)))
            let room = try XCTUnwrap(room)
            room.onReveal { _ in
                Task.detached {
                    if wait > 0 { try? await Task.sleep(for: .milliseconds(wait)) }
                    try? room.end(.gone)
                }
                return .gone
            }
            try reading.show("older")
            try await waitUntil("the path") { self.stage.app.places.isEmpty }
            try await expect(pages: 1, "\(wait) ms after the answer")
            try await close()
        }
    }

    func testALinkToAnotherRoomWhileAMessageIsLookedFor() async throws {
        for _ in 0..<5 {
            try await open(Records.timeline(rows(0..<30) + [linked(30, Self.near)]))
            stage.account.onLink { _ in LinkTarget(target: .room(rid: "random"), messageId: "3") }
            let gate = Gate()
            try await look(for: "older", until: gate)
            try await stage.frames(10)
            try tapLink("row.30")
            try await waitUntil("the path") { self.stage.app.places.count == 2 }
            try await expect(pages: 3, "a link")
            gate.open()
            try await close()
        }
    }

    func testASecondLinkWhileTheFirstRoomIsAskedFor() async throws {
        for fails in [false, true, false, true] {
            try await open(Records.timeline(rows(0..<29) + [linked(29, Self.slow), linked(30, Self.near)]))
            let gate = Gate()
            stage.account.onLink {
                LinkTarget(target: $0 == Self.slow ? .name(name: "slow") : .room(rid: "random"), messageId: "3")
            }
            let timeline = Records.timeline(rows(0..<20), rid: "slow", name: "slow", send: .notJoined)
            stage.account.onTarget { _ in
                await gate.pass()
                return timeline
            }
            stage.account.onOpen { _ in if fails { throw FfiError.NotConnected } }
            try tapLink("row.29")
            try await waitUntil("the way") { self.stage.app.isOnTheWay }
            try await stage.frames(10)
            try tapLink("row.30")
            try await waitUntil("the path") { self.stage.app.places.count == 2 }
            try await expect(pages: 3, "the second link, fails \(fails)")
            gate.open()
            try await close()
        }
    }
}
