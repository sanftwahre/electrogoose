// Standalone macOS AVFoundation experiment, not the application's media backend.
import AVFoundation
import CoreVideo
import Foundation

@main
struct AVPlayerProbe {
    static func main() async {
        guard CommandLine.arguments.count == 2 else {
            fputs("Usage: avplayer_probe /absolute/path/to/video\n", stderr)
            exit(2)
        }
        do {
            try await run(URL(fileURLWithPath: CommandLine.arguments[1]))
        } catch {
            fputs("Media probe failed: \(error)\n", stderr)
            exit(1)
        }
    }

    @MainActor
    static func run(_ url: URL) async throws {
        let asset = AVURLAsset(url: url)
        let duration = try await asset.load(.duration)
        let tracks = try await asset.loadTracks(withMediaType: .video)
        guard !tracks.isEmpty, duration.seconds.isFinite, duration.seconds > 2 else {
            throw ProbeError.invalidVideo
        }
        let output = AVPlayerItemVideoOutput(pixelBufferAttributes: [
            kCVPixelBufferPixelFormatTypeKey as String: kCVPixelFormatType_32BGRA
        ])
        let item = AVPlayerItem(asset: asset)
        item.add(output)
        let player = AVPlayer(playerItem: item)
        defer {
            player.pause()
            item.remove(output)
            player.replaceCurrentItem(with: nil)
            print("Stopped playback and detached player item and video output")
        }
        player.play()
        let first = try await frame(output, player: player, minimumTime: 0.2)
        print("Playback produced a frame at \(first)s")
        let target = CMTime(seconds: min(1.5, duration.seconds / 2), preferredTimescale: 600)
        let finished = await player.seek(to: target, toleranceBefore: .zero, toleranceAfter: .zero)
        guard finished else { throw ProbeError.seekFailed }
        let afterSeek = try await frame(output, player: player, minimumTime: target.seconds - 0.1)
        print("Seek to \(target.seconds)s produced a frame at \(afterSeek)s")
    }

    @MainActor
    static func frame(_ output: AVPlayerItemVideoOutput, player: AVPlayer, minimumTime: Double) async throws -> Double {
        for _ in 0..<100 {
            try await Task.sleep(for: .milliseconds(50))
            if player.status == .failed || player.currentItem?.status == .failed {
                throw player.error ?? player.currentItem?.error ?? ProbeError.playbackFailed
            }
            let time = player.currentTime()
            if time.seconds >= minimumTime, output.hasNewPixelBuffer(forItemTime: time),
               output.copyPixelBuffer(forItemTime: time, itemTimeForDisplay: nil) != nil {
                return time.seconds
            }
        }
        throw ProbeError.frameTimeout
    }

    enum ProbeError: Error {
        case invalidVideo, seekFailed, playbackFailed, frameTimeout
    }
}
