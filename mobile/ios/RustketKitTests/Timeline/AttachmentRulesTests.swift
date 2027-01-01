import Foundation
import RustketCore
import XCTest

@testable import RustketKit

private typealias R = RowRecords

final class AttachmentRulesTests: XCTestCase {
    private func nodes(_ attachments: Attachment...) -> [AttachmentNode] { face(attachments).attachments }

    private func face(_ attachments: [Attachment]) -> RowFace {
        RowValue(R.row(R.plain(""), attachments: attachments), in: R.context()).face(startsGroup: true)
    }

    func testEachKindIsDrawnAsWhatItIs() throws {
        let nodes = nodes(
            R.image(caption: R.text("look")), R.file(name: "song.mp3", media: .audio, size: 4_000_000),
            R.file(name: "clip.mp4", media: .video), R.file(), R.quote(),
            R.card(title: "Build", link: "https://ci.example.org/1", author: "CI", text: "passed"), R.preview(),
            R.removed())
        let picture = try XCTUnwrap(nodes[0].file)
        XCTAssertEqual(picture.symbol, .picture)
        XCTAssertEqual(picture.title, "cat.png")
        XCTAssertEqual(picture.details, "121 KB · PNG")
        XCTAssertEqual(picture.caption.plain, "look")
        XCTAssertNil(picture.lock)
        XCTAssertEqual(nodes[1...3].map { $0.file?.symbol }, [.audio, .video, .other])
        XCTAssertEqual(nodes[1...3].map { $0.file?.details }, ["3.8 MB · MP3", "2.4 MB · MP4", "2.4 MB · PDF"])
        let quote = try XCTUnwrap(nodes[4].quote)
        XCTAssertEqual(quote.author, "Priya")
        XCTAssertEqual(quote.time, "10:30")
        XCTAssertEqual(quote.text.plain, "quoted")
        XCTAssertEqual(quote.messageId, "q1")
        let card = try XCTUnwrap(nodes[5].card)
        XCTAssertEqual(card.title, "Build")
        XCTAssertEqual(card.link?.absoluteString, "https://ci.example.org/1")
        XCTAssertEqual(card.address, "https://ci.example.org/1")
        XCTAssertEqual(card.source, "CI")
        XCTAssertEqual(card.text.plain, "passed")
        let preview = try XCTUnwrap(nodes[6].card)
        XCTAssertEqual(
            [preview.title, preview.address, preview.site], ["A page", "https://example.org/a", "Example"])
        XCTAssertNil(preview.source)
        XCTAssertEqual(preview.text.plain, "About it")
        XCTAssertEqual(nodes[7].look, .removed("File removed"))
    }

    func testAQuoteOfAnotherDayHasItsDate() {
        let day: Int64 = 86_400_000
        func time(_ now: Int64) -> String? {
            RowValue(R.row(R.plain(""), attachments: [R.quote()]), in: R.context(now: now))
                .face(startsGroup: true).attachments[0].quote?.time
        }
        XCTAssertEqual(time(R.at), "10:30")
        XCTAssertEqual(time(R.at + day), "21 Dec 2026 at 10:30")
        XCTAssertEqual(time(R.at - day), "21 Dec 2026 at 10:30")
    }

    func testWhatTheServerLeftOutHasNoPlace() throws {
        let nodes = nodes(
            R.image(name: nil, size: nil), R.file(name: nil, size: nil),
            R.quote(author: "", text: nil, id: "", atMs: nil), R.card(),
            R.preview(title: nil, description: nil, site: nil), R.file(name: " ", media: .audio, size: nil))
        XCTAssertEqual(nodes.count, 5, "an empty card is left out")
        XCTAssertEqual([nodes[0], nodes[1], nodes[4]].map { $0.file?.title }, ["Image", "File", "Audio"])
        XCTAssertEqual([nodes[0], nodes[1], nodes[4]].map { $0.file?.details }, [nil, nil, nil])
        let quote = try XCTUnwrap(nodes[2].quote)
        XCTAssertEqual([quote.author, quote.time, quote.messageId], [nil, nil, nil])
        XCTAssertTrue(quote.text.isEmpty)
        // A link has words to tap.
        XCTAssertEqual(nodes[3].card?.title, "https://example.org/a")
        XCTAssertNil(nodes[3].card?.address)
    }

    func testWhatDoesNotOpenIsNoLink() {
        let nodes = nodes(
            R.card(title: "x", link: "javascript:alert(1)"), R.preview(url: "intent://evil#Intent;end"),
            R.card(title: "y", link: "mailto:a@example.org"), R.card(link: "rocketchat://room?rid=x"))
        XCTAssertEqual(nodes.map { $0.card?.link?.absoluteString }, [nil, nil, "mailto:a@example.org"])
        XCTAssertEqual(nodes.map { $0.card?.address }, [nil, nil, "mailto:a@example.org"])
    }

    /// A long address is cut, but it says where it leads.
    func testAnAddressIsShownWithTheWholeOfItsPlace() throws {
        let place = "https://shop.example." + String(repeating: "sub.", count: 90) + "other.example"
        let tail = String(repeating: "p", count: 400)
        let addresses: [(String, String)] = [
            ("\(place)/\(tail)", place + "…"), ("\(place)?\(tail)", place + "…"), ("\(place)#\(tail)", place + "…"),
            (place, place), ("https://a.example/\(tail)", String("https://a.example/\(tail)".prefix(300)) + "…"),
            ("https://a.example/" + tail.prefix(200), "https://a.example/" + tail.prefix(200)),
            ("mailto:\(tail)/x@other.example?subject=\(tail)", "mailto:\(tail)/x@other.example…"),
        ]
        for (link, shown) in addresses {
            let face = face([R.card(title: "Shop", link: link)])
            XCTAssertEqual(face.attachments.first?.card?.address, shown)
            XCTAssertEqual(face.spoken.ways.first?.name, "Link: Shop (\(shown))")
            // Without words of the sender the address is the title.
            let bare = self.face([R.card(link: link)])
            XCTAssertEqual(bare.attachments.first?.card?.title, shown)
            XCTAssertEqual(bare.spoken.ways.first?.name, "Link: " + shown)
        }
    }

    /// A longer one would have to be cut, and its end says where it leads.
    func testACardWhosePlaceIsTooLongHasNoLink() throws {
        func links(_ length: Int) -> [String] {
            let place = String(repeating: "h", count: length)
            return ["https://\(place)", "https://\(place)/path", "mailto:\(place)", "mailto:\(place)?subject=x"]
        }
        for link in links(512) {
            let face = face([R.card(title: "Shop", link: link)])
            XCTAssertEqual(face.attachments.first?.card?.link?.absoluteString, link)
            XCTAssertEqual(face.spoken.ways.count, 1)
        }
        for link in links(513) {
            let face = face([R.card(title: "Shop", link: link, author: "CI", text: "passed")])
            let card = try XCTUnwrap(face.attachments.first?.card)
            XCTAssertNil(card.link)
            XCTAssertNil(card.address)
            XCTAssertEqual([card.title, card.source, card.text.plain], ["Shop", "CI", "passed"])
            XCTAssertEqual(face.spoken.ways, [])
            XCTAssertEqual(face.names, ["header", "attachments", "note"], "the row says that something is missing")
            XCTAssertEqual(nodes(R.card(link: link)).count, 0, "nothing is left of it")
            XCTAssertEqual(self.face([R.card(link: link)]).names.last, "note")
        }
    }

    func testTheAddressesOfCardsShareTheBudgetWithTheTexts() throws {
        // 500 units each: 16 fit.
        let link = "mailto:" + String(repeating: "m", count: 493)
        func many(_ card: Attachment, _ count: Int) -> RowFace { face([Attachment](repeating: card, count: count)) }
        let titled = many(R.card(title: "Shop", link: link), 32)
        XCTAssertEqual(titled.attachments.map { $0.card?.link != nil }, (0..<32).map { $0 < 16 })
        XCTAssertEqual(titled.attachments.map { $0.card?.address }, (0..<32).map { $0 < 16 ? link : nil })
        XCTAssertEqual(titled.attachments.compactMap { $0.card?.title }.count, 32)
        XCTAssertEqual(titled.names, ["header", "attachments", "note"])
        XCTAssertEqual(many(R.card(title: "Shop", link: link), 16).names.last, "attachments")
        // Without a title nothing is left of the others.
        let bare = many(R.preview(url: link, title: nil, description: nil, site: nil), 32)
        XCTAssertEqual(bare.attachments.map { $0.card?.title }, [String?](repeating: link, count: 16))
        XCTAssertEqual(bare.names, ["header", "attachments", "note"])
        // The address comes before the card's own text.
        let long = String(repeating: "d", count: 8000)
        let card = try XCTUnwrap(face([R.preview(url: link, description: long)]).attachments.first?.card)
        XCTAssertEqual(card.address, link)
        XCTAssertEqual(card.text.plain.count, 7501)
    }

    /// Its title would tell what the spoiler covers.
    func testACardThatLostItsLinkIsStillCoveredWithIt() {
        let long = "https://" + String(repeating: "h", count: 600)
        let link = "https://example.org/a"
        let spent = R.image(caption: R.text(String(repeating: "c", count: 16_000)))
        for (link, others) in [(long, []), (link, [spent])] {
            let body = R.rich(R.block(.paragraph, R.span("secret", spoiler: true, link: link)))
            let row = RowValue(R.row(body, attachments: others + [R.preview(url: link)]), in: R.context())
            XCTAssertEqual(row.face(startsGroup: true).attachments.compactMap(\.card).count, 0)
            let shown = row.face(startsGroup: true, showsSpoilers: true).attachments.compactMap(\.card)
            XCTAssertEqual(shown.map(\.link), [nil])
        }
    }

    func testWhereAQuoteAndACardLeadIsShownInWhole() throws {
        let host = String(repeating: "sub.", count: 60) + "other.example"
        let link = "https://\(host)/x"
        let face = face([
            R.quote(id: nil, host: host), R.quote(), R.card(title: "shop.example", link: link, host: host),
            R.card(title: "Build", link: link), R.preview(site: host + " · A shop"),
        ])
        let nodes = face.attachments
        XCTAssertEqual(nodes[0].quote?.linkHost, "(\(host))")
        XCTAssertNil(nodes[0].quote?.messageId)
        XCTAssertNil(nodes[1].quote?.linkHost)
        XCTAssertEqual(nodes[2].card?.linkHost, "(\(host))")
        XCTAssertEqual(nodes[2].card?.address, link)
        XCTAssertNil(nodes[3].card?.linkHost)
        XCTAssertEqual(nodes[4].card?.site, host + " · A shop")
        // Without its link the title leads nowhere.
        XCTAssertNil(self.nodes(R.card(title: "shop.example", link: "file:///x", host: host))[0].card?.linkHost)
    }

    func testACardsHostIsPaidForWithItsAddress() throws {
        let (link, host) = ("https://other.example/x", "other.example")
        let cost = link.count + host.count + 2
        for (room, isOffered) in [(cost, true), (cost - 1, false), (link.count, false)] {
            let spent = R.image(caption: R.text(String(repeating: "c", count: 8000 - 40 - room)))
            let face = face([spent, R.card(title: "shop.example", link: link, host: host)])
            let card = try XCTUnwrap(face.attachments[1].card)
            XCTAssertEqual(card.title, "shop.example")
            let isThere = [card.link != nil, card.address != nil, card.linkHost != nil]
            XCTAssertEqual(isThere, [Bool](repeating: isOffered, count: 3))
            // The picture that has paid has one of its own.
            XCTAssertEqual(face.spoken.ways.count, isOffered ? 2 : 1)
            XCTAssertEqual(face.names.last, isOffered ? "attachments" : "note")
        }
    }

    func testNestedOnesGoIntoTheirQuoteOrCard() {
        let nodes = nodes(
            R.quote(id: "outer"), R.quote(id: "inner", depth: 1), R.image(depth: 2), R.file(depth: 1),
            // An empty card holds what nests in it.
            R.card(), R.image(depth: 1), R.card(), R.image(),
            // A depth that skips a level goes into the nearest one above.
            R.quote(id: "skip"), R.removed(depth: 2), R.file(depth: 1))
        XCTAssertEqual(nodes.count, 4)
        XCTAssertEqual(nodes[0].children.count, 2)
        XCTAssertEqual(nodes[0].children[0].quote?.messageId, "inner")
        XCTAssertEqual(nodes[0].children[0].children.map { $0.file?.symbol }, [.picture])
        XCTAssertEqual(nodes[0].children[1].file?.symbol, .other)
        XCTAssertNil(nodes[1].look)
        XCTAssertEqual(nodes[1].children.map { $0.file?.symbol }, [.picture])
        XCTAssertEqual(nodes[2].file?.symbol, .picture)
        XCTAssertEqual(nodes[3].children.count, 2)
    }

    func testSizesInTheReadersUnits() {
        let russian = Texts(directory: KitFiles.strings, language: .ru) { XCTFail($0) }
        let context = R.context(formats: R.formats("ru_RU"), texts: russian)
        let sizes: [(UInt64, String)] = [
            (0, "0 Б"), (1023, "1023 Б"), (1024, "1,0 КБ"), (2_500_000, "2,4 МБ"), (123_456, "121 КБ"),
            (5 << 40, "5120 ГБ"),
        ]
        for (bytes, text) in sizes { XCTAssertEqual(AttachmentRules.size(bytes, context), text) }
        XCTAssertEqual(AttachmentRules.size(2_500_000, R.context()), "2.4 MB")
        XCTAssertNil(AttachmentRules.size(.max, context), "a size no file has")
    }

    func testAnExtensionIsShort() {
        XCTAssertEqual(AttachmentRules.fileExtension("x.ab"), "AB")
        XCTAssertEqual(AttachmentRules.fileExtension("a.tar.gz"), "GZ")
        for name in ["noext", ".hidden", "dot.", "a.verylongextension", "a.b c", "a.b\u{202E}", nil] {
            XCTAssertNil(AttachmentRules.fileExtension(name))
        }
    }

    func testTheTextsOfAllShareOneBudgetAndTheNoteStandsBelowThem() {
        let caption = R.text(String(repeating: "c", count: 256 * 1024))
        let face = face([Attachment](repeating: R.image(caption: caption), count: 32))
        XCTAssertEqual(face.attachments.count, 32, "each file keeps its line")
        let captions = face.attachments.compactMap { $0.file?.caption.plain }
        XCTAssertEqual(captions[0].count, 8000 - 40 + 1)
        XCTAssertEqual(Set(captions[1...]), ["…"])
        XCTAssertEqual(face.names, ["header", "attachments", "note"])
        // The lines of all count together.
        let tall = R.text(String(repeating: "\n", count: 150))
        let lines = self.face([R.image(caption: tall), R.image(caption: tall)]).attachments
            .compactMap { $0.file?.caption.plain }.joined().filter { $0 == "\n" }.count
        XCTAssertLessThanOrEqual(lines, 200)
    }

    func testADescriptionThatIsCutEndsWithDotsAndWithoutRoomThereIsNone() {
        let cut = nodes(R.preview(description: String(repeating: "d", count: 8100)))
        // Its address comes first.
        XCTAssertEqual(
            cut[0].card?.text.plain, String(repeating: "d", count: 8000 - "https://example.org/a".count) + "…")
        let spent = nodes(R.image(caption: R.text(String(repeating: "c", count: 16_000))), R.preview())
        XCTAssertEqual(spent[1].card?.text, [])
        XCTAssertEqual(spent[1].card?.title, "A page")
    }

    func testAnEncryptedFileSaysSo() {
        XCTAssertEqual(nodes(R.image(encrypted: true))[0].file?.lock, "Encrypted file")
    }
}
