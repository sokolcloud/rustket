/// Where the person wants the list of a room to be: what they wished last holds. A tap on "Send" is the wish to be at its
/// end, made at the tap, though the list goes there only once the message is there.
struct ListWishes {
    /// A moment between two wishes.
    struct Moment {
        fileprivate let number: Int
    }

    private var last = 0
    /// Of the last tap on "Send".
    private var send = 0
    /// Of the last send whose list went to its end.
    private var done = 0

    var now: Moment { Moment(number: last) }

    /// The person goes elsewhere, or stays where a finger holds the list.
    mutating func elsewhere() { last += 1 }

    mutating func sends() {
        last += 1
        send = last
    }

    /// The message is there. False: the person has wished something else since the tap.
    mutating func sent() -> Bool {
        guard send > 0, send == last else { return false }
        done = send
        return true
    }

    /// The list went to its end for a message that was sent later.
    func areOver(since moment: Moment) -> Bool { done > moment.number }
}
