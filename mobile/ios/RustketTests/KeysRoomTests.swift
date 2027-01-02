import RustketCore
import UIKit
import XCTest

@testable import RustketApp
@testable import RustketKit

/// The ways from an encrypted room to the page for the password, and what the room looks like when it opens.
final class KeysRoomTests: KeysPageTestCase {
    private let action = L10n.e2e_banner_enter_password_action
    private let largest = UIContentSizeCategory.accessibilityExtraExtraExtraLarge

    private func words(_ text: LocalizedText) -> String { stage.shown.texts.resolve(text) }

    private func closes(_ what: String) async throws {
        _ = try await unlockPage()
        XCTAssertTrue(stage.app.isRoomCovered)
        try await press("unlock.later")
        try await nothing(what)
    }

    func testEachWayFromTheRoom() async throws {
        try await start()
        try await openLocked(rows(0..<20) + locked(20..<30))
        let strip = try await tap("timeline.unlock")
        XCTAssertGreaterThanOrEqual(strip.height, 44)
        try await closes("the strip")
        let below = try await tap("room.unlock")
        XCTAssertGreaterThanOrEqual(below.height, 44)
        try await closes("the line in place of the field")
        XCTAssertEqual(there("room.bottom")?.label, words(L10n.e2e_composer_locked))
        var heard: [UIView] = []
        Say.heard = { heard.append($0) }
        let row = try XCTUnwrap(there("row.29"))
        XCTAssertGreaterThanOrEqual(row.object.accessibilityFrame.height, 44)
        XCTAssertEqual(row.actions.first?.name, words(action))
        row.actions.first?.act()
        try await closes("the row")
        try await waitUntil("the ear is back at the row") {
            heard.last.map { $0 === self.controller.cell("m:29") } ?? false
        }
        // Its double tap.
        XCTAssertTrue(try XCTUnwrap(there("row.28")).activate())
        try await closes("the double tap")
        // One that can be read leads nowhere.
        XCTAssertFalse(there("row.19")?.actions.contains { $0.name == words(action) } ?? false)
    }

    /// Where the server would take readable text there is neither strip nor panel: this line alone leads to the password.
    func testTheLineWhereTheServerAllowsReadableText() async throws {
        func header(_ isLocked: Bool) -> RoomHeader {
            Records.header(
                send: .askUnencrypted(why: .noKey, keyLocked: isLocked), encrypted: true, sending: .notEncrypted)
        }
        try await start()
        try await openLocked([], header(true))
        try await waitUntil("the line") { self.there("room.unlock") != nil }
        XCTAssertEqual(there("room.bottom")?.label, words(L10n.e2e_composer_locked))
        XCTAssertNil(there("timeline.unlock"))
        let frame = try await tap("room.unlock")
        XCTAssertGreaterThanOrEqual(frame.height, 44)
        try await closes("the line in place of the field")
        core(says: .ready)
        try await stage.publish(Records.timeline([], version: 5).with(header: header(false)), in: room)
        try await waitUntil("it waits for the key") {
            self.there("room.bottom")?.label == self.words(L10n.e2e_composer_waiting)
        }
        XCTAssertNil(there("room.unlock"))
    }

    func testARoomWithoutMessages() async throws {
        for size in [UIContentSizeCategory.large, largest] {
            try await start(size, .ru)
            try await openLocked([])
            try await waitUntil("the panel") { self.there("timeline.state") != nil }
            let frame = try await tap("timeline.unlock")
            XCTAssertGreaterThanOrEqual(frame.height, 44)
            XCTAssertTrue(frame.minX >= 0 && frame.maxX <= stage.window.bounds.maxX)
            try await closes("the panel")
            try await tap("room.unlock")
            try await closes("the line in place of the field")
            core(says: .loading)
            try await waitUntil("it rests, once that lasts") {
                self.there("timeline.unlock")?.object.accessibilityTraits.contains(.notEnabled) ?? false
            }
            XCTAssertEqual(there("timeline.unlock")?.label, words(action))
            try await stage.close()
            stage = nil
        }
    }

    func testARoomThatWaitsForSomebodyElseOrForTheSavedPassword() async throws {
        try await start()
        core(says: .ready)
        try await openLocked([], header(.waitingKeys, .waitingKeys))
        try await waitUntil("the panel") { self.there("timeline.state") != nil }
        XCTAssertNil(there("timeline.unlock"))
        XCTAssertNil(there("room.unlock"))
        core(says: .passphraseToSave)
        try await stage.publish(Records.timeline([], version: 5).with(header: header(.savePassphrase)), in: room)
        try await waitUntil("its button") { self.there("timeline.unlock") != nil }
        XCTAssertEqual(there("timeline.unlock")?.label, words(L10n.e2e_banner_save_password_action))
        try await tap("timeline.unlock")
        try await waitUntil("the page") { self.isThere("save.sheet") }
        XCTAssertTrue(stage.app.isRoomCovered)
        try await press("save.later")
        try await nothing("later")
        // With messages it is the strip's.
        try await stage.publish(
            Records.timeline(rows(0..<20), version: 6).with(header: header(.savePassphrase)), in: room)
        try await waitUntil("the strip") { self.there("row.19") != nil && self.there("timeline.unlock") != nil }
        try await tap("timeline.unlock")
        try await waitUntil("the page again") { self.isThere("save.sheet") }
    }

    /// At the largest text all that is the end of the list, and its button is there once.
    func testTheEndOfTheListAtTheLargestText() async throws {
        for language in [TextLanguage.ru, .th] {
            try await start(largest, language)
            try await openLocked(locked(0..<12))
            list.contentOffset.y = list.contentSize.height + list.adjustedContentInset.bottom - list.bounds.height
            try await rest()
            try await waitUntil("the strip's button") { self.there("timeline.unlock") != nil }
            XCTAssertNil(there("room.unlock"))
            let frame = try await tap("timeline.unlock")
            XCTAssertGreaterThanOrEqual(frame.height, 44)
            XCTAssertLessThanOrEqual(frame.maxX, stage.window.bounds.maxX)
            try await closes("the end of the list")
            try await stage.close()
            stage = nil
        }
    }

    // The banner

    func testTheBannerAtTheLargestText() async throws {
        for language in [TextLanguage.ru, .th] {
            for state in [
                Encryption.passphraseNeeded(lastWrong: false), .failed(failure: .server, retrying: false),
            ] {
                try await start(largest, language)
                core(says: state)
                let cross = keys.banner?.hasLater == true ? ["rooms.keys.later"] : []
                let ids = ["rooms.keys", "rooms.keys.act"] + cross
                try await waitUntil("all of it") { ids.allSatisfy { self.there($0) != nil } }
                try await waitUntil("its words") {
                    self.there("rooms.keys.act")?.label == self.keys.banner?.action.map(self.words)
                }
                try await Task.sleep(for: .milliseconds(200))
                let frames = ids.compactMap { there($0)?.object.accessibilityFrame }
                for frame in frames {
                    XCTAssertGreaterThanOrEqual(frame.height, 43.9)
                    XCTAssertGreaterThanOrEqual(frame.width, 43.9)
                    XCTAssertTrue(frame.minX >= 0 && frame.maxX <= stage.window.bounds.maxX)
                }
                XCTAssertFalse(frames[0].insetBy(dx: 1, dy: 1).intersects(frames[1]))
                try await stage.close()
                stage = nil
            }
        }
    }

    func testTheBannersButtons() async throws {
        try await start()
        try await tap("rooms.keys.later")
        try await waitUntil("later") { self.there("rooms.keys") == nil }
        core(says: .failed(failure: .network, retrying: false))
        try await waitUntil("another state") { self.there("rooms.keys") != nil }
        let gate = gate()
        stage.account.onKeysRetry { await gate.pass() }
        try await tap("rooms.keys.act")
        try await waitUntil("once at a time") {
            self.there("rooms.keys.act")?.object.accessibilityTraits.contains(.notEnabled) ?? false
        }
        XCTAssertTrue(stage.account.calls.contains("retryKeys"))
    }

    /// The row in sight stays where it is when the banner comes and goes.
    func testTheBannerMovesNoRowThatIsRead() async throws {
        stage = try await RoomStage(
            rooms: (0..<40).map { Records.row("\($0)") }, pictures: PictureLoaders())
        try await waitUntil("the rooms") { self.roomList != nil }
        let list = try XCTUnwrap(roomList)
        list.contentOffset.y = 600
        /// Where the room stands, once it has a name and has not moved for some frames.
        func rest(_ what: String, _ room: @MainActor () -> (id: String, top: CGFloat)?) async throws
            -> (id: String, top: CGFloat)
        {
            var (last, same) = (room(), 0)
            try await waitUntil(what) {
                let now = room()
                same = now != nil && now?.id == last?.id && now?.top == last?.top ? same + 1 : 0
                last = now
                return same == 40
            }
            return try XCTUnwrap(last)
        }
        func place(_ cell: UICollectionViewCell) -> (id: String, top: CGFloat)? {
            let id = Ear.elements(cell).lazy.map(\.id).first { $0.hasPrefix("room.") }
            return id.map { ($0, cell.convert(cell.bounds, to: nil).minY) }
        }
        let before = try await rest("the rooms at rest") {
            list.indexPathsForVisibleItems.sorted()[safe: 3].flatMap(list.cellForItem).flatMap(place)
        }
        func now() -> (id: String, top: CGFloat)? {
            list.visibleCells.lazy.compactMap(place).first { $0.id == before.id }
        }
        let count = list.numberOfItems(inSection: 0)
        core(says: .passphraseNeeded(lastWrong: false))
        try await waitUntil("the banner") { list.numberOfItems(inSection: 0) == count + 1 }
        let under = try await rest("the room under the banner", now)
        XCTAssertEqual(under.top, before.top, accuracy: 1)
        core(says: .ready)
        try await waitUntil("no banner") { list.numberOfItems(inSection: 0) == count }
        let after = try await rest("the room without the banner", now)
        XCTAssertEqual(after.top, before.top, accuracy: 1)
    }

    private var roomList: UICollectionView? {
        func find(_ view: UIView) -> UICollectionView? {
            if let list = view as? UICollectionView, list.accessibilityIdentifier == "rooms.list" { return list }
            return view.subviews.lazy.compactMap(find).first
        }
        return find(stage.window)
    }

    // The rows

    /// Short lines become long texts, above and below what is read.
    func testTheRowInSightStaysWhenAllOpen() async throws {
        try await start()
        try await openLocked(locked(0..<61))
        for middle in [30, 45] {
            let id = "m:\(middle)"
            let path = try XCTUnwrap(controller.layout.table.index(of: id))
            list.scrollToItem(at: IndexPath(item: path, section: 0), at: .centeredVertically, animated: false)
            try await rest()
            func place() -> CGFloat? {
                guard let cell = controller.cell(id) else { return nil }
                return cell.convert(cell.bounds, to: nil).minY
            }
            // What the list itself holds on to: the first row that is seen whole.
            let anchor = try XCTUnwrap(firstWhole())
            let before = try XCTUnwrap(top(anchor))
            XCTAssertNotNil(place())
            let version = UInt64(middle)
            let texts = Records.timeline(rows(0..<61, lines: 4), version: version)
            try await stage.publish(texts.with(header: Records.header(encrypted: true)), in: room)
            core(says: .ready)
            try await rest()
            XCTAssertEqual(try XCTUnwrap(top(anchor)), before, accuracy: 1, "from \(middle)")
            core(says: .passphraseNeeded(lastWrong: false))
            let closed = Records.timeline(locked(0..<61), version: version + 1)
            try await stage.publish(closed.with(header: header()), in: room)
            try await rest()
        }
    }

    /// The strip leaves, the keys of the room come, then the texts: what was tapped stays through all of it.
    private func opens(_ lines: Int, _ step: @MainActor (String) throws -> Void) async throws {
        let (_, field) = try await unlockPage()
        let gate = gate()
        stage.account.onUnlock { [weak account = stage.account] _ in
            await gate.pass()
            account?.set(.ready)
        }
        field.insertText(Self.password)
        try await press("unlock.send")
        gate.open()
        try await nothing("opened")
        try step("the page has gone")
        let waiting = (0..<61).map {
            Records.message("\($0)", at: Int64($0) * 1000, body: .encrypted(reason: .waiting), follows: $0 % 3 != 0)
        }
        let version = try XCTUnwrap(stage.model?.newest).version
        let opening = Records.header(send: .encryptionRequired(block: .keysLoading), encrypted: true)
        try await stage.publish(Records.timeline(waiting, version: version + 1).with(header: opening), in: room)
        try await waitUntil("no strip") { self.there("timeline.unlock") == nil }
        try await rest()
        try step("without the strip")
        let texts = Records.timeline(rows(0..<61, lines: lines), version: version + 10)
        try await stage.publish(texts.with(header: Records.header(encrypted: true)), in: room)
        try await rest()
        try step("open")
    }

    /// In the middle of the room, and above the newest messages where the list stands at its end.
    func testTheTappedRowStaysWhileTheRoomOpens() async throws {
        for (row, lines) in [(40, 7), (40, 14), (57, 7)] {
            try await start()
            try await openLocked(locked(0..<61))
            let id = "m:\(row)"
            if row == 40 {
                let item = try XCTUnwrap(controller.layout.table.index(of: id))
                list.scrollToItem(at: IndexPath(item: item, section: 0), at: .centeredVertically, animated: false)
            }
            try await rest()
            let before = try XCTUnwrap(top(id))
            var heard: [UIView] = []
            Say.heard = { heard.append($0) }
            XCTAssertTrue(try XCTUnwrap(there("row.\(row)")).activate())
            try await opens(lines) {
                XCTAssertEqual(try XCTUnwrap(top(id), $0), before, accuracy: 1, "\(row), \(lines) lines: \($0)")
            }
            XCTAssertTrue(heard.contains { $0 === controller.cell(id) }, "VoiceOver is not back")
            try await stage.close()
            stage = nil
        }
    }

    /// The row that was read before the page came, and not one that the strip had covered.
    func testTheRowInSightStaysAfterTheButtonOfTheStrip() async throws {
        try await start()
        try await openLocked(locked(0..<61))
        let item = try XCTUnwrap(controller.layout.table.index(of: "m:40"))
        list.scrollToItem(at: IndexPath(item: item, section: 0), at: .centeredVertically, animated: false)
        try await rest()
        let id = try XCTUnwrap(firstWhole())
        let before = try XCTUnwrap(top(id))
        try await tap("timeline.unlock")
        try await opens(7) { XCTAssertEqual(try XCTUnwrap(top(id), $0), before, accuracy: 1, $0) }
    }

    /// The page is put off while the password is checked, and the person reads elsewhere.
    func testWhoeverScrollsIsNotHeld() async throws {
        try await start()
        try await openLocked(locked(0..<61))
        let item = try XCTUnwrap(controller.layout.table.index(of: "m:40"))
        list.scrollToItem(at: IndexPath(item: item, section: 0), at: .centeredVertically, animated: false)
        try await rest()
        let before = try XCTUnwrap(top("m:40"))
        XCTAssertTrue(try XCTUnwrap(there("row.40")).activate())
        let (_, field) = try await unlockPage()
        let gate = gate()
        stage.account.onUnlock { _ in await gate.pass() }
        field.insertText(Self.password)
        try await press("unlock.send")
        try await waitUntil("it is checked") { self.keys.isUnlocking }
        stage.app.closeKeys()
        try await nothing("put off")
        controller.scrollViewWillBeginDragging(list)
        list.contentOffset.y -= 100
        controller.scrollViewDidEndDragging(list, willDecelerate: false)
        try await rest()
        XCTAssertTrue(keys.isUnlocking)
        XCTAssertEqual(try XCTUnwrap(top("m:40")), before + 100, accuracy: 1)
        let version = try XCTUnwrap(stage.model?.newest).version
        let more = Records.timeline(locked(0..<62), version: version + 1).with(header: header())
        try await stage.publish(more, in: room)
        try await rest()
        XCTAssertEqual(try XCTUnwrap(top("m:40")), before + 100, accuracy: 1)
    }

    /// Nobody's finger is on the glass: as VoiceOver's three fingers scroll.
    func testWhoeverScrollsWithoutAFingerIsNotHeld() async throws {
        try await start()
        try await openLocked(locked(0..<61))
        let item = try XCTUnwrap(controller.layout.table.index(of: "m:40"))
        list.scrollToItem(at: IndexPath(item: item, section: 0), at: .centeredVertically, animated: false)
        try await rest()
        XCTAssertTrue(try XCTUnwrap(there("row.40")).activate())
        let (_, field) = try await unlockPage()
        let gate = gate()
        stage.account.onUnlock { [weak account = stage.account] _ in
            await gate.pass()
            account?.set(.ready)
        }
        field.insertText(Self.password)
        try await press("unlock.send")
        try await waitUntil("it is checked") { self.keys.isUnlocking }
        stage.app.closeKeys()
        try await nothing("put off")
        let place = list.contentOffset.y
        list.setContentOffset(CGPoint(x: 0, y: place - 500), animated: true)
        // The lines that come on screen get their heights on the way.
        try await waitUntil("scrolled") { self.list.contentOffset.y < place - 300 }
        try await rest()
        let id = try XCTUnwrap(firstWhole())
        let before = try XCTUnwrap(top(id))
        gate.open()
        try await waitUntil("unlocked") { !self.keys.isUnlocking }
        let version = try XCTUnwrap(stage.model?.newest).version
        let texts = Records.timeline(rows(0..<61, lines: 4), version: version + 1)
        try await stage.publish(texts.with(header: Records.header(encrypted: true)), in: room)
        try await rest()
        XCTAssertEqual(try XCTUnwrap(top(id)), before, accuracy: 1)
    }

    // A room whose messages stay closed

    private func waiting(_ numbers: Range<Int>) -> [MessageRow] {
        numbers.map {
            Records.message("\($0)", at: Int64($0) * 1000, body: .encrypted(reason: .waiting), follows: $0 % 3 != 0)
        }
    }

    /// The right password, asked for by a tap above the newest message: that one is held, and no row opens.
    private func unlockedInVain(_ before: RoomHeader, _ after: RoomHeader) async throws {
        try await start()
        try await openLocked(locked(0..<61), before)
        XCTAssertTrue(controller.followsNewest)
        XCTAssertTrue(try XCTUnwrap(there("row.56")).activate())
        let (_, field) = try await unlockPage()
        stage.account.onUnlock { [weak account = stage.account] _ in account?.set(.ready) }
        field.insertText(Self.password)
        try await press("unlock.send")
        try await nothing("opened")
        let version = try XCTUnwrap(stage.model?.newest).version
        try await stage.publish(Records.timeline(waiting(0..<61), version: version + 1).with(header: after), in: room)
        try await rest()
    }

    private func followsNewMessages(_ header: RoomHeader) async throws {
        for end in 62...64 {
            let version = try XCTUnwrap(stage.model?.newest).version
            let more = Records.timeline(waiting(0..<61) + rows(61..<end, lines: 1), version: version + 1)
            try await stage.publish(more.with(header: header), in: room)
            try await rest()
            XCTAssertTrue(controller.followsNewest, "\(end - 61) new")
            XCTAssertNotNil(top("m:\(end - 1)"), "\(end - 61) new")
        }
    }

    func testARoomThatWaitsForSomebodyIsFollowed() async throws {
        let before = RowRecords.header(send: .encryptionRequired(block: .locked), encrypted: true, key: .locked)
        let after = RowRecords.header(
            body: .waitingKeys, send: .encryptionRequired(block: .waitingKeys), encrypted: true, key: .waitingKeys)
        try await unlockedInVain(before, after)
        try await followsNewMessages(after)
    }

    /// Encrypted no longer, and its old messages stay closed: nothing says so.
    func testARoomThatWasEncryptedIsFollowed() async throws {
        let header = Records.header(send: .allowed, sending: .agreed)
        try await unlockedInVain(header, header)
        try await followsNewMessages(header)
    }

    func testTheKeyboardCoversNoNewestMessageOfARoomThatWasEncrypted() async throws {
        let header = Records.header(send: .allowed, sending: .agreed)
        try await unlockedInVain(header, header)
        try await stage.openKeyboard()
        try await rest()
        XCTAssertTrue(controller.followsNewest)
    }

    /// Under the page the text gets other sizes, and the list has the keyboard over it.
    func testTheTappedRowStaysThroughOtherTextSizes() async throws {
        try await start()
        try await openLocked(locked(0..<61))
        let item = try XCTUnwrap(controller.layout.table.index(of: "m:40"))
        list.scrollToItem(at: IndexPath(item: item, section: 0), at: .centeredVertically, animated: false)
        try await rest()
        // Low enough for the keyboard to cover it.
        let first = try XCTUnwrap(top("m:43"))
        XCTAssertTrue(try XCTUnwrap(there("row.43")).activate())
        let (_, field) = try await unlockPage()
        XCTAssertTrue(field.becomeFirstResponder())
        for size in [largest, .extraSmall, .large] {
            stage.window.traitOverrides.preferredContentSizeCategory = size
            try await rest()
        }
        try await opens(7) { XCTAssertEqual(try XCTUnwrap(top("m:43"), $0), first, accuracy: 1, $0) }
    }

    func testTheTappedRowStaysOnAPhoneThatWasTurned() async throws {
        try await start()
        try await openLocked(locked(0..<61))
        let item = try XCTUnwrap(controller.layout.table.index(of: "m:40"))
        list.scrollToItem(at: IndexPath(item: item, section: 0), at: .centeredVertically, animated: false)
        try await rest()
        XCTAssertTrue(try XCTUnwrap(there("row.40")).activate())
        _ = try await unlockPage()
        try await stage.turn(.landscapeRight)
        try await rest()
        let before = try XCTUnwrap(top("m:40"))
        try await opens(7) { XCTAssertEqual(try XCTUnwrap(top("m:40"), $0), before, accuracy: 1, $0) }
    }

    func testTheNewestRowStaysAtTheEnd() async throws {
        try await start()
        try await openLocked(locked(0..<61))
        XCTAssertTrue(controller.followsNewest)
        XCTAssertTrue(try XCTUnwrap(there("row.60")).activate())
        try await opens(7) { XCTAssertTrue(controller.followsNewest, $0) }
    }

    /// The person puts the password off: the end of the room is followed as before.
    func testNothingIsHeldOnceThePageWasPutOff() async throws {
        try await start()
        try await openLocked(locked(0..<61))
        XCTAssertTrue(try XCTUnwrap(there("row.55")).activate())
        try await closes("put off")
        try await waitUntil("not held any more") { self.controller.followsNewest }
        let version = try XCTUnwrap(stage.model?.newest).version
        let more = Records.timeline(locked(0..<62), version: version + 1).with(header: header())
        try await stage.publish(more, in: room)
        try await rest()
        XCTAssertNotNil(top("m:61"))
        XCTAssertTrue(controller.followsNewest)
    }

    func testOnlyTheButtonIsDimmedWhileTheKeysLoad() async throws {
        try await start()
        try await openLocked(locked(0..<30))
        func isDimmed(_ id: String) -> Bool? { there(id)?.object.accessibilityTraits.contains(.notEnabled) }
        core(says: .loading)
        try await waitUntil("the button rests") { isDimmed("room.unlock") == true }
        XCTAssertEqual(isDimmed("room.bottom"), false)
        XCTAssertEqual(isDimmed("timeline.unlock"), true)
        XCTAssertEqual(isDimmed("timeline.state"), false)
    }

    /// One that follows in its group is lower than a finger needs: what is left over stands on both sides.
    func testALockedRowStandsInTheMiddleOfItsPlace() async throws {
        try await start()
        try await openLocked(locked(0..<30))
        let cell = try XCTUnwrap(controller.cell("m:29"))
        XCTAssertGreaterThanOrEqual(cell.bounds.height, 43.9)
        let format = UIGraphicsImageRendererFormat()
        format.scale = 1
        let image = UIGraphicsImageRenderer(bounds: cell.bounds, format: format).image { _ in
            cell.drawHierarchy(in: cell.bounds, afterScreenUpdates: true)
        }
        let drawn = try XCTUnwrap(image.cgImage)
        let (width, height) = (drawn.width, drawn.height)
        var bytes = [UInt8](repeating: 255, count: width * height)
        let context = CGContext(
            data: &bytes, width: width, height: height, bitsPerComponent: 8, bytesPerRow: width,
            space: CGColorSpaceCreateDeviceGray(), bitmapInfo: CGImageAlphaInfo.none.rawValue)
        try XCTUnwrap(context).draw(drawn, in: CGRect(x: 0, y: 0, width: width, height: height))
        let dark = (0..<height).filter { line in bytes[line * width..<(line + 1) * width].contains { $0 < 160 } }
        let (first, last) = (try XCTUnwrap(dark.first), try XCTUnwrap(dark.last))
        XCTAssertEqual(CGFloat(first), CGFloat(height - 1 - last), accuracy: 6)
    }

    private func top(_ id: String) -> CGFloat? {
        controller.cell(id).map { $0.convert($0.bounds, to: nil).minY }
    }

    private func firstWhole() -> String? {
        let free = list.bounds.inset(by: list.adjustedContentInset)
        return list.visibleCells.sorted { $0.frame.minY < $1.frame.minY }
            .first { $0.frame.minY >= free.minY && ($0 as? TimelineCell)?.holds?.line.hasPrefix("m:") == true }
            .flatMap { ($0 as? TimelineCell)?.holds?.line }
    }
}

extension Array {
    fileprivate subscript(safe index: Int) -> Element? { indices.contains(index) ? self[index] : nil }
}
