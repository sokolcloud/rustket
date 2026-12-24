import Foundation
import RustketCore

@testable import RustketKit

extension Records {
    static func header(_ name: String = "general", body: EncryptedBody? = nil) -> RoomHeader {
        RoomHeader(
            name: name, kind: .channel, avatarUrl: "", topic: nil, send: .allowed, canReact: true, dmStatus: nil,
            threads: true, threadsUnread: nil, unreadThreads: [], upload: .allowed, uploadMaxBytes: nil, join: nil,
            detailsDigest: 0,
            encryption: RoomEncryption(
                encrypted: body != nil, key: .off, body: body, sending: .off, canToggle: false, canResetKey: false,
                filesEncrypted: false),
            videoCall: nil)
    }

    /// `text` counts for the revision, as in the facade.
    static func message(
        _ id: String, at ms: Int64 = 0, revision: UInt64 = 1, text: String = "", body: MessageBody? = nil,
        follows: Bool = false
    ) -> MessageRow {
        MessageRow(
            id: id, revision: revision, tsMs: ms,
            author: Author(userId: "u", username: "leo", name: "Leo", avatarUrl: nil, isMe: false),
            body: body ?? .system(text: L10n.mobile_text(text: text)), edited: false,
            thread: nil, tmid: nil, inThread: nil,
            attachments: [], moreAttachments: 0, partHidden: false, reactions: [], moreReactions: 0, delivery: .sent,
            ephemeral: false, followsPrevious: follows)
    }

    static func timeline(
        _ rows: [MessageRow] = [], rid: String = "general", epoch: UInt64 = 1, version: UInt64 = 1,
        name: String = "general", more: Bool = false, loading: Bool = false, loaded: Bool = true,
        error: ErrorInfo? = nil,
        divider: String? = nil, typing: LocalizedText? = nil, saved: Bool = false, body: EncryptedBody? = nil
    ) -> TimelineSnapshot {
        TimelineSnapshot(
            rid: rid, epoch: epoch, version: version, header: header(name, body: body), rows: rows, hasMoreBefore: more,
            loadingBefore: loading, firstPageLoaded: loaded, historyError: error, unreadDividerId: divider,
            typing: typing, reading: .notWaiting, firstUnreadId: nil, thread: nil, savedRows: saved)
    }

    /// The same timeline with somebody typing, so that a test sees when it is drawn.
    static func marked(_ timeline: TimelineSnapshot, typing: LocalizedText) -> TimelineSnapshot {
        Records.timeline(
            timeline.rows, rid: timeline.rid, epoch: timeline.epoch, name: timeline.header.name,
            more: timeline.hasMoreBefore, loading: timeline.loadingBefore, loaded: timeline.firstPageLoaded,
            error: timeline.historyError, divider: timeline.unreadDividerId, typing: typing, saved: timeline.savedRows)
    }

    /// Of the same content as another one with the same number.
    static func context(_ number: Int = 0) -> RowContext {
        RowRecords.context(me: number == 0 ? "maya" : "reader-\(number)")
    }

    /// 21 December 2026, 12:00 UTC, the clock of the mock's scenes.
    static let noon = Date(timeIntervalSince1970: 1_797_854_400)

    static func setting(
        _ context: RowContext = Records.context(), zone: TimeZone = .gmt, now: Date = Records.noon
    ) -> TimelineSetting {
        TimelineSetting(zone: zone, now: { now }, rows: { _ in context })
    }
}
