import XCTest

/// Pass 23: notifications, from the system's question to the sign-out. Before a walk says that nothing was shown the app
/// has told that the notification came; before it says that nothing is left something was there, seen the same way.
final class PushWalk: WalkCase {
    private static let leo = (rid: "demo-dm-leo", name: "Leo Fischer")
    private static let team = (rid: "demo-platform-team", name: "platform-team")

    @MainActor
    override func setUp() async throws {
        continueAfterFailure = true
        XCUIDevice.shared.orientation = .portrait
    }

    /// The rooms, live, with the permission; the app's own number is on the icon.
    @MainActor
    private func enter(
        _ scene: String = "rooms", asked: (Walk) async throws -> Void = { _ in }
    ) async throws -> (Walk, Mock.Server, Pushes) {
        let walk = try Walk(self)
        let pushes = try await walk.beginPushes()
        let server = try await walk.enterRooms(scene, state: Walk.freshState())
        try await walk.needPushQuestion()
        try await asked(walk)
        try await walk.answerPushQuestion(allow: true)
        try await walk.needLiveRooms()
        try await walk.need("no number for the icon") {
            scene == "rooms" ? pushes.badge == Self.unread : pushes.badge != nil
        }
        return (walk, server, pushes)
    }

    /// Of the scene's rooms, but for a muted one: it hides that something is unread.
    private static let unread = SceneRow.sections.flatMap(\.rows)
        .filter { !$0.marks.contains("mobile.room_mark.muted") }.map(\.unread).reduce(0, +)

    /// The question, the section, a banner on the home screen and the tap on it.
    @MainActor
    func testFirst() async throws {
        let (walk, server, pushes) = try await enter { walk in
            XCTAssertTrue(walk.element("rooms.title").exists, "the question does not stand over the rooms")
            try await walk.shootSystem("first-01-question")
        }
        try await walk.openAccount()
        try await walk.needPushSection(on: true, "mobile.push.state_registered")
        let records = try await walk.mock.pushRecords(server)
        XCTAssertEqual(records.count, 1, "the phones that the server knows")
        XCTAssertTrue(records.allSatisfy { $0.kind == "apn" && $0.token == Pushes.token.prefix(8) }, "another phone")
        try await walk.shootPushes("first-02-section")
        try await walk.goBack()

        try await walk.goHome()
        // Not yet the icon's number: iOS 26.5 keeps the one of the app that was deleted, and one that is set again to
        // the same is not shown.
        let first = try await walk.mock.push(server, .message, in: Self.leo.rid, from: "leo", "The kettle is on")
        try await pushes.send(first, badge: Self.unread + 1)
        try await walk.expectSays("a message", [Self.leo.name, "The kettle is on"])
        try await walk.shootSystem("first-03-banner")
        try await walk.needIconNumber(Self.unread + 1)
        try await walk.needNoBanner()
        try await walk.expectCenter("after the first message", holdsOurs: true, picture: "first-04-center")
        // The first one is still there when the second one is tapped.
        let second = try await walk.mock.push(server, .message, in: Self.leo.rid, from: "leo", "It boils")
        try await pushes.send(second, badge: Self.unread + 2)
        try await walk.openBanner("the second message", ["It boils"])
        try await walk.needPlace(Self.leo.name)
        try await walk.need("the first notification stays") { pushes.count("removed 1") == 1 }
        try await walk.need("the number does not fit") { pushes.badge == Self.unread }
        try await walk.shoot("first-05-room")
        try await walk.goHome()
        try await walk.needIconNumber(Self.unread)
        try await walk.expectCenter("after the room was read", holdsOurs: false)
        try await walk.shootSystem("first-06-home")
        try await walk.expectOnlyRead(server, [Self.leo.rid])
    }

    /// A tap starts the app that was ended: the room, once.
    @MainActor
    func testEnded() async throws {
        let (walk, server, pushes) = try await enter()
        try await walk.keepEnvironment()
        try await walk.endInBackground(server)
        let push = try await walk.mock.push(server, .message, in: Self.leo.rid, from: "leo", "The kettle is on")
        try await pushes.send(push, badge: Self.unread + 1)
        XCTAssertEqual(walk.app.state, .notRunning, "the notification started the app")
        try await walk.openBanner("a message for an ended app", ["The kettle is on"])
        try await walk.needPlace(Self.leo.name)
        // The app has only begun to connect.
        try await walk.needRead(server, Self.leo.rid)
        try await walk.shoot("ended-01-room")
        try await walk.goBack()
        try await walk.needLiveRooms()
        try await walk.goHome()
        walk.app.activate()
        try await walk.needRoomsTitle()
        let again = try await walk.wait(5) { walk.element("room.title").exists }
        XCTAssertFalse(again, "the room opens again by itself")
        XCTAssertEqual(pushes.count("tapped"), 1, "the taps that the app was told of")
        try await walk.expectOnlyRead(server, [Self.leo.rid])
    }

    /// Of a reply: its thread opens, over its room, with the app closed and with it in another room. Read is the thread.
    @MainActor
    func testAReply() async throws {
        let (walk, server, pushes) = try await enter("threads")
        let (room, one, followed) = (Walk.Place.roadmap, Walk.Thread.one, Walk.Thread.followed)
        try await walk.keepEnvironment()
        try await walk.endInBackground(server)
        let first = try await walk.mock.push(
            server, .thread, in: room.rid, from: "leo", "Dry since noon", thread: one.id)
        try await pushes.send(first)
        XCTAssertEqual(walk.app.state, .notRunning, "the notification started the app")
        try await walk.needNotification("a reply for an ended app", ["#\(room.name)", Self.leo.name, "Dry since noon"])
        try await walk.shootSystem("reply-01-banner")
        try await walk.openBanner("a reply for an ended app", ["Dry since noon"])
        try await walk.needThread(one, replies: 2)
        XCTAssertTrue(walk.row("Dry since noon").exists, "the thread does not show the reply")
        try await walk.expectReads(server, [one.id], "the thread of the notification")
        try await walk.shoot("reply-02-thread")
        try await walk.leaveThread()
        try await walk.goBack()

        try await walk.needLiveRooms()
        let kitchen = Walk.Place.kitchen
        try await walk.tapRow("room.\(kitchen.rid)")
        try await walk.needPlace(kitchen.name)
        try await walk.goHome()
        let second = try await walk.mock.push(
            server, .thread, in: room.rid, from: "leo", "It fell down", thread: followed.id)
        try await pushes.send(second)
        try await walk.openBanner("a reply over another room", ["It fell down"])
        try await walk.needThread(followed, replies: 2)
        XCTAssertTrue(walk.row("It fell down").exists, "the thread does not show the second reply")
        try await walk.leaveThread()
        XCTAssertEqual(pushes.count("tapped"), 2, "the taps that the app was told of")
    }

    /// The rooms themselves show what is new; the administrator's test names no room and is shown.
    @MainActor
    func testInFront() async throws {
        let (walk, server, pushes) = try await enter()
        let test = try await walk.mock.push(server, .test)
        try await pushes.send(test)
        try await walk.needNotification("the test over the rooms", [])
        try await walk.shootSystem("front-01-test")
        try await walk.need("the app does not tell of the test") { pushes.count("arrived shown") == 1 }
        try await walk.needNoBanner()

        let elsewhere = try await walk.mock.push(server, .message, in: "demo-design", from: "leo", "Still wet")
        try await pushes.send(elsewhere)
        try await walk.expectSilent("of a room, over the list", after: 0)
        try await walk.tapRow("room.\(Self.leo.rid)")
        try await walk.needPlace(Self.leo.name)
        let here = try await walk.mock.push(server, .message, in: Self.leo.rid, from: "leo", "The kettle is on")
        try await pushes.send(here)
        try await walk.expectSilent("of the room on screen", after: 1)
        // Once more in the room: a banner can come here.
        try await pushes.send(test)
        try await walk.needNotification("the test over a room", [])
        try await walk.need("the app does not tell of the second test") { pushes.count("arrived shown") == 2 }
        XCTAssertEqual(pushes.count("arrived silent"), 2)
        XCTAssertEqual(pushes.count("tapped"), 0)
    }

    /// No word of an encrypted message, nor of one that is named by its id alone.
    @MainActor
    func testGeneric() async throws {
        let (walk, server, pushes) = try await enter()
        let (encrypted, more) = ("Encrypted message", Self.unread + 1)
        // One without a title gets the app's name from the system.
        let (new, byName) = ("New message", "You have a new message")
        try await walk.goHome()
        try await pushes.send(
            try await walk.mock.push(server, .encrypted, in: Self.leo.rid, from: "leo"), badge: more)
        try await walk.expectSays("encrypted, of two", [Self.leo.name, encrypted])
        try await walk.shootSystem("generic-01-direct")
        try await walk.needNoBanner()
        try await pushes.send(
            try await walk.mock.push(server, .encrypted, in: Self.team.rid, from: "leo"), badge: more)
        try await walk.expectSays("encrypted, of a group", ["#\(Self.team.name)", Self.leo.name, encrypted])
        try await walk.shootSystem("generic-02-group")
        try await walk.openBanner("encrypted, of a group", [encrypted])
        try await walk.needPlace(Self.team.name)

        try await walk.goHome()
        let byGateway = try await walk.mock.push(
            server, .idOnly, in: Self.leo.rid, from: "leo", "Too long for Apple", byGateway: true)
        try await pushes.send(byGateway, badge: more)
        try await walk.expectSays("the id by the gateway", ["Rustket", new])
        try await walk.shootSystem("generic-03-id")
        try await walk.openBanner("the id by the gateway", [new])
        try await walk.needPlace(Self.leo.name)

        try await walk.goHome()
        let byServer = try await walk.mock.push(server, .idOnly, in: Self.leo.rid, from: "leo", "It boils")
        try await pushes.send(byServer, badge: more)
        try await walk.expectSays("the id by the server", ["Rustket", byName])
        try await walk.openBanner("the id by the server", [byName])
        try await walk.needRoomsTitle()
        let opens = try await walk.wait(3) { walk.element("room.title").exists }
        XCTAssertFalse(opens, "a room opens for a notification that names none")
    }

    /// Nothing of ours is left behind.
    @MainActor
    func testSignOut() async throws {
        let (walk, server, pushes) = try await enter()
        try await walk.goHome()
        for (rid, text) in [(Self.leo.rid, "The kettle is on"), ("demo-design", "Still wet")] {
            try await pushes.send(
                try await walk.mock.push(server, .message, in: rid, from: "leo", text), badge: Self.unread + 1)
            try await walk.needNotification("before the sign-out", [text])
            try await walk.needNoBanner()
        }
        try await walk.needIconNumber(Self.unread + 1)
        try await walk.expectCenter("before the sign-out", holdsOurs: true)
        walk.app.activate()
        try await walk.needLiveRooms()
        try await walk.openAccount()
        try await walk.tap("home.signOut")
        try await walk.expectSignIn(server.address)
        try await walk.need("the notifications stay") { pushes.count("removed 2") == 1 }
        try await walk.need("the number stays") { pushes.badge == 0 }
        try await walk.goHome()
        try await walk.needIconNumber(0)
        try await walk.expectCenter("after the sign-out", holdsOurs: false)
        let records = try await walk.mock.pushRecords(server)
        XCTAssertEqual(records.count, 0, "the server still knows the phone")
    }

    override func tearDown() { Walk.end() }
}
