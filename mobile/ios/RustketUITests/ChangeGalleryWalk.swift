import XCTest

/// Pass 28: the menu of a message, the sheets over it, the ring, the question and the sentence of a failure at the largest
/// text, in the language with the longest words, in the dark, and on a turned phone.
final class ChangeGalleryWalk: WalkCase {
    private let room = Walk.Place.workshop

    @MainActor
    override func setUp() async throws {
        continueAfterFailure = true
        XCUIDevice.shared.orientation = .portrait
    }

    override func tearDown() { Walk.end() }

    /// So much of the message is on screen that a finger finds it.
    @MainActor
    private func see(_ word: String, _ walk: Walk) async throws {
        let line = room.line(word)
        for older in [true, false] {
            for _ in 0..<30 {
                let frame = try walk.frame
                if let free = frame.free, let shown = frame.line(line),
                    min(free.upperBound, shown.bottom) - max(free.lowerBound, shown.top) >= 44
                {
                    return
                }
                walk.scroll(older: older)
                try await walk.needRest()
            }
        }
        try await walk.need("\(line) cannot be reached", timeout: 0) { false }
    }

    /// Upright and turned.
    @MainActor
    private func both(_ walk: Walk, _ steps: @MainActor (String) async throws -> Void) async throws {
        try await steps("")
        try await walk.turn()
        try await walk.needPageRest()
        try await steps("-turned")
        try await walk.turn(to: .portrait)
        try await walk.needPageRest()
    }

    /// From its first to its last entry, which is reached with a finger.
    @MainActor
    func testMenu() async throws {
        let (walk, server) = try await Walk.inTalk(self, room)
        let all: [Walk.Choice] = [.quote, .reactions, .copy, .select, .link, .pin, .star, .unread, .delete]
        try await both(walk) { turned in
            try await see("leo", walk)
            try await walk.openMenu(room.line("leo"))
            try await walk.shoot("menu-01-top\(turned)")
            // The audit changes the text size, and the menu may go with that.
            if try walk.choices().isEmpty {
                try await see("leo", walk)
                try await walk.openMenu(room.line("leo"))
            }
            try await walk.expectMenu(all, reacts: true, given: 1, "the menu\(turned)")
            try await walk.shoot("menu-02-end\(turned)", audited: true)
            try await walk.closeMenu()
        }
        try await see("leo", walk)
        try await walk.openMenu(room.line("leo"))
        try await walk.choose(.delete)
        try await walk.needAlert("room_timeline.delete_title")
        let yes = walk.app.alerts.buttons[try walk.words("room_timeline.delete_confirm")].firstMatch
        try await walk.need("the yes stays off") { yes.exists && yes.isEnabled }
        try await both(walk) { turned in try await walk.shoot("question\(turned)") }
        try await walk.answer("room_timeline.cancel")
        try await walk.needNoAlert()
        try await walk.expectChanges(server, [])
    }

    @MainActor
    func testPicker() async throws {
        let (walk, server) = try await Walk.inTalk(self, room)
        try await see("sam", walk)
        try await walk.openPicker(room.line("sam"))
        try await both(walk) { turned in try await walk.shoot("picker-01\(turned)") }
        try await walk.closeSheet()
        try await walk.expectChanges(server, [])
    }

    @MainActor
    func testWhoReacted() async throws {
        let (walk, server) = try await Walk.inTalk(self, room)
        try await see("leo", walk)
        try await walk.openWho(room.line("leo"))
        try await both(walk) { turned in try await walk.shoot("who-01\(turned)") }
        try await walk.closeSheet()
        try await walk.expectChanges(server, [])
    }

    @MainActor
    func testUnderWay() async throws {
        let (walk, server) = try await Walk.inTalk(self, room)
        let sam = room.id("sam")
        try await see("sam", walk)
        try await walk.mock.answer(server, on: .change, how: .hold)
        try await walk.change(room.line("sam"), .star)
        try await walk.needRing(at: sam)
        try await walk.shoot("ring", audited: true, still: false)
        try walk.auditAlone("ring")
        try await walk.mock.answer(server, on: .change, how: .lost)
        // A message goes by itself after 10 seconds.
        try await walk.needSentence(try walk.failure(.star, "mobile.action.maybe_done"), "lost")
        try await walk.shoot("failed", audited: true)
        try await walk.closeMessage()
        try await walk.turn()
        try await walk.needPageRest()
        try await see("sam", walk)
        try await walk.change(room.line("sam"), .unstar)
        try await walk.needSentence(try walk.failure(.unstar, "mobile.action.maybe_done"), "lost")
        try await walk.shoot("failed-turned", audited: true)
        try await walk.closeMessage()
        try await walk.turn(to: .portrait)
        try await walk.expectChanges(server, [.init(.starMessage, sam), .init(.unStarMessage, sam)])
    }
}
