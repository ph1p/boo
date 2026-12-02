import AVKit
import Cocoa

/// ContentViewProtocol implementation for video tabs, built on AVKit.
///
/// The video fits the tab on the theme background with the system floating
/// controls: space plays and pauses, arrow keys step and seek. Playback starts
/// paused; the position is saved with the session.
final class VideoPlayerContentView: NSView, ContentViewProtocol {
    let contentType: ContentType = .videoPlayer

    private let playerView = FocusingPlayerView()
    private let messageLabel = NSTextField(labelWithString: "")
    private var filePath: String?
    private var currentTitle = "Video"
    /// Seconds to seek to once the item is ready to play.
    private var pendingPosition: Double?
    private var statusObservation: NSKeyValueObservation?

    // MARK: - Callbacks

    var onTitleChanged: ((String) -> Void)?
    var onFocused: (() -> Void)?
    var onCloseRequested: (() -> Void)?

    // MARK: - Init

    init(filePath: String?, position: Double = 0) {
        pendingPosition = position
        super.init(frame: .zero)
        wantsLayer = true
        setupViews()
        applyTheme()
        if let filePath { load(path: filePath) }
        NotificationCenter.default.addObserver(
            self, selector: #selector(settingsDidChange), name: .settingsChanged, object: nil)
    }

    required init?(coder: NSCoder) {
        fatalError("init(coder:) has not been implemented")
    }

    deinit {
        NotificationCenter.default.removeObserver(self)
    }

    private func setupViews() {
        playerView.controlsStyle = .floating
        playerView.videoGravity = .resizeAspect
        playerView.showsFullScreenToggleButton = true
        playerView.showsFrameSteppingButtons = true
        playerView.allowsPictureInPicturePlayback = true
        playerView.onMouseDown = { [weak self] in self?.onFocused?() }
        playerView.translatesAutoresizingMaskIntoConstraints = false
        addSubview(playerView)

        messageLabel.alignment = .center
        messageLabel.font = .systemFont(ofSize: 13)
        messageLabel.isHidden = true
        messageLabel.translatesAutoresizingMaskIntoConstraints = false
        addSubview(messageLabel)

        NSLayoutConstraint.activate([
            playerView.topAnchor.constraint(equalTo: topAnchor),
            playerView.bottomAnchor.constraint(equalTo: bottomAnchor),
            playerView.leadingAnchor.constraint(equalTo: leadingAnchor),
            playerView.trailingAnchor.constraint(equalTo: trailingAnchor),
            messageLabel.centerXAnchor.constraint(equalTo: centerXAnchor),
            messageLabel.centerYAnchor.constraint(equalTo: centerYAnchor),
            messageLabel.widthAnchor.constraint(lessThanOrEqualTo: widthAnchor, constant: -40)
        ])
    }

    // MARK: - Loading

    private func load(path: String) {
        filePath = path
        currentTitle = (path as NSString).lastPathComponent
        messageLabel.isHidden = true
        playerView.isHidden = false

        let item = AVPlayerItem(url: URL(fileURLWithPath: path))
        statusObservation = item.observe(\.status, options: [.initial, .new]) { [weak self] item, _ in
            let status = item.status
            DispatchQueue.main.async { self?.itemStatusChanged(status, path: path) }
        }
        playerView.player?.pause()
        playerView.player = AVPlayer(playerItem: item)
    }

    private func itemStatusChanged(_ status: AVPlayerItem.Status, path: String) {
        guard path == filePath else { return }
        switch status {
        case .readyToPlay:
            applyPendingPosition()
        case .failed:
            playerView.player = nil
            playerView.isHidden = true
            messageLabel.stringValue = "Cannot play \((path as NSString).lastPathComponent)"
            messageLabel.isHidden = false
        default:
            break
        }
    }

    private func applyPendingPosition() {
        if let position = pendingPosition, position > 0 {
            playerView.player?.seek(
                to: CMTime(seconds: position, preferredTimescale: 600), toleranceBefore: .zero,
                toleranceAfter: .zero)
        }
        pendingPosition = nil
    }

    private var currentPosition: Double {
        guard let seconds = playerView.player?.currentTime().seconds, seconds.isFinite else { return 0 }
        return seconds
    }

    // MARK: - ContentViewProtocol

    func activate() {
        window?.makeFirstResponder(playerView)
        onFocused?()
    }

    func deactivate() {}

    func cleanup() {
        NotificationCenter.default.removeObserver(self)
        statusObservation = nil
        playerView.player?.pause()
        playerView.player = nil
        playerView.removeFromSuperview()
    }

    func saveState() -> ContentState {
        .videoPlayer(
            VideoPlayerContentState(
                title: currentTitle, filePath: filePath ?? "",
                position: pendingPosition ?? currentPosition))
    }

    func restoreState(_ state: ContentState) {
        guard case .videoPlayer(let videoState) = state else { return }
        pendingPosition = max(videoState.position, 0)
        if videoState.filePath != filePath || playerView.player == nil {
            if !videoState.filePath.isEmpty { load(path: videoState.filePath) }
        } else if playerView.player?.currentItem?.status == .readyToPlay {
            applyPendingPosition()
        }
        if !videoState.title.isEmpty { currentTitle = videoState.title }
    }

    // MARK: - Theme

    @objc private func settingsDidChange(_ note: Notification) {
        guard note.settingsTopic == .theme else { return }
        applyTheme()
    }

    private func applyTheme() {
        let theme = AppSettings.shared.theme
        layer?.backgroundColor = theme.background.nsColor.cgColor
        messageLabel.textColor = theme.textSecondary
    }

    // MARK: - First Responder

    override var acceptsFirstResponder: Bool { true }

    /// Hands focus to the player, so space and the arrow keys control playback.
    override func becomeFirstResponder() -> Bool {
        DispatchQueue.main.async { [weak self] in
            guard let self, self.window?.firstResponder === self else { return }
            self.window?.makeFirstResponder(self.playerView)
        }
        return true
    }
}

/// Reports clicks, so a click on the video focuses the pane.
private final class FocusingPlayerView: AVPlayerView {
    var onMouseDown: (() -> Void)?

    override func mouseDown(with event: NSEvent) {
        onMouseDown?()
        super.mouseDown(with: event)
    }
}
