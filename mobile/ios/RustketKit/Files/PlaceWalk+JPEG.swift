import Foundation

extension PlaceWalk {
    /// Up to the end mark of the first picture. What follows it (the small pictures and the light of a phone's photo,
    /// a film) has notes of its own. A frame without a loss or with arithmetic codes is none that others show.
    static func jpeg(_ data: Data, _ notes: PictureNotes, _ plan: inout Plan) -> Bool {
        var file = Cursor(data)
        let start = file.at
        guard file.big(2) == 0xFFD8 else { return false }
        plan.keep(start..<file.at)
        var exif = plan.gap()
        var hasJFIF = false
        // Our own Exif, if the file has it already.
        var told: Data?
        var height: Int?
        var scans = 0
        while plan.step() {
            let gap = file.at
            _ = file.skip(nextMark(data, gap) - gap)
            guard file.skip(1), var mark = file.byte() else { return false }
            while mark == 0xFF {
                guard let next = file.byte() else { return false }
                mark = next
            }
            let begin = file.at - 2
            // Bytes that belong to nothing, or fill up.
            if begin > gap { plan.leaveOut() }
            if mark == 0xD9 {
                guard scans > 0, height != 0 else { return false }
                plan.keep(begin..<file.at)
                plan.end(file)
                if let made = notes.exif {
                    plan.write(made, over: told)
                    plan.fill(exif, with: segment(0xE1, Data("Exif\0\0".utf8) + made))
                }
                return true
            }
            guard let length = file.big(2), let body = file.take(length - 2) else { return false }
            switch mark {
            case 0xC0...0xC2:
                guard height == nil, let own = frameHeight(body) else { return false }
                height = own
            case 0xC4: guard hasOnlyCodes(body) else { return false }
            case 0xDB: guard hasOnlyTables(body) else { return false }
            case 0xDD: guard body.count == 2 else { return false }
            case 0xDC:
                // The height of a picture whose frame did not know it.
                guard scans == 1, height == 0, let late = bigNumber(body, count: 2) else { return false }
                height = late
            case 0xDA:
                guard height != nil, isScan(body) else { return false }
                scans += 1
                skipPixels(data, &file)
            case 0xE0:
                guard !hasJFIF, body.count >= 14, body.starts(with: Data("JFIF\0".utf8)) else {
                    plan.leaveOut()
                    continue
                }
                hasJFIF = true
                if body.count == 14, body.suffix(2) == Data(count: 2) {
                    plan.keep(begin..<file.at)
                } else {
                    // Without its small picture.
                    plan.leaveOut()
                    plan.add(segment(0xE0, body.prefix(12) + Data(count: 2)))
                }
                // It is the first of all, then the Exif.
                if scans == 0, height == nil { exif = plan.gap() }
                continue
            case 0xE1:
                let name = Data("Exif\0\0".utf8)
                if told == nil, body.starts(with: name), PictureNotes.isOwn(body.dropFirst(name.count)) {
                    told = body.dropFirst(name.count)
                } else {
                    plan.leaveOut()
                }
                continue
            case 0xE2 where body.starts(with: Data("ICC_PROFILE\0".utf8)): break
            case 0xEE where body.count >= 12 && body.starts(with: Data("Adobe".utf8)):
                // How the colours are written. More than this says something else.
                if body.count > 12 {
                    plan.leaveOut()
                    plan.add(segment(0xEE, body.prefix(12)))
                    continue
                }
            case 0xE2...0xEF, 0xFE:
                plan.leaveOut()
                continue
            default: return false
            }
            plan.keep(begin..<file.at)
        }
        return false
    }

    private static func segment(_ mark: UInt8, _ body: Data) -> Data {
        var data = Data([0xFF, mark])
        data.append(big: body.count + 2, count: 2)
        return data + body
    }

    /// Where the next 0xFF stands, or the end. Pixels are many: byte by byte would take its time.
    private static func nextMark(_ data: Data, _ from: Int) -> Int {
        data[from...].withUnsafeBytes { bytes in
            guard let first = bytes.baseAddress, let found = memchr(first, 0xFF, bytes.count) else {
                return data.endIndex
            }
            return from + (UnsafeRawPointer(found) - first)
        }
    }

    /// Up to the next mark that is not a part of the pixels.
    private static func skipPixels(_ data: Data, _ file: inout Cursor) {
        while true {
            _ = file.skip(nextMark(data, file.at) - file.at)
            var next = file
            guard next.skip(1), let mark = next.byte(), mark == 0 || (0xD0...0xD7).contains(mark) else { return }
            file = next
        }
    }

    private static func bigNumber(_ body: Data, count: Int) -> Int? {
        var file = Cursor(body)
        return body.count == count ? file.big(count) : nil
    }

    // Each fills its segment to the end, or there would be room for something else.

    private static func frameHeight(_ body: Data) -> Int? {
        var file = Cursor(body)
        guard file.skip(1), let height = file.big(2), file.skip(2), let parts = file.byte(), file.left == 3 * parts
        else { return nil }
        return height
    }

    private static func isScan(_ body: Data) -> Bool {
        var file = Cursor(body)
        guard let parts = file.byte() else { return false }
        return file.left == 2 * parts + 3
    }

    private static func hasOnlyTables(_ body: Data) -> Bool {
        var file = Cursor(body)
        while let kind = file.byte() {
            guard file.skip(kind < 0x10 ? 64 : 128) else { return false }
        }
        return true
    }

    private static func hasOnlyCodes(_ body: Data) -> Bool {
        var file = Cursor(body)
        while file.skip(1) {
            guard let counts = file.take(16), file.skip(counts.reduce(0) { $0 + Int($1) }) else { return false }
        }
        return true
    }
}
