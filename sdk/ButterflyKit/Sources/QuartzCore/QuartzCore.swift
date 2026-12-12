@_exported import Foundation
@_exported import ButterflyKit
@_exported import CoreGraphics

open class CALayer {
    open var bounds: ButterflyKit.CGRect = .zero
    open var position: ButterflyKit.CGPoint = ButterflyKit.CGPoint(x: 0, y: 0)
    open var anchorPoint: ButterflyKit.CGPoint = ButterflyKit.CGPoint(x: 0.5, y: 0.5)
    open var backgroundColor: CoreGraphics.CGColor?
    open var cornerRadius: CGFloat = 0
    open var borderWidth: CGFloat = 0
    open var borderColor: CoreGraphics.CGColor?
    open var opacity: Float = 1
    open var contents: Any?
    open var sublayers: [CALayer] = []
}

open class CAAnimation {}
open class CABasicAnimation: CAAnimation {
    public var keyPath: String?
    public var fromValue: Any?
    public var toValue: Any?
    public init(keyPath: String) { super.init(); self.keyPath = keyPath }
}

public final class CADisplayLink {
    public var timestamp: TimeInterval = 0
    public static func displayLink(target: AnyObject, selector: Selector) -> CADisplayLink {
        CADisplayLink()
    }
    public func add(to runLoop: RunLoop, forMode mode: RunLoop.Mode) {}
    public func invalidate() {}
}
