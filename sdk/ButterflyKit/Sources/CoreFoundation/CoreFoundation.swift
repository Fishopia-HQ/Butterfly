@_exported import Foundation

public typealias CFStringRef = String
public typealias CFArrayRef = [Any]
public typealias CFDictionaryRef = [String: Any]
public typealias CFDataRef = Data

open class CFRunLoop {
    public static let main = CFRunLoop()
    public func run() {}
    public func stop() {}
}

public final class CFRunLoopTimer {
    public init(interval: TimeInterval, handler: @escaping () -> Void) {}
    public func invalidate() {}
}

public struct CFBundle {
    public static let main = CFBundle()
    public func object(forInfoDictionaryKey key: String) -> Any? { nil }
}
