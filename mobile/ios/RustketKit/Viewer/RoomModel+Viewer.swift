import RustketCore

/// Whether something of a room lies over its list that `OverRoom` does not have.
@MainActor
final class RoomCover {
    var isOver = false
}

/// The files and the viewer of a room.
extension RoomModel {
    /// A page, a sheet or a question lies over the messages.
    public var isCovered: Bool { over != nil || viewer != nil || files.handed != nil }

    /// Opens the viewer at a picture of a drawn row, also at one in a quote, which is shown alone. False: it is not there,
    /// or has no whole file. In place of what lay over the messages.
    @discardableResult
    public func openPicture(_ place: FilePlace) -> Bool {
        guard calls != nil, phase == .open, !saysGone(place) else { return false }
        guard let face = drawnFace(place.message), let atMs = time(of: place.message),
            let picture = PictureRow.picture(place, of: face, atMs: atMs)
        else { return false }
        acts()
        laid = nil
        files.close()
        overs += 1
        viewer = ViewerModel(
            number: overs, picture, in: pictureRow(), downloads: files.account.downloads, disk: files.account.disk,
            fresh: { [weak self] in self?.file(at: $0) }, loadOlder: { [weak self] in self?.loadOlder() })
        return true
    }

    /// The message of a file was deleted since it was drawn, and that is said.
    func saysGone(_ place: FilePlace) -> Bool { saysGone(place.message, atMs: time(of: place.message)) }

    /// The page of the viewer has gone. `number`: only this one's.
    public func closeViewer(_ number: Int? = nil) {
        if let viewer, number == nil || viewer.number == number { self.viewer = nil }
    }

    /// As the core has it now, also when that is not drawn yet.
    func file(at place: FilePlace) -> MessageFile? {
        guard let row = newest?.rows.first(where: { $0.id == place.message }),
            row.attachments.indices.contains(place.number)
        else { return nil }
        return MessageFile(row.attachments[place.number], number: place.number)
    }

    /// The person is still where they asked for a file: in this viewer, or without one at the messages.
    func isBeforeEyes(viewer number: Int?) -> Bool {
        guard calls != nil, isAppInFront(), over == nil, files.handed == nil, viewer?.number == number else {
            return false
        }
        return number != nil || !reading.isUnderSomething
    }

    func coverChanged() {
        cover.isOver = viewer != nil || files.handed != nil
        reading.refresh()
    }

    /// Of the messages as they are drawn.
    func pictureRow() -> PictureRow {
        let pictures = view.lines.flatMap { line -> [ViewerPicture] in
            guard line.isMessage, case .message(let row)? = view.item(line.id) else { return [] }
            let face = row.face(startsGroup: true, showsAnyway: line.showsAnyway, showsSpoilers: line.opensSpoilers)
            return PictureRow.pictures(of: face, in: row.id, atMs: row.atMs)
        }
        // The first message of a thread is there before all of its replies are.
        let gap = pictures.prefix { $0.place.message == chat.thread }.count
        return PictureRow(pictures: pictures, older: olderPictures, gap: gap, fromMs: drawnFromMs)
    }

    /// With each change of the lines or of the page that is asked for.
    func followViewer() {
        guard let viewer else { return }
        viewer.follow(pictureRow(), isDeleted: isDeleted(viewer.picture.place.message, atMs: viewer.picture.atMs))
    }
}
