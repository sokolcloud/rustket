import XCTest

/// Pass 38: the picture viewer at the largest text, in the language with the longest words, in the dark, upright and on
/// a turned phone.
final class ViewerGalleryWalk: WalkCase {
    private typealias Viewed = Walk.Viewed
    private static let room = Walk.Place.pictures

    @MainActor
    override func setUp() async throws {
        continueAfterFailure = true
        XCUIDevice.shared.orientation = .portrait
    }

    override func tearDown() { Walk.end() }

    /// White words on the ground of the bars, over whatever lies under them.
    @MainActor
    private func expectReadable(_ walk: Walk, _ what: String) throws {
        let title = walk.element("viewer.title").frame.intersection(walk.window)
        let contrast = try Pixels(png: walk.picture(), width: walk.window.width).contrast(in: title)
        try walk.note("contrast of the name", what, "\(contrast)")
        XCTAssertGreaterThanOrEqual(contrast, 4.5, "the name over \(what)")
    }

    /// A white, a black, a very wide and a very high picture with its bars and without.
    @MainActor
    func testPictures() async throws {
        let walk = try Walk(self)
        let server = try await walk.enterReading("files")
        let made: [(word: String, name: String, png: Data)] = [
            ("high", "Лестница на чердак после большой перестановки.png", Drawn.plain(.orange, 120, 3000)),
            ("wide", "Полка.png", Drawn.plain(.orange, 3000, 120)),
            ("black", "Подвал.png", Drawn.plain(.black, 600, 1200)),
            ("white", "Снег.png", Drawn.plain(.white, 600, 1200)),
        ]
        var pictures: [(word: String, viewed: Viewed)] = []
        for (word, name, png) in made {
            let id = try await walk.mock.upload(server, png, as: name, to: Self.room.rid)
            pictures.append((word, Viewed(word: id, title: name)))
        }
        try await walk.enter(Self.room)
        let newest = try XCTUnwrap(pictures.last).viewed
        try await walk.reachPicture(newest.word)
        try await walk.tapPicture(newest.word)
        let (all, known) = (Viewed.all.count + made.count, Viewed.all.count)
        for turned in ["", "-turned"] {
            if !turned.isEmpty { try await walk.turn() }
            // To the oldest of them, and back on the turned phone.
            for (number, picture) in turned.isEmpty ? pictures.enumerated().reversed() : Array(pictures.enumerated()) {
                if number != (turned.isEmpty ? made.count - 1 : 0) {
                    try await walk.swipe(turned.isEmpty ? .older : .newer, to: picture.viewed)
                }
                try await walk.needThere(picture.viewed, try walk.position(known + number + 1, of: all))
                try await walk.shoot("over-\(picture.word)\(turned)")
                try expectReadable(walk, picture.word + turned)
                try await walk.setBars(false)
                try await walk.shoot("bare-\(picture.word)\(turned)", audited: true)
                try await walk.setBars(true)
            }
        }
        try await walk.closeViewer()
        try await walk.turn(to: .portrait)
    }

    @MainActor
    private func both(_ walk: Walk, _ steps: @MainActor (String) async throws -> Void) async throws {
        try await steps("")
        try await walk.turn()
        try await steps("-turned")
        try await walk.turn(to: .portrait)
    }

    /// Too large, failed, on its way, "Share" that waits, failed beside a page that failed too, no picture, deleted.
    @MainActor
    func testStates() async throws {
        let walk = try Walk(self)
        let server = try await walk.enterReading("files")
        for number in 1...46 {
            try await walk.mock.message(server, in: Self.room.rid, from: "leo", "\(number)")
        }
        let huge = Viewed(word: "huge", title: "hall.jpg")
        try await walk.mock.post(server, walk.hugePicture(huge.word))
        try await walk.enter(Self.room)
        try await walk.reachPicture(huge.word)
        try await walk.tapPicture(huge.word)
        try await walk.needSaid(huge, "mobile.refusal.file_too_large")
        try await both(walk) { turned in try await walk.shoot("states-01-too-large\(turned)") }

        try await walk.swipe(.older, to: .of("missing"))
        let retry = walk.button("viewer.retry")
        try await walk.need("no way to try again") { retry.exists }
        try await both(walk) { turned in
            XCTAssertTrue(walk.window.contains(retry.frame), "\"Retry\" is not whole\(turned)")
            try await walk.shoot("states-02-failed\(turned)")
        }

        try await walk.mock.answer(server, on: .file, how: .hold)
        let large = Viewed.of("large")
        try await walk.swipe(.older, to: large)
        try await walk.needLoading(large)
        try await both(walk) { turned in
            try await walk.shoot("states-03-loading\(turned)", still: false)
        }
        let share = walk.button("viewer.share")
        try await walk.touch(share, "viewer.share")
        try await walk.need("the button does not say that it waits") { !(share.value as? String ?? "").isEmpty }
        try await both(walk) { turned in
            try await walk.shoot("states-04-share-waits\(turned)", audited: true, still: false)
        }

        try await walk.mock.answer(server, on: .history, how: .error)
        // What is held stays held: the other files fail.
        try await walk.mock.answer(server, on: .file, how: .error)
        let svg = Viewed.of("svg")
        try await walk.swipe(.older, to: svg)
        try await walk.need("the two failures are not told") {
            retry.exists && walk.button("viewer.older.retry").exists
        }
        try await both(walk) { turned in
            for id in ["viewer.retry", "viewer.older.retry"] {
                XCTAssertTrue(walk.window.contains(walk.button(id).frame), "\(id) is not whole\(turned)")
            }
            try await walk.shoot("states-05-both-failed\(turned)")
        }
        try await walk.mock.answer(server, on: .file, how: .ok)
        try await walk.tapRested("viewer.retry")
        try await walk.needSaid(svg, "mobile.viewer.not_a_picture")
        try await both(walk) { turned in try await walk.shoot("states-06-no-picture\(turned)") }
        try await walk.mock.delete(server, Self.room.id("svg"), in: Self.room.rid)
        try await walk.needSaid(svg, "room_timeline.image_gone")
        try await both(walk) { turned in try await walk.shoot("states-07-gone\(turned)") }
        try await walk.closeViewer()
    }
}
