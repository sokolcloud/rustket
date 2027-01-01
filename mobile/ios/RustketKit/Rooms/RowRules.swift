import RustketCore

/// The colour of a badge or dot, loudest first.
public enum BadgeTone: Hashable, CaseIterable, Sendable { case mention, groupMention, thread, unread, muted }

/// 0xRRGGBB.
public struct BadgeColors: Equatable, Sendable {
    public let background: UInt32
    public let content: UInt32
}

/// The sidebar colours of Rocket.Chat's own look, the same in light and dark. Only the quiet badge of a
/// muted room differs.
public enum BadgePalette {
    public static func of(_ tone: BadgeTone, dark: Bool) -> BadgeColors {
        switch tone {
        case .mention: return BadgeColors(background: 0xB43C4C, content: 0xFFFFFF)
        case .groupMention: return BadgeColors(background: 0x955828, content: 0xFFFFFF)
        case .thread: return BadgeColors(background: 0x2C65BA, content: 0xFFFFFF)
        case .unread: return BadgeColors(background: 0x6C737A, content: 0xFFFFFF)
        case .muted:
            return dark
                ? BadgeColors(background: 0x474C55, content: 0xEEF1F5)
                : BadgeColors(background: 0xCBCED1, content: 0x1A1D22)
        }
    }
}

/// The symbol before a room's name.
public enum KindIcon: Hashable, CaseIterable, Sendable {
    case channel, privateGroup, direct, groupDirect, discussion, team, privateTeam, omnichannel
}

/// The quiet marks after a room's name, in the order they are drawn.
public enum RowMark: Hashable, CaseIterable, Sendable {
    case favorite, muted, notSent, waiting, draft, encrypted, invited
}

/// A number on a pill.
public struct Badge: Equatable, Sendable {
    public let count: UInt64
    public let tone: BadgeTone
}

/// What a row draws beside its texts, each from its own field of `RoomRow`.
public struct RowLook: Equatable, Sendable {
    public let kind: KindIcon
    /// The name is bold.
    public let bold: Bool
    public let badge: Badge?
    /// A dot without a number, only without a badge.
    public let dot: BadgeTone?
    /// The partner's, in a direct conversation.
    public let presence: PresenceStatus?
    public let marks: [RowMark]
}

/// What VoiceOver reads of an element.
public struct Spoken: Equatable, Sendable, Unprinted {
    public let label: String
    public let value: String
}

public enum RowRules {
    /// `presence`: whether what is known of people is up to date (`AccountModel.showsPresence`).
    public static func look(_ row: RoomRow, presence: Bool) -> RowLook {
        let indicator = row.indicator
        let badge = indicator.count > 0 ? Badge(count: indicator.count, tone: tone(indicator.variant)) : nil
        let typed = typedMark(row.unsent, hasDraft: row.hasDraft)
        let marks: [(RowMark, Bool)] = [
            (.favorite, row.favorite), (.muted, row.muted), (.notSent, typed == .notSent),
            (.waiting, typed == .waiting), (.draft, typed == .draft), (.encrypted, row.encrypted),
            (.invited, row.invited),
        ]
        return RowLook(
            kind: kind(row.kind), bold: indicator.highlighted, badge: badge,
            dot: badge == nil && indicator.dot ? tone(indicator.variant) : nil,
            presence: presence && row.kind == .direct ? row.dmStatus : nil,
            marks: marks.filter(\.1).map(\.0))
    }

    /// The one mark of what the person typed in the room: a message that needs them, before one that is
    /// sent by itself, before a draft.
    static func typedMark(_ unsent: UnsentMark?, hasDraft: Bool) -> RowMark? {
        switch unsent {
        case .failed?: return .notSent
        case .waiting?: return .waiting
        case nil: return hasDraft ? .draft : nil
        }
    }

    /// Beside the name of an open room: what the list says of it, but the key by the room's own header, which has none
    /// while the question before readable text is open and after a yes to it. Not the draft, which stands in the field.
    /// `header`: nil until it is there.
    public static func marks(_ listed: [RowMark], header: RoomHeader?) -> [RowMark] {
        RowMark.allCases.filter { mark in
            switch mark {
            case .draft: false
            case .encrypted: header?.encryption.marked ?? listed.contains(mark)
            default: listed.contains(mark)
            }
        }
    }

    /// `time`: when the room was last active, as it is shown.
    public static func spoken(_ row: RoomRow, _ look: RowLook, time: String?, texts: Texts) -> Spoken {
        var label = [look.presence.map(presenceText), kindText(look.kind)].compactMap { $0 }.map(texts.resolve)
        label.append(row.name)
        label += look.marks.map { texts.resolve(markText($0)) }
        label += [time, row.preview.map { texts.resolve($0.text) }].compactMap { $0 }
        let value = [look.badge.map(badgeText), look.badge.flatMap { badgeKindText($0.tone) }, unreadText(look)]
        return Spoken(label: joined(label), value: joined(value.compactMap { $0 }.map(texts.resolve)))
    }

    /// Without the empty ones, which would leave a comma.
    static func joined(_ parts: [String]) -> String {
        parts.compactMap(SpokenRules.said).joined(separator: ", ")
    }

    /// Without a variant it is a plain unread.
    static func tone(_ variant: BadgeVariant?) -> BadgeTone {
        switch variant {
        case .mention?: return .mention
        case .groupMention?: return .groupMention
        case .thread?: return .thread
        case .muted?: return .muted
        case .unread?, nil: return .unread
        }
    }

    public static func kind(_ kind: RoomKind) -> KindIcon {
        switch kind {
        case .channel: return .channel
        case .private: return .privateGroup
        case .direct: return .direct
        case .groupDirect: return .groupDirect
        case .discussion: return .discussion
        case .team(let isPrivate): return isPrivate ? .privateTeam : .team
        case .omnichannel: return .omnichannel
        }
    }

    public static func kindText(_ kind: KindIcon) -> LocalizedText {
        switch kind {
        case .channel: return L10n.create_room_kind_channel
        case .privateGroup: return L10n.admin_rooms_t_private
        case .direct: return L10n.create_room_kind_dm
        case .groupDirect: return L10n.mobile_room_kind_group_direct
        case .discussion: return L10n.create_room_kind_discussion
        case .team: return L10n.teams_team
        case .privateTeam: return L10n.mobile_room_kind_private_team
        case .omnichannel: return L10n.sidebar_omnichannel
        }
    }

    public static func markText(_ mark: RowMark) -> LocalizedText {
        switch mark {
        case .favorite: return L10n.mobile_room_mark_favorite
        case .muted: return L10n.mobile_room_mark_muted
        case .notSent: return L10n.mobile_room_mark_not_sent
        case .waiting: return L10n.mobile_uploads_waiting
        case .draft: return L10n.mobile_room_mark_draft
        case .encrypted: return L10n.room_panel_encrypted
        case .invited: return L10n.mobile_room_mark_invited
        }
    }

    /// The number is that of the unread messages whatever the colour, never of mentions.
    static func badgeText(_ badge: Badge) -> LocalizedText {
        L10n.sidebar_rc_unread(count: Int64(clamping: badge.count))
    }

    /// What the colour says: the loudest kind among the unread messages; nil for a quiet one.
    static func badgeKindText(_ tone: BadgeTone) -> LocalizedText? {
        switch tone {
        case .mention: return L10n.mobile_room_mark_mention
        case .groupMention: return L10n.mobile_room_mark_group_mention
        case .thread: return L10n.mobile_room_mark_thread
        case .unread, .muted: return nil
        }
    }

    /// Of an unread row without a number.
    static func unreadText(_ look: RowLook) -> LocalizedText? {
        look.badge == nil && (look.bold || look.dot != nil) ? L10n.mobile_room_mark_unread : nil
    }

    public static func presenceText(_ status: PresenceStatus) -> LocalizedText {
        switch status {
        case .online: return L10n.status_menu_online
        case .away: return L10n.status_menu_away
        case .busy: return L10n.status_menu_busy
        case .offline: return L10n.room_panel_status_offline
        }
    }
}
