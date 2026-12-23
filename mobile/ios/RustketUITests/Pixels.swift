import UIKit
import XCTest

/// The colours of a picture, by the points of the screen.
struct Pixels {
    typealias Colour = [UInt8]

    private let bytes: [UInt8]
    private let width: Int
    private let height: Int
    private let scale: CGFloat

    /// `width`: of the screen, in points.
    init(png: Data, width points: CGFloat) throws {
        let image = try XCTUnwrap(UIImage(data: png)?.cgImage)
        (width, height) = (image.width, image.height)
        scale = CGFloat(image.width) / points
        var bytes = [UInt8](repeating: 0, count: image.width * image.height * 4)
        try bytes.withUnsafeMutableBytes { buffer in
            let context = try XCTUnwrap(
                CGContext(
                    data: buffer.baseAddress, width: image.width, height: image.height, bitsPerComponent: 8,
                    bytesPerRow: image.width * 4, space: CGColorSpaceCreateDeviceRGB(),
                    bitmapInfo: CGImageAlphaInfo.premultipliedLast.rawValue))
            context.draw(image, in: CGRect(x: 0, y: 0, width: image.width, height: image.height))
        }
        self.bytes = bytes
    }

    func at(_ point: CGPoint) -> Colour { pixel(Int(point.x * scale), Int(point.y * scale)) }

    /// How much of `rect`, from 0 to 1, has clearly another colour.
    func part(of rect: CGRect, unlike colour: Colour) -> Double {
        var (all, other) = (0, 0)
        for y in Int(rect.minY * scale)..<Int(rect.maxY * scale) {
            for x in Int(rect.minX * scale)..<Int(rect.maxX * scale) {
                all += 1
                if zip(pixel(x, y), colour).contains(where: { abs(Int($0) - Int($1)) > 40 }) { other += 1 }
            }
        }
        return all == 0 ? 0 : Double(other) / Double(all)
    }

    /// Between the lightest and the most frequent colour of `rect`, as WCAG counts it: from 1 to 21.
    func contrast(in rect: CGRect) -> Double {
        var counts: [Colour: Int] = [:]
        for y in Int(rect.minY * scale)..<Int(rect.maxY * scale) {
            for x in Int(rect.minX * scale)..<Int(rect.maxX * scale) { counts[pixel(x, y), default: 0] += 1 }
        }
        let lightest = counts.keys.map(Self.luminance).max() ?? 0
        let ground = counts.max { $0.value < $1.value }.map { Self.luminance($0.key) } ?? 0
        return (lightest + 0.05) / (ground + 0.05)
    }

    private static func luminance(_ colour: Colour) -> Double {
        zip(colour, [0.2126, 0.7152, 0.0722]).reduce(0) { sum, part in
            let value = Double(part.0) / 255
            return sum + part.1 * (value <= 0.04045 ? value / 12.92 : pow((value + 0.055) / 1.055, 2.4))
        }
    }

    private func pixel(_ x: Int, _ y: Int) -> Colour {
        let start = (min(max(y, 0), height - 1) * width + min(max(x, 0), width - 1)) * 4
        return Array(bytes[start..<start + 3])
    }
}
