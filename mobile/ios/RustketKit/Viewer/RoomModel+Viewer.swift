import RustketCore

/// Whether something of a room lies over its list that `OverRoom` does not have.
@MainActor
final class RoomCover {
    var isOver = false
}

/// The files and the viewer of a room.
extension RoomModel {
    /// A page, a sheet or a question lies over the messages.
    public var isCovered: Bool { isOverMessages || sheet.isOpen }

    /// Something of a message lies there; the files that are chosen are no such thing.
    public var isOverMessages: Bool { over != nil || viewer != nil || files.handed != nil }

    /// Opens the viewer at a picture of a drawn row, also at one in a quote, which is shown alone. False: it is not there,
    /// or has no whole file. In place of what lay over the messages.
    @discardableResult
    public func openPicture(_ place: FilePlace) -> Bool {
        guard calls != nil, phase == .open, !isUnderPerson, !saysGone(place) else { return false }
        guard let face = drawnFace(place.message), let atMs = time(of: place.message),
            let picture = PictureRow.picture(place, of: face, atMs: atMs)
        else { return false }
        acts()
        laid = nil
        files.close()
        overs += 1
        viewer = ViewerModel(
            number: overs, picture, in: pictureRow(), downloads: files.account.downloads, disk: files.account.disk,
            fresh: { [weak self] in self?.file(like: $0.file, at: $0.place) },
            loadOlder: { [weak self] in self?.loadOlder() })
        return true
    }

    /// The message of a file was deleted since it was drawn, and that is said.
    func saysGone(_ place: FilePlace) -> Bool { saysGone(place.message, atMs: time(of: place.message)) }

    /// The page of the viewer has gone, and the sheet over it with it. `number`: only this one's.
    public func closeViewer(_ number: Int? = nil) {
        guard let viewer, number == nil || viewer.number == number else { return }
        files.close()
        self.viewer = nil
    }

    /// As the core has it now, also when that is not drawn yet.
    func file(at place: FilePlace) -> MessageFile? {
        guard let row = newest?.row(place.message),
            row.attachments.indices.contains(place.number)
        else { return nil }
        return MessageFile(row.attachments[place.number], number: place.number)
    }

    /// The same file as its message has it now: an edit can give it another number, and a new key another address.
    func file(like file: MessageFile, at place: FilePlace) -> MessageFile? {
        guard let row = newest?.row(place.message) else { return nil }
        let same = row.attachments.enumerated()
            .compactMap { MessageFile($0.element, number: $0.offset) }
            .filter { $0.isSame(as: file) }
        return same.first { $0.number == place.number } ?? same.first
    }

    /// The person is still where they asked for a file: at this picture of this viewer, or without one at the messages.
    func isBeforeEyes(viewer number: Int?, _ place: FilePlace, _ file: MessageFile) -> Bool {
        guard calls != nil, isAppInFront(), over == nil, files.handed == nil, viewer?.number == number else {
            return false
        }
        guard let shown = viewer?.place else { return !reading.isUnderSomething }
        return !shown.isGone && shown.picture.place.message == place.message && shown.picture.file.isSame(as: file)
    }

    func coverChanged() {
        cover.isOver = viewer != nil || files.handed != nil || sheet.isOpen || isUnderSystem
        // The keyboard would open late, when it has gone.
        if cover.isOver { writing.fieldHasFocus() }
        reading.refresh()
        // A message or a file that has failed under it is told now.
        writing.refresh()
        uploads.refresh()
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
        let picture = viewer.picture
        let isCutOut =
            newest?.row(picture.place.message) != nil
            && file(like: picture.file, at: picture.place) == nil
        viewer.follow(
            pictureRow(), isGone: isCutOut || isDeleted(picture.place.message, atMs: picture.atMs))
    }
}
