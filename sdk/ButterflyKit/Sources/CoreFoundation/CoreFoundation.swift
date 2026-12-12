@_exported import Foundation

public typealias CFStringRef = String
public typealias CFArrayRef = [Any]
public typealias CFDictionaryRef = [String: Any]
public typealias CFDataRef = Data

open class CFRunLoop {
    public static let main = CFRunLoop()
    private var timers: [ObjectIdentifier: CFRunLoopTimer] = [:]
    private var blocks: [() -> Void] = []

    public func run() {}
    public func stop() {}

    public func add(_ timer: CFRunLoopTimer) {
        timers[ObjectIdentifier(timer)] = timer
    }

    public func remove(_ timer: CFRunLoopTimer) {
        timers.removeValue(forKey: ObjectIdentifier(timer))
    }

    public func enqueue(_ block: @escaping () -> Void) {
        blocks.append(block)
    }

    public func tick(deltaSeconds: TimeInterval) {
        for timer in Array(timers.values) where !timer.isInvalid {
            timer.tick(deltaSeconds)
        }
        for (key, timer) in timers where timer.isInvalid {
            timers.removeValue(forKey: key)
        }
        let pending = blocks
        blocks.removeAll(keepingCapacity: true)
        for block in pending {
            block()
        }
    }
}

public final class CFRunLoopTimer {
    public private(set) var isInvalid = false
    private let interval: TimeInterval
    private var elapsed: TimeInterval = 0
    private let repeats: Bool
    private let handler: () -> Void

    public init(interval: TimeInterval, repeats: Bool = false, handler: @escaping () -> Void) {
        self.interval = max(interval, 0.001)
        self.repeats = repeats
        self.handler = handler
    }

    public func schedule() {
        CFRunLoop.main.add(self)
    }

    public func tick(_ deltaSeconds: TimeInterval) {
        elapsed += max(deltaSeconds, 0)
        guard elapsed >= interval else { return }
        elapsed.formTruncatingRemainder(dividingBy: interval)
        handler()
        if !repeats {
            invalidate()
        }
    }

    public func invalidate() {
        isInvalid = true
        CFRunLoop.main.remove(self)
    }
}

public struct CFBundle {
    public static let main = CFBundle()
    public func object(forInfoDictionaryKey key: String) -> Any? { nil }
}
