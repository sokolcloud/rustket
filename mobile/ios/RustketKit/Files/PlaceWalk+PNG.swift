import Foundation

extension PlaceWalk {
    /// The pixels, their colours, their times and their measures, and how long each may be. No words: a title or a
    /// comment can name a place like every other text.
    private static let keptChunks: [String: ClosedRange<Int>] = [
        "IHDR": 13...13, "PLTE": 3...768, "IDAT": 0...Int.max, "IEND": 0...0, "tRNS": 1...256, "gAMA": 4...4,
        "cHRM": 32...32, "sRGB": 1...1, "iCCP": 1...Int.max, "cICP": 4...4, "mDCV": 24...24, "cLLI": 8...8,
        "sBIT": 1...4, "bKGD": 1...6, "pHYs": 9...9, "tIME": 7...7, "acTL": 8...8, "fcTL": 26...26,
        "fdAT": 4...Int.max,
    ]

    static func png(_ data: Data, _ notes: PictureNotes, _ plan: inout Plan) -> Bool {
        var file = Cursor(data)
        let start = file.at
        guard file.byte() == 0x89, file.has("PNG\r\n\u{1A}\n") else { return false }
        plan.keep(start..<file.at)
        var exif: Int?
        var told: Data?
        var hasPixels = false
        while plan.step() {
            let begin = file.at
            guard let length = file.big(4), let name = file.name(), let body = file.take(length), file.skip(4),
                (exif == nil) == (name == "IHDR")
            else { return false }
            let isKept = keptChunks[name]?.contains(length) ?? false
            if isKept {
                plan.keep(begin..<file.at)
            } else if name == "eXIf", told == nil, PictureNotes.isOwn(body) {
                told = body
            } else {
                plan.leaveOut()
            }
            switch name {
            case "IHDR":
                guard isKept else { return false }
                exif = plan.gap()
            case "IDAT": hasPixels = true
            case "fcTL": guard plan.frame() else { return false }
            case "IEND":
                guard isKept, hasPixels else { return false }
                plan.end(file)
                if let exif, let made = notes.exif {
                    plan.write(made, over: told)
                    plan.fill(exif, with: chunk("eXIf", made))
                }
                return true
            default: break
            }
        }
        return false
    }

    private static func chunk(_ name: String, _ body: Data) -> Data {
        let named = Data(name.utf8) + body
        var sum = UInt32.max
        for byte in named {
            sum ^= UInt32(byte)
            for _ in 0..<8 { sum = sum & 1 == 0 ? sum >> 1 : sum >> 1 ^ 0xEDB8_8320 }
        }
        var data = Data()
        data.append(big: body.count, count: 4)
        data += named
        data.append(big: Int(~sum), count: 4)
        return data
    }
}
