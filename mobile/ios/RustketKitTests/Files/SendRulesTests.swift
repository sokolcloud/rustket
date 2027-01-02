import RustketCore
import XCTest

@testable import RustketKit

/// The rules for files that are sent, which Android has too. `sheet` is in `SendSheetTests`.
final class SendRulesTests: XCTestCase {
    /// Stricter than the table: a button that only waits for the keys stands in an encrypted room, which has none on the
    /// iPhone yet.
    func testTheButtonBesideTheField() throws {
        let cases = try FilesTable.read().button
        for one in cases {
            let header = Records.header(send: one.send.value, upload: one.upload.value)
            XCTAssertEqual(AttachRules.mayAttach(header, isEditing: one.editing), one.takesTap, one.name)
        }
        let waiting = cases.filter { $0.shown != $0.takesTap }
        XCTAssertEqual(waiting.map(\.name), ["the room's keys load: off, not away"])
        XCTAssertEqual(Set(cases.map(\.upload)), Set(FilesTable.Upload.allCases))
    }

    /// Stricter than the table: the iPhone sends no files into an encrypted room yet, which has its field.
    func testNoButtonWithoutAFieldNorInAnEncryptedRoom() {
        XCTAssertFalse(AttachRules.mayAttach(nil, isEditing: false))
        XCTAssertFalse(
            AttachRules.mayAttach(
                Records.header(encrypted: true, sending: .encrypted, filesEncrypted: true), isEditing: false))
        XCTAssertFalse(
            AttachRules.mayAttach(
                Records.header(send: .askUnencrypted(why: .roomOff, keyLocked: false)), isEditing: false))
    }

    func testHowFilesGoOutOfARoom() throws {
        let cases = try FilesTable.read().route
        for one in cases {
            let route = FileRoute.of(one.header)
            XCTAssertEqual(FilesTable.Goes(route), one.goes, one.name)
            let why: String? = if case .refused(let why) = route { why.key } else { nil }
            XCTAssertEqual(why, one.why, one.name)
        }
        XCTAssertEqual(Set(cases.map(\.goes)), Set(FilesTable.Goes.allCases))
    }

    func testWhatATapAgreesTo() throws {
        let cases = try FilesTable.read().yes
        for one in cases {
            let yes = SendYes(one.route, why: one.why, sending: one.sending.value)
            XCTAssertEqual(yes.isUnencrypted, one.unencrypted, one.name)
            XCTAssertEqual(yes.isReadable, one.readable, one.name)
        }
        XCTAssertFalse(cases.isEmpty)
    }

    func testTheKindOfAFile() throws {
        for one in try FilesTable.read().types {
            XCTAssertEqual(FileTypes.symbol(one.given), one.kind, one.name)
            XCTAssertEqual(FileTypes.isDrawn(one.given), one.small, one.name)
        }
    }

    func testARowOfTheStrip() throws {
        let cases = try FilesTable.read().strip
        let context = Records.context()
        for one in cases {
            let line = UploadLine(row: one.row, limit: one.limit, isBusy: false)
            let shows: FilesTable.StripCase.Shows =
                switch line.shows {
                case .waiting: .waiting
                case .progress: .progress
                case .failed: .failed
                }
            XCTAssertEqual(shows, one.shows, one.name)
            XCTAssertEqual(line.percent, one.percent, one.name)
            XCTAssertEqual(line.shows == .failed ? line.text(in: context)?.key : nil, one.key, one.name)
            XCTAssertEqual(line.behind?.key, one.behind, one.name)
            XCTAssertEqual(line.asks, one.row.asks, one.name)
        }
        XCTAssertEqual(Set(cases.map(\.shows)), Set(FilesTable.StripCase.Shows.allCases))
    }

    func testWhatStandsUnderANameOnItsWay() {
        let context = Records.context()
        func text(_ state: UploadState, size: UInt64 = 1000) -> LocalizedText? {
            UploadLine(
                row: UploadRow(id: "u", name: "a", size: size, sent: 500, state: state, asks: false, maybeSent: false),
                limit: nil, isBusy: false
            ).text(in: context)
        }
        XCTAssertEqual(text(.waiting), L10n.mobile_uploads_waiting)
        XCTAssertEqual(text(.uploading), L10n.mobile_uploads_progress(percent: "50"))
        XCTAssertNil(text(.uploading, size: 0))
    }

    func testWhatIsSaidOfFilesThatWereCutOff() throws {
        let cases = try FilesTable.read().cut
        for one in cases {
            let files = one.files.enumerated().map {
                CutUpload(rid: "r\($0.offset)", tmid: nil, roomName: $0.element.room, file: $0.element.file)
            }
            let expected: LocalizedText? =
                switch (one.key, one.count, one.file, one.rooms) {
                case (nil, nil, nil, nil): nil
                case ("mobile.uploads.cut_file"?, nil, let file?, let room?):
                    L10n.mobile_uploads_cut_file(file: file, room: room)
                case ("mobile.uploads.cut"?, let count?, nil, let rooms?):
                    L10n.mobile_uploads_cut(count: count, rooms: rooms)
                case ("mobile.uploads.cut_unknown"?, let count?, nil, nil):
                    L10n.mobile_uploads_cut_unknown(count: count)
                default: throw Unknown(what: "cut")
                }
            XCTAssertEqual(CutWords.of(files), expected, one.name)
        }
        XCTAssertEqual(Set(cases.compactMap(\.key)).count, 3)
    }

    func testTheLargestFile() {
        XCTAssertEqual(AttachRules.limit(nil), 2 << 30)
        XCTAssertEqual(AttachRules.limit(Records.header(maxBytes: 500)), 500)
        XCTAssertEqual(AttachRules.limit(Records.header(maxBytes: 5 << 30)), 2 << 30)
    }

    func testWhatIsCleaned() {
        XCTAssertEqual(FileSource.allCases.filter { !$0.isCleaned }, [.files])
    }

    func testTheNameOfAFileInAnotherForm() {
        XCTAssertEqual(CopyName.with(ending: "jpg", "IMG_1.HEIC"), "IMG_1.jpg")
        XCTAssertEqual(CopyName.with(ending: "MP4", "a.b.mov"), "a.b.mp4")
        XCTAssertEqual(CopyName.with(ending: "jpg", "photo"), "photo.jpg")
        XCTAssertEqual(CopyName.with(ending: "../x", "photo.heic"), "photo.heic")
        XCTAssertEqual(CopyName.with(ending: "jpg", String(repeating: "x", count: 197) + ".x").utf8.count, 200)
    }

    func testWhyAFileCannotBeSent() {
        let size: (UInt64) -> String? = { "\($0) B" }
        let expected: [(FileProblem, LocalizedText)] = [
            (.init(.unreadable), L10n.mobile_send_files_read_failed),
            (.init(.unclean), L10n.mobile_send_files_unclean),
            (.init(.noRoom), L10n.mobile_send_files_no_room),
            (.empty, L10n.room_composer_upload_empty),
            (.tooLarge(max: 5), L10n.room_composer_upload_too_large(max: "5 B")),
        ]
        for (problem, text) in expected { XCTAssertEqual(problem.text(size: size), text) }
        XCTAssertEqual(FileProblem.tooLarge(max: 5).text { _ in nil }, L10n.mobile_refusal_file_too_large)
    }
}
