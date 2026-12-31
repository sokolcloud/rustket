import RustketCore

/// How something that was done to a person has ended.
struct PersonEnd: Equatable, Sendable, Unprinted {
    let line: LocalizedText
    /// In the colour of errors, and told also when the card is gone.
    var isError = true
    var readsAgain = false
    /// The person or the room is not there any more: what can be done to a member leaves the card.
    var isGone = false
    /// The list of the room's members is out of date.
    var changesMembers = false
    /// Said in place of `line` once the card was read again and shows the block, or its end, as done.
    var shown: LocalizedText?
    /// Told also when the card is gone, although nothing failed.
    var isTold = false
}

enum MemberRules {
    /// `hasRoom`: the card was opened from one; `isGone`: see `PersonEnd`.
    static func offered(_ card: UserCard, hasRoom: Bool, isGone: Bool) -> [MemberAction] {
        let isThere = hasRoom && !isGone
        let block = isOfAccount(card) ? card.blocking.action : isThere ? card.block : .notOffered
        return (isThere ? card.member.map(ofMember) ?? [] : []) + self.block(block)
    }

    /// Blocking goes by the account, not by the direct message that the card was opened from.
    static func isOfAccount(_ card: UserCard) -> Bool { card.block == .notOffered }

    private static func ofMember(_ member: MemberActions) -> [MemberAction] {
        var all = role(member.owner, .setOwner, .removeOwner)
        all += role(member.moderator, .setModerator, .removeModerator)
        all += role(member.leader, .setLeader, .removeLeader)
        switch member.mute {
        case .mute: all.append(.mute)
        case .unmute: all.append(.unmute)
        // The core does not know which.
        case .either: all += [.mute, .unmute]
        case .notOffered: break
        }
        if member.remove { all.append(.remove) }
        switch member.ignore {
        case .ignore: all.append(.ignore)
        case .unignore: all.append(.unignore)
        case .notOffered: break
        }
        return all
    }

    private static func role(_ role: RoleAction, _ set: MemberAction, _ remove: MemberAction) -> [MemberAction] {
        switch role {
        case .set: return [set]
        case .remove: return [remove]
        case .notOffered: return []
        }
    }

    private static func block(_ block: BlockAction) -> [MemberAction] {
        switch block {
        case .block: return [.block]
        case .unblock: return [.unblock]
        case .notOffered: return []
        }
    }

    /// `inTeam`: the room is a team's main one.
    static func label(_ action: MemberAction, inTeam: Bool = false) -> LocalizedText {
        switch action {
        case .setOwner: return L10n.room_panel_set_owner
        case .removeOwner: return L10n.room_panel_unset_owner
        case .setModerator: return L10n.room_panel_set_moderator
        case .removeModerator: return L10n.room_panel_unset_moderator
        case .setLeader: return L10n.room_panel_set_leader
        case .removeLeader: return L10n.room_panel_unset_leader
        case .mute: return L10n.room_panel_mute_user
        case .unmute: return L10n.room_panel_unmute_user
        case .remove: return inTeam ? L10n.room_panel_remove_from_team : L10n.room_panel_remove_from_room
        case .ignore: return L10n.room_panel_ignore
        case .unignore: return L10n.room_panel_unignore
        case .block: return L10n.moderation_block
        case .unblock: return L10n.moderation_unblock
        }
    }

    static func isDestructive(_ action: MemberAction) -> Bool { action == .remove || action == .block }

    static func done(_ action: MemberAction, _ user: String) -> LocalizedText {
        switch action {
        case .setOwner: return L10n.room_panel_done_set_owner(user: user)
        case .removeOwner: return L10n.room_panel_done_unset_owner(user: user)
        case .setModerator: return L10n.room_panel_done_set_moderator(user: user)
        case .removeModerator: return L10n.room_panel_done_unset_moderator(user: user)
        case .setLeader: return L10n.room_panel_done_set_leader(user: user)
        case .removeLeader: return L10n.room_panel_done_unset_leader(user: user)
        case .mute: return L10n.room_panel_done_muted(user: user)
        case .unmute: return L10n.room_panel_done_unmuted(user: user)
        case .remove: return L10n.room_panel_done_removed(user: user)
        case .ignore: return L10n.room_panel_done_ignored(user: user)
        case .unignore: return L10n.room_panel_done_unignored(user: user)
        case .block: return L10n.moderation_done_blocked(user: user)
        case .unblock: return L10n.moderation_done_unblocked(user: user)
        }
    }

    /// Nil: it is done without asking. `room`: its name; nil: it has none.
    static func question(_ action: MemberAction, _ card: UserCard, user: String, room: String?) -> LocalizedText? {
        switch action {
        case .setOwner:
            guard let room else {
                return L10n.mobile_member_confirm_owner(room: L10n.mobile_member_this_room_from, user: user)
            }
            return L10n.mobile_member_confirm_owner(room: room, user: user)
        case .mute:
            guard let room else { return L10n.room_panel_confirm_mute(room: L10n.mobile_member_this_room, user: user) }
            return L10n.room_panel_confirm_mute(room: room, user: user)
        case .remove:
            guard let room else {
                return L10n.room_panel_confirm_remove(room: L10n.mobile_member_this_room_from, user: user)
            }
            return L10n.room_panel_confirm_remove(room: room, user: user)
        case .block:
            guard isOfAccount(card) else { return L10n.moderation_confirm_block(user: user) }
            return card.blocking.ignores
                ? L10n.mobile_block_confirm_here(user: user) : L10n.mobile_block_confirm(user: user)
        default: return nil
        }
    }

    /// `error`: nil: it is done.
    static func end(_ action: MemberAction, _ user: String, _ error: (any Error)?) -> PersonEnd {
        guard let error else {
            return PersonEnd(
                line: done(action, user), isError: false, readsAgain: true, isGone: action == .remove,
                changesMembers: true)
        }
        if ChangeFailure.mayHaveHappened(error) {
            return PersonEnd(line: L10n.mobile_member_may_have_happened, readsAgain: true, changesMembers: true)
        }
        switch (error as? FfiError)?.info().kind {
        case .refused(.notInRoom): return PersonEnd(line: L10n.mobile_refusal_not_in_room, isGone: true)
        case .refused(.lastOwner): return PersonEnd(line: L10n.mobile_refusal_member_last_owner, readsAgain: true)
        case .refused: return PersonEnd(line: Sentences.inRoom(error), readsAgain: true)
        case .notConnected: return PersonEnd(line: L10n.mobile_admin_not_connected)
        case .unknownRoom: return PersonEnd(line: L10n.mobile_room_closed_gone, isGone: true)
        default: return PersonEnd(line: Sentences.inRoom(error))
        }
    }

    /// Of `blockPerson`.
    static func end(ofBlock action: MemberAction, _ user: String, _ outcome: BlockOutcome) -> PersonEnd {
        if let failed = outcome.failed {
            let isOpen = failed.mayHaveHappened()
            let line =
                isOpen
                ? L10n.mobile_block_half_unknown(user: user)
                : L10n.mobile_block_half(user: user, why: Sentences.inRoom(failed))
            return PersonEnd(line: line, readsAgain: true, shown: L10n.mobile_block_done_here(user: user))
        }
        let line =
            switch outcome.ignore {
            case .ignored: L10n.mobile_block_done_here(user: user)
            case .refused: L10n.mobile_block_done_not_here(user: user)
            case .notAsked: done(action, user)
            }
        return PersonEnd(line: line, isError: false, readsAgain: true, isTold: outcome.ignore == .refused)
    }

    static func end(ofBlock action: MemberAction, _ user: String, error: any Error) -> PersonEnd {
        if ChangeFailure.mayHaveHappened(error) {
            return PersonEnd(line: L10n.mobile_block_unknown(user: user), readsAgain: true, shown: done(action, user))
        }
        switch (error as? FfiError)?.info().kind {
        // The direct message is gone, not the card's room.
        case .unknownRoom: return PersonEnd(line: L10n.mobile_member_may_have_happened, readsAgain: true)
        // One may have been made for the block.
        case .notConnected where action == .block: return PersonEnd(line: L10n.mobile_invite_not_connected)
        default:
            var end = end(action, user, error)
            end.isGone = false
            return end
        }
    }

    /// Of a block and of its end.
    static func opposite(_ action: MemberAction) -> MemberAction? {
        switch action {
        case .block: return .unblock
        case .unblock: return .block
        default: return nil
        }
    }
}
