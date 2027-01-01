import XCTest

/// Pass 33: the pictures of messages in their room, one sequence per test, each from a fresh start on a server of its
/// own. The mock counts how often each file was asked for.
final class PictureWalk: WalkCase {
    @MainActor
    override func setUp() async throws {
        continueAfterFailure = true
        XCUIDevice.shared.orientation = .portrait
    }

    override func tearDown() { Walk.end() }

    // From end to end

    /// Up through the room each picture comes, asked for once and not before its message is near; down again it is
    /// there without the server. No line jumps on the way. The picture in the quote leads to the quoted message.
    @MainActor
    func testFromEndToEnd() async throws {
        let (walk, server) = try await Walk.atPictures(self)
        try await walk.needRest()
        let newest = try await walk.expectPictures("the newest")
        try await walk.expectAsked(server, Walk.files(of: try walk.wordsOnScreen()), "the room was opened")
        try await walk.shoot("room-01-newest")
        // After the audit, which changes the text size.
        let mark = try await walk.needRest()
        try await noPictures(walk, server)

        let all = Walk.files(of: ScenePicture.words)
        try await goUp(walk, server, past: newest)
        try await walk.expectAsked(server, all, "on the way up")
        for step in 1...30 where !walk.isAtEnd {
            walk.scroll(older: false)
            try await walk.needRest()
            try await walk.expectPictures("down \(step)")
        }
        XCTAssertTrue(walk.isAtEnd, "no way back to the newest message")
        try await walk.expectAsked(server, all, "on the way back")
        try walk.expectSmooth(try walk.seen(since: mark), "drags past pictures")

        try await followQuote(walk)
        try await walk.expectPictures("the quoted message")
        try await walk.expectAsked(server, all, "after the way to the quoted message")
        // It was read before.
        try await walk.expectOnlyRead(server, [])
    }

    @MainActor
    private func followQuote(_ walk: Walk) async throws {
        try await walk.bringPicture("quote")
        XCTAssertNil(try walk.frame.line(Walk.Place.pictures.line("landscape")), "the quoted message is on screen")
        try await walk.touchPicture("quote")
        try await walk.need("the picture in the quote does not lead to its message") {
            (try? walk.frame.showsWhole(Walk.Place.pictures.line("landscape"))) == true
        }
        try await walk.needRest()
        XCTAssertEqual(walk.element("room.title").label, Walk.Place.pictures.name)
    }

    /// What is no picture says so, and a tap opens it as a file: here the viewer, since both call themselves pictures.
    @MainActor
    private func noPictures(_ walk: Walk, _ server: Mock.Server) async throws {
        for word in ["svg", "broken"] {
            try await walk.bringPicture(word)
            try await walk.needPicture(word, .never)
            let asked = try await walk.filesAsked(server)
            XCTAssertEqual(asked["\(word)-file"], 1)
            try await walk.touchPicture(word)
            try await walk.needSaid(Walk.Viewed.of(word), "mobile.viewer.not_a_picture")
            try await walk.closeViewer()
            try await walk.expectAsked(server, asked, "after a tap on \(word)", for: 2)
            XCTAssertTrue(try walk.says(word, .never), "\(word) says something else after a tap")
        }
    }

    /// By half of what is seen, to the end of the room; each picture is wholly on screen once.
    @MainActor
    private func goUp(_ walk: Walk, _ server: Mock.Server, past newest: Set<Int>) async throws {
        var all = newest
        var steps: [(asked: [String: Int], oldest: Int)] = []
        for step in 1...60 {
            all.formUnion(try await walk.expectPictures("up \(step)"))
            // First the server: what is on screen only later does not count.
            let asked = try await walk.filesAsked(server)
            let seen = try walk.picturesSeen(since: 0).compactMap(ScenePicture.words.firstIndex(of:))
            steps.append((asked, seen.min() ?? 0))
            let (now, free) = (try walk.frame, try XCTUnwrap(try walk.frame.free))
            if let top = now.line("top"), top.top >= free.lowerBound - 1 { break }
            walk.drag(by: (free.upperBound - free.lowerBound) * 0.5, in: walk.free)
            try await walk.needRest()
        }
        // A high one can be cut by an edge each time.
        for number in ScenePicture.all.indices where !all.contains(number) {
            let word = ScenePicture.all[number].word
            try await walk.bringPicture(word)
            all.formUnion(try await walk.expectPictures(word))
        }
        XCTAssertEqual(all, Set(ScenePicture.all.indices), "not all were wholly on screen")

        // The list makes some rows before they are seen, but none that is further away than its own height.
        let (frames, words) = (try walk.seen(since: 0), ScenePicture.words)
        var heights: [String: CGFloat] = [:]
        for line in frames.flatMap(\.messages) { heights[line.id] = line.bottom - line.top }
        let free = try XCTUnwrap(try walk.frame.free)
        for (asked, oldest) in steps {
            for (file, count) in asked {
                // The newest of the messages with this file asks first.
                let own = ScenePicture.all.reversed().filter { $0.file == file }
                guard count <= own.count else {
                    XCTFail("\(file) was asked for \(count) times")
                    continue
                }
                let number = try XCTUnwrap(words.firstIndex(of: own[count - 1].word))
                guard number < oldest else { continue }
                let between = words[(number + 1)..<oldest]
                    .reduce(0) { $0 + (heights[Walk.Place.pictures.line($1)] ?? 0) }
                XCTAssertLessThan(
                    between, free.upperBound - free.lowerBound, "\(file) with nothing seen above \(words[oldest])")
            }
        }
    }

    // On the way

    /// The places stand before the pictures come, and no line moves for one that comes or fails: at the end of the room
    /// and in its middle.
    @MainActor
    func testHeld() async throws {
        let (walk, server) = try await Walk.atPictures(self, how: .hold, animated: true)
        for (name, word) in [("end", "large"), ("middle", "caption")] {
            try await walk.mock.answer(server, on: .file, how: .hold)
            // Those at the end were asked for as the room opened.
            let sent = name == "end" ? walk.entered : Date()
            if name == "middle" { try await walk.bringPicture(word) }
            let mark = try await walk.needRest()
            let words = Set(try walk.wordsOnScreen())
            try await walk.need("\(name): the server was not asked") {
                walk.pictures(word).map(\.look) == [.waiting]
            }
            let before = try walk.picturesOnScreen()
            for (word, seen) in before {
                XCTAssertEqual(
                    seen.count, ScenePicture.of([word]).count, "\(name): the places in \(word)")
                // A file that is not there is not held.
                if word == "missing" { continue }
                XCTAssertEqual(Set(seen.map(\.look)), [.waiting], "\(name): \(word)")
                XCTAssertTrue(try walk.says(word, .waiting), "\(name): \(word) says something of its picture")
            }
            try await walk.shoot("held-\(name)-01", audited: true)
            let isHeld = try await walk.isUnderWay("held-\(name)-01", since: sent, limit: Walk.heldFile) {
                // The large ones can wait on when the small ones have been given up.
                let now = try walk.picturesOnScreen()
                return now[word]?.map(\.look) == [.waiting]
                    && now.allSatisfy { $0.key == "missing" || $0.value.allSatisfy { $0.look == .waiting } }
            }
            try await walk.mock.answer(server, on: .file, how: .ok)
            // One that the app has given up does not come by itself.
            guard isHeld else { continue }
            try await walk.expectPictures(name)
            try await walk.needRest()
            XCTAssertEqual(Set(try walk.wordsOnScreen()), words)
            walk.expectStill(try walk.seen(since: mark), after: "the pictures came, \(name)")
            for (word, seen) in try walk.picturesOnScreen() {
                // Over the words why there is none a symbol stands higher.
                for (old, new) in zip(before[word] ?? [], seen) where new.look == .there {
                    XCTAssertEqual(old.frame.midX, new.frame.midX, accuracy: 1, "\(name): \(word)")
                    XCTAssertEqual(old.frame.midY, new.frame.midY, accuracy: 1, "\(name): \(word)")
                }
            }
            try await walk.shoot("held-\(name)-02", audited: true)
        }
        try await walk.expectOnlyRead(server, [])
    }

    // What fails

    /// The rows say so, and nobody asks again but a finger: not the clock, and not a row that comes back. One in a
    /// quote leads to its message as ever.
    @MainActor
    func testRefused() async throws {
        let (walk, server) = try await Walk.atPictures(self, how: .error)
        let words = try walk.wordsOnScreen()
        for word in words { try await walk.needPicture(word, .failed) }
        let since = Date()
        let old = Walk.files(of: words)
        try await walk.shoot("refused-01-failed")
        try await followQuote(walk)
        try await walk.needPicture("landscape", .failed)
        try await walk.touch(walk.button("button.newest"), "button.newest")
        try await walk.need("no way to the newest message") { walk.isAtEnd }
        try await walk.bringPicture("large")
        for word in ["large", "missing"] { try await walk.needPicture(word, .failed, "back on screen") }
        var asked = try await walk.filesAsked(server)
        // It stands in the quote too, and was asked for in both sizes.
        XCTAssertEqual(asked["landscape-file-thumb"], 2)
        XCTAssertTrue(
            asked.allSatisfy { $0.value == 1 || $0.key == "landscape-file-thumb" },
            "a row that came back asked again: \(asked)")

        #if compiler(>=6.4)
            if #available(iOS 27, *) {
                // XCTest cannot do it: that it asks again is held by `RowPictureTests`.
                let action = try await walk.byEar {
                    try await walk.hear(Walk.Place.pictures.id("large"))
                    return try await walk.nextAction()
                }
                XCTAssertEqual(action, try walk.words("room_timeline.retry"), "the first action that VoiceOver has")
                try await walk.bringPicture("large")
            }
        #endif

        try await walk.mock.answer(server, on: .file, how: .ok)
        // The avatars that failed are asked for again after 15 seconds.
        try await walk.expectAsked(
            server, asked, "nobody touched it", for: max(2, 20 - Date().timeIntervalSince(since)))
        XCTAssertTrue(old.allSatisfy { asked[$0.key] == $0.value })
        for word in ["large", "missing"] { XCTAssertTrue(try walk.says(word, .failed), "\(word) came by itself") }
        try await tapAgain(walk, server, &asked)
        // There is no such file: it fails again.
        try await walk.bringPicture("missing")
        try await walk.touch(walk.rowOfPicture("missing"), "the picture of missing")
        asked["missing-file"] = 2
        try await walk.expectAsked(server, asked, "after a tap in vain")
        try await walk.needPicture("missing", .failed, "after a tap in vain")
        try await walk.shoot("refused-02-tapped", audited: true)
        try await walk.expectOnlyRead(server, [])
    }

    /// The same where the connection breaks off.
    @MainActor
    func testBrokenOff() async throws {
        let (walk, server) = try await Walk.atPictures(self, how: .cut)
        let words = try walk.wordsOnScreen()
        for word in words { try await walk.needPicture(word, .failed) }
        var asked = Walk.files(of: words)
        try await walk.expectAsked(server, asked, "broken off", for: 2)
        try await walk.mock.answer(server, on: .file, how: .ok)
        try await tapAgain(walk, server, &asked)
        try await walk.shoot("broken-off", audited: true)
        try await walk.expectOnlyRead(server, [])
    }

    /// One tap brings the picture, and no other.
    @MainActor
    private func tapAgain(_ walk: Walk, _ server: Mock.Server, _ asked: inout [String: Int]) async throws {
        try await walk.bringPicture("large")
        try await walk.touch(walk.rowOfPicture("large"), "the picture of large")
        try await walk.needPicture("large", .there, "after a tap")
        asked["large-file-thumb"] = 2
        try await walk.expectAsked(server, asked, "after a tap")
        try await walk.expectPictures("after a tap", only: ["large"])
    }

    // Away and back

    /// What failed comes by itself when the app is back from the home screen.
    @MainActor
    func testBackground() async throws {
        let (walk, server) = try await Walk.atPictures(self, how: .error)
        for word in ["large", "missing"] { try await walk.needPicture(word, .failed) }
        let mark = try await walk.needRest()
        let asked = try await walk.filesAsked(server)
        let fingers = walk.fingers.count
        try await walk.leaveApp(server)
        try await walk.mock.answer(server, on: .file, how: .ok)
        try await walk.expectAsked(server, asked, "in the background", for: 3)
        walk.app.activate()
        try await walk.needSockets(server, live: 1)
        try await walk.needPicture("large", .there, "after the home screen")
        try await walk.expectPictures("after the home screen")
        // Each once more, and what the server does not have is failed again.
        try await walk.expectAsked(server, asked.mapValues { $0 + 1 }, "after the home screen", for: 3)
        XCTAssertEqual(walk.fingers.count, fingers)
        walk.expectStill(try walk.seen(since: mark), after: "the home screen")
        try await walk.shoot("background-back", audited: true)

        // What is there stays there.
        try await walk.leaveApp(server)
        walk.app.activate()
        try await walk.needSockets(server, live: 1)
        try await walk.expectPictures("after the home screen again")
        try await walk.expectOnlyRead(server, [])
    }

    /// Without the server what comes on screen fails, and comes by itself once the server is back.
    @MainActor
    func testLostServer() async throws {
        let (walk, server) = try await Walk.atPictures(self)
        try await walk.expectPictures("before")
        try await walk.loseServer(server)
        try await walk.needCountdown(atLeast: 1)
        try await walk.bringPicture("caption")
        for word in ["caption", "quote"] { try await walk.needPicture(word, .failed, "without the server") }
        let asked = try await walk.filesAsked(server)
        XCTAssertNil(asked["caption-file"], "the server was there")
        try await walk.shoot("lost-01-failed", still: false)
        let fingers = walk.fingers.count
        try await walk.mock.refuse(server, false)
        try await walk.needLiveRoom()
        for word in ["caption", "quote"] { try await walk.needPicture(word, .there, "with the server") }
        try await walk.expectPictures("with the server")
        XCTAssertEqual(walk.fingers.count, fingers)
        try await walk.shoot("lost-02-back", audited: true)
        try await walk.expectOnlyRead(server, [])
    }
}

extension Walk {
    /// The newest line ends where the list does.
    fileprivate var isAtEnd: Bool {
        guard let now = try? frame, let free = now.free, let last = now.lines?.last else { return false }
        return now.messages.last?.id == Place.pictures.line("missing") && last.bottom <= free.upperBound + 1
    }
}
