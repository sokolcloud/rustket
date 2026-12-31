import XCTest

/// A picture of the room `demo-pictures` in the mock's scene `files`.
struct ScenePicture {
    enum End: Equatable {
        /// It has this colour there, in parts of its sides: so it is the right one, and stands whole.
        case comes(x: Double, y: Double, Pixels.Colour)
        /// What the server has is no picture.
        case never
        /// The server has no such file.
        case missing
    }

    /// The end of its message's id.
    let word: String
    /// The end of the id of the file that the row asks for.
    let file: String
    /// As large as it stands in its place at the usual width of a row.
    let size: CGSize
    let end: End

    private static let (red, blue): (Pixels.Colour, Pixels.Colour) = ([194, 80, 63], [82, 128, 164])

    private init(_ word: String, _ file: String, _ width: CGFloat, _ height: CGFloat, _ end: End) {
        (self.word, self.file, self.end) = (word, file, end)
        size = CGSize(width: width, height: height)
    }

    /// All of them, the oldest first.
    static let all = [
        Self("landscape", "landscape-file-thumb", 280, 175, .comes(x: 0.634, y: 0.56, red)),
        Self("tall", "tall-file-thumb", 75, 300, .comes(x: 0.285, y: 0.3, [195, 156, 112])),
        Self("wide", "wide-file-thumb", 280, 45, .comes(x: 0.355, y: 0.45, blue)),
        Self("tiny", "tiny-file", 16, 16, .comes(x: 0.5, y: 0.15, red)),
        Self("no-sides", "no-sides-file", 240, 180, .comes(x: 0.45, y: 0.5, blue)),
        // The message says 300 x 300.
        Self("wrong-sides", "wrong-sides-file", 280, 140, .comes(x: 0.45, y: 0.5, red)),
        Self("two", "two-file", 280, 210, .comes(x: 0.45, y: 0.5, blue)),
        Self("two", "two-file2", 280, 140, .comes(x: 0.45, y: 0.5, red)),
        Self("caption", "caption-file", 280, 210, .comes(x: 0.45, y: 0.5, blue)),
        // Half as large, and so fetched for itself.
        Self("quote", "landscape-file-thumb", 140, 88, .comes(x: 0.634, y: 0.56, red)),
        Self("gif", "gif-file", 280, 210, .comes(x: 0.5, y: 0.3, red)),
        Self("webp", "webp-file", 240, 180, .comes(x: 0.5, y: 0.3, red)),
        Self("broken", "broken-file", 280, 175, .never),
        Self("svg", "svg-file", 280, 175, .never),
        Self("large", "large-file-thumb", 280, 175, .comes(x: 0.634, y: 0.56, red)),
        Self("missing", "missing-file", 280, 210, .missing),
    ]

    static var words: [String] {
        all.map(\.word).reduce(into: []) { if $0.last != $1 { $0.append($1) } }
    }

    static func of(_ words: some Collection<String>) -> [ScenePicture] { all.filter { words.contains($0.word) } }
}

/// What stands in the place of a picture on screen.
struct SeenPicture: Equatable {
    enum Look: Equatable { case waiting, there, failed, never }

    let look: Look
    /// Of the picture, else of the symbol in the middle of its place.
    let frame: CGRect

    /// Of a message, in the order of its files. A row is one element, but XCTest finds what is drawn in it.
    static func all(in row: any XCUIElementSnapshot) -> [SeenPicture] {
        var (images, texts): ([any XCUIElementSnapshot], [CGRect]) = ([], [])
        func add(_ element: any XCUIElementSnapshot) {
            if element.elementType == .image { images.append(element) }
            if element.elementType == .staticText { texts.append(element.frame) }
            element.children.forEach(add)
        }
        add(row)
        return images.compactMap { image in
            let frame = image.frame
            // An avatar has the name beside it, and the symbol of a file its title.
            let isBesideText = texts.contains { text in
                (0...30).contains(text.minX - frame.maxX) && text.minY < frame.maxY && text.maxY > frame.minY
            }
            if isBesideText { return nil }
            let look: Look =
                switch image.identifier {
                case "photo": .waiting
                // The other one: a tap leads to the quoted message.
                case "arrow.clockwise", "exclamationmark.triangle": .failed
                case "doc": .never
                default: .there
                }
            return SeenPicture(look: look, frame: frame)
        }
    }
}

/// The steps of the walks through the room with the pictures.
extension Walk {
    static func atPictures(
        _ test: XCTestCase, how: Mock.How = .ok, animated: Bool = false
    ) async throws -> (Walk, Mock.Server) {
        let walk = try Walk(test)
        walk.isAnimated = animated
        let server = try await walk.enterReading("files")
        if how != .ok { try await walk.mock.answer(server, on: .file, how: how) }
        try await walk.enter(.pictures)
        return (walk, server)
    }

    /// What stands in the places of the pictures of the messages that are on screen, by the ends of their ids.
    func picturesOnScreen() throws -> [String: [SeenPicture]] {
        var all: [String: [SeenPicture]] = [:]
        func add(_ element: any XCUIElementSnapshot) {
            let id = element.identifier
            guard id.hasPrefix("row.\(Place.pictures.rid)-") else { return element.children.forEach(add) }
            all[String(id.dropFirst("row.\(Place.pictures.rid)-".count))] = SeenPicture.all(in: element)
        }
        add(try app.snapshot())
        return all
    }

    func pictures(_ word: String) -> [SeenPicture] { (try? picturesOnScreen())?[word] ?? [] }

    /// The row of the message.
    func rowOfPicture(_ word: String) -> XCUIElement { element("row.\(Place.pictures.id(word))") }

    /// One tap on the first picture of the message, which is no element of its own. As `touch`.
    func touchPicture(_ word: String) async throws {
        let before = fingers.count
        for _ in 1...3 {
            guard let place = pictures(word).first?.frame else { break }
            tapWindow(at: CGPoint(x: place.midX, y: place.midY))
            if try await wait(12, { fingers.count > before }) { return }
            try note("the picture of \(word)", "lost tap", "no finger came down in the app")
        }
        throw Stuck(what: "no tap on the picture of \(word) comes to the app")
    }

    /// The words at the end of a row's label, for what became of its pictures.
    private static let ends = [
        SeenPicture.Look.failed: "mobile.room.image_failed", .never: "mobile.viewer.not_a_picture",
    ]

    /// Whether the row says at its end what became of its picture, or nothing of the kind.
    func says(_ word: String, _ look: SeenPicture.Look) throws -> Bool {
        let row = rowOfPicture(word)
        guard row.exists else { return false }
        let label = row.label
        return try Self.ends.allSatisfy { try label.hasSuffix("\n" + words($1)) == ($0 == look) }
    }

    /// In the end this stands in the place of each picture of the message, and the row says so.
    func needPicture(_ word: String, _ look: SeenPicture.Look, _ what: String = "") async throws {
        try await need("\(word) is not \(look)\(what.isEmpty ? "" : ", \(what)")") {
            let seen = pictures(word)
            return !seen.isEmpty && seen.allSatisfy { $0.look == look } && (try? says(word, look)) == true
        }
    }

    /// The pictures of these messages that are wholly to be seen, by their place in `ScenePicture.all`, once each of
    /// them has come or has its reason: those that came are drawn, whole and as large as they are to be.
    @discardableResult
    func expectPictures(
        _ what: String, only words: [String] = ScenePicture.words, file: StaticString = #filePath, line: UInt = #line
    ) async throws -> Set<Int> {
        func look(_ picture: ScenePicture) -> SeenPicture.Look {
            switch picture.end {
            case .comes: .there
            case .never: .never
            case .missing: .failed
            }
        }
        let free = free
        func seen() throws -> [(number: Int, seen: SeenPicture)] {
            let all = try picturesOnScreen()
            return words.flatMap { word -> [(Int, SeenPicture)] in
                let numbers = ScenePicture.all.indices.filter { ScenePicture.all[$0].word == word }
                guard let shown = all[word], shown.count == numbers.count else { return [] }
                return Array(zip(numbers, shown)).filter { free.contains($0.1.frame) }
            }
        }
        try await need("\(what): a picture does not come") {
            (try? seen())?.allSatisfy { $0.seen.look == look(ScenePicture.all[$0.number]) } == true
        }
        let shown = try seen()
        let pixels = try Pixels(png: picture(), width: window.width)
        for (number, seen) in shown {
            let (picture, frame) = (ScenePicture.all[number], seen.frame)
            XCTAssertTrue(
                try says(picture.word, seen.look), "\(what): \(picture.word) says something else", file: file,
                line: line)
            guard case .comes(let x, let y, let colour) = picture.end else { continue }
            let there = pixels.at(CGPoint(x: frame.minX + frame.width * x, y: frame.minY + frame.height * y))
            XCTAssertTrue(
                zip(there, colour).allSatisfy { abs(Int($0) - Int($1)) <= 40 },
                "\(what): \(picture.file) is not drawn: \(there) in \(frame)", file: file, line: line)
            if isLargest { continue }
            XCTAssertTrue(
                abs(frame.width - picture.size.width) <= 1 && abs(frame.height - picture.size.height) <= 1,
                "\(what): \(picture.file) is \(frame.size)", file: file, line: line)
        }
        return Set(shown.map(\.number))
    }

    // What the server was asked for

    /// By the ends of the files' ids.
    func filesAsked(_ server: Mock.Server) async throws -> [String: Int] {
        let start = "\(Place.pictures.rid)-"
        let all = try await mock.downloads(server).map { file, count in
            (file.hasPrefix(start) ? String(file.dropFirst(start.count)) : file, count)
        }
        return Dictionary(uniqueKeysWithValues: all)
    }

    /// Once each picture of these messages.
    static func files(of words: some Collection<String>) -> [String: Int] {
        ScenePicture.of(words).reduce(into: [:]) { $0[$1.file, default: 0] += 1 }
    }

    /// Exactly these requests came, and for `seconds` none comes after them.
    func expectAsked(
        _ server: Mock.Server, _ expected: [String: Int], _ what: String, for seconds: TimeInterval = 1,
        file: StaticString = #filePath, line: UInt = #line
    ) async throws {
        var end = Date().addingTimeInterval(20)
        while try await filesAsked(server) != expected, Date() < end {
            try await Task.sleep(nanoseconds: 50_000_000)
        }
        end = Date().addingTimeInterval(seconds)
        var asked = try await filesAsked(server)
        while asked == expected, Date() < end {
            try await Task.sleep(nanoseconds: 200_000_000)
            asked = try await filesAsked(server)
        }
        XCTAssertEqual(asked, expected, "\(what): the files that were asked for", file: file, line: line)
    }

    /// The messages that were on screen since `mark`, by the ends of their ids.
    func picturesSeen(since mark: Int) throws -> Set<String> {
        let ids = try seen(since: mark).flatMap(\.messages).map(\.id)
        return Set(ids.map { String($0.dropFirst(Place.pictures.line("").count)) })
    }

    /// Those of them now.
    func wordsOnScreen() throws -> [String] {
        try frame.messages.map { String($0.id.dropFirst(Place.pictures.line("").count)) }
    }

    /// The message is wholly to be seen, as far as there is room for it.
    func bringPicture(_ word: String) async throws {
        let line = Place.pictures.line(word)
        for _ in 0..<30 {
            try await needRest()
            let now = try frame
            guard let free = now.free else { throw Stuck(what: "no list") }
            if now.showsWhole(line) { return }
            let numbers = try wordsOnScreen().compactMap(ScenePicture.words.firstIndex(of:))
            guard let number = ScenePicture.words.firstIndex(of: word) else { break }
            var distance: CGFloat
            if let shown = now.line(line) {
                distance = (free.lowerBound + free.upperBound - shown.top - shown.bottom) / 2
            } else {
                distance = (numbers.min().map { number < $0 } ?? true ? 1 : -1) * 400
            }
            let most = (free.upperBound - free.lowerBound) * 0.7
            distance = min(max(distance, -most), most)
            // Shorter ones are taps.
            if abs(distance) < 24 { distance = distance < 0 ? -24 : 24 }
            drag(by: distance, in: self.free, velocity: abs(distance) < 100 ? .slow : .default)
        }
        throw Stuck(what: "\(word) cannot be brought to where nothing covers it")
    }
}

extension Walk.Place {
    /// Of the scene `files`.
    static let pictures = Self(rid: "demo-pictures", name: "pictures")
}
