// MindVault iOS host. UIKit owns the window; GPUI (Rust, via gpui-mobile)
// owns everything rendered inside it. Adapted from the gpui-mobile example
// host at rev a6d4262 (Apache-2.0 option of its license).
import UIKit

@main
final class AppDelegate: UIResponder, UIApplicationDelegate {
    var window: UIWindow?

    func application(_ application: UIApplication,
                     didFinishLaunchingWithOptions options: [UIApplication.LaunchOptionsKey: Any]?) -> Bool {
        let window = UIWindow(frame: UIScreen.main.bounds)
        window.rootViewController = MindVaultContainerController()
        window.makeKeyAndVisible()
        self.window = window
        return true
    }

    func applicationDidBecomeActive(_ application: UIApplication) {
        gpui_ios_did_become_active(nil)
    }

    func applicationWillResignActive(_ application: UIApplication) {
        gpui_ios_will_resign_active(nil)
    }
}

/// Hosts the GPUI view, pinned to the safe area above the keyboard so the
/// Rust layout's keyboard inset and UIKit agree.
final class MindVaultContainerController: UIViewController {
    private var gpuiView: GPUIView!
    private var displayLink: CADisplayLink?

    override func viewDidLoad() {
        super.viewDidLoad()
        view.backgroundColor = UIColor(red: 0x12 / 255, green: 0x13 / 255, blue: 0x18 / 255, alpha: 1)
        gpuiView = GPUIView(frame: .zero)
        gpuiView.translatesAutoresizingMaskIntoConstraints = false
        view.addSubview(gpuiView)
        gpuiView.attach(to: self)
        NSLayoutConstraint.activate([
            gpuiView.topAnchor.constraint(equalTo: view.safeAreaLayoutGuide.topAnchor),
            gpuiView.leadingAnchor.constraint(equalTo: view.leadingAnchor),
            gpuiView.trailingAnchor.constraint(equalTo: view.trailingAnchor),
            gpuiView.bottomAnchor.constraint(equalTo: view.keyboardLayoutGuide.topAnchor),
        ])
    }

    override func viewDidAppear(_ animated: Bool) {
        super.viewDidAppear(animated)
        let link = CADisplayLink(target: self, selector: #selector(renderFrame))
        let maxFPS = Float(view.window?.windowScene?.screen.maximumFramesPerSecond ?? 120)
        link.preferredFrameRateRange = CAFrameRateRange(minimum: 60, maximum: maxFPS, preferred: maxFPS)
        link.add(to: .main, forMode: .common)
        displayLink = link
    }

    override func viewWillDisappear(_ animated: Bool) {
        displayLink?.invalidate()
        displayLink = nil
        super.viewWillDisappear(animated)
    }

    @objc private func renderFrame() { gpuiView.drawFrame() }
}

final class GPUIView: UIView {
    private let gpuiWindow: UnsafeMutableRawPointer
    let contentController: UIViewController

    override init(frame: CGRect) {
        gpui_ios_set_embedded()
        gpui_ios_register_app() // defined in the Rust static lib (mobile/src/lib.rs)
        gpui_ios_run_demo()     // defined in gpui-mobile
        guard let window = gpui_ios_get_window(),
              let controller = gpui_ios_view_controller(window) else {
            fatalError("Could not create the GPUI window")
        }
        gpuiWindow = window
        contentController = Unmanaged<UIViewController>.fromOpaque(controller).takeUnretainedValue()
        super.init(frame: frame)
        clipsToBounds = true
    }

    required init?(coder: NSCoder) { fatalError("init(coder:) is unsupported") }

    func attach(to parent: UIViewController) {
        parent.addChild(contentController)
        addSubview(contentController.view)
        contentController.didMove(toParent: parent)
    }

    override func layoutSubviews() {
        super.layoutSubviews()
        guard bounds.width > 0, bounds.height > 0,
              contentController.view.frame != bounds else { return }
        CATransaction.begin()
        CATransaction.setDisableActions(true)
        contentController.view.frame = bounds
        gpui_ios_layout_view(gpuiWindow)
        drawFrame()
        CATransaction.commit()
    }

    func drawFrame() { _ = gpui_ios_request_frame(gpuiWindow) }
}
