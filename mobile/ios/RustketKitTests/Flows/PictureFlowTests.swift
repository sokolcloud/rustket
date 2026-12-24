import Foundation
import RustketCore
import XCTest

@testable import RustketKit

/// The avatars of the mock server. A picture here is its bytes; the pauses pass on a clock of the test's.
@MainActor
final class PictureFlowTests: RoomFlowTestCase {
    private var viewers: [String: UUID] = [:]
    /// PNG's signature.
    private let png: [UInt8] = [0x89, 0x50, 0x4E, 0x47]

    private enum Seen: Equatable {
        case nothing, png, other
        case letter(String)
    }

    private func ask(_ address: String) -> Seen {
        let viewer = viewers[address] ?? UUID()
        viewers[address] = viewer
        switch phone.pictures.ask(server: account.id, address: address, pixels: 96, for: viewer) {
        case nil: return .nothing
        case .letter(let letter)?: return .letter(letter.text)
        case .picture(let bytes)?: return bytes.starts(with: png) ? .png : .other
        }
    }

    private func address(_ rid: String) throws -> String {
        try XCTUnwrap(rooms.latest.sections.row(rid), "no such room").avatarUrl
    }

    private func shows(_ what: String, _ rid: String, _ seen: Seen) async throws {
        let address = try address(rid)
        try await waitUntil(what, timeout: 30) { ask(address) == seen }
    }

    /// The requests for pictures so far.
    private func asked() async throws -> [String] {
        try await mock.requests().map(\.path).filter { $0.hasPrefix("/avatar/") }
    }

    private func waitAsked(_ count: Int) async throws {
        let end = Date().addingTimeInterval(30)
        while try await asked().count < count {
            guard Date() < end else { throw TimedOut(what: "\(count) requests for pictures") }
            try await Task.sleep(nanoseconds: 20_000_000)
        }
    }

    func testLettersAPictureAndAMissingOne() async throws {
        try await enter("rooms")
        try await live()
        try await shows("a room's letter", "demo-design", .letter("D"))
        // A discussion has its parent's.
        try await shows("a discussion's letter", "demo-thread-panel", .letter("E"))
        try await shows("Priya's letter", "demo-dm-priya", .letter("P"))
        try await shows("Leo's picture", "demo-dm-leo", .png)
        let own = try XCTUnwrap(account.state.me?.avatarUrl)
        try await waitUntil("one's own letter", timeout: 30) { ask(own) == .letter("M") }

        let before = try await asked().count
        let sam = try address("demo-dm-sam")
        XCTAssertEqual(ask(sam), .nothing)
        try await waitUntil("the pause", timeout: 30) { phone.pictureClock.waits == [.seconds(15)] }
        for _ in 0..<20 { XCTAssertEqual(ask(sam), .nothing) }
        try await quietWindow()
        var after = try await asked().count
        XCTAssertEqual(after, before + 1)
        try await mock.avatar("sam", .png)
        // The notice of the change does not wait for the pause.
        try await waitUntil("Sam's picture", timeout: 30) { ask(sam) == .png }
        after = try await asked().count
        XCTAssertEqual(after, before + 2)
        try await nothingWasRead()
    }

    func testAMissingPictureIsAskedForAgainAfterItsPause() async throws {
        try await enter("rooms")
        try await live()
        let sam = try address("demo-dm-sam")
        XCTAssertEqual(ask(sam), .nothing)
        try await waitUntil("the pause", timeout: 30) { phone.pictureClock.waits == [.seconds(15)] }
        phone.pictureClock.advance(by: .seconds(15))
        try await waitUntil("a longer pause", timeout: 30) { phone.pictureClock.waits == [.seconds(30)] }
        let count = try await asked().count
        XCTAssertEqual(count, 2)
    }

    func testAChangedAvatarIsShown() async throws {
        try await enter("rooms")
        try await live()
        try await shows("Leo's picture", "demo-dm-leo", .png)
        try await shows("Priya's letter", "demo-dm-priya", .letter("P"))
        let before = try await asked().count
        try await mock.avatar("leo", .letter)
        try await shows("Leo's letter", "demo-dm-leo", .letter("L"))
        XCTAssertEqual(ask(try address("demo-dm-priya")), .letter("P"))
        let after = try await asked().count
        XCTAssertEqual(after, before + 1)
    }

    func testALateAnswerAfterTheSignOutIsNotKept() async throws {
        try await enter("rooms")
        try await live()
        let leo = try address("demo-dm-leo")
        try await mock.answer(.avatars, .hold)
        XCTAssertEqual(ask(leo), .nothing)
        try await waitAsked(1)
        try await phone.signOut(account)
        try await mock.answer(.avatars, .ok)
        try await quietWindow()
        XCTAssertEqual(ask(leo), .nothing)
        XCTAssertEqual(phone.pictures.bytes, 0)
        let count = try await asked().count
        XCTAssertEqual(count, 1)
        // The next session asks for itself.
        try await signIn()
        try await waitUntil("Leo's picture", timeout: 30) { ask(leo) == .png }
    }

    func testThreeHundredRowsAskAtMostFourAtOnce() async throws {
        try await enter("many-rooms")
        try await live()
        try await mock.answer(.avatars, .hold)
        let addresses = rooms.latest.sections.flatMap(\.rooms).prefix(300).map(\.avatarUrl)
        XCTAssertEqual(Set(addresses).count, 300)
        for address in addresses { XCTAssertEqual(ask(address), .nothing) }
        try await waitAsked(4)
        try await quietWindow()
        let held = try await asked().count
        XCTAssertEqual(held, 4)
        try await mock.answer(.avatars, .ok)
        // The server cuts an emoji in half: no letter of its own, and nothing for a decoder.
        let emoji = try address("demo-room-050")
        try await waitUntil("all but one", timeout: 60) { addresses.allSatisfy { ask($0) != .nothing || $0 == emoji } }
        try await waitUntil("the pause of that one", timeout: 30) { phone.pictureClock.waits == [.seconds(3600)] }
        XCTAssertEqual(ask(emoji), .nothing)
        let all = try await asked()
        XCTAssertEqual(all.count, 300)
        XCTAssertEqual(Set(all).count, 300)
    }
}
