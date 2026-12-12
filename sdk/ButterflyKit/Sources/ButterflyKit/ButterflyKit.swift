import CButterfly
import Foundation
#if canImport(FoundationNetworking)
import FoundationNetworking
#endif

/// Tap handlers keyed by view handle. The C callback looks them up here.
/// Butterfly is single-threaded, so this is only touched from the UI thread.
private var tapHandlers: [UInt32: () -> Void] = [:]

/// Row-selection handlers keyed by table handle. The argument is the flattened row index.
private var selectHandlers: [UInt32: (Int) -> Void] = [:]

public struct Selector: Hashable, ExpressibleByStringLiteral {
    public let name: String
    public init(_ name: String) { self.name = name }
    public init(stringLiteral value: String) { name = value }
}

open class NSObject {}

public struct CGPoint: Equatable {
    public var x: CGFloat
    public var y: CGFloat
    public init(x: CGFloat, y: CGFloat) { self.x = x; self.y = y }
}

public struct CGSize: Equatable {
    public var width: CGFloat
    public var height: CGFloat
    public init(width: CGFloat, height: CGFloat) { self.width = width; self.height = height }
}

public struct CGRect: Equatable {
    public var origin: CGPoint
    public var size: CGSize
    public init(x: CGFloat, y: CGFloat, width: CGFloat, height: CGFloat) {
        origin = CGPoint(x: x, y: y)
        size = CGSize(width: width, height: height)
    }
    public init(origin: CGPoint, size: CGSize) { self.origin = origin; self.size = size }
    public static let zero = CGRect(x: 0, y: 0, width: 0, height: 0)
}

public struct UIColor {
    public var red: CGFloat
    public var green: CGFloat
    public var blue: CGFloat
    public var alpha: CGFloat
    public init(red: CGFloat, green: CGFloat, blue: CGFloat, alpha: CGFloat = 1) {
        self.red = red; self.green = green; self.blue = blue; self.alpha = alpha
    }
    public static let clear = UIColor(red: 0, green: 0, blue: 0, alpha: 0)
    public static let white = UIColor(red: 1, green: 1, blue: 1)
    public static let black = UIColor(red: 0, green: 0, blue: 0)
    public static let systemBlue = UIColor(red: 0, green: 0.48, blue: 1)
}

/// A UIKit-style view. Wraps a Butterfly view handle.
open class UIView {
    public let handle: UInt32
    public private(set) weak var superview: UIView?
    open var backgroundColor: UIColor?
    open var alpha: CGFloat = 1
    open var isHidden: Bool = false
    open var frame: CGRect = .zero
    open var bounds: CGRect = .zero

    public init() {
        handle = bf_view_create(UInt32(BF_KIND_CONTAINER))
    }

    fileprivate init(kind: UInt32) {
        handle = bf_view_create(kind)
    }

    open func addSubview(_ view: UIView) {
        _ = bf_view_add_subview(handle, view.handle)
        view.superview = self
    }

    public var leadingAnchor: NSLayoutAnchor {
        NSLayoutAnchor(view: self, attribute: UInt32(BF_LAYOUT_LEADING))
    }

    public var trailingAnchor: NSLayoutAnchor {
        NSLayoutAnchor(view: self, attribute: UInt32(BF_LAYOUT_TRAILING))
    }

    public var topAnchor: NSLayoutAnchor {
        NSLayoutAnchor(view: self, attribute: UInt32(BF_LAYOUT_TOP))
    }

    public var bottomAnchor: NSLayoutAnchor {
        NSLayoutAnchor(view: self, attribute: UInt32(BF_LAYOUT_BOTTOM))
    }

    public var centerXAnchor: NSLayoutAnchor {
        NSLayoutAnchor(view: self, attribute: UInt32(BF_LAYOUT_CENTER_X))
    }

    public var centerYAnchor: NSLayoutAnchor {
        NSLayoutAnchor(view: self, attribute: UInt32(BF_LAYOUT_CENTER_Y))
    }

    public var widthAnchor: NSLayoutDimension {
        NSLayoutDimension(view: self, attribute: UInt32(BF_LAYOUT_WIDTH))
    }

    public var heightAnchor: NSLayoutDimension {
        NSLayoutDimension(view: self, attribute: UInt32(BF_LAYOUT_HEIGHT))
    }
}

public class NSLayoutAnchor {
    fileprivate let view: UIView
    fileprivate let attribute: UInt32

    fileprivate init(view: UIView, attribute: UInt32) {
        self.view = view
        self.attribute = attribute
    }

    public func constraint(
        equalTo anchor: NSLayoutAnchor,
        constant: CGFloat = 0
    ) -> NSLayoutConstraint {
        precondition(Self.compatible(attribute, anchor.attribute), "incompatible layout anchors")
        let isSuperview = view.superview === anchor.view
        let isSibling = view.superview != nil && view.superview === anchor.view.superview
        precondition(isSuperview || isSibling, "constraint target must be the superview or a sibling")
        return NSLayoutConstraint(
            view: view,
            attribute: attribute,
            relatedView: anchor.view,
            relatedAttribute: anchor.attribute,
            constant: constant
        )
    }

    private static func compatible(_ first: UInt32, _ second: UInt32) -> Bool {
        switch first {
        case UInt32(BF_LAYOUT_LEADING), UInt32(BF_LAYOUT_TRAILING), UInt32(BF_LAYOUT_CENTER_X):
            return second == UInt32(BF_LAYOUT_LEADING)
                || second == UInt32(BF_LAYOUT_TRAILING)
                || second == UInt32(BF_LAYOUT_CENTER_X)
        case UInt32(BF_LAYOUT_TOP), UInt32(BF_LAYOUT_BOTTOM), UInt32(BF_LAYOUT_CENTER_Y):
            return second == UInt32(BF_LAYOUT_TOP)
                || second == UInt32(BF_LAYOUT_BOTTOM)
                || second == UInt32(BF_LAYOUT_CENTER_Y)
        case UInt32(BF_LAYOUT_WIDTH):
            return second == UInt32(BF_LAYOUT_WIDTH)
        case UInt32(BF_LAYOUT_HEIGHT):
            return second == UInt32(BF_LAYOUT_HEIGHT)
        default:
            return false
        }
    }
}

public final class NSLayoutDimension: NSLayoutAnchor {
    public func constraint(equalToConstant constant: CGFloat) -> NSLayoutConstraint {
        NSLayoutConstraint(view: view, attribute: attribute, constant: constant)
    }
}

public final class NSLayoutConstraint {
    private let view: UIView
    private let attribute: UInt32
    private let relatedView: UIView?
    private let relatedAttribute: UInt32?
    private let constant: CGFloat

    fileprivate init(
        view: UIView,
        attribute: UInt32,
        relatedView: UIView? = nil,
        relatedAttribute: UInt32? = nil,
        constant: CGFloat
    ) {
        self.view = view
        self.attribute = attribute
        self.relatedView = relatedView
        self.relatedAttribute = relatedAttribute
        self.constant = constant
    }

    public static func activate(_ constraints: [NSLayoutConstraint]) {
        for constraint in constraints {
            let status: Int32
            if let relatedView = constraint.relatedView,
               let relatedAttribute = constraint.relatedAttribute {
                status = bf_view_add_relative_constraint(
                    constraint.view.handle,
                    constraint.attribute,
                    relatedView.handle,
                    relatedAttribute,
                    Float(constraint.constant)
                )
            } else {
                status = bf_view_set_constraint(
                    constraint.view.handle,
                    constraint.attribute,
                    Float(constraint.constant)
                )
            }
            guard status == 0 else {
                fatalError("butterfly: invalid NSLayoutConstraint")
            }
        }
    }
}

open class UILabel: UIView {
    public var text: String = "" {
        didSet { _ = bf_view_set_text(handle, text) }
    }

    public init(text: String = "") {
        super.init(kind: UInt32(BF_KIND_LABEL))
        self.text = text
        _ = bf_view_set_text(handle, text)
    }
}

public final class UIButton: UIView {
    public var title: String = "" {
        didSet { _ = bf_view_set_text(handle, title) }
    }

    /// Called on the UI thread when the button is tapped.
    public var onTap: (() -> Void)? {
        didSet { tapHandlers[handle] = onTap }
    }

    public init(title: String = "") {
        super.init(kind: UInt32(BF_KIND_BUTTON))
        self.title = title
        _ = bf_view_set_text(handle, title)
    }
}

/// Displays URL or HTML content using the Linux WebKitGTK backend.
public final class WKWebView: UIView {
    public override init() {
        super.init(kind: UInt32(BF_KIND_WEBVIEW))
    }

    public func load(_ request: URLRequest) {
        guard let url = request.url else {
            fatalError("WebKit: URLRequest has no URL")
        }
        guard request.httpMethod == nil || request.httpMethod == "GET",
              request.httpBody == nil else {
            fatalError("WebKit: only bodyless GET requests are supported")
        }
        load(url)
    }

    public func load(_ url: URL) {
        let status = url.absoluteString.withCString { bf_webview_load_url(handle, $0) }
        guard status == 0 else {
            fatalError("WebKit: could not load URL")
        }
    }

    public func loadHTMLString(_ string: String, baseURL: URL? = nil) {
        let status = string.withCString { html in
            if let baseURL {
                return baseURL.absoluteString.withCString {
                    bf_webview_load_html(handle, html, $0)
                }
            }
            return bf_webview_load_html(handle, html, nil)
        }
        guard status == 0 else {
            fatalError("WebKit: could not load HTML")
        }
    }
}

/// Arranges child views horizontally or vertically with equal sizing on the stack axis.
public final class UIStackView: UIView {
    public enum Axis: Equatable {
        case horizontal
        case vertical
    }

    public var axis: Axis = .vertical {
        didSet { configure() }
    }

    public var spacing: CGFloat = 0 {
        didSet { configure() }
    }

    public private(set) var arrangedSubviews: [UIView] = []

    public override init() {
        super.init(kind: UInt32(BF_KIND_STACK))
        configure()
    }

    public convenience init(axis: Axis, spacing: CGFloat = 0) {
        self.init()
        self.axis = axis
        self.spacing = spacing
    }

    public convenience init(
        arrangedSubviews: [UIView],
        axis: Axis = .vertical,
        spacing: CGFloat = 0
    ) {
        self.init(axis: axis, spacing: spacing)
        arrangedSubviews.forEach(addArrangedSubview)
    }

    public func addArrangedSubview(_ view: UIView) {
        arrangedSubviews.append(view)
        addSubview(view)
    }

    private func configure() {
        precondition(spacing.isFinite && spacing >= 0, "UIStackView spacing must be finite and non-negative")
        let rawAxis = axis == .vertical ? UInt32(BF_STACK_VERTICAL) : UInt32(BF_STACK_HORIZONTAL)
        guard bf_stack_configure(handle, rawAxis, Float(spacing)) == 0 else {
            fatalError("butterfly: failed to configure UIStackView")
        }
    }
}

/// A pixel surface the app fills with RGBA pixels, for games and custom drawing.
/// It fills the space left below it in its parent and scales its pixels to fit,
/// with nearest-neighbour filtering, so small resolutions stay crisp.
public final class UICanvas: UIView {
    public override init() {
        super.init(kind: UInt32(BF_KIND_CANVAS))
    }

    /// Replaces the canvas pixels. `rgba` holds `width * height * 4` bytes, row by row,
    /// as red, green, blue, alpha for each pixel.
    public func setPixels(width: Int, height: Int, rgba: [UInt8]) {
        precondition(width > 0 && height > 0, "UICanvas size must be positive")
        let status = rgba.withUnsafeBufferPointer { buffer in
            bf_canvas_set_pixels(handle, UInt32(width), UInt32(height), buffer.baseAddress, buffer.count)
        }
        guard status == 0 else {
            fatalError("butterfly: canvas pixels must be width * height * 4 bytes")
        }
    }
}

/// Keys that Butterfly reports to `Butterfly.onKey`. Other keys are ignored.
public enum Key: UInt32, Hashable {
    case left = 1
    case right = 2
    case up = 3
    case down = 4
    case space = 5
    case escape = 6
    case enter = 7
    case w = 8
    case a = 9
    case s = 10
    case d = 11
}

/// Stand-in for Foundation's `IndexPath`: the position of a row in a table.

public struct IndexPath: Hashable {
    public var section: Int
    public var row: Int

    public init(row: Int, section: Int) {
        self.row = row
        self.section = section
    }
}

/// One row of a `UITableView`: a main title, optional detail text, and an accessory icon.
///
/// Unlike UIKit, cells are drawn by the runtime from these properties, so they do not
/// hold subviews. `title` stands in for `textLabel.text`, and `detailText` for
/// `detailTextLabel.text`.
public final class UITableViewCell {
    public enum AccessoryType {
        case none
        case disclosureIndicator
        case checkmark
    }

    public var title: String
    public var detailText: String?
    public var accessoryType: AccessoryType = .none

    public init(title: String = "", detailText: String? = nil) {
        self.title = title
        self.detailText = detailText
    }

    /// The accessory code the C ABI expects.
    fileprivate var accessoryCode: UInt32 {
        switch accessoryType {
        case .none: return UInt32(BF_ACCESSORY_NONE)
        case .disclosureIndicator: return UInt32(BF_ACCESSORY_DISCLOSURE)
        case .checkmark: return UInt32(BF_ACCESSORY_CHECKMARK)
        }
    }
}

/// Supplies the sections and cells of a `UITableView`, like UIKit's data source.
public protocol UITableViewDataSource: AnyObject {
    func tableView(_ tableView: UITableView, numberOfRowsInSection section: Int) -> Int
    func tableView(_ tableView: UITableView, cellForRowAt indexPath: IndexPath) -> UITableViewCell
    /// Number of sections. Defaults to 1.
    func numberOfSections(in tableView: UITableView) -> Int
    /// Header title for a section, or nil for no header. Defaults to nil.
    func tableView(_ tableView: UITableView, titleForHeaderInSection section: Int) -> String?
}

extension UITableViewDataSource {
    public func numberOfSections(in tableView: UITableView) -> Int { 1 }
    public func tableView(_ tableView: UITableView, titleForHeaderInSection section: Int) -> String? { nil }
}

/// Receives row events from a `UITableView`. Section headers are never reported.
public protocol UITableViewDelegate: AnyObject {
    func tableView(_ tableView: UITableView, didSelectRowAt indexPath: IndexPath)
}

extension UITableViewDelegate {
    public func tableView(_ tableView: UITableView, didSelectRowAt indexPath: IndexPath) {}
}

/// A scrolling list of cells, like UITableView.
///
/// Rows are 44 points high, so cells draw at a fixed height. The table fills the space
/// left below it in its parent and scrolls when its rows do not fit. Section headers
/// draw as grey bands and cannot be selected.
///
/// `reloadData()` asks the data source for every cell up front, rather than one at a
/// time as the user scrolls. Call it after the data changes.
///
/// Still missing compared with UIKit: cell reuse, custom cell subviews, variable row
/// heights, and swipe actions.
public final class UITableView: UIView {
    public weak var dataSource: UITableViewDataSource?
    public weak var delegate: UITableViewDelegate?

    /// One entry per flattened table row, in display order. Header rows hold nil.
    private var positions: [IndexPath?] = []

    public override init() {
        super.init(kind: UInt32(BF_KIND_TABLE))
        selectHandlers[handle] = { [weak self] index in
            guard let self, index < self.positions.count, let path = self.positions[index] else { return }
            self.delegate?.tableView(self, didSelectRowAt: path)
        }
    }

    /// Asks the data source for every section, header, and cell, and sends them to the table.
    public func reloadData() {
        _ = bf_table_clear(handle)
        positions = []
        guard let dataSource else { return }

        let sections = max(dataSource.numberOfSections(in: self), 0)
        for section in 0..<sections {
            if let header = dataSource.tableView(self, titleForHeaderInSection: section) {
                _ = bf_table_append_row(handle, Self.singleLine(header), "", 1, 0)
                positions.append(nil)
            }
            let count = max(dataSource.tableView(self, numberOfRowsInSection: section), 0)
            for row in 0..<count {
                let path = IndexPath(row: row, section: section)
                let cell = dataSource.tableView(self, cellForRowAt: path)
                let detail = cell.detailText.map(Self.singleLine) ?? ""
                _ = bf_table_append_row(handle, Self.singleLine(cell.title), detail, 0, cell.accessoryCode)
                positions.append(path)
            }
        }
    }

    /// A newline would split one row into two, so replace it with a space.
    private static func singleLine(_ text: String) -> String {
        String(text.map { $0 == "\n" ? " " : $0 })
    }
}

public struct UIControlEvents: OptionSet, Hashable {
    public let rawValue: UInt
    public init(rawValue: UInt) { self.rawValue = rawValue }
    public static let touchUpInside = UIControlEvents(rawValue: 1 << 0)
    public static let valueChanged = UIControlEvents(rawValue: 1 << 1)
}

open class UIControl: UIView {
    private var actions: [UInt: [(AnyObject, Selector)]] = [:]

    public func addTarget(_ target: AnyObject?, action: Selector, for controlEvents: UIControlEvents) {
        guard let target else { return }
        actions[controlEvents.rawValue, default: []].append((target, action))
    }

    public func removeTarget(_ target: AnyObject?, action: Selector?, for controlEvents: UIControlEvents) {
        actions[controlEvents.rawValue] = nil
    }
}

public final class UIImageView: UIView {
    public var image: UIImage?
    public init(image: UIImage? = nil) {
        self.image = image
        super.init()
    }
}

public struct UIImage {
    public let name: String?
    public init(named name: String) { self.name = name }
}

open class UITextField: UILabel {
    public var placeholder: String = ""
    public var isSecureTextEntry: Bool = false
}

open class UITextView: UIView {
    public var text: String = "" { didSet { _ = bf_view_set_text(handle, text) } }
    public init(text: String = "") {
        super.init(kind: UInt32(BF_KIND_LABEL))
        self.text = text
    }
}

public final class UISwitch: UIControl {
    public var isOn: Bool = false
}

public final class UISlider: UIControl {
    public var value: Float = 0
    public var minimumValue: Float = 0
    public var maximumValue: Float = 1
}

open class UIScrollView: UIView {}

public struct UITouch {}
public struct UIEvent {}

open class UIGestureRecognizer: NSObject {
    public weak var view: UIView?
    public var isEnabled: Bool = true
}

public final class UITapGestureRecognizer: UIGestureRecognizer {
    public var numberOfTapsRequired: Int = 1
    public init(target: AnyObject? = nil, action: Selector? = nil) { super.init() }
}

public final class UIPanGestureRecognizer: UIGestureRecognizer {}
public final class UIPinchGestureRecognizer: UIGestureRecognizer {}

public final class NSTimer {
    public let timeInterval: TimeInterval
    public private(set) var isValid: Bool = true
    private let repeats: Bool
    private let block: () -> Void
    private var elapsed: TimeInterval = 0

    private init(timeInterval: TimeInterval, repeats: Bool, block: @escaping () -> Void) {
        self.timeInterval = max(timeInterval, 0.001)
        self.repeats = repeats
        self.block = block
    }

    public static func scheduledTimer(
        withTimeInterval interval: TimeInterval,
        repeats: Bool,
        block: @escaping (NSTimer) -> Void
    ) -> NSTimer {
        var timer: NSTimer!
        timer = NSTimer(timeInterval: interval, repeats: repeats) {
            block(timer)
        }
        NSRunLoop.main.add(timer)
        return timer
    }

    public func invalidate() {
        isValid = false
        NSRunLoop.main.remove(self)
    }

    fileprivate func tick(_ deltaSeconds: TimeInterval) {
        guard isValid else { return }
        elapsed += max(deltaSeconds, 0)
        guard elapsed >= timeInterval else { return }
        elapsed.formTruncatingRemainder(dividingBy: timeInterval)
        block()
        if !repeats {
            invalidate()
        }
    }

}

public final class NSRunLoop {
    public static let main = NSRunLoop()
    private var timers: [ObjectIdentifier: NSTimer] = [:]
    private var pending: [() -> Void] = []

    public func add(_ timer: NSTimer) {
        timers[ObjectIdentifier(timer)] = timer
    }

    public func remove(_ timer: NSTimer) {
        timers.removeValue(forKey: ObjectIdentifier(timer))
    }

    public func enqueue(_ block: @escaping () -> Void) {
        pending.append(block)
    }

    public func tick(deltaSeconds: TimeInterval) {
        for timer in Array(timers.values) {
            timer.tick(deltaSeconds)
        }
        for (key, timer) in timers where !timer.isValid {
            timers.removeValue(forKey: key)
        }
        let blocks = pending
        pending.removeAll(keepingCapacity: true)
        for block in blocks {
            block()
        }
    }
}

public struct Notification {
    public struct Name: Hashable, ExpressibleByStringLiteral {
        public let rawValue: String
        public init(_ rawValue: String) { self.rawValue = rawValue }
        public init(rawValue: String) { self.rawValue = rawValue }
        public init(stringLiteral value: String) { rawValue = value }
    }
    public let name: Name
    public init(name: Name) { self.name = name }
}

public final class NotificationCenter {
    public static let `default` = NotificationCenter()
    public typealias Observer = (Notification) -> Void
    private var observers: [String: [ObjectIdentifier: Observer]] = [:]
    private final class ObserverToken: NSObject {}

    public func addObserver(
        forName name: Notification.Name?,
        object: AnyObject?,
        queue: OperationQueue?,
        using block: @escaping Observer
    ) -> AnyObject {
        let token = ObserverToken()
        let key = name?.rawValue ?? ""
        observers[key, default: [:]][ObjectIdentifier(token)] = block
        return token
    }

    public func removeObserver(_ observer: AnyObject?) {
        if let token = observer as? ObserverToken {
            let id = ObjectIdentifier(token)
            for key in observers.keys {
                observers[key]?.removeValue(forKey: id)
            }
        }
    }

    public func post(name: Notification.Name, object: AnyObject? = nil) {
        let notification = Notification(name: name)
        if let blocks = observers[name.rawValue]?.values {
            for block in blocks {
                block(notification)
            }
        }
    }
}

public typealias OperationQueue = Foundation.OperationQueue

public final class DispatchQueue {
    public static let main = DispatchQueue()
    public static let global = DispatchQueue()

    public func async(_ block: @escaping () -> Void) {
        if self === DispatchQueue.main {
            NSRunLoop.main.enqueue(block)
        } else {
            DispatchQueueWorker.shared.execute(block)
        }
    }

    public func sync(_ block: () -> Void) {
        block()
    }

    public func asyncAfter(deadline: DispatchTime, execute block: @escaping () -> Void) {
        let nanoseconds = deadline.uptimeNanoseconds
        let seconds = Double(nanoseconds) / 1_000_000_000.0
        NSTimer.scheduledTimer(withTimeInterval: seconds, repeats: false) { _ in
            block()
        }
    }
}

public struct DispatchTime {
    public let uptimeNanoseconds: UInt64
    public static let now = DispatchTime(uptimeNanoseconds: 0)
}

private final class DispatchQueueWorker {
    static let shared = DispatchQueueWorker()
    private let lock = NSLock()
    private var workers: [Thread] = []

    func execute(_ block: @escaping () -> Void) {
        lock.lock()
        let thread = Thread(block: block)
        workers.append(thread)
        lock.unlock()
        thread.start()
    }
}

public final class NSUserDefaults {
    public static let standard = NSUserDefaults()
    private let url: URL
    private var values: [String: Any]

    private init() {
        let directory = URL(fileURLWithPath: NSHomeDirectory())
            .appendingPathComponent(".Butterfly")
        try? FileManager.default.createDirectory(
            at: directory,
            withIntermediateDirectories: true
        )
        url = directory.appendingPathComponent("standard.json")
        values = (try? Data(contentsOf: url))
            .flatMap { try? JSONSerialization.jsonObject(with: $0) as? [String: Any] } ?? [:]
    }

    public func object(forKey key: String) -> Any? { values[key] }
    public func set(_ value: Any?, forKey key: String) {
        if let value {
            values[key] = value
        } else {
            values.removeValue(forKey: key)
        }
        guard JSONSerialization.isValidJSONObject(values),
              let data = try? JSONSerialization.data(withJSONObject: values) else {
            return
        }
        try? data.write(to: url, options: .atomic)
    }
}

public final class NSFileManager {
    public static let `default` = NSFileManager()
    private let sandboxRoot = URL(fileURLWithPath: NSHomeDirectory())
        .appendingPathComponent(".Butterfly")

    public func fileExists(atPath path: String) -> Bool {
        FileManager.default.fileExists(atPath: mappedPath(path))
    }

    public func createDirectory(atPath path: String, withIntermediateDirectories: Bool) -> Bool {
        (try? FileManager.default.createDirectory(
            at: URL(fileURLWithPath: mappedPath(path)),
            withIntermediateDirectories: withIntermediateDirectories
        )) != nil
    }

    private func mappedPath(_ path: String) -> String {
        if path.hasPrefix("/") {
            let relative = String(path.dropFirst())
            var mapped = sandboxRoot
            for component in relative.split(separator: "/") {
                mapped.appendPathComponent(String(component))
            }
            return mapped.path
        }
        return sandboxRoot.appendingPathComponent(path).path
    }
}

public struct UIScreen {
    public static let main = UIScreen()
    public var bounds: CGRect = CGRect(x: 0, y: 0, width: 390, height: 844)
    public var scale: CGFloat = 1
}

public final class UIWindow: UIView {
    public var rootViewController: UIViewController?
    public func makeKeyAndVisible() {}
}

public protocol UIApplicationDelegate: AnyObject {
    func application(_ application: UIApplication,
                     didFinishLaunchingWithOptions launchOptions: [UIApplication.LaunchOptionsKey: Any]?) -> Bool
}

public final class UIApplication {
    public enum LaunchOptionsKey: Hashable { case custom }
    public static let shared = UIApplication()
    public weak var delegate: UIApplicationDelegate?
}

/// Stand-in for UIViewController: owns the root view of a screen.
open class UIViewController {
    open var view: UIView = UIView()

    public init() {}

    open func viewDidLoad() {}
    open func viewWillAppear(_ animated: Bool) {}
    open func viewDidAppear(_ animated: Bool) {}
    open func viewWillDisappear(_ animated: Bool) {}
    open func viewDidDisappear(_ animated: Bool) {}
    open func viewDidLayoutSubviews() {}
}

open class UINavigationController: UIViewController {
    private var controllers: [UIViewController]
    public init(rootViewController: UIViewController) {
        controllers = [rootViewController]
        super.init()
        view = rootViewController.view
    }
    public func pushViewController(_ controller: UIViewController, animated: Bool) {
        controllers.append(controller)
        view = controller.view
    }
    public func popViewController(animated: Bool) -> UIViewController? {
        guard controllers.count > 1 else { return nil }
        let popped = controllers.removeLast()
        view = controllers.last?.view ?? UIView()
        return popped
    }
}

open class UITabBarController: UIViewController {
    public var viewControllers: [UIViewController] = []
    public init(viewControllers: [UIViewController]? = nil) {
        super.init()
        self.viewControllers = viewControllers ?? []
        view = self.viewControllers.first?.view ?? UIView()
    }
}

public enum Butterfly {
    /// Pages from the root down to the one on screen. Holding them here keeps each
    /// page's controller and its tap handlers alive.
    private static var stack: [UIViewController] = []
    private static var frameHandler: ((Double) -> Void)?
    private static var keyHandler: ((Key, Bool) -> Void)?

    /// Opens a window showing `controller.view` and runs until it closes.

    /// Returns when the user closes the window.
    public static func run(
        _ controller: UIViewController,
        title: String = "Butterfly",
        width: UInt32 = 390,
        height: UInt32 = 844
    ) {
        stack = [controller]
        _ = bf_set_root(controller.view.handle)
        controller.viewDidLoad()
        controller.viewWillAppear(false)
        controller.viewDidAppear(false)
        bf_set_frame_callback({ dtMs, _ in
            NSRunLoop.main.tick(deltaSeconds: Double(dtMs) / 1000.0)
        }, nil)
        let status = bf_run(title, width, height, { handle, _ in
            tapHandlers[handle]?()
        }, { handle, row, _ in
            selectHandlers[handle]?(Int(row))
        }, nil)
        if status != 0 {
            fatalError("butterfly: could not open a window (is a display available?)")
        }
    }

    /// Shows `controller` on top of the current page, like pushing onto a navigation stack.
    /// Call it from a tap handler. The previous page stays alive underneath.
    public static func push(_ controller: UIViewController) {
        precondition(!stack.isEmpty, "Butterfly.push called before Butterfly.run")
        let previous = stack.last
        previous?.viewWillDisappear(false)
        stack.append(controller)
        show(controller)
        controller.viewDidLoad()
        controller.viewWillAppear(false)
        controller.viewDidAppear(false)
        previous?.viewDidDisappear(false)
    }

    /// Returns to the previous page. Does nothing on the first page.
    public static func pop() {
        guard stack.count > 1 else { return }
        stack.last?.viewWillDisappear(false)
        stack.last?.viewDidDisappear(false)
        stack.removeLast()
        stack.last?.viewWillAppear(false)
        show(stack[stack.count - 1])
        stack.last?.viewDidAppear(false)
    }

    private static func show(_ controller: UIViewController) {
        _ = bf_set_root(controller.view.handle)
    }

    /// Called once per frame with the seconds since the previous frame. Use it for game loops.
    /// Runs on the UI thread, and it may update a `UICanvas` directly.
    public static func onFrame(_ handler: @escaping (Double) -> Void) {
        frameHandler = handler
        bf_set_frame_callback({ dtMs, _ in
            let seconds = Double(dtMs) / 1000.0
            NSRunLoop.main.tick(deltaSeconds: seconds)
            Butterfly.frameHandler?(seconds)
        }, nil)
    }

    /// Called when a key is pressed (`isDown` true) or released. Keys outside `Key` are ignored.
    public static func onKey(_ handler: @escaping (Key, Bool) -> Void) {
        keyHandler = handler
        bf_set_key_callback({ code, down, _ in
            guard let key = Key(rawValue: code) else { return }
            Butterfly.keyHandler?(key, down != 0)
        }, nil)
    }

    /// Plays a 16-bit PCM WAV file and returns when it has finished.
    /// Returns false if the file cannot be read or played.
    public static func playWAV(at path: String) -> Bool {
        bf_audio_play_wav(path) == 0
    }

    /// Returns the current view tree as text.

    public static func dump() -> String {
        var buffer = [CChar](repeating: 0, count: 64 * 1024)
        _ = bf_dump(&buffer, buffer.count)
        return String(cString: buffer)
    }
}
