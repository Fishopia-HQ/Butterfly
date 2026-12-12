@_exported import Foundation

public struct CLLocationCoordinate2D {
    public var latitude: Double
    public var longitude: Double
}

open class CLLocationManager {
    public var desiredAccuracy: CLLocationAccuracy = 0
    public func requestWhenInUseAuthorization() {}
    public func startUpdatingLocation() {}
    public func stopUpdatingLocation() {}
    public init() {}
}

public typealias CLLocationAccuracy = Double
