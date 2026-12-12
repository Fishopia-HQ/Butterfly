@_exported import Foundation

public struct CTFont { public let name: String; public let size: CGFloat }
public struct CTLine { public let text: String }

public func CTFontCreateWithName(_ name: String, size: CGFloat) -> CTFont {
    CTFont(name: name, size: size)
}

public func CTLineCreateWithAttributedString(_ string: NSAttributedString) -> CTLine {
    CTLine(text: string.string)
}
