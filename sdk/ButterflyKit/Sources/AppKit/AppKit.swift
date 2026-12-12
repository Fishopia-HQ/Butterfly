import ButterflyKit

// An AppKit-style subset for source apps. It is written from the public AppKit naming
// and shapes, not copied from Apple's code, and it sits on ButterflyKit's view tree:
// each NS view wraps the UIKit-style view that actually draws.

/// A view in the AppKit style. `backing` is the view that is drawn.
open class NSView {
    public let backing: UIView

    public init(backing: UIView) {
        self.backing = backing
    }

    public convenience init() {
        self.init(backing: UIView())
    }

    open func addSubview(_ view: NSView) {
        backing.addSubview(view.backing)
    }
}

/// A static text field, like NSTextField(labelWithString:). Editing is not supported yet.
public final class NSTextField: NSView {
    private let label: UILabel

    public var stringValue: String {
        get { label.text }
        set { label.text = newValue }
    }

    public init(labelWithString string: String) {
        label = UILabel(text: string)
        super.init(backing: label)
    }
}

/// A push button. `action` runs on the UI thread when the button is clicked.
public final class NSButton: NSView {
    private let button: UIButton

    public var title: String {
        get { button.title }
        set { button.title = newValue }
    }

    public var action: (() -> Void)? {
        get { button.onTap }
        set { button.onTap = newValue }
    }

    public init(title: String, action: (() -> Void)? = nil) {
        button = UIButton(title: title)
        super.init(backing: button)
        self.action = action
    }
}

/// Hosts a content view in a window. The window appears when the application runs.
public final class NSWindow {
    public var title: String
    public let contentView: NSView

    public init(contentView: NSView, title: String) {
        self.contentView = contentView
        self.title = title
    }
}

private final class WindowController: UIViewController {
    init(view: UIView) {
        super.init()
        self.view = view
    }
}

/// The application object. `run(_:)` shows the window and returns when it is closed.
public final class NSApplication {
    public static let shared = NSApplication()

    private init() {}

    public func run(_ window: NSWindow) {
        Butterfly.run(
            WindowController(view: window.contentView.backing),
            title: window.title
        )
    }
}
