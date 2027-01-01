import Foundation
import RustketCore

@testable import RustketKit

extension Records {
    /// The name is not the id: a test sees which of the two is shown.
    static func header(
        _ name: String = "Lounge", body: EncryptedBody? = nil, send: SendAvailability = .allowed,
        join: JoinOffer? = nil, encrypted: Bool = false, sending: SendEncryption? = nil, marked: Bool = false,
        canReact: Bool = true, threads: Bool = true, unreadThreads: [String] = [], mark: Indicator? = nil,
        search: SearchBlock? = nil, upload: UploadAvailability = .allowed, maxBytes: UInt64? = nil,
        filesEncrypted: Bool = false, kind: RoomKind = .channel
    ) -> RoomHeader {
        // As the facade does it, where a test does not say it.
        let sending = sending ?? (encrypted && send == .allowed ? .encrypted : .off)
        return RoomHeader(
            name: name, kind: kind, avatarUrl: "", topic: nil, send: send, canReact: canReact, dmStatus: nil,
            threads: threads, threadsUnread: mark, unreadThreads: unreadThreads, upload: upload,
            uploadMaxBytes: maxBytes,
            join: join, detailsDigest: 0,
            encryption: RoomEncryption(
                encrypted: encrypted || body != nil, key: .off, body: body, sending: sending, canToggle: false,
                canResetKey: false,
                filesEncrypted: filesEncrypted, marked: marked, search: search),
            videoCall: nil)
    }

    /// `text` counts for the revision, as in the facade.
    static func message(
        _ id: String, at ms: Int64 = 0, revision: UInt64 = 1, text: String = "", body: MessageBody? = nil,
        follows: Bool = false, mine: Bool = false, delivery: Delivery = .sent,
        maybeSent: Bool = false, ephemeral: Bool = false, reactions: [ReactionStub] = [],
        thread: ThreadSummary? = nil, tmid: String? = nil, inThread: String? = nil, threadUnsent: UnsentMark? = nil,
        attachments: [Attachment] = [], collapsed: Collapsed? = nil
    ) -> MessageRow {
        MessageRow(
            id: id, revision: revision, tsMs: ms,
            author: Author(userId: "u", username: "leo", name: "Leo", avatarUrl: nil, isMe: mine),
            body: body
                ?? (attachments.isEmpty ? .system(text: L10n.mobile_text(text: text)) : RowRecords.plain("words")),
            edited: false,
            thread: thread, tmid: tmid, inThread: inThread,
            attachments: attachments, moreAttachments: 0, partHidden: false, reactions: reactions, moreReactions: 0,
            delivery: delivery,
            ephemeral: ephemeral, collapsed: collapsed, followsPrevious: follows, maybeSent: maybeSent,
            threadUnsent: threadUnsent)
    }

    static func timeline(
        _ rows: [MessageRow] = [], rid: String = "general", epoch: UInt64 = 1, name: String = "Lounge",
        more: Bool = false, loading: Bool = false, loaded: Bool = true, error: ErrorInfo? = nil,
        divider: String? = nil, typing: LocalizedText? = nil, saved: Bool = false, body: EncryptedBody? = nil,
        reading: RoomReading = .notWaiting, first: String? = nil, version: UInt64 = 1, viewing: UInt64 = 1,
        send: SendAvailability = .allowed, join: JoinOffer? = nil, encrypted: Bool = false, from: Int64? = nil,
        thread: ThreadInfo? = nil, kind: RoomKind = .channel, header given: RoomHeader? = nil
    ) -> TimelineSnapshot {
        TimelineSnapshot(
            rid: rid, epoch: epoch, version: version,
            header: given
                ?? header(name, body: body, send: send, join: join, encrypted: encrypted, kind: kind),
            rows: rows, hasMoreBefore: more, loadingBefore: loading, firstPageLoaded: loaded, historyError: error,
            unreadDividerId: divider, typing: typing, reading: reading, firstUnreadId: first, thread: thread,
            savedRows: saved,
            viewing: viewing, loadedFromMs: from)
    }

    /// The same timeline with somebody typing, so that a test sees when it is drawn.
    static func marked(_ timeline: TimelineSnapshot, typing: LocalizedText) -> TimelineSnapshot {
        Records.timeline(
            timeline.rows, rid: timeline.rid, epoch: timeline.epoch, name: timeline.header.name,
            more: timeline.hasMoreBefore, loading: timeline.loadingBefore, loaded: timeline.firstPageLoaded,
            error: timeline.historyError, divider: timeline.unreadDividerId, typing: typing, saved: timeline.savedRows,
            reading: timeline.reading, first: timeline.firstUnreadId, version: timeline.version,
            viewing: timeline.viewing, send: timeline.header.send, join: timeline.header.join,
            from: timeline.loadedFromMs, thread: timeline.thread)
    }

    static func summary(_ replies: UInt64 = 1, following: FollowState = .notFollowing) -> ThreadSummary {
        ThreadSummary(replies: replies, lastReplyMs: 0, participants: [], following: following, unread: nil)
    }

    /// Of a thread's page. Its first message is there unless `error` says why it is not, it is still `waiting`, or the
    /// room `hides` it.
    static func thread(
        _ id: String, parent: MessageRow? = nil, waiting: Bool = false, hides: Bool = false, error: ErrorInfo? = nil,
        title: String? = "The plan", replies: UInt64 = 1, following: FollowState? = .notFollowing,
        also: Bool? = false
    ) -> ThreadInfo {
        ThreadInfo(
            tmid: id, parent: waiting || hides || error != nil ? nil : parent ?? message(id), parentError: error,
            title: title.map { L10n.mobile_text(text: $0) } ?? L10n.room_panel_thread, replies: replies,
            following: following, alsoSendDefault: also, parentLoading: waiting)
    }

    static func numbered(
        _ timeline: TimelineSnapshot, _ viewing: UInt64, thread: ThreadInfo? = nil
    ) -> TimelineSnapshot {
        TimelineSnapshot(
            rid: timeline.rid, epoch: timeline.epoch, version: timeline.version, header: timeline.header,
            rows: timeline.rows, hasMoreBefore: timeline.hasMoreBefore, loadingBefore: timeline.loadingBefore,
            firstPageLoaded: timeline.firstPageLoaded, historyError: timeline.historyError,
            unreadDividerId: timeline.unreadDividerId, typing: timeline.typing, reading: timeline.reading,
            firstUnreadId: timeline.firstUnreadId, thread: timeline.thread ?? thread, savedRows: timeline.savedRows,
            viewing: viewing, loadedFromMs: timeline.loadedFromMs)
    }

    /// The same timeline with other rows or another header.
    static func changed(
        _ timeline: TimelineSnapshot, rows: [MessageRow]? = nil, header: RoomHeader? = nil,
        thread: ThreadInfo? = nil
    ) -> TimelineSnapshot {
        TimelineSnapshot(
            rid: timeline.rid, epoch: timeline.epoch, version: timeline.version + 1, header: header ?? timeline.header,
            rows: rows ?? timeline.rows, hasMoreBefore: timeline.hasMoreBefore, loadingBefore: timeline.loadingBefore,
            firstPageLoaded: timeline.firstPageLoaded, historyError: timeline.historyError,
            unreadDividerId: timeline.unreadDividerId, typing: timeline.typing, reading: timeline.reading,
            firstUnreadId: timeline.firstUnreadId, thread: thread ?? timeline.thread, savedRows: timeline.savedRows,
            viewing: timeline.viewing, loadedFromMs: timeline.loadedFromMs)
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
