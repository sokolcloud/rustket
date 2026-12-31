import Foundation
import RustketCore

/// The size at which a picture lies in the viewer, and how far its middle is from that of the screen, in points.
public struct ViewerZoom: Equatable, Sendable {
    /// 1: the whole picture is in the viewer.
    public private(set) var scale: Double
    public private(set) var x, y: Double

    public static let whole = ViewerZoom(scale: 1, x: 0, y: 0)

    public static let most = 8.0
    static let double = 2.5
    /// Of one step for VoiceOver.
    static let step = 0.5

    init(scale: Double, x: Double, y: Double) { (self.scale, self.x, self.y) = (scale, x, y) }

    /// Not when it is so by less than anybody sees.
    public var isZoomed: Bool { scale > 1.001 }

    /// To a half, for the ear.
    var times: Double { (scale * 2).rounded() / 2 }
}

/// What a person's fingers and VoiceOver make of a zoom. All sizes are in points.
public struct ZoomRules: Equatable, Sendable {
    /// Of the viewer.
    let box: CGSize
    /// Of the whole picture in it.
    let fitted: CGSize

    /// `picture`: of any unit; only its shape counts.
    public init(picture: CGSize, box: CGSize) {
        self.box = box
        let isThere = [picture.width, picture.height, box.width, box.height].allSatisfy { $0 > 0 && $0.isFinite }
        let scale = isThere ? min(box.width / picture.width, box.height / picture.height) : 0
        fitted = CGSize(width: picture.width * scale, height: picture.height * scale)
    }

    /// No empty band beside a picture that is wider than the viewer; a smaller one stands in the middle.
    private func within(_ zoom: ViewerZoom) -> ViewerZoom {
        func side(_ value: Double, _ fitted: Double, _ box: Double) -> Double {
            let most = max(0, (fitted * zoom.scale - box) / 2)
            return min(max(value, -most), most) + 0
        }
        return ViewerZoom(
            scale: zoom.scale, x: side(zoom.x, fitted.width, box.width), y: side(zoom.y, fitted.height, box.height))
    }

    /// Two fingers: larger by `factor` around their middle `at`, from the viewer's upper left corner, which has moved by
    /// `by`. The point under them stays there.
    public func pinched(
        _ zoom: ViewerZoom, by factor: Double, at: CGPoint, moved by: CGSize = CGSize()
    ) -> ViewerZoom {
        guard factor.isFinite, factor > 0 else { return zoom }
        let scale = min(max(zoom.scale * factor, 1), ViewerZoom.most)
        let grown = scale / zoom.scale
        let (x, y) = (at.x - box.width / 2, at.y - box.height / 2)
        return within(
            ViewerZoom(
                scale: scale, x: x - grown * (x - zoom.x) + by.width, y: y - grown * (y - zoom.y) + by.height))
    }

    /// One finger over a picture that is zoomed.
    public func moved(_ zoom: ViewerZoom, by: CGSize) -> ViewerZoom {
        within(ViewerZoom(scale: zoom.scale, x: zoom.x + by.width, y: zoom.y + by.height))
    }

    public func doubleTapped(_ zoom: ViewerZoom, at: CGPoint) -> ViewerZoom {
        zoom.isZoomed ? .whole : pinched(.whole, by: ViewerZoom.double, at: at)
    }

    /// Another picture or a turned phone: the zoom stays, and the picture within its edges.
    public func kept(_ zoom: ViewerZoom) -> ViewerZoom { within(zoom) }

    /// What VoiceOver can do. Nil: nothing would change.
    public func stepped(_ zoom: ViewerZoom, _ step: ViewerStep) -> ViewerZoom? {
        let middle = CGPoint(x: box.width / 2, y: box.height / 2)
        let next: ViewerZoom
        switch step {
        case .larger: next = pinched(zoom, by: (zoom.scale + ViewerZoom.step) / zoom.scale, at: middle)
        case .smaller:
            next = pinched(zoom, by: max(zoom.scale - ViewerZoom.step, 1) / zoom.scale, at: middle)
        // The picture goes the other way than the eye.
        case .left: next = moved(zoom, by: CGSize(width: box.width / 2, height: 0))
        case .right: next = moved(zoom, by: CGSize(width: -box.width / 2, height: 0))
        case .up: next = moved(zoom, by: CGSize(width: 0, height: box.height / 2))
        case .down: next = moved(zoom, by: CGSize(width: 0, height: -box.height / 2))
        }
        return next == zoom ? nil : next
    }
}

/// The steps of VoiceOver over a picture.
public enum ViewerStep: Hashable, CaseIterable, Sendable {
    case larger
    case smaller
    /// The part of the picture on that side comes into view.
    case up
    case down
    case left
    case right

    /// Of an action. Nil: of the two that VoiceOver makes with its own gesture for a value, `ViewerWords.zoom`.
    public var name: LocalizedText? {
        switch self {
        case .larger, .smaller: nil
        case .up: L10n.mobile_viewer_move_up
        case .down: L10n.mobile_viewer_move_down
        case .left: L10n.mobile_viewer_move_left
        case .right: L10n.mobile_viewer_move_right
        }
    }
}

public enum ViewerWords {
    /// What the value is called that `ViewerStep.larger` and `.smaller` change.
    public static let zoom = L10n.mobile_viewer_zoom

    /// "Zoom 2.5×"
    public static func scale(_ zoom: ViewerZoom, in context: RowContext) -> LocalizedText {
        let times = zoom.times
        let decimals = times == times.rounded() ? 0 : 1
        return L10n.mobile_viewer_scale(times: context.formats.number(times, decimals: decimals))
    }
}

/// What one finger does over a picture that is not zoomed, in points and points a second.
public enum SwipeRules {
    /// Of the width that a slow finger has to pass.
    static let part = 0.25
    static let flick = 400.0
    /// Of the height, and the speed, by which the viewer is closed.
    static let closingPart = 0.2
    static let closingFlick = 800.0

    public enum Kind: Hashable, Sendable {
        /// To a neighbour.
        case sideways
        /// Down, to close.
        case down
    }

    /// What a finger does that has moved so far. Nil: nothing; it moves a zoomed picture, or two fingers pinch.
    public static func kind(_ moved: CGSize, _ zoom: ViewerZoom, fingers: Int = 1) -> Kind? {
        guard !zoom.isZoomed, fingers == 1 else { return nil }
        if abs(moved.width) > abs(moved.height) { return .sideways }
        return moved.height > 0 ? .down : nil
    }

    /// What the finger asks for when it is lifted. To the right comes the older one, whichever way the writing goes.
    public static func turn(x: Double, speed: Double, width: Double, _ zoom: ViewerZoom) -> Turn? {
        guard passes(x, speed, part * width, flick, zoom), width > 0 else { return nil }
        return x > 0 ? .older : .newer
    }

    public static func closes(y: Double, speed: Double, height: Double, _ zoom: ViewerZoom) -> Bool {
        y > 0 && height > 0 && passes(y, speed, closingPart * height, closingFlick, zoom)
    }

    /// Far enough or by a flick the same way; a flick back takes it back.
    private static func passes(
        _ way: Double, _ speed: Double, _ far: Double, _ flick: Double, _ zoom: ViewerZoom
    ) -> Bool {
        guard !zoom.isZoomed, way != 0 else { return false }
        if abs(speed) >= flick { return (speed > 0) == (way > 0) }
        return abs(way) >= far
    }
}
