import Foundation

extension PlaceWalk {
    private static let hasExif: UInt8 = 0x08
    private static let hasXMP: UInt8 = 0x04

    static func webP(_ data: Data, _ notes: PictureNotes) -> Plan? {
        var whole = Cursor(data)
        guard whole.has("RIFF"), let length = whole.little(4), length >= 4, let body = whole.take(length) else {
            return nil
        }
        var file = Cursor(body)
        guard file.has("WEBP") else { return nil }
        var plan = Plan()
        // The length of all is known at the end.
        let front = plan.gap()
        var head: (gap: Int, bytes: Data)?
        var hasPixels = false
        var isTold = false
        while file.left > 0 {
            let begin = file.at
            guard plan.step(), let name = file.name(), let length = file.little(4), let body = file.take(length) else {
                return nil
            }
            // Some programs leave out the last byte that fills up.
            if length % 2 == 1, file.left > 0 { _ = file.skip(1) }
            switch name {
            case "VP8X":
                guard head == nil, plan.pieces.count == 1, length == 10 else { return nil }
                head = (plan.gap(), Data("VP8X".utf8) + little(length) + body)
            case "ANMF":
                guard hasOnlyPixels(body, &plan) else { return nil }
                hasPixels = true
                plan.keep(begin..<file.at)
            case "VP8 ", "VP8L":
                hasPixels = true
                plan.keep(begin..<file.at)
            case "ALPH", "ICCP": plan.keep(begin..<file.at)
            case "ANIM" where length == 6: plan.keep(begin..<file.at)
            case "EXIF" where !isTold && PictureNotes.isOwn(body): isTold = true
            default: plan.leaveOut()
            }
        }
        guard hasPixels else { return nil }
        plan.end(whole)
        if var head {
            // Behind the name and the length of the chunk.
            let flags = head.bytes.startIndex + 8
            if head.bytes[flags] & (hasExif | hasXMP) != (isTold ? hasExif : 0) { plan.leaveOut() }
            head.bytes[flags] &= ~(hasExif | hasXMP)
            if let made = notes.exif {
                head.bytes[flags] |= hasExif
                if plan.size % 2 == 1 { plan.add(Data([0])) }
                plan.add(Data("EXIF".utf8) + little(made.count) + made)
            }
            plan.fill(head.gap, with: head.bytes)
        }
        plan.fill(front, with: Data("RIFF".utf8) + little(plan.size + 4) + Data("WEBP".utf8))
        return plan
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
