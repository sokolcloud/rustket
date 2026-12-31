import Foundation

/// Whether a film's file (MP4, MOV) says nothing of a place, by its boxes and never by its pictures and sounds.
/// For what this app's own export has written: what is not known here does not pass.
struct FilmWalk {
    /// The head of a film of hours has a few megabytes.
    static let mostHead = 64 << 20
    static let mostBoxes = 100_000
    /// Track, media, its information, its table.
    static let mostDepth = 4

    private var boxes = 0

    static func hasNoPlace(_ url: URL) throws -> Bool {
        let file = try FileHandle(forReadingFrom: url)
        defer { try? file.close() }
        let size = try file.seekToEnd()
        var walk = FilmWalk()
        var at: UInt64 = 0
        var hasHead = false
        while at < size {
            try file.seek(toOffset: at)
            var start = Cursor(try file.read(upToCount: 16) ?? Data())
            guard walk.step(), let box = Self.box(&start, left: Int(size - at)) else { return false }
            switch box.name {
            case "ftyp", "mdat", "wide": break
            case "free", "skip", "moov":
                guard box.length <= mostHead else { return false }
                try file.seek(toOffset: at + UInt64(box.head))
                let body = try file.read(upToCount: box.length) ?? Data()
                guard body.count == box.length else { return false }
                if box.name != "moov" {
                    guard body.allSatisfy({ $0 == 0 }) else { return false }
                } else {
                    hasHead = true
                    guard walk.isClean(body, depth: 0) else { return false }
                }
            default: return false
            }
            at += UInt64(box.head + box.length)
        }
        return hasHead
    }

    private mutating func step() -> Bool {
        boxes += 1
        return boxes <= Self.mostBoxes
    }

    /// A box behind the cursor: its name, and the lengths of its start and its body.
    private static func box(_ file: inout Cursor, left: Int) -> (name: String, head: Int, length: Int)? {
        guard let short = file.big(4), let name = file.take(4) else { return nil }
        var (head, whole) = (8, short)
        if short == 0 { whole = left }
        if short == 1 {
            guard let long = file.take(8), long.first == 0 else { return nil }
            (head, whole) = (16, long.reduce(0) { $0 << 8 | Int($1) })
        }
        guard whole >= head, whole <= left else { return nil }
        return (String(data: name, encoding: .isoLatin1) ?? "", head, whole - head)
    }

    /// How a film is cut into its samples: numbers, and many.
    private static let tables: Set<String> = [
        "stts", "stss", "stsz", "stz2", "stsc", "stco", "co64", "ctts", "cslg", "sdtp",
    ]
    /// Pictures, sound, texts, the time code. A track of anything else can hold places ("camm", "gpmd").
    private static let tracks: Set<String> = ["vide", "soun", "text", "sbtl", "subt", "clcp", "tmcd", "auxv"]

    /// The boxes of the head, down to those that hold no others.
    private mutating func isClean(_ body: Data, depth: Int) -> Bool {
        guard depth <= Self.mostDepth else { return false }
        var file = Cursor(body)
        while file.left > 0 {
            guard step(), let (name, inner) = Self.next(&file) else { return false }
            switch name {
            case "trak", "minf", "stbl": guard isClean(inner, depth: depth + 1) else { return false }
            case "mdia": guard isKnownTrack(inner), isClean(inner, depth: depth + 1) else { return false }
            case _ where Self.tables.contains(name): break
            default:
                let own = Data(name.utf8)
                guard !PlaceWords.stand(inHead: own), !PlaceWords.stand(inHead: inner) else { return false }
            }
        }
        return true
    }

    private static func next(_ file: inout Cursor) -> (name: String, body: Data)? {
        let left = file.left
        guard let box = box(&file, left: left), let body = file.take(box.length) else { return nil }
        return (box.name, body)
    }

    private mutating func isKnownTrack(_ media: Data) -> Bool {
        guard let handler = find("hdlr", in: media), handler.count >= 12 else { return false }
        let kind = String(decoding: handler.dropFirst(8).prefix(4), as: UTF8.self)
        if kind != "meta" { return Self.tracks.contains(kind) }
        guard let parts = find("minf", in: media), let table = find("stbl", in: parts),
            let entries = find("stsd", in: table)
        else { return false }
        var file = Cursor(entries)
        guard file.skip(8), file.left > 0 else { return false }
        while file.left > 0 {
            // Eight bytes of its own, then boxes.
            guard step(), let (name, entry) = Self.next(&file), name == "mebx",
                let keys = find("keys", in: entry.dropFirst(8)), hasOnlyKnownKeys(keys)
            else { return false }
        }
        return true
    }

    /// What a phone notes for each moment beside the place, such as a face or the light, has names of Apple's.
    private mutating func hasOnlyKnownKeys(_ keys: Data) -> Bool {
        var file = Cursor(keys)
        guard file.left > 0 else { return false }
        while file.left > 0 {
            guard step(), let (_, key) = Self.next(&file), let name = find("keyd", in: key),
                name.starts(with: Data("mdtacom.apple.quicktime.".utf8)), !PlaceWords.stand(inHead: name)
            else { return false }
        }
        return true
    }

    private mutating func find(_ name: String, in boxes: Data) -> Data? {
        var file = Cursor(boxes)
        while file.left > 0, step(), let box = Self.next(&file) {
            if box.name == name { return box.body }
        }
        return nil
    }
}
