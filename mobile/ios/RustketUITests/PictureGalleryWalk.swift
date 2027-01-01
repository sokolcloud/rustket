import XCTest

/// Pass 34: the pictures of messages at the largest text, in the language with the longest words, in the dark, and on a
/// turned phone.
final class PictureGalleryWalk: WalkCase {
    @MainActor
    override func setUp() async throws {
        continueAfterFailure = true
        XCUIDevice.shared.orientation = .portrait
    }

    override func tearDown() { Walk.end() }

    /// What stands in a place while the picture is on its way, when it failed and when it can never be shown, upright
    /// and turned; then the room from end to end. One test: with this text it takes long to come to the room.
    @MainActor
    func testPictures() async throws {
        let (walk, server) = try await Walk.atPictures(self, how: .error)
        try await walk.bringPlace("svg")
        try await walk.needPicture("svg", .failed)
        try await walk.bringPlace("large")
        try await walk.needPicture("large", .failed)
        try await waits(walk, server, "large", "")
        try await walk.needPicture("large", .there)

        try await walk.turn()
        try await walk.needPageRest()
        try await walk.bringPlace("large")
        try await walk.expectPictures("turned")
        try await walk.shoot("turned-there", audited: true)
        try await walk.bringPlace("svg")
        try await walk.needPicture("svg", .failed)
        try await walk.shoot("turned-failed", audited: true)
        try walk.auditAlone("turned-failed")
        try await walk.bringPlace("svg")
        try await waits(walk, server, "svg", "turned-")
        try await walk.bringPlace("svg")
        try await walk.needPicture("svg", .never)
        try await walk.shoot("turned-never", audited: true)
        try walk.auditAlone("turned-never")
        try await walk.turn(to: .portrait)

        // Those that were near failed too.
        try await walk.leaveApp(server)
        walk.app.activate()
        try await walk.needSockets(server, live: 1)
        try await walk.needRest()
        try await walk.bringPlace("missing")
        try await goUp(walk)
        try await walk.expectOnlyRead(server, [])
    }

    /// After a tap on one that failed. The app gives a file up after 30 seconds without a piece of it, and the picture
    /// and the audit may take as long: then there is another tap.
    @MainActor
    private func waits(_ walk: Walk, _ server: Mock.Server, _ word: String, _ name: String) async throws {
        try await walk.mock.answer(server, on: .file, how: .hold)
        let sent = Date()
        func isHeld() async throws -> Bool {
            try await walk.isUnderWay("\(name)waiting", since: sent, limit: Walk.heldFile) {
                walk.pictures(word).map(\.look) == [.waiting]
            }
        }
        // The middle of its row can be under the bar.
        try await walk.touchPicture(word)
        try await walk.needPicture(word, .waiting)
        try await walk.shoot("\(name)waiting", audited: true)
        var waits = try await isHeld()
        if waits {
            try walk.auditAlone("\(name)waiting")
            waits = try await isHeld()
        }
        try await walk.mock.answer(server, on: .file, how: .ok)
        if !waits { try await walk.touchPicture(word) }
    }

    /// A picture of each screen up to the first message; an audit where something new comes.
    @MainActor
    private func goUp(_ walk: Walk) async throws {
        var audits = ["missing", "svg", "quote"]
        var seen: Set<String> = []
        for step in 1...60 {
            let name = "room-\(String(format: "%02d", step))"
            try await walk.expectPictures(name)
            seen.formUnion(try walk.wordsOnScreen())
            try await walk.shoot(name, audited: true)
            let shown = try walk.wordsOnScreen()
            if let number = audits.firstIndex(where: shown.contains) {
                let word = audits.remove(at: number)
                try await walk.bringPlace(word)
                try walk.auditAlone(name)
                // It leaves the list somewhere else.
                try await walk.bringPlace(word)
            }
            let now = try walk.frame
            let free = try XCTUnwrap(now.free)
            if let top = now.line("top"), top.top >= free.lowerBound - 1 { break }
            walk.drag(by: (free.upperBound - free.lowerBound) * 0.85, in: walk.free)
            try await walk.needRest()
        }
        XCTAssertEqual(audits, [], "without an audit")
        XCTAssertEqual(seen, Set(ScenePicture.words), "not all were on screen")
    }
}

extension Walk {
    /// The place of the picture is where nothing covers it, by its picture or the symbol in its middle.
    func bringPlace(_ word: String) async throws {
        var (last, most) = (CGFloat.zero, CGFloat.infinity)
        for _ in 0..<60 {
            try await needRest()
            let free = free
            let seen = pictures(word)
            var distance: CGFloat
            if let place = seen.first?.frame {
                if free.contains(place)
                    || place.height > free.height && place.minY <= free.minY + 40 && place.minY >= free.minY
                {
                    return
                }
                distance = place.height > free.height ? free.minY + 20 - place.minY : free.midY - place.midY
            } else if let line = try frame.line(Place.pictures.line(word)) {
                distance = free.midY - (line.top + line.bottom) / 2
            } else {
                guard let own = ScenePicture.words.firstIndex(of: word) else { break }
                let shown = try wordsOnScreen().compactMap(ScenePicture.words.firstIndex(of:))
                distance = (shown.min().map { own < $0 } ?? true ? 1 : -1) * free.height
            }
            if distance * last < 0 { most = abs(last) / 2 }
            distance = min(max(distance, -min(free.height * 0.7, most)), min(free.height * 0.7, most))
            if abs(distance) < 24 { distance = distance < 0 ? -24 : 24 }
            last = distance
            drag(by: distance, in: free, velocity: abs(distance) < 100 ? .slow : .default)
        }
        throw Stuck(what: "the place of \(word) cannot be brought to where nothing covers it")
    }
}
