import Foundation

extension PlaceWalk {
    /// A GIF has no turn and no date.
    static func gif(_ data: Data, _ notes: PictureNotes, _ plan: inout Plan) -> Bool {
        var file = Cursor(data)
        let start = file.at
        guard file.has("GIF87a") || file.has("GIF89a"), file.skip(4), let flags = file.byte(), file.skip(2),
            file.skip(paletteSize(flags))
        else { return false }
        plan.keep(start..<file.at)
        var hasPixels = false
        while plan.step() {
            let begin = file.at
            switch file.byte() {
            case 0x21:
                guard let label = file.byte() else { return false }
                let body = file.at
                guard skipBlocks(&file, &plan) else { return false }
                switch label {
                // How long a frame stands and what is clear in it.
                case 0xF9 where file.at - body == 6 && data[body] == 4: plan.keep(begin..<file.at)
                case 0xFF: keepOwn(data, begin..<file.at, body, &plan)
                // Comments, a text over the picture that nobody shows, and what is not known.
                default: plan.leaveOut()
                }
            case 0x2C:
                guard plan.frame(), file.skip(8), let own = file.byte(), file.skip(paletteSize(own)), file.skip(1),
                    skipBlocks(&file, &plan)
                else { return false }
                hasPixels = true
                plan.keep(begin..<file.at)
            case 0x3B:
                guard hasPixels else { return false }
                plan.keep(begin..<file.at)
                plan.end(file)
                return true
            default: return false
            }
        }
        return false
    }

    /// The part of a program: how often the picture runs, or its colours. Its name fills the first block.
    private static func keepOwn(_ data: Data, _ whole: Range<Int>, _ body: Int, _ plan: inout Plan) {
        let words = data[body..<whole.upperBound]
        let isRun = ["NETSCAPE2.0", "ANIMEXTS1.0"].contains { words.starts(with: Data("\u{0B}\($0)\u{3}\u{1}".utf8)) }
        // The length, the name, a block of three bytes, the end.
        let run = 1 + 11 + 4 + 1
        if isRun ? words.count == run : words.starts(with: Data("\u{0B}ICCRGBG1012".utf8)) {
            plan.keep(whole)
            return
        }
        plan.leaveOut()
        // More blocks than the one that says how often.
        if isRun, words.count > run {
            plan.keep(whole.lowerBound..<body + run - 1)
            plan.add(Data([0]))
        }
    }

    private static func paletteSize(_ flags: Int) -> Int { flags & 0x80 == 0 ? 0 : 3 << (flags & 7 + 1) }

    private static func skipBlocks(_ file: inout Cursor, _ plan: inout Plan) -> Bool {
        while plan.step(), let length = file.byte(), file.skip(length) {
            if length == 0 { return true }
        }
        return false
    }
}
