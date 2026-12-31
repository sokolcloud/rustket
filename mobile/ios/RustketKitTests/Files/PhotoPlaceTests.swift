#if canImport(ImageIO) && canImport(AVFoundation)
    import CoreGraphics
    import CoreVideo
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
            let sides = (width: 64, height: 40)
            let notes = PictureNotes()
            XCTAssertTrue(PhotoPlace.passes(clean, as: .jpeg, sides, notes: notes))
            // The system says nothing of this one.
            let comment = try jpeg(P.segment(0xFE, P.here))
            XCTAssertFalse(try XCTUnwrap(SystemPicture(comment)).namesPlace(isMoving: false))
            let other = try jpeg(image: image(40, 64))
            for file in [comment, other, clean.dropLast(2), Data()] {
                XCTAssertFalse(PhotoPlace.passes(file, as: .jpeg, sides, notes: notes))
            }
            XCTAssertFalse(PhotoPlace.passes(clean, as: .jpeg, sides, notes: PictureNotes(turn: 3)))
            XCTAssertFalse(PhotoPlace.passes(clean, as: .png, sides, notes: notes))
            XCTAssertFalse(PhotoPlace.passes(clean, as: nil, sides, notes: notes))

            let heic = try encoded(image(256, 160), "public.heic")
            let still = (width: 256, height: 160)
            XCTAssertTrue(PhotoPlace.passes(heic, as: nil, still, notes: notes))
            let burst = try several("public.heic")
            XCTAssertFalse(
                PhotoPlace.passes(burst, as: nil, (64, 80), notes: PictureNotes(turn: 6)), "more than was seen")
            let words = P.join(heic, P.big(20, 4), Data("freeexif:GPS\0\0\0\0".utf8))
            XCTAssertNotNil(SystemPicture(words))
            XCTAssertFalse(PhotoPlace.passes(words, as: nil, still, notes: notes))
        }

        func testTheSystemIsAskedForAPlace() throws {
            for file in [try jpeg(P.exif(P.placedExif())), try jpeg(P.xmp(P.placedXMP()))] {
                XCTAssertTrue(try XCTUnwrap(SystemPicture(file)).namesPlace(isMoving: false))
            }
            XCTAssertFalse(try XCTUnwrap(SystemPicture(jpeg())).namesPlace(isMoving: false))
        }

        func testWhatNoWalkKnowsIsMadeAnewUpright() async throws {
            let place = P.exif(P.placedExif(turn: 6))
            let date = "2026:12:30 12:00:00"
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
                    kCGImagePropertyExifDictionary: [kCGImagePropertyExifDateTimeOriginal: date],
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
                let exif = try properties(new)[kCGImagePropertyExifDictionary] as? [CFString: Any]
                let isDated = exif?[kCGImagePropertyExifDateTimeOriginal] as? String == date
                XCTAssertEqual(isDated, what == "TIFF", "the date of a picture that is made anew")
            }
        }

        /// The system's JPEG of one has nothing to leave out, and has to get its date all the same.
        func testAnAVIFKeepsItsDate() async throws {
            let date = "2026:12:30 12:00:00"
            let file = try encoded(
                image(space: CGColorSpace(name: CGColorSpace.sRGB)), "public.avif",
                [kCGImagePropertyExifDictionary: [kCGImagePropertyExifDateTimeOriginal: date]])
            let (made, new) = try await clean(file)
            XCTAssertEqual(made.type, "image/jpeg")
            let exif = try properties(new)[kCGImagePropertyExifDictionary] as? [CFString: Any]
            XCTAssertEqual(exif?[kCGImagePropertyExifDateTimeOriginal] as? String, date)
        }

        private func several(_ type: String) throws -> Data {
            let data = NSMutableData()
            let to = try XCTUnwrap(CGImageDestinationCreateWithData(data, type as CFString, 3, nil))
            let turned = [kCGImagePropertyOrientation: type == "public.heic" ? 6 : 1] as CFDictionary
            for side in [80, 160, 96] { CGImageDestinationAddImage(to, try image(side, 64), turned) }
            XCTAssertTrue(CGImageDestinationFinalize(to))
            return data as Data
        }

        /// The person saw one of them.
        func testOfSeveralPicturesOneGoes() async throws {
            let pages = try await clean(several("public.tiff"), "pages").file
            XCTAssertEqual([pages.width, pages.height], [80, 64], "the first page")
            var heic = try several("public.heic")
            let first = try await clean(heic, "the first").file
            XCTAssertEqual(first.type, "image/jpeg")
            XCTAssertEqual([first.width, first.height], [64, 80])
            // The box that names the picture that is shown: four bytes of its own, then the number.
            let primary = try XCTUnwrap(heic.range(of: Data("pitm".utf8))).upperBound + 4
            // The number of a picture stands four bytes before its kind, in the list of all parts.
            let kind = Data("hvc1".utf8)
            let one = try XCTUnwrap(heic.range(of: kind))
            let two = try XCTUnwrap(heic.range(of: kind, in: one.upperBound..<heic.endIndex)).lowerBound
            heic.replaceSubrange(primary..<primary + 2, with: heic[two - 4..<two - 2])
            let (second, new) = try await clean(heic, "the second")
            XCTAssertEqual([second.width, second.height], [64, 160], "the one that is shown")
            let picture = try decoded(new)
            XCTAssertEqual([picture.width, picture.height], [160, 64], "with its turn beside it")
            XCTAssertEqual(try properties(new)[kCGImagePropertyOrientation] as? Int, 6)
        }

        /// The system copies the map of light with all that is noted of it.
        func testAPlaceBesideTheMapsOfAHEICGoes() async throws {
            func file(_ names: [String]) throws -> Data {
                let tags = CGImageMetadataCreateMutable()
                for name in names {
                    let space = "http://example.com/map/" as CFString
                    CGImageMetadataRegisterNamespaceForPrefix(tags, space, "map" as CFString, nil)
                    CGImageMetadataSetValueWithPath(tags, nil, name as CFString, "HERE" as CFString)
                }
                let form: [String: Any] = [
                    "PixelFormat": kCVPixelFormatType_OneComponent8, "Width": 128, "Height": 80, "BytesPerRow": 128,
                ]
                let map: [CFString: Any] = [
                    kCGImageAuxiliaryDataInfoData: Data(repeating: 90, count: 128 * 80),
                    kCGImageAuxiliaryDataInfoDataDescription: form, kCGImageAuxiliaryDataInfoMetadata: tags,
                ]
                let data = NSMutableData()
                let to = try XCTUnwrap(CGImageDestinationCreateWithData(data, "public.heic" as CFString, 1, nil))
                CGImageDestinationAddImage(to, try image(256, 160), nil)
                CGImageDestinationAddAuxiliaryDataInfo(to, kCGImageAuxiliaryDataTypeHDRGainMap, map as CFDictionary)
                XCTAssertTrue(CGImageDestinationFinalize(to))
                return data as Data
            }
            let placed = try file(["map:Where"])
            XCTAssertNotEqual(P.left(in: placed), [], "the map has its notes")
            let made = try await clean(placed).file
            XCTAssertEqual(made.type, "image/jpeg")
            let plain = try await clean(file([])).file
            XCTAssertEqual(plain.type, "image/heic", "a map without words is copied")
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

        func testAPictureThatIsTooLargeToMakeAnewIsMadeSmaller() async throws {
            let from = try write(encoded(image(1500, 1000), "public.tiff", [kCGImagePropertyOrientation: 6]))
            let bytes = 1500 * 1000 * 12
            for (most, sides) in [(bytes, [1000, 1500]), (bytes - 1, [341, 512]), (0, [341, 512])] {
                let made = try await PhotoPlace.clean(from, into: out, mostMemory: most)
                XCTAssertEqual([made.width, made.height], sides, "in \(most) bytes")
                let picture = try decoded(Data(contentsOf: made.url))
                XCTAssertEqual([picture.width, picture.height], sides, "in \(most) bytes")
            }
        }

        func testHowLargeAPictureIsMadeAnew() {
            let most = PhotoPlace.mostMemory
            let sides: [(Int, Int, Bool, Int, Int)] = [
                (7300, 5475, false, most, 7300), (8064, 6048, false, most, 4096), (6048, 8064, false, most, 4096),
                (5376, 4032, true, most, 5376), (8064, 6048, true, most, 3072),
                // As many dots as fit in, not as long a side.
                (8000, 8000, false, most, 3072), (60_000, 60_000, true, most, 2048), (60_000, 600, true, most, 4096),
                (8064, 6048, false, 60_000_000, 1024), (8064, 6048, true, 60_000_000, 512), (400, 300, true, 0, 400),
            ]
            for (width, height, isDeep, most, side) in sides {
                XCTAssertEqual(
                    SystemPicture.side(width, height, isDeep: isDeep, within: most), side, "\(width) × \(height)")
            }
        }

        func testAFolderThatIsOfNoUseIsToldApart() async throws {
            let locked = folder.appendingPathComponent("locked")
            let mode = [FileAttributeKey.posixPermissions: 0o500]
            try FileManager.default.createDirectory(at: locked, withIntermediateDirectories: true, attributes: mode)
            for place in [folder.appendingPathComponent("none"), locked] {
                for from in [try write(P.jpeg(P.exif(P.placedExif()))), try write(encoded(image(), "public.tiff"))] {
                    do {
                        _ = try await PhotoPlace.clean(from, into: place)
                        XCTFail("nothing can be written there")
                    } catch {
                        XCTAssertEqual(error as? PlaceError, .noFolder)
                    }
                }
            }
        }

        func testAPictureOfTooManyFramesIsNotAskedFor() async throws {
            // Without its end the system would make it anew.
            let frames = P.join(Array(repeating: P.gifFrame, count: PlaceWalk.mostFrames + 1))
            let error = try await error(P.gif(frames))
            XCTAssertEqual(error, .unclean)
        }

        // One after the other

        func testPicturesTakeTurns() async throws {
            let (busy, overlaps) = (Counter(), Counter())
            let work = { @Sendable (_: () throws -> Void) in
                if busy.add(1) > 1 { overlaps.add(1) }
                // Long enough for another to come in between, if it could.
                Thread.sleep(forTimeInterval: 0.02)
                busy.add(-1)
            }
            try await withThrowingTaskGroup(of: Void.self) { group in
                for _ in 0..<6 { group.addTask { try await PhotoPlace.inLine(work) } }
                try await group.waitForAll()
            }
            XCTAssertEqual(overlaps.add(0), 0)
        }

        /// Ends the test all the same when a call waits that should not: the work it waits for ends then.
        private static func signal(_ end: DispatchSemaphore) -> Task<Void, any Error> {
            Task {
                try await Task.sleep(for: .seconds(20))
                end.signal()
            }
        }

        func testWhoWaitsForItsTurnIsCancelledAtOnce() async throws {
            let (begun, end) = (Answer<Void>(), DispatchSemaphore(value: 0))
            let first = Task {
                try await PhotoPlace.inLine { _ in
                    begun.give(.success(()))
                    end.wait()
                    return 1
                }
            }
            try await begun.value()
            let calls = Counter()
            let second = Task { try await PhotoPlace.inLine { _ in calls.add(1) } }
            second.cancel()
            let limit = Self.signal(end)
            do {
                _ = try await second.value
                XCTFail("it is not its turn")
            } catch {
                XCTAssertTrue(error is CancellationError)
            }
            limit.cancel()
            end.signal()
            let one = try await first.value
            let three = try await PhotoPlace.inLine { _ in 3 }
            XCTAssertEqual([one, three], [1, 3], "the line goes on")
            XCTAssertEqual(calls.add(0), 0, "what nobody waits for is not begun")
        }

        func testWhatIsMadeForNobodyIsGivenBack() async throws {
            let (begun, end, late) = (Answer<Void>(), DispatchSemaphore(value: 0), Answer<Int>())
            let work = { @Sendable (check: () throws -> Void) in
                begun.give(.success(()))
                end.wait()
                XCTAssertThrowsError(try check())
                return 7
            }
            let task = Task { try await PhotoPlace.inLine(work) { late.give(.success($0)) } }
            try await begun.value()
            task.cancel()
            let limit = Self.signal(end)
            do {
                _ = try await task.value
                XCTFail("it goes on")
            } catch {
                XCTAssertTrue(error is CancellationError)
            }
            limit.cancel()
            end.signal()
            let none = Task {
                try await Task.sleep(for: .seconds(20))
                late.give(.success(0))
            }
            let made = try await late.value()
            none.cancel()
            XCTAssertEqual(made, 7)
        }

        func testEveryStepLooksForACancellation() throws {
            struct Stop: Error {}
            let jpeg = try write(P.jpeg(P.exif(P.placedExif())))
            let heic = try write(encoded(image(256, 160), "public.heic"))
            let tiff = try write(encoded(image(), "public.tiff"))
            // Before anything, and when the file is written; before it is made anew.
            for (from, steps) in [(jpeg, 2), (heic, 2), (tiff, 3)] {
                for step in 1...steps + 1 {
                    var count = 0
                    let made = try? PhotoPlace.picture(from, into: out) {
                        count += 1
                        if count == step { throw Stop() }
                    }
                    XCTAssertEqual(made != nil, step > steps, "step \(step) of \(steps)")
                    XCTAssertEqual(count, min(step, steps))
                    if let made { try FileManager.default.removeItem(at: made.url) }
                    XCTAssertEqual(try self.made(), [])
                }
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

    /// Counted from several threads. Gives the new number.
    private final class Counter: @unchecked Sendable {
        private let lock = NSLock()
        private var number = 0

        @discardableResult
        func add(_ more: Int) -> Int {
            lock.withLock {
                number += more
                return number
            }
        }
    }
#endif
