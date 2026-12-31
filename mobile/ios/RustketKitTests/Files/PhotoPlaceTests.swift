#if canImport(ImageIO) && canImport(AVFoundation)
    import CoreGraphics
    import Foundation
    import ImageIO
    import XCTest

    @testable import RustketKit

    private typealias P = PictureParts

    final class PhotoPlaceTests: PhotoPlaceTestCase {
        /// A picture of the system with these parts behind its start, and without its own Exif.
        private func jpeg(_ parts: Data..., image: CGImage? = nil, options: [CFString: Any] = [:]) throws -> Data {
            let whole = try encoded(try image ?? self.image(), "public.jpeg", options)
            let bare = try XCTUnwrap(PlaceWalk(whole)).made()
            return P.join(P.start, P.join(parts), bare.dropFirst(2))
        }

        func testAJPEGLosesItsPlaceAndNothingElse() async throws {
            let guid = String(repeating: "A", count: 32)
            let far = Data(P.placedXMP(more: " exif:UserComment=\"\(String(repeating: "x", count: 900))\"").utf8)
            func extended(_ from: Int, _ part: Data) -> Data {
                let name = Data("http://ns.adobe.com/xmp/extension/\0\(guid)".utf8)
                return P.segment(0xE1, P.join(name, P.big(far.count, 4), P.big(from, 4), part))
            }
            let note = " xmlns:xmpNote=\"http://ns.adobe.com/xmp/note/\" xmpNote:HasExtendedXMP=\"\(guid)\""
            let near = P.xmp(P.placedXMP(more: note).replacingOccurrences(of: "Lisbon", with: ""))
            let city = Data([0x1C, 2, 0x5A, 0, 6]) + Data("Lisbon".utf8)
            let words = P.join(Data("Photoshop 3.0\08BIM\u{4}\u{4}\0\0".utf8), P.big(city.count, 4), city, Data([0]))
            let files: [(String, Data)] = [
                ("Exif", try jpeg(P.exif(P.placedExif(turn: 6)))), ("XMP", try jpeg(P.xmp(P.placedXMP(turn: 6)))),
                ("both", try jpeg(P.exif(P.placedExif(turn: 6)), P.xmp(P.placedXMP(turn: 6)))),
                ("extended XMP", try jpeg(near, extended(0, far.prefix(500)), extended(500, far.dropFirst(500)))),
                ("IPTC", try jpeg(P.segment(0xED, words))),
                ("a comment", try jpeg(P.segment(0xFE, Data("+38.7200-009.1400/".utf8)))),
                ("a second picture", try jpeg() + jpeg(P.exif(P.placedExif()))),
                ("a part of no name", try jpeg(P.segment(0xE7, P.here))),
            ]
            for (what, file) in files {
                XCTAssertNotEqual(P.left(in: file), [], what)
                let (made, new) = try await clean(file, what)
                XCTAssertEqual([made.type, made.fileExtension], ["image/jpeg", "jpg"], what)
                try checkSamePicture(file, new, what)
            }
        }

        func testEveryTurnStays() async throws {
            let bare = try encoded(image(), "public.png")
            for turn in 1...8 {
                let exif = P.placedExif(turn: turn)
                let head = 8 + 25
                let png = P.join(bare.prefix(head), P.chunk("eXIf", exif), bare.dropFirst(head))
                for file in [try jpeg(P.exif(exif)), png] {
                    let (made, new) = try await clean(file, "turn \(turn)")
                    XCTAssertEqual([made.width, made.height], turn > 4 ? [40, 64] : [64, 40])
                    XCTAssertEqual(try properties(new)[kCGImagePropertyOrientation] as? Int ?? 1, turn)
                    try checkSamePicture(file, new, "turn \(turn)")
                }
            }
        }

        func testTheDateStays() async throws {
            let date = "2026:12:30 12:00:00"
            let file = try encoded(
                image(), "public.jpeg",
                [
                    kCGImagePropertyExifDictionary: [kCGImagePropertyExifDateTimeOriginal: date],
                    kCGImagePropertyGPSDictionary: [
                        kCGImagePropertyGPSLatitude: 38.72, kCGImagePropertyGPSLatitudeRef: "N",
                    ],
                ])
            XCTAssertNotNil(try properties(file)[kCGImagePropertyGPSDictionary])
            let new = try await clean(file).data
            XCTAssertNil(try properties(new)[kCGImagePropertyGPSDictionary])
            let exif = try properties(new)[kCGImagePropertyExifDictionary] as? [CFString: Any]
            XCTAssertEqual(exif?[kCGImagePropertyExifDateTimeOriginal] as? String, date)
        }

        func testEveryKindOfJPEGStaysAsItIs() async throws {
            let place = P.exif(P.placedExif(turn: 6))
            let grey = try image(space: CGColorSpaceCreateDeviceGray(), alpha: .none)
            let print = try image(space: CGColorSpaceCreateDeviceCMYK(), alpha: .none)
            let gradual = try jpeg(
                place, options: [kCGImagePropertyJFIFDictionary: [kCGImagePropertyJFIFIsProgressive: true]])
            XCTAssertNotNil(gradual.range(of: Data([0xFF, 0xC2])))
            let printed = try jpeg(place, image: print)
            XCTAssertNotNil(printed.range(of: Data("Adobe".utf8)))
            let files: [(String, Data)] = [
                ("in several scans", gradual), ("grey", try jpeg(place, image: grey)), ("CMYK", printed),
                ("marks to start again", P.jpeg(P.jfif, place)), ("a profile in parts", try withProfileInParts(place)),
            ]
            for (what, file) in files {
                let (made, new) = try await clean(file, what)
                XCTAssertEqual(made.type, "image/jpeg", what)
                try checkSamePicture(file, new, what)
            }
        }

        private func withProfileInParts(_ place: Data) throws -> Data {
            let file = try jpeg(place)
            let name = Data("ICC_PROFILE\0".utf8)
            let at = try XCTUnwrap(file.range(of: name))
            let start = at.lowerBound - 4
            let length = Int(file[start + 2]) << 8 | Int(file[start + 3])
            let profile = file[at.upperBound + 2..<start + 2 + length]
            let half = profile.count / 2
            return P.join(
                file[..<start], P.segment(0xE2, P.join(name, Data([1, 2]), profile.prefix(half))),
                P.segment(0xE2, P.join(name, Data([2, 2]), profile.dropFirst(half))), file[(start + 2 + length)...])
        }

        func testAFileThatIsCutNeverGoesOutWithItsPlace() async throws {
            let file = P.jpeg(P.jfif, P.exif(P.placedExif(turn: 6)), P.xmp(P.placedXMP()))
            for length in 0..<file.count {
                let from = try write(file.prefix(length))
                guard let made = try? await PhotoPlace.clean(from, into: out) else {
                    XCTAssertEqual(try self.made(), [])
                    continue
                }
                XCTAssertEqual(P.left(in: try Data(contentsOf: made.url)), [], "\(length) bytes")
                try FileManager.default.removeItem(at: made.url)
            }
        }

        func testAPNGAndAGIFLoseTheirPlaceAndMove() async throws {
            let frames = 3
            for (type, mime) in [("public.png", "image/png"), ("com.compuserve.gif", "image/gif")] {
                let data = NSMutableData()
                let to = try XCTUnwrap(CGImageDestinationCreateWithData(data, type as CFString, frames, nil))
                let time = [kCGImagePropertyPNGDictionary: [kCGImagePropertyAPNGDelayTime: 0.1]] as CFDictionary
                for number in 0..<frames {
                    let space = number == 1 ? CGColorSpaceCreateDeviceRGB() : CGColorSpace(name: CGColorSpace.displayP3)
                    CGImageDestinationAddImage(to, try image(space: space), time)
                }
                XCTAssertTrue(CGImageDestinationFinalize(to))
                let bare = data as Data
                let file: Data
                if type == "public.png" {
                    let text = Data("XML:com.adobe.xmp\0\0\0\0\0\(P.placedXMP())".utf8)
                    // Behind the pixels: there the system does not see it.
                    file = P.join(
                        bare.dropLast(12), P.chunk("eXIf", P.placedExif()), P.chunk("iTXt", text), bare.suffix(12))
                } else {
                    file = P.join(bare.dropLast(), Data([0x21, 0xFE, 4]), P.here, Data([0]), P.gifEnd)
                }
                let (made, new) = try await clean(file, mime)
                XCTAssertEqual(made.type, mime)
                try checkSamePicture(file, new, mime)
                let source = try XCTUnwrap(CGImageSourceCreateWithData(new as CFData, nil))
                XCTAssertEqual(CGImageSourceGetCount(source), frames, mime)
            }
        }

        func testAWebPLosesItsPlace() async throws {
            // Two dots of one colour without a loss: five codes of one sign each.
            let dots = Data([0x2F, 1, 0, 0, 0, 0x88, 0x88, 0x88, 0x88, 0x08, 0])
            guard (try? decoded(P.webP(P.part("VP8L", dots)))) != nil else { return XCTFail("no picture") }
            let head = P.part("VP8X", Data([0x0C, 0, 0, 0, 1, 0, 0, 0, 0, 0]))
            let file = P.webP(
                head, P.part("VP8L", dots), P.part("EXIF", P.placedExif(turn: 6)),
                P.part("XMP ", Data(P.placedXMP().utf8)))
            let (made, new) = try await clean(file)
            XCTAssertEqual(made.type, "image/webp")
            XCTAssertEqual([made.width, made.height], [1, 2])
            try checkSamePicture(file, new)
        }

        func testAHEICLosesItsPlace() async throws {
            for turn in [1, 6] {
                let file = try encoded(
                    image(256, 160), "public.heic",
                    [
                        kCGImagePropertyOrientation: turn,
                        kCGImagePropertyGPSDictionary: [
                            kCGImagePropertyGPSLatitude: 38.72, kCGImagePropertyGPSLatitudeRef: "N",
                        ],
                        kCGImagePropertyIPTCDictionary: [kCGImagePropertyIPTCCity: "Lisbon"],
                        kCGImagePropertyExifDictionary: [
                            kCGImagePropertyExifUserComment: "HERE",
                            kCGImagePropertyExifDateTimeOriginal: "2026:12:30 12:00:00",
                        ],
                    ])
                XCTAssertTrue(PlaceWords.stand(in: file))
                XCTAssertNotEqual(P.left(in: file), [])
                let (made, new) = try await clean(file, "turn \(turn)")
                XCTAssertEqual(made.type, "image/heic")
                XCTAssertEqual([made.width, made.height], turn == 1 ? [256, 160] : [160, 256])
                XCTAssertFalse(PlaceWords.stand(in: new))
                try checkSamePicture(file, new, "turn \(turn)")
                let exif = try properties(new)[kCGImagePropertyExifDictionary] as? [CFString: Any]
                XCTAssertNotNil(exif?[kCGImagePropertyExifDateTimeOriginal])
            }
        }

        func testAFinishedFileIsReadAgain() throws {
            let clean = try jpeg()
            let old = try XCTUnwrap(SystemPicture(clean))
            let notes = PictureNotes()
            XCTAssertTrue(PhotoPlace.passes(clean, as: .jpeg, like: old, notes: notes))
            // The system says nothing of this one.
            let comment = try jpeg(P.segment(0xFE, P.here))
            XCTAssertFalse(try XCTUnwrap(SystemPicture(comment)).namesPlace(isMoving: false))
            let other = try jpeg(image: image(40, 64))
            for file in [comment, other, clean.dropLast(2), Data()] {
                XCTAssertFalse(PhotoPlace.passes(file, as: .jpeg, like: old, notes: notes))
            }
            XCTAssertFalse(PhotoPlace.passes(clean, as: .jpeg, like: old, notes: PictureNotes(turn: 3)))
            XCTAssertFalse(PhotoPlace.passes(clean, as: .png, like: old, notes: notes))
            XCTAssertFalse(PhotoPlace.passes(clean, as: nil, like: old, notes: notes))

            let heic = try encoded(image(256, 160), "public.heic")
            let still = try XCTUnwrap(SystemPicture(heic))
            XCTAssertTrue(PhotoPlace.passes(heic, as: nil, like: still, notes: notes))
            let words = P.join(heic, P.big(20, 4), Data("freeexif:GPS\0\0\0\0".utf8))
            XCTAssertNotNil(SystemPicture(words))
            XCTAssertFalse(PhotoPlace.passes(words, as: nil, like: still, notes: notes))
        }

        func testTheSystemIsAskedForAPlace() throws {
            for file in [try jpeg(P.exif(P.placedExif())), try jpeg(P.xmp(P.placedXMP()))] {
                XCTAssertTrue(try XCTUnwrap(SystemPicture(file)).namesPlace(isMoving: false))
            }
            XCTAssertFalse(try XCTUnwrap(SystemPicture(jpeg())).namesPlace(isMoving: false))
        }

        func testWhatNoWalkKnowsIsMadeAnewUpright() async throws {
            let place = P.exif(P.placedExif(turn: 6))
            // A part that no walk knows, before the end: the system reads the picture.
            let odd = P.join(try jpeg(place).dropLast(2), Data([0xFF, 0xF0]), P.big(6, 2), P.here, P.end)
            XCTAssertNil(PlaceWalk(odd))
            let tiff = try encoded(
                image(), "public.tiff",
                [
                    kCGImagePropertyOrientation: 6,
                    kCGImagePropertyGPSDictionary: [
                        kCGImagePropertyGPSLatitude: 38.72, kCGImagePropertyGPSLatitudeRef: "N",
                    ],
                ])
            for (what, file) in [("JPEG", odd), ("TIFF", tiff)] {
                let (made, new) = try await clean(file, what)
                XCTAssertEqual(made.type, "image/jpeg", what)
                XCTAssertEqual([made.width, made.height], [40, 64], what)
                let picture = try decoded(new)
                XCTAssertEqual([picture.width, picture.height], [40, 64], what)
                XCTAssertTrue(picture.colorSpace?.name == CGColorSpace.displayP3, what)
                XCTAssertNil(try properties(new)[kCGImagePropertyGPSDictionary], what)
                XCTAssertEqual(PlaceWalk(new)?.isChanged, false, what)
            }
        }

        func testWhatIsClearStaysClear() async throws {
            let file = try encoded(image(alpha: .premultipliedLast), "public.tiff")
            let (made, new) = try await clean(file)
            XCTAssertEqual([made.type, made.fileExtension], ["image/png", "png"])
            XCTAssertEqual(try properties(new)[kCGImagePropertyHasAlpha] as? Bool, true)
        }

        func testWhatCannotBeReadIsNotSent() async throws {
            let files = [
                Data(), P.here, Data("<svg xmlns=\"http://www.w3.org/2000/svg\"/>".utf8), P.png(P.chunk("IEND")),
                P.join(P.big(16, 4), Data("ftypmp42".utf8), P.big(0, 4)), P.join(P.big(16, 4), Data("ftypheic".utf8)),
            ]
            for (number, file) in files.enumerated() {
                let error = try await error(file)
                XCTAssertEqual(error, .unreadable, "\(number)")
            }
            do {
                _ = try await PhotoPlace.clean(folder.appendingPathComponent("none"), into: out)
                XCTFail("a file that is not there")
            } catch {
                XCTAssertEqual(error as? PlaceError, .unreadable)
            }
        }

        func testAPictureThatIsTooLargeToMakeAnewIsNotSent() async throws {
            // Without its end no walk takes it; the system knows its size all the same.
            let cut = P.join(P.start, P.table, P.codes, P.frame(width: 8000, height: 6000), P.pixels)
            let error = try await error(cut)
            XCTAssertEqual(error, .unclean)
        }

        func testAFolderThatIsNotThereIsNoFile() async throws {
            let from = try write(P.jpeg(P.exif(P.placedExif())))
            do {
                _ = try await PhotoPlace.clean(from, into: folder.appendingPathComponent("none"))
                XCTFail("there is no folder")
            } catch {
                XCTAssertEqual(error as? PlaceError, .unclean)
            }
        }

        func testACancelledPictureLeavesNothing() async throws {
            let from = try write(P.jpeg(P.exif(P.placedExif())))
            let out = out
            let task = Task {
                withUnsafeCurrentTask { $0?.cancel() }
                return try await PhotoPlace.clean(from, into: out)
            }
            do {
                _ = try await task.value
                XCTFail("it goes on")
            } catch {
                XCTAssertTrue(error is CancellationError)
            }
            XCTAssertEqual(try made(), [])
        }
    }
#endif
