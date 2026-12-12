@_exported import Foundation
@_exported import ButterflyKit

public struct CGAffineTransform: Equatable {
    public var a: CGFloat = 1
    public var b: CGFloat = 0
    public var c: CGFloat = 0
    public var d: CGFloat = 1
    public var tx: CGFloat = 0
    public var ty: CGFloat = 0
    public init() {}
    public static let identity = CGAffineTransform()
}

public struct CGColor { public var red: CGFloat; public var green: CGFloat; public var blue: CGFloat; public var alpha: CGFloat }
public struct CGImage { public let width: Int; public let height: Int; public let rgba: [UInt8] }

public final class CGContext {
    public init(width: Int, height: Int) {}
    public func saveGState() {}
    public func restoreGState() {}
    public func translateBy(x: CGFloat, y: CGFloat) {}
    public func rotate(by angle: CGFloat) {}
    public func scaleBy(x: CGFloat, y: CGFloat) {}
    public func clip() {}
    public func fill(_ rect: ButterflyKit.CGRect) {}
    public func stroke(_ rect: ButterflyKit.CGRect) {}
}
