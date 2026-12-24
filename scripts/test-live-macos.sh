#!/usr/bin/env bash
# Only a disposable AppKit window is in scope. The bench mode confirms its own single press.
set -euo pipefail
root="$(cd "$(dirname "$0")/.." && pwd)"
work=$(mktemp -d)
trap 'if [[ -n "${fixture:-}" ]]; then kill "$fixture" 2>/dev/null || true; wait "$fixture" 2>/dev/null || true; fi; rm -rf "$work"' EXIT
title="Nova-Live-$(uuidgen)"
cat > "$work/demo.swift" <<'SWIFT'
import AppKit

let sequence = CommandLine.arguments[2].hasSuffix("sequence")
let app = NSApplication.shared
app.setActivationPolicy(.accessory)
let window = NSWindow(contentRect: NSRect(x:150, y:180, width:520, height:300),
                      styleMask:[.titled, .closable], backing:.buffered, defer:false)
window.title = CommandLine.arguments[1]
let label = NSTextField(labelWithString:"Demo — Ready")
label.font = NSFont.systemFont(ofSize:26)
label.frame = NSRect(x:50, y:195, width:420, height:52)
label.alignment = .center
window.contentView!.addSubview(label)

class Receiver: NSObject {
    @objc func clicked(_ sender:NSButton) {
        if sequence && sender.title == "Start Demo" {
            sender.title = "Finish Demo"
            label.stringValue = "Demo — Running"
            print("START_RECEIVED")
            fflush(stdout)
            return
        }
        label.stringValue = "Demo — Complete"
        sender.title = "Completed"
        sender.isEnabled = false
        print("CLICK_RECEIVED")
        fflush(stdout)
    }
}
let receiver = Receiver()
let startTitle = CommandLine.arguments[2] == "match" ? "Create Meeting" : "Start Demo"
let button = NSButton(title:startTitle, target:receiver, action:#selector(Receiver.clicked(_:)))
button.bezelStyle = .regularSquare
button.font = NSFont.systemFont(ofSize:24)
button.frame = NSRect(x:140, y:65, width:240, height:88)
window.contentView!.addSubview(button)
// The parent signals only after receiving the proposal. Test target drift
// deterministically without posting any system input or relying on timers.
let changes = DispatchSource.makeReadSource(fileDescriptor: STDIN_FILENO, queue: .main)
if CommandLine.arguments[2] == "locator" {
    changes.setEventHandler {
        var signal: UInt8 = 0
        guard read(STDIN_FILENO, &signal, 1) == 1 else { changes.cancel(); return }
        switch signal {
        case 1: button.setFrameOrigin(NSPoint(x: 10, y: 60))
        case 2, 3:
            let other = NSButton(title: startTitle, target:receiver, action:#selector(Receiver.clicked(_:)))
            other.bezelStyle = button.bezelStyle
            other.font = button.font
            other.frame = button.frame
            if signal == 2 { button.removeFromSuperview() }
            else { other.setFrameOrigin(NSPoint(x: 270, y: 60)) }
            window.contentView!.addSubview(other)
        case 4: label.stringValue = "Other document"
        case 5: button.isEnabled = false
        default: fatalError("unexpected fixture event")
        }
        window.displayIfNeeded()
        print("CHANGED")
        fflush(stdout)
    }
    changes.resume()
}
window.orderFrontRegardless()
print("READY")
fflush(stdout)
app.run()
SWIFT
swiftc "$work/demo.swift" -o "$work/demo"
if [[ "${1:-}" == shared || "${1:-}" == bench-shared ]]; then
    python3 "$root/scripts/test-shared-minilm.py" "$1" "${NOVA_BIN:-$root/target/release/nova}" "$work/demo" \
        "${BAMBOO_BIN:-$root/../bamboo/target/debug/bamboo}" "${JIANDU_BIN:-$root/../jiandu/target/debug/jiandu}"
    exit
fi
if [[ "${1:-}" == locator ]]; then
    python3 "$root/scripts/test-live-locator.py" "${NOVA_BIN:-$root/target/debug/nova}" "$work/demo"
    exit
fi
if [[ "${1:-local}" == bench || "${1:-}" == bench-model || "${1:-}" == bench-local ]]; then
    python3 "$root/scripts/bench-live-macos.py" "${NOVA_BIN:-$root/target/debug/nova}" "$work/demo" "$1"
    exit
fi
"$work/demo" "$title" "${1:-local}" > "$work/events" &
fixture=$!
for _ in {1..50}; do
    if grep -q '^READY$' "$work/events"; then break; fi
    sleep 0.1
done
grep -q '^READY$' "$work/events"
case "${1:-local}" in
    local) mode=--local-only; goal='点击“Start Demo”'; steps=1 ;;
    sequence) mode=--local-only; goal='点击“Start Demo”，然后点击“Finish Demo”'; steps=2 ;;
    match) mode=--match; goal='安排会议'; steps=1 ;;
    ocr) mode=--ocr; goal='Start Demo'; steps=1 ;;
    stream)
        goal='请先按“Start Demo”，在下一页按“Finish Demo”。'
        output=$("${NOVA_BIN:-$root/target/debug/nova}" live --port "${BAMBOO_PORT:-9562}" \
            --stream --window "$title" --max-steps 2 "$goal" 2>&1) || { echo "$output" >&2; exit 1; }
        echo "$output"
        grep -Fq 'Button sequence ["Start Demo", "Finish Demo"]. No screenshot or input.' <<<"$output"
        ! grep -q '_RECEIVED' "$work/events" || exit 1
        exit 0 ;;
    text) mode=; goal="${2:-请帮我开始演示}" ; steps=1 ;;
    vision) mode=--vision; goal="${2:-Click the large button in the lower center of the window. Locate it by position in the screenshot.}"; steps=1 ;;
    vision-sequence) mode=--vision; goal='Use one button plan. Press Start Demo followed by Finish Demo. Verify Demo — Complete.'; steps=2 ;;
    *) echo 'Expected shared, bench-shared, locator, bench, bench-local, bench-model, local, sequence, match, ocr, stream, text, vision or vision-sequence' >&2; exit 2 ;;
esac
"${NOVA_BIN:-$root/target/debug/nova}" live --port "${BAMBOO_PORT:-9562}" \
    ${mode:+"$mode"} --window "$title" --execute --max-steps "$steps" --expect 'Demo — Complete' "$goal"
[[ $(grep -c '^CLICK_RECEIVED$' "$work/events") == 1 ]]
[[ $(grep -c '^START_RECEIVED$' "$work/events") == $((steps - 1)) ]]
echo "Verified $steps native button press(es) and completion."
