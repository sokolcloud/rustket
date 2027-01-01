import XCTest

/// Pass 37: the picture viewer over a room and its "Share". Each test starts by itself on a server of its own; the mock
/// counts how often each file was asked for.
final class ViewerWalk: WalkCase {
    private typealias Viewed = Walk.Viewed
    private static let room = Walk.Place.pictures
    private static let all = Viewed.all.count

    @MainActor
    override func setUp() async throws {
        continueAfterFailure = true
        XCUIDevice.shared.orientation = .portrait
    }

    override func tearDown() { Walk.end() }

    // The way in

    /// A tap on a picture opens it, also on the second one of a message; closed, the room stands where it stood. A quote
    /// leads to its message, a long press opens the menu, and neither opens the viewer.
    @MainActor
    func testTheWayIn() async throws {
        let (walk, server) = try await Walk.atPictures(self, animated: true)
        let caption = Viewed.of("caption")
        try await walk.bringPicture("caption")
        try await walk.needPicture("caption", .there)
        let before = try walk.frame
        try await walk.tapPicture(Self.room.id("caption"))
        try await walk.needThere(caption, try walk.position(caption.place, of: Self.all))
        try await walk.expectWhole(caption, "opened")
        XCTAssertEqual(walk.element("viewer.title").label, caption.title)
        XCTAssertEqual(
            walk.element("viewer.position").label, try walk.position(caption.place, of: Self.all), "the bar")
        try await walk.shoot("way-01-there")
        try await walk.closeViewer()
        try walk.expectSamePlace(before, "closed")
        try await walk.expectNoKeyboard(after: "the viewer")

        let red = Viewed.of("two", 1)
        try await walk.bringPicture("two")
        // Both do not have to be wholly on screen: the second one is.
        try await walk.reachPicture(Self.room.id("two"), 1)
        try await walk.tapPicture(Self.room.id("two"), 1)
        try await walk.needThere(red, try walk.position(red.place, of: Self.all))
        try await walk.expectWhole(red, "the second one")
        try await walk.closeViewer()

        try await walk.bringPicture("caption")
        let place = walk.placeOfPicture(Self.room.id("caption")).frame
        try await walk.openMenu(Self.room.line("caption"), at: place.center)
        XCTAssertFalse(walk.viewer.exists, "a long press opens the viewer")
        try await walk.closeMenu()
        try await walk.expectNoViewer("a long press")

        try await walk.bringPicture("quote")
        try await walk.touchPicture("quote")
        try await walk.need("the picture in the quote does not lead to its message") {
            (try? walk.frame.showsWhole(Self.room.line("landscape"))) == true
        }
        try await walk.expectNoViewer("a tap on a quote")
        try await walk.expectOnlyRead(server, [])
    }

    /// A link beside a picture leads out of the app, and what is covered comes to light by the first tap: neither opens
    /// the viewer. The next tap on the uncovered picture does.
    @MainActor
    func testWhatDoesNotOpenIt() async throws {
        let walk = try Walk(self)
        let server = try await walk.enterReading("files")
        try await walk.mock.ignore(server, "demo-leo", in: Self.room.rid)
        let id = "beside"
        try await walk.mock.post(server, walk.pictureBesideALink(id, server))
        try await walk.enter(Self.room)

        try await walk.reachPicture(id)
        try walk.link(in: "row.\(id)", to: "/handbook").tap()
        try await walk.need("a tap on the link does not leave the app") { walk.app.state != .runningForeground }
        try await walk.needPage(server, "/handbook")
        walk.app.activate()
        try await walk.need("the room is gone after the browser") {
            walk.app.state == .runningForeground && walk.element("row.\(id)").exists
        }
        try await walk.expectNoViewer("a tap on a link")
        try await walk.needPageRest()

        // Leo's ladder.
        let (tall, line) = (Viewed.of("tall"), Self.room.line("tall"))
        try await walk.reachWhole(line)
        let row = walk.element("row.\(Self.room.id("tall"))")
        XCTAssertTrue(row.label.contains(try walk.words("room_timeline.message_ignored")), "it is not covered")
        XCTAssertFalse(walk.placeOfPicture(Self.room.id("tall")).exists, "a covered picture shows")
        try await walk.shoot("covered-01", audited: true)
        let asked = try await walk.filesAsked(server)
        XCTAssertNil(asked["tall-file"], "a covered picture is asked for")
        XCTAssertNil(asked["tall-file-thumb"], "a covered picture is asked for")
        let frame = row.frame
        try await walk.finger("the covered row") { walk.tapWindow(at: CGPoint(x: 90, y: frame.maxY - 24)) }
        try await walk.need("the tap does not uncover it") {
            walk.placeOfPicture(Self.room.id("tall")).exists
        }
        try await walk.expectNoViewer("the tap that uncovers")
        try await walk.reachPicture(Self.room.id("tall"))
        try await walk.shoot("covered-02-shown", audited: true)
        try await walk.tapPicture(Self.room.id("tall"))
        // Two of Leo's stay covered, and the one beside the link has come.
        try await walk.needThere(tall, try walk.position(tall.place, of: Self.all - 1))
        try await walk.expectWhole(tall, "uncovered")
        try await walk.closeViewer()
    }

    /// One whose small picture is still on its way opens as well, says that it loads, and comes. Then the moving one.
    @MainActor
    func testHeldAndMoving() async throws {
        let (walk, server) = try await Walk.atPictures(self, how: .hold, animated: true)
        let large = Viewed.of("large")
        try await walk.bringPicture("large")
        try await walk.needPicture("large", .waiting)
        try await walk.tapPicture(Self.room.id("large"))
        try await walk.needLoading(large)
        XCTAssertFalse(walk.button("viewer.retry").exists, "one that loads has a button to try again")
        try await walk.shoot("held-01-loading", audited: true, still: false)
        try await walk.needLoading(large)
        try await walk.mock.answer(server, on: .file, how: .ok)
        try await walk.needThere(large, try walk.position(large.place, of: Self.all))
        try await walk.expectWhole(large, "it has come")
        try await walk.closeViewer()
        try await walk.needPicture("large", .there)
        let asked = try await walk.filesAsked(server)
        XCTAssertEqual(asked["large-file"], 1, "the whole picture")
        XCTAssertEqual(asked["large-file-thumb"], 1, "the small one")
        try await playAndPause(walk)
    }

    /// In a thread: its first message and a reply, which are the thread's row of pictures.
    @MainActor
    func testInAThread() async throws {
        let walk = try Walk(self)
        walk.isAnimated = true
        let server = try await walk.enterReading("files")
        let first = Self.room.id("landscape")
        try await walk.mock.reply(server, to: first, in: Self.room.rid, from: "leo", "Who made it?")
        let id = try await walk.mock.upload(
            server, Drawn.plain(.white, 600, 400), as: "white.png", to: Self.room.rid, thread: first)
        try await walk.enter(Self.room)
        try await walk.reachWhole(Self.room.line("landscape"))
        try await walk.touch(try await walk.way(first, .replies), "row.thread")
        try await walk.need("no page of the thread") {
            walk.element("thread.bar").exists && walk.element("row.\(id)").exists
        }
        try await walk.needPageRest()
        let (parent, reply) = (Viewed.of("landscape"), Viewed(word: id, title: "white.png"))
        try await walk.reachPicture(id)
        try await walk.tapPicture(id)
        try await walk.needThere(reply, try walk.position(2, of: 2))
        try await walk.swipe(.older, to: parent)
        try await walk.needThere(parent, try walk.position(1, of: 2))
        try await walk.expectWhole(parent, "the first message")
        try await walk.shoot("thread-01-first", audited: true)
        try await walk.closeViewer()
        XCTAssertTrue(walk.element("thread.bar").exists, "the thread goes with the viewer")
        try await walk.reachPicture(first)
        try await walk.tapPicture(first)
        try await walk.needThere(parent, try walk.position(1, of: 2))
        try await walk.closeViewer()
        try await walk.leaveThread(to: Self.room)
    }

    // Along the row

    /// To older ones and back, to the soft stop at the newest; a picture that comes meanwhile is counted and reached, and
    /// one that is deleted says so until one goes on.
    @MainActor
    func testAlongTheRow() async throws {
        let (walk, server) = try await Walk.atPictures(self, animated: true)
        let caption = Viewed.of("caption")
        try await walk.view(caption)
        var place = caption.place
        for step in 1...2 {
            place -= 1
            let next = Viewed.all[place - 1]
            try await walk.swipe(.older, to: next)
            try await walk.needThere(next, try walk.position(place, of: Self.all), "\(step) back")
            try await walk.expectWhole(next, "\(step) back")
        }
        // Less than a quarter of the way, slowly: it goes back.
        try await walk.swipe(.newer, by: 0.15, velocity: 100)
        try await Task.sleep(nanoseconds: 700_000_000)
        try await walk.needThere(Viewed.all[place - 1], try walk.position(place, of: Self.all), "after a short way")
        try await walk.expectWhole(Viewed.all[place - 1], "after a short way")
        for _ in place..<Self.all {
            place += 1
            try await walk.swipe(.newer, to: Viewed.all[place - 1])
        }
        let missing = Viewed.of("missing")
        try await walk.swipe(.newer)
        try await walk.needViewer(missing, "at the newest")

        // One comes, and the newest is not the last any more.
        try await walk.mock.message(server, in: Self.room.rid, from: "leo", "Look at this one")
        let id = try await walk.mock.upload(server, Drawn.plain(.white, 600, 400), as: "white.png", to: Self.room.rid)
        let new = Viewed(word: id, title: "white.png")
        try await walk.need("a new picture is not counted") {
            walk.element("viewer.position").label == (try? walk.position(Self.all, of: Self.all + 1))
        }
        try await walk.needViewer(missing, "a picture comes")
        try await walk.swipe(.newer, to: new)
        try await walk.needThere(new, try walk.position(Self.all + 1, of: Self.all + 1))
        try await walk.shoot("row-01-new", audited: true)

        try await walk.mock.delete(server, id, in: Self.room.rid)
        try await walk.needSaid(new, "room_timeline.image_gone", "deleted")
        XCTAssertFalse(walk.element("viewer.position").exists, "a deleted one has a place among the others")
        XCTAssertFalse(walk.button("viewer.share").isEnabled, "a deleted one can be shared")
        try await walk.shoot("row-02-gone", audited: true)
        try await walk.swipe(.newer)
        try await walk.needSaid(new, "room_timeline.image_gone", "nothing is newer")
        try await walk.swipe(.older, to: missing)
        try await walk.need("the deleted one is still counted") {
            walk.element("viewer.position").label == (try? walk.position(Self.all, of: Self.all))
        }
        try await walk.closeViewer()
    }

    /// The page before the oldest loaded picture fails, is asked for again, and the step is made when it comes. The place
    /// among all is told only when all are there, and the room under the viewer stands where it stood.
    @MainActor
    func testAnOlderPage() async throws {
        let walk = try Walk(self)
        walk.isAnimated = true
        let server = try await walk.enterReading("files")
        for number in 1...46 {
            let user = number % 2 == 0 ? "leo" : "sam"
            try await walk.mock.message(server, in: Self.room.rid, from: user, "Line \(number)")
        }
        let id = try await walk.mock.upload(server, Drawn.plain(.white, 600, 400), as: "white.png", to: Self.room.rid)
        try await walk.enter(Self.room)
        try await walk.reachPicture(id)
        let before = try walk.frame
        try await walk.mock.answer(server, on: .history, how: .error)
        try await walk.tapPicture(id)
        let new = Viewed(word: id, title: "white.png")
        try await walk.needThere(new)
        let (missing, large, svg) = (Viewed.of("missing"), Viewed.of("large"), Viewed.of("svg"))
        for next in [missing, large, svg] { try await walk.swipe(.older, to: next) }
        // The page is asked for as soon as the oldest one is shown.
        try await walk.need("the failed page is not told") {
            walk.element("viewer.older").exists
                && walk.element("viewer.older").label == (try? walk.words("room_timeline.history_failed"))
        }
        XCTAssertFalse(walk.element("viewer.position").exists, "a place among pictures that are not known")
        try await walk.shoot("older-01-failed")
        try await walk.mock.answer(server, on: .history, how: .hold)
        try await walk.tapRested("viewer.older.retry")
        try await walk.need("the page on its way is not told") {
            walk.element("viewer.older").label == (try? walk.words("room_timeline.loading_older"))
        }
        try await walk.shoot("older-02-held", audited: true, still: false)
        try await walk.needViewer(svg, "the page is held")
        try await walk.mock.answer(server, on: .history, how: .ok)
        let broken = Viewed.of("broken")
        try await walk.needViewer(broken, "the page has come")
        try await walk.needSaid(broken, "mobile.viewer.not_a_picture")
        XCTAssertEqual(walk.element("viewer.position").label, try walk.position(broken.place, of: Self.all + 1))
        try await walk.swipe(.older, to: .of("webp"))
        try await walk.closeViewer()
        try walk.expectSamePlace(before, "an older page came under the viewer")
    }

    // Zoom and closing

    @MainActor
    func testZoomAndClosing() async throws {
        let (walk, _) = try await Walk.atPictures(self, animated: true)
        let caption = Viewed.of("caption")
        let position = try walk.position(caption.place, of: Self.all)
        try await walk.view(caption)
        try await walk.needThere(caption, position)
        let point = try walk.markedPoint(of: caption)
        let above = CGPoint(x: walk.window.midX, y: walk.fitted(CGSize(width: 4, height: 3)).minY - 40)
        func pixels() throws -> Pixels { try Pixels(png: walk.picture(), width: walk.window.width) }
        XCTAssertTrue(Walk.isLike(try pixels().at(above), [0, 0, 0]), "something lies above the whole picture")
        let colour = try pixels().at(point)

        try await walk.doubleTap(at: point)
        try await walk.needThere(caption, position, zoom: "2.5", "after a double tap")
        // The place under the fingers stays, and the picture is larger than it was.
        XCTAssertTrue(Walk.isLike(try pixels().at(point), colour), "another place of the picture is under the fingers")
        XCTAssertFalse(Walk.isLike(try pixels().at(above), [0, 0, 0]), "the picture is not larger")
        try await walk.shoot("zoom-01-double")
        // To its edge and beyond, both ways, and down: it is the picture that moves.
        for way in [Walk.Turn.newer, .newer, .older, .older] {
            try await walk.swipe(way, by: 0.7, velocity: 1500)
            try await walk.needThere(caption, position, zoom: "2.5", "a finger over a zoomed picture")
        }
        try await walk.swipeDown(by: 0.4, velocity: 1500)
        try await walk.needThere(caption, position, zoom: "2.5", "a finger down a zoomed picture")
        try await walk.doubleTap(at: point)
        try await walk.needThere(caption, position, "after another double tap")
        try await walk.expectWhole(caption, "after another double tap")

        walk.viewer.pinch(withScale: 2, velocity: 2)
        try await walk.need("two fingers do not enlarge the picture") { walk.zoom() ?? 1 > 1.4 }
        try walk.note("zoom", "two fingers, by 2", "\(walk.zoom() ?? 0)")
        try await walk.swipe(.older)
        try await walk.needViewer(caption, "a finger over a zoomed picture")
        // Two fingers begin near the corners here, where the bars lie.
        try await walk.setBars(false)
        for turn in 1...3 where walk.zoom() ?? 1 > 1 {
            walk.viewer.pinch(withScale: 0.5, velocity: -0.5)
            if try await walk.wait(5, { walk.zoom() == 1 }) { break }
            try walk.note("zoom", "two fingers, by 0.5, try \(turn)", "\(walk.zoom() ?? 0)")
        }
        try await walk.needThere(caption, position, "two fingers together")
        try await walk.expectWhole(caption, "two fingers together")
        try await walk.setBars(true)
        try await walk.closeViewer()
        try await fingerDown(walk)
    }

    /// A finger down closes the whole picture, a short one does not. The keyboard comes back only if it was there.
    @MainActor
    private func fingerDown(_ walk: Walk) async throws {
        let caption = Viewed.of("caption")
        let position = try walk.position(caption.place, of: Self.all)
        try await walk.bringPicture("caption")
        let before = try walk.frame
        try await walk.view(caption)
        try await walk.needThere(caption, position)
        try await walk.swipeDown(by: 0.1, velocity: 100)
        try await Task.sleep(nanoseconds: 700_000_000)
        try await walk.needThere(caption, position, "a short way down")
        try await walk.expectWhole(caption, "a short way down")
        try await walk.setBars(false)
        try await walk.shoot("closing-01-no-bars")
        try await walk.setBars(true)
        try await walk.swipeDown(by: 0.4)
        try await walk.needNoViewer("after a finger down")
        try await walk.needPageRest()
        try walk.expectSamePlace(before, "after a finger down")
        try await walk.expectNoKeyboard(after: "a finger down")

        try await walk.openField()
        try await walk.write("It is mine.")
        try await walk.needPageRest()
        try await walk.reachPicture(Self.room.id("caption"))
        let open = try walk.frame
        try await walk.tapPicture(Self.room.id("caption"))
        try await walk.needThere(caption, position)
        XCTAssertNil(walk.keyboard, "the keyboard lies over the viewer")
        try await walk.swipeDown(by: 0.4)
        try await walk.needNoViewer("after a finger down")
        try await walk.need("the keyboard does not come back") { walk.keyboard != nil }
        try await walk.needPageRest()
        try walk.expectSamePlace(open, "with the keyboard")
        XCTAssertTrue(walk.typed == "It is mine.", "another text in the field")
    }

    // The states

    /// On its way, failed and tried again, what is no picture, what is not there at all, too large.
    @MainActor
    func testStates() async throws {
        let walk = try Walk(self)
        walk.isAnimated = true
        let server = try await walk.enterReading("files")
        let huge = Viewed(word: "huge", title: "hall.jpg")
        try await walk.mock.post(server, walk.hugePicture(huge.word))
        try await walk.enter(Self.room)
        try await walk.reachPicture(huge.word)
        try await walk.tapPicture(huge.word)
        try await walk.needSaid(huge, "mobile.refusal.file_too_large")
        let asked = try await walk.filesAsked(server)
        XCTAssertNil(asked["large-file"], "one that is too large is asked for")
        XCTAssertTrue(walk.button("viewer.share").isEnabled, "one that is too large cannot be shared")
        try await walk.shoot("states-01-too-large", audited: true)
        let missing = Viewed.of("missing")
        try await walk.swipe(.older, to: missing)
        try await walk.need("no way to try again") { walk.button("viewer.retry").exists }
        try await walk.shoot("states-02-missing")
        try await walk.tapRested("viewer.retry")
        // The row, the viewer, and "Retry".
        try await walk.needAsked(server, "missing-file", 3)
        try await walk.need("it does not fail again") { walk.button("viewer.retry").exists }

        try await walk.mock.answer(server, on: .file, how: .error)
        let large = Viewed.of("large")
        try await walk.swipe(.older, to: large)
        try await walk.need("a failure is not told") { walk.sentence.exists && walk.button("viewer.retry").exists }
        try await walk.shoot("states-03-failed", audited: true)
        try await walk.mock.answer(server, on: .file, how: .hold)
        try await walk.tapRested("viewer.retry")
        try await walk.needLoading(large)
        try await walk.mock.answer(server, on: .file, how: .ok)
        try await walk.needThere(large, try walk.position(large.place, of: Self.all + 1))
        try await walk.expectWhole(large, "after \"Retry\"")

        for word in ["svg", "broken"] {
            let none = Viewed.of(word)
            try await walk.swipe(.older, to: none)
            try await walk.needSaid(none, "mobile.viewer.not_a_picture")
            XCTAssertTrue(walk.button("viewer.share").isEnabled, "\(word) cannot be shared")
        }
        try await walk.shoot("states-04-not-a-picture", audited: true)
        try await walk.closeViewer()
    }

    /// It plays by itself, stops and goes on by its button.
    @MainActor
    private func playAndPause(_ walk: Walk) async throws {
        let gif = Viewed.of("gif")
        let (play, pause) = (try walk.words("mobile.viewer.play"), try walk.words("mobile.viewer.pause"))
        try await walk.view(gif)
        let button = walk.button("viewer.play")
        try await walk.need("it does not play by itself") { button.exists && button.label == pause }
        try await walk.needMoving("opened")
        try await walk.touch(button, "viewer.play")
        try await walk.need("it does not stop") { button.label == play }
        try await walk.expectStands("paused")
        try await walk.shoot("moving-01-paused")
        try await walk.touch(button, "viewer.play")
        try await walk.need("it does not go on") { button.label == pause }
        try await walk.needMoving("after the pause")
        // One that stands still has no such button.
        try await walk.swipe(.older, to: .of("caption"))
        try await walk.need("a picture that stands still can be played") { !button.exists }
        try await walk.closeViewer()
    }

    // "Share"

    /// The system's sheet once for each tap, whether it is cancelled or drawn away; the picture is asked for once,
    /// whoever wants it.
    @MainActor
    func testShareAndSignedOut() async throws {
        let (walk, server) = try await Walk.atPictures(self, animated: true)
        let large = Viewed.of("large")
        try await walk.view(large)
        let position = try walk.position(large.place, of: Self.all)
        try await walk.needThere(large, position)
        let share = walk.button("viewer.share")
        try await walk.touch(share, "viewer.share")
        try await walk.needSheet("\"Share\"")
        try await walk.shootSystem("share-01-sheet")
        try await walk.dismissShare()
        try await walk.needNoSheet("cancelled")
        try await walk.needThere(large, position, "after the sheet")
        // Two quick taps bring one sheet.
        share.doubleTap()
        try await walk.needSheet("two quick taps")
        try await walk.drawShareAway()
        try await walk.needNoSheet("of two quick taps")
        try await walk.needThere(large, position, "after two taps")
        // Without a smaller one its row has loaded the same file, and it lies on the disk.
        let svg = Viewed.of("svg")
        try await walk.swipe(.older, to: svg)
        try await walk.needSaid(svg, "mobile.viewer.not_a_picture")
        var asked = try await walk.filesAsked(server)
        XCTAssertEqual(asked["large-file"], 1, "the whole picture was asked for")
        XCTAssertEqual(asked["svg-file"], 1, "the row and the viewer have one file")

        // One that is not there yet: the button waits, takes nothing more, and the sheet comes with the file.
        let id = try await walk.mock.upload(server, Drawn.plain(.white, 600, 400), as: "white.png", to: Self.room.rid)
        let new = Viewed(word: id, title: "white.png")
        try await walk.mock.answer(server, on: .file, how: .hold)
        let sent = Date()
        for next in [large, .of("missing"), new] { try await walk.swipe(.newer, to: next) }
        try await walk.needLoading(new)
        asked = try await walk.filesAsked(server)
        XCTAssertEqual(share.value as? String ?? "", "", "\"Share\" waits before it was tapped")
        try await walk.touch(share, "viewer.share")
        try await walk.need("the button does not say that it waits") { !(share.value as? String ?? "").isEmpty }
        try await walk.touch(share, "viewer.share")
        XCTAssertFalse(walk.shareSheet.exists, "a sheet without a file")
        try await walk.shoot("share-02-waits", audited: true, still: false)
        let isHeld = try await walk.isUnderWay("share-02-waits", since: sent, limit: Walk.heldFile) {
            !(share.value as? String ?? "").isEmpty
        }
        try await walk.mock.answer(server, on: .file, how: .ok)
        // No sheet comes with a file that the app has given up.
        if isHeld {
            try await walk.needSheet("the file has come")
            try await walk.dismissShare()
            try await walk.needNoSheet("of a file that was waited for")
            XCTAssertEqual(share.value as? String ?? "", "", "the button waits still")
            let after = try await walk.filesAsked(server)
            XCTAssertEqual(after, asked, "the file is loaded for the viewer and for the sheet")
        }

        // The server signs the person out.
        try await walk.mock.forceLogout(server)
        try await walk.need(walk.element("login.notice"), "login.notice")
        XCTAssertFalse(walk.viewer.exists, "the viewer stays after the sign-out")
        try await walk.shoot("signed-out-01", audited: true)
    }

    // What takes it away

    /// In the background and back it stays, turned it stays, a link from outside takes it and its sheet away.
    @MainActor
    func testTurnedAndLeft() async throws {
        let (walk, server) = try await Walk.atPictures(self, animated: true)
        let caption = Viewed.of("caption")
        let position = try walk.position(caption.place, of: Self.all)
        try await walk.bringPicture("caption")
        try await walk.view(caption)
        try await walk.needThere(caption, position)
        try await walk.turn()
        try await walk.needThere(caption, position, "turned")
        try await walk.expectWhole(caption, "turned")
        try await walk.shoot("turned-01")
        try await walk.turn(to: .portrait)
        try await walk.needThere(caption, position, "turned back")
        try await walk.expectWhole(caption, "turned back")

        try await walk.leaveApp(server)
        walk.app.activate()
        try await walk.needSockets(server, live: 1)
        try await walk.needThere(caption, position, "after the home screen")
        try await walk.expectWhole(caption, "after the home screen")

        try walk.openLink(to: "path=channel/roadmap", of: server)
        try await walk.needPlace("roadmap")
        try await walk.needNoViewer("after a link into another room")
        try await walk.expectNoViewer("a link into another room")
        try await walk.needPageRest()
        try await walk.goBack()

        try await walk.enter(Self.room)
        try await walk.view(caption)
        try await walk.needThere(caption, position)
        try await walk.touch(walk.button("viewer.share"), "viewer.share")
        try await walk.needSheet("before a link")
        try walk.openLink(to: "path=channel/roadmap", of: server)
        try await walk.needPlace("roadmap")
        try await walk.need("the sheet stays after a link") { !walk.shareSheet.exists }
        // The page goes after its sheet.
        try await walk.needNoViewer("after a link under the sheet")
        try await walk.expectNoViewer("a link under the sheet")
        try await walk.needPageRest()
        try await walk.shoot("link-01-other-room", audited: true)
    }
}
