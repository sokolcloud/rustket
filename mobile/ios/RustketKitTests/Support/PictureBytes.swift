import Foundation

/// Files as short as they can be, with all that says how many pictures are in them.
enum PictureBytes {
    static let png = Data([0x89]) + Data("PNG\r\n\u{1A}\n".utf8)

    static func big(_ value: Int, _ count: Int = 4) -> Data {
        Data((0..<count).reversed().map { UInt8(truncatingIfNeeded: value >> (8 * $0)) })
    }

    static func little(_ value: Int, _ count: Int = 4) -> Data {
        Data((0..<count).map { UInt8(truncatingIfNeeded: value >> (8 * $0)) })
    }

    static func times(_ data: Data, _ count: Int) -> Data {
        var all = Data(capacity: data.count * count)
        for _ in 0..<count { all.append(data) }
        return all
    }

    // PNG

    static func chunk(_ name: String, _ body: Data) -> Data {
        big(body.count) + Data(name.utf8) + body + Data(count: 4)
    }

    /// `frames`: nil for one that says nothing of moving; `claimed`: what it says instead of their number.
    static func png(
        frames: Int?, claimed: Int? = nil, text: Int = 0, canvas: (Int, Int) = (4, 4), frame: [Int] = [0, 0, 1, 1],
        time: (Int, Int) = (1, 10), runs: Int = 0, startsBehindTheFirst: Bool = false
    ) -> Data {
        var file =
            png + chunk("IHDR", big(canvas.0) + big(canvas.1) + Data([8, 6, 0, 0, 0]))
            + chunk("tEXt", Data(count: text))
        guard let frames else { return file + chunk("IDAT", Data(count: 9)) + chunk("IEND", Data()) }
        file += chunk("acTL", big(claimed ?? frames) + big(runs))
        if startsBehindTheFirst { file += chunk("IDAT", Data(count: 9)) }
        var number = 0
        func next() -> Data {
            defer { number += 1 }
            return big(number)
        }
        for index in 0..<frames {
            let place = big(frame[2]) + big(frame[3]) + big(frame[0]) + big(frame[1])
            file += chunk("fcTL", next() + place + big(time.0, 2) + big(time.1, 2) + Data(count: 2))
            let isFirst = index == 0 && !startsBehindTheFirst
            file += isFirst ? chunk("IDAT", Data(count: 9)) : chunk("fdAT", next() + Data(count: 9))
        }
        return file + chunk("IEND", Data())
    }

    // GIF

    /// `time`: in hundredths of a second; `again`: nil for one that says nothing of it.
    static func gif(
        frames: Int, canvas: (Int, Int) = (1, 1), frame: [Int] = [0, 0, 1, 1], time: Int = 10, again: Int? = 0
    ) -> Data {
        var one = Data([0x21, 0xF9, 4, 0]) + little(time, 2) + Data([0, 0, 0x2C])
        for side in frame { one += little(side, 2) }
        one += Data([0x80, 0, 0, 0, 0, 0, 0, 2, 3, 1, 2, 3, 0])
        var file = Data("GIF89a".utf8) + little(canvas.0, 2) + little(canvas.1, 2)
        file += Data([0x81, 0, 0]) + Data(count: 12)
        if let again {
            file += Data([0x21, 0xFF, 11]) + Data("NETSCAPE2.0".utf8)
            file += Data([3, 1]) + little(again, 2) + Data([0])
        }
        return file + times(one, frames) + Data([0x3B])
    }

    // WebP

    static func part(_ name: String, _ body: Data) -> Data {
        Data(name.utf8) + little(body.count) + body + Data(count: body.count & 1)
    }

    /// `own`: the sides that the picture within a frame has, if not those of its frame; `alpha`: how that of a picture
    /// with loss is stored, which has none without; `isExact`: without loss; `tail`: behind the frames.
    static func webP(
        frames: Int, flags: UInt8 = 2, canvas: (Int, Int) = (4, 4), frame: [Int] = [0, 0, 1, 1],
        own: (Int, Int)? = nil, isExact: Bool = true, alpha: UInt8? = nil, time: Int = 100, runs: Int = 0,
        tail: Data = Data()
    ) -> Data {
        let own = own ?? (frame[2], frame[3])
        let exact = part("VP8L", Data([0x2F]) + little((own.0 - 1) | (own.1 - 1) << 14))
        let lossy = part("VP8 ", Data([0, 0, 0, 0x9D, 0x01, 0x2A]) + little(own.0, 2) + little(own.1, 2))
        let pixels = isExact ? exact : (alpha.map { part("ALPH", Data([$0])) } ?? Data()) + lossy
        var one = Data()
        for number in [frame[0] / 2, frame[1] / 2, frame[2] - 1, frame[3] - 1, time] { one += little(number, 3) }
        one += Data([0]) + pixels
        let head = Data([flags, 0, 0, 0]) + little(canvas.0 - 1, 3) + little(canvas.1 - 1, 3)
        var parts = part("VP8X", head) + part("ANIM", Data(count: 4) + little(runs, 2))
        parts += times(part("ANMF", one), frames) + tail
        return Data("RIFF".utf8) + little(4 + parts.count) + Data("WEBP".utf8) + parts
    }
}

/// The start of a file of each type that is opened by it.
enum LoadedBytes {
    static func of(_ type: String?) -> Data {
        switch type {
        case "application/pdf": Data("%PDF-1.7\n".utf8)
        case "text/plain": Data("words".utf8)
        default: PictureBytes.png(frames: nil)
        }
    }
}
