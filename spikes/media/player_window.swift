// Standalone AVKit experiment; this is not integrated with the GPUI application.
import AppKit
import AVFoundation
import AVKit

final class PlayerWindow: NSObject, NSApplicationDelegate, NSWindowDelegate {
    let url: URL
    var window: NSWindow?
    var player: AVPlayer?
    var observation: NSKeyValueObservation?

    init(url: URL) {
        self.url = url
    }

    func applicationDidFinishLaunching(_ notification: Notification) {
        let item = AVPlayerItem(url: url)
        let player = AVPlayer(playerItem: item)
        self.player = player
        let view = AVPlayerView(frame: NSRect(x: 0, y: 0, width: 800, height: 450))
        view.player = player
        view.controlsStyle = .floating
        let window = NSWindow(contentRect: view.frame,
                              styleMask: [.titled, .closable, .resizable, .miniaturizable],
                              backing: .buffered, defer: false)
        window.title = "Electro Goose — AVKit experiment"
        window.contentView = view
        window.delegate = self
        window.center()
        window.makeKeyAndOrderFront(nil)
        self.window = window
        observation = item.observe(\.status, options: [.initial, .new]) { [weak window] item, _ in
            guard item.status == .failed else { return }
            let message = item.error?.localizedDescription ?? "Unknown playback error"
            DispatchQueue.main.async {
                let alert = NSAlert()
                alert.messageText = "Could not play this video"
                alert.informativeText = message
                if let window { alert.beginSheetModal(for: window) }
            }
        }
        NSApp.activate(ignoringOtherApps: true)
        player.play()
    }

    func windowWillClose(_ notification: Notification) {
        observation?.invalidate()
        observation = nil
        player?.pause()
        (window?.contentView as? AVPlayerView)?.player = nil
        player?.replaceCurrentItem(with: nil)
        player = nil
        NSApp.terminate(nil)
    }
}

let arguments = CommandLine.arguments
if arguments.count != 2 {
    fputs("Usage: player_window /absolute/path/to/video\n", stderr)
    exit(2)
}
let app = NSApplication.shared
let delegate = PlayerWindow(url: URL(fileURLWithPath: arguments[1]))
app.delegate = delegate
app.setActivationPolicy(.regular)
app.run()
