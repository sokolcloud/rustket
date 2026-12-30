import RustketCore

/// What is asked before something of an edit goes for good. It goes with its edit and with the room's page.
public struct EditQuestion: Equatable, Sendable, Identifiable, Unprinted {
    public enum Kind: Sendable {
        /// Whether the changes are thrown away.
        case discard
        /// Whether the message is deleted: its new text is blank.
        case delete
    }

    /// Another one each time. For `RoomModel.answer`.
    public let id: Int
    public let kind: Kind
    /// What is done after a yes.
    let next: EditNext?

    /// Its number among what lies over the room (`OverRoom`), where the others count upwards.
    var over: Int { -id }

    public var title: LocalizedText {
        kind == .discard ? L10n.admin_unsaved_title : L10n.room_composer_delete_title
    }
    public var text: LocalizedText {
        kind == .discard ? L10n.mobile_composer_unsaved_edit : L10n.room_composer_delete_body
    }
    /// It takes something away: in red.
    public var yes: LocalizedText {
        kind == .discard ? L10n.mobile_composer_discard_edit : L10n.room_composer_delete_confirm
    }
    public var no: LocalizedText {
        kind == .discard ? L10n.mobile_composer_keep_editing : L10n.room_composer_cancel
    }

    public static func == (one: EditQuestion, other: EditQuestion) -> Bool { one.id == other.id }
}

/// What a person has chosen while an edit was open, and what needs the field for itself.
enum EditNext: Sendable, Unprinted {
    /// `source`: the text of the message, by the core's word; nil: a changed one of it waits here.
    case edit(String, source: String?, atMs: Int64?)
    case quote(String, atMs: Int64?)

    var message: String {
        switch self {
        case .edit(let id, _, _), .quote(let id, _): id
        }
    }
}

/// What came of a save.
enum EditEnd: Sendable, Unprinted {
    case done
    /// Nothing was sent: the message has another text by now than the one that the edit began with.
    case changedMeanwhile
    /// It is not saved. Nil: nobody is signed in any more, which is said elsewhere.
    case refused(LocalizedText?)
    /// The message is only not loaded here, or was deleted: it is not saved, and which of the two is not known.
    case notFound
    /// Nothing was sent: the message stands above the loaded ones, and the older pages have not brought it.
    case notLoaded
    /// Nobody knows it.
    case unsure

    /// `error`: nil: it is done. `room`: as it is now; `quote`: the message there.
    init(_ error: (any Error)?, send: SendAvailability?, _ message: Quote, in room: () -> TimelineSnapshot) {
        guard let error else {
            self = .done
            return
        }
        if ChangeFailure.mayHaveHappened(error) {
            self = .unsure
        } else if case .refused(.changedMeanwhile)? = (error as? FfiError)?.info().kind {
            self = .changedMeanwhile
        } else {
            self = Self.refused(error, send: send, message, in: room)
        }
    }

    /// Of an error after which nothing has changed, as of the question for the message's text.
    static func refused(
        _ error: any Error, send: SendAvailability?, _ message: Quote, in room: () -> TimelineSnapshot
    ) -> EditEnd {
        if ChangeFailure.isEnd(error) { return .refused(nil) }
        // The core says "gone" of whatever it has not loaded.
        if ChangeFailure.isGone(error), QuoteRules.place(message, in: room()) == .older { return .notFound }
        return .refused(ChangeFailure.why(error, send: send))
    }

    /// Over the field. Nil: there is nothing to say.
    var why: LocalizedText? {
        switch self {
        case .done: return nil
        case .changedMeanwhile: return L10n.mobile_composer_edit_changed
        case .refused(let why): return why
        case .notFound: return L10n.room_timeline_action_failed(action: L10n.room_timeline_act_edit)
        case .notLoaded: return L10n.room_timeline_jump_not_loaded
        case .unsure: return L10n.mobile_composer_edit_maybe_saved
        }
    }

    /// Where no field is seen that it stands over. `isOpen`: the edit is there still.
    func told(isOpen: Bool) -> LocalizedText? {
        // Of what the person has thrown away only that it may stand there all the same.
        guard isOpen else {
            guard case .unsure = self else { return nil }
            return Self.failed(L10n.mobile_action_maybe_done)
        }
        if case .notFound = self { return why }
        return why.map(Self.failed)
    }

    /// Named, since the choice is not on screen any more.
    static func failed(_ why: LocalizedText) -> LocalizedText {
        L10n.mobile_report_failed_why(failed: L10n.room_timeline_act_edit, why: why)
    }
}
