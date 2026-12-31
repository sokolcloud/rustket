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

    public init(scale: Double, x: Double, y: Double) { (self.scale, self.x, self.y) = (scale, x, y) }

    /// Not when it is so by less than anybody sees.
    public var isZoomed: Bool { scale > 1.001 }

    /// To a half, for the ear.
    var times: Double { (scale * 2).rounded() / 2 }
}

/// What a double tap, a turned phone and VoiceOver make of a zoom; two fingers are the system's. All sizes are in points.
public struct ZoomRules: Equatable, Sendable {
    /// Of the viewer.
    let box: CGSize
    /// Of the whole picture in it.
    public let fitted: CGSize

    /// `picture`: of any unit; only its shape counts.
    public init(picture: CGSize, box: CGSize) {
        self.box = box
        let isThere = [picture.width, picture.height, box.width, box.height].allSatisfy { $0 > 0 && $0.isFinite }
        let scale = isThere ? min(box.width / picture.width, box.height / picture.height) : 0
        fitted = isThere ? CGSize(width: picture.width * scale, height: picture.height * scale) : .zero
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

    /// The point of the picture `at`, from the viewer's upper left corner, stays there.
    private func scaled(_ zoom: ViewerZoom, to new: Double, at: CGPoint) -> ViewerZoom {
        let scale = min(max(new, 1), ViewerZoom.most)
        let grown = scale / zoom.scale
        let (x, y) = (at.x - box.width / 2, at.y - box.height / 2)
        return within(ViewerZoom(scale: scale, x: x - grown * (x - zoom.x), y: y - grown * (y - zoom.y)))
    }

    /// `at`: from the viewer's upper left corner. That point of the picture stays there.
    public func doubleTapped(_ zoom: ViewerZoom, at: CGPoint) -> ViewerZoom {
        zoom.isZoomed ? .whole : scaled(.whole, to: ViewerZoom.double, at: at)
    }

    /// The phone was turned, or the same picture has come in another shape. The zoom stays, and what of the picture was
    /// in the middle of the viewer, within its edges. `old`: as it was when `zoom` was right.
    public func kept(_ zoom: ViewerZoom, from old: ZoomRules) -> ViewerZoom {
        func side(_ value: Double, _ old: Double, _ new: Double) -> Double { old > 0 ? value * new / old : 0 }
        return within(
            ViewerZoom(
                scale: zoom.scale, x: side(zoom.x, old.fitted.width, fitted.width),
                y: side(zoom.y, old.fitted.height, fitted.height)))
    }

    /// What VoiceOver can do. Nil: nothing would change.
    public func stepped(_ zoom: ViewerZoom, _ step: ViewerStep) -> ViewerZoom? {
        let middle = CGPoint(x: box.width / 2, y: box.height / 2)
        func moved(_ x: Double, _ y: Double) -> ViewerZoom {
            within(ViewerZoom(scale: zoom.scale, x: zoom.x + x * box.width / 2, y: zoom.y + y * box.height / 2))
        }
        let next =
            switch step {
            case .larger: scaled(zoom, to: zoom.scale + ViewerZoom.step, at: middle)
            case .smaller: scaled(zoom, to: zoom.scale - ViewerZoom.step, at: middle)
            // The picture goes the other way than the eye.
            case .left: moved(1, 0)
            case .right: moved(-1, 0)
            case .up: moved(0, 1)
            case .down: moved(0, -1)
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

    /// What a finger does that goes this way. Nil: nothing here; it moves a zoomed picture.
    public static func kind(_ moved: CGSize, _ zoom: ViewerZoom) -> Kind? {
        guard !zoom.isZoomed else { return nil }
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
