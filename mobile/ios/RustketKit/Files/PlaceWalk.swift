import Foundation

/// A picture's file without what could say where it was taken: only the parts that are known here to be needed for
/// the picture stay, every other goes, also what stands behind its end. The turn and the date are written back.
/// Nothing is decoded, and nothing is copied before `write`, so the file may be mapped into memory.
struct PlaceWalk: Unprinted {
    enum Kind: CaseIterable, Sendable {
        case jpeg, png, gif, webP
    }

    enum Piece {
        case kept(Range<Int>)
        case made(Data)
    }

    let kind: Kind
    /// Whether anything is left out or the notes have to be written. An Exif as this walk writes it, with these notes
    /// or with none asked for, is neither.
    let isChanged: Bool
    let pieces: [Piece]
    private let file: Data

    /// More parts than any program writes cost their time each: a GIF of 1 GB has four million.
    static let mostSteps = 4_000_000
    /// More parts to leave out than any program writes cost their memory each.
    static let mostPieces = 10_000
    /// Of a picture that moves: a quarter of an hour of a film. The system goes through all of a GIF whatever it is
    /// asked: 0.04 s and 14 MB for these, 1.4 s and 360 MB for a million.
    static let mostFrames = 30_000

    /// Nil: no file of the four, broken, of a rare kind, or made to cost too much.
    init?(_ file: Data, notes: PictureNotes = PictureNotes()) {
        var hasTooManyFrames = false
        self.init(file, notes: notes, &hasTooManyFrames)
    }

    /// The last says of a file that is none for its frames alone: the system must not see it either.
    init?(_ file: Data, notes: PictureNotes = PictureNotes(), _ hasTooManyFrames: inout Bool) {
        let walks: [(Kind, (Data, PictureNotes, inout Plan) -> Bool)] = [
            (.jpeg, Self.jpeg), (.png, Self.png), (.gif, Self.gif), (.webP, Self.webP),
        ]
        for (kind, walk) in walks {
            var plan = Plan()
            guard walk(file, notes, &plan) else {
                if plan.frames > Self.mostFrames { hasTooManyFrames = true }
                continue
            }
            self.kind = kind
            self.file = file
            isChanged = plan.isChanged
            pieces = plan.isChanged ? plan.pieces : [.kept(file.startIndex..<file.endIndex)]
            return
        }
        return nil
    }

    func made() -> Data {
        var whole = Data()
        for piece in pieces { whole.append(bytes(piece)) }
        return whole
    }

    /// Into a file that is there already.
    func write(to handle: FileHandle) throws {
        let most = 1 << 20
        for piece in pieces {
            guard case .kept(let range) = piece else {
                try handle.write(contentsOf: bytes(piece))
                continue
            }
            for start in stride(from: range.lowerBound, to: range.upperBound, by: most) {
                try handle.write(contentsOf: file[start..<min(start + most, range.upperBound)])
            }
        }
    }

    private func bytes(_ piece: Piece) -> Data {
        switch piece {
        case .kept(let range): return file[range]
        case .made(let data): return data
        }
    }
}

/// What stays of a file, in its order.
struct Plan {
    private(set) var pieces: [PlaceWalk.Piece] = []
    private(set) var isChanged = false
    private(set) var frames = 0
    private var steps = 0

    /// False: the file has more parts than are looked at.
    mutating func step() -> Bool {
        steps += 1
        return steps <= PlaceWalk.mostSteps && pieces.count <= PlaceWalk.mostPieces
    }

    /// False: the picture has more frames than are looked at.
    mutating func frame() -> Bool {
        frames += 1
        return frames <= PlaceWalk.mostFrames
    }

    mutating func keep(_ range: Range<Int>) {
        if case .kept(let last) = pieces.last, last.upperBound == range.lowerBound {
            pieces[pieces.count - 1] = .kept(last.lowerBound..<range.upperBound)
        } else if !range.isEmpty {
            pieces.append(.kept(range))
        }
    }

    mutating func leaveOut() { isChanged = true }

    /// `told`: the notes that the file has already. None are asked for by who only reads it.
    mutating func write(_ notes: Data, over told: Data?) {
        if told != notes { leaveOut() }
    }

    mutating func add(_ data: Data) { pieces.append(.made(data)) }

    /// A place for what is known only at the end. Gives its number.
    mutating func gap() -> Int {
        add(Data())
        return pieces.count - 1
    }

    mutating func fill(_ gap: Int, with made: Data) { pieces[gap] = .made(made) }

    /// What stands behind the end of the picture is shown by nobody.
    mutating func end(_ file: Cursor) {
        if file.left > 0 { leaveOut() }
    }

    var size: Int {
        pieces.reduce(0) { sum, piece in
            switch piece {
            case .kept(let range): return sum + range.count
            case .made(let data): return sum + data.count
            }
        }
    }
}

/// What is told of a photo besides its pixels: how it is turned (1 to 8), and when it was taken, as Exif writes it.
struct PictureNotes: Equatable, Unprinted {
    let turn: Int
    let date: String?

    init(turn: Int = 1, date: String? = nil) {
        self.turn = (1...8).contains(turn) ? turn : 1
        self.date = date.flatMap { Self.isDate($0) ? $0 : nil }
    }

    /// Sides as they are shown, after the turn.
    func shown(_ width: Int, _ height: Int) -> (width: Int, height: Int) {
        turn > 4 ? (height, width) : (width, height)
    }

    private static func isDate(_ text: String) -> Bool { has(text.utf8, form: "0000:00:00 00:00:00") }

    /// Whether these are the letters of `form`, with any digit where it has a zero.
    static func has(_ text: some Collection<UInt8>, form: String) -> Bool {
        let digits = UInt8(ascii: "0")...UInt8(ascii: "9")
        return text.count == form.utf8.count
            && zip(text, form.utf8).allSatisfy { $1 == digits.lowerBound ? digits.contains($0) : $0 == $1 }
    }

    /// An Exif that says nothing else. Nil: there is nothing to say.
    var exif: Data? {
        guard turn != 1 || date != nil else { return nil }
        var data = Data("MM\0*".utf8)
        data.append(big: 8, count: 4)
        data.append(big: date == nil ? 1 : 2, count: 2)
        data += Self.entry(0x0112, type: 3, count: 1, value: turn << 16)
        guard let date else { return data + Data(count: 4) }
        // The directory of the date stands behind this one, and the date behind that.
        let second = data.count + 12 + 4
        data += Self.entry(0x8769, type: 4, count: 1, value: second)
        data.append(big: 0, count: 4)
        data.append(big: 1, count: 2)
        data += Self.entry(0x9003, type: 2, count: date.utf8.count + 1, value: second + 2 + 12 + 4)
        data.append(big: 0, count: 4)
        return data + Data(date.utf8) + [0]
    }

    private static func entry(_ tag: Int, type: Int, count: Int, value: Int) -> Data {
        var data = Data()
        data.append(big: tag, count: 2)
        data.append(big: type, count: 2)
        data.append(big: count, count: 4)
        data.append(big: value, count: 4)
        return data
    }

    /// Whether these bytes are an Exif as `exif` makes it.
    static func isOwn(_ data: Data) -> Bool {
        guard data.count == 26 || data.count == 76 else { return false }
        let date = data.count == 76 ? String(decoding: data.suffix(20).dropLast(), as: UTF8.self) : nil
        return PictureNotes(turn: Int(data[data.startIndex + 19]), date: date).exif == data
    }
}

extension Data {
    mutating func append(big value: Int, count: Int) {
        for byte in (0..<count).reversed() { append(UInt8(truncatingIfNeeded: value >> (8 * byte))) }
    }
}
