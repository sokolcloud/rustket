import XCTest

/// Passes 13 and 16: every kind of message in another language, look and text size.
final class RoomBlocksWalk: WalkCase {
    @MainActor
    override func setUp() async throws {
        continueAfterFailure = true
        XCUIDevice.shared.orientation = .portrait
    }

    /// Every kind of message, pictures of each screen from the newest one up.
    @MainActor
    func testBlocks() async throws {
        let walk = try Walk(self)
        let server = try await walk.enterReading()
        try await walk.openRoom("demo-blocks", "formatting")
        let mark = try await walk.needRest()
        var (filling, first): (String?, String?)
        var audited: Set<String> = []
        for number in 1...200 {
            let before = try walk.frame
            // Of the inside of a message that is higher than the screen one picture is enough, and one audit of each
            // message: it takes longer than all the rest.
            if before.filling == nil || before.filling?.id != filling {
                let lines = Set((before.lines ?? []).map(\.id))
                let name = String(format: "blocks-%03d", number)
                try await walk.shoot(name, audited: lines.isSubset(of: audited))
                audited.formUnion(lines)
                try await goDownAgain(walk, to: before, after: name, since: mark)
            }
            filling = before.filling?.id
            try await walk.needRest()
            let now = try walk.frame
            if let top = now.line("top"), let free = now.free, top.top >= free.lowerBound - 1 { break }
            if let free = now.free, let line = now.filling, free.lowerBound - line.top > 6000 {
                // Far inside a long message: a fling goes 3400 points at most.
                walk.fling()
            } else {
                walk.scroll(older: true)
            }
            // The audit changes the text size, and the first message comes back to the upper end with that: without
            // a second step the walk would stay with it.
            if now.uppermost != nil, now.uppermost?.id == first { walk.scroll(older: true) }
            first = now.uppermost?.id
            try await walk.needRest()
        }
        XCTAssertEqual(try unseen(walk, since: mark, of: Mock.blocks), [], "never on screen")
        // It was read before.
        try await walk.expectOnlyRead(server, [])
    }

    private static func id(_ block: String) -> String { "m:demo-blocks-\(block)" }

    /// The messages that were in no frame since `mark`.
    @MainActor
    private func unseen(_ walk: Walk, since mark: Int, of blocks: some Sequence<String>) throws -> [String] {
        let seen = Set(try walk.seen(since: mark).flatMap(\.messages).map(\.id))
        return blocks.filter { !seen.contains(Self.id($0)) }
    }

    /// The audit leaves the list at the offset from before it, while the lines have got other heights: that can be far
    /// above, past messages that nobody has seen. Then down again until they were on screen.
    @MainActor
    private func goDownAgain(
        _ walk: Walk, to before: FrameLog.Frame, after name: String, since mark: Int
    ) async throws {
        func numbers(_ frame: FrameLog.Frame) -> [Int] {
            frame.messages.compactMap { line in Mock.blocks.firstIndex { line.id == Self.id($0) } }
        }
        guard let oldest = numbers(before).min() else { return }
        for step in 0..<60 {
            try await walk.needRest()
            let now = try walk.frame
            guard let newest = numbers(now).max(), newest < oldest else { return }
            let passed = try unseen(walk, since: mark, of: Mock.blocks[newest..<oldest])
            if passed.isEmpty { return }
            if step == 0 {
                try walk.note(name, "went back", "from \(Mock.blocks[newest]) for \(passed.joined(separator: ", "))")
            }
            if let free = now.free, let line = now.filling, line.bottom - free.upperBound > 3400 {
                walk.fling(older: false)
            } else {
                walk.scroll(older: false)
            }
        }
        XCTFail("\(name): no way back to \(Mock.blocks[oldest])")
    }

    /// Pass 16: the bar over unread messages and the button to the newest.
    @MainActor
    func testUnread() async throws {
        let walk = try Walk(self)
        try XCTSkipUnless(walk.isLargest, "only at the largest text: pass 13 has them in RoomGalleryWalk")
        let server = try await walk.enterReading()
        try await walk.shootUnread(server)
    }

    override func tearDown() { Walk.end() }
}
