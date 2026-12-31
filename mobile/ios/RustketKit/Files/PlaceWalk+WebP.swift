import Foundation

extension PlaceWalk {
    private static let hasExif: UInt8 = 0x08
    private static let hasXMP: UInt8 = 0x04

    static func webP(_ data: Data, _ notes: PictureNotes, _ plan: inout Plan) -> Bool {
        var whole = Cursor(data)
        guard whole.has("RIFF"), let length = whole.little(4), length >= 4, let body = whole.take(length) else {
            return false
        }
        var file = Cursor(body)
        guard file.has("WEBP") else { return false }
        // The length of all is known at the end.
        let front = plan.gap()
        var head: (gap: Int, bytes: Data)?
        var hasPixels = false
        var told: Data?
        while file.left > 0 {
            let begin = file.at
            guard plan.step(), let name = file.name(), let length = file.little(4), let body = file.take(length) else {
                return false
            }
            // Some programs leave out the last byte that fills up.
            if length % 2 == 1, file.left > 0 { _ = file.skip(1) }
            switch name {
            case "VP8X":
                guard head == nil, plan.pieces.count == 1, length == 10 else { return false }
                head = (plan.gap(), Data("VP8X".utf8) + little(length) + body)
            case "ANMF":
                guard plan.frame(), hasOnlyPixels(body, &plan) else { return false }
                hasPixels = true
                plan.keep(begin..<file.at)
            case "VP8 ", "VP8L":
                hasPixels = true
                plan.keep(begin..<file.at)
            case "ALPH", "ICCP": plan.keep(begin..<file.at)
            case "ANIM" where length == 6: plan.keep(begin..<file.at)
            case "EXIF" where told == nil && PictureNotes.isOwn(body): told = body
            default: plan.leaveOut()
            }
        }
        guard hasPixels else { return false }
        plan.end(whole)
        if var head {
            // Behind the name and the length of the chunk.
            let flags = head.bytes.startIndex + 8
            if head.bytes[flags] & (hasExif | hasXMP) != (told != nil ? hasExif : 0) { plan.leaveOut() }
            head.bytes[flags] &= ~(hasExif | hasXMP)
            if let made = notes.exif {
                plan.write(made, over: told)
                head.bytes[flags] |= hasExif
                if plan.size % 2 == 1 { plan.add(Data([0])) }
                plan.add(Data("EXIF".utf8) + little(made.count) + made)
            }
            plan.fill(head.gap, with: head.bytes)
        }
        plan.fill(front, with: Data("RIFF".utf8) + little(plan.size + 4) + Data("WEBP".utf8))
        return true
    }

    /// One frame of a picture that moves: 16 bytes of its own, then chunks.
    private static func hasOnlyPixels(_ frame: Data, _ plan: inout Plan) -> Bool {
        var file = Cursor(frame)
        guard file.skip(16) else { return false }
        while file.left > 0 {
            guard plan.step(), let name = file.name(), ["VP8 ", "VP8L", "ALPH"].contains(name),
                let length = file.little(4), file.skip(length)
            else { return false }
            if length % 2 == 1, file.left > 0 { _ = file.skip(1) }
        }
        return true
    }

    private static func little(_ value: Int) -> Data {
        Data([0, 8, 16, 24].map { UInt8(truncatingIfNeeded: value >> $0) })
    }
}
