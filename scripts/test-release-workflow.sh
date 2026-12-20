#!/usr/bin/env bash
# Hermetic/static checks for the release DAG, tag pin, and macOS app assembly.
# The app test runs on Linux by replacing macOS-only tools with narrow mocks;
# the real release still performs lipo/codesign/plutil plus executable/archive
# smoke checks on macos-15.

set -euo pipefail

ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
WORKFLOW="$ROOT/.github/workflows/release.yml"

for script in \
  "$ROOT/packaging/macos/package-development-app.sh" \
  "$ROOT/packaging/macos/package-development-dmg.sh" \
  "$ROOT/scripts/verify-release-immutable.sh" \
  "$ROOT/scripts/verify-release-tag.sh"; do
  bash -n "$script"
done

# Keep the committed master artwork suitable for the largest macOS icon
# representation without depending on Pillow or ImageMagick in CI.
python3 - "$ROOT/assets/nova-app-icon.png" <<'PY'
import pathlib
import struct
import sys

icon_path = pathlib.Path(sys.argv[1])
data = icon_path.read_bytes()
if data[:8] != b"\x89PNG\r\n\x1a\n" or data[12:16] != b"IHDR":
    raise SystemExit("Nova app icon is not a valid PNG with an IHDR header")
width, height, bit_depth, color_type = struct.unpack(">IIBB", data[16:26])
if (width, height) != (1024, 1024):
    raise SystemExit(f"Nova app icon must be 1024x1024, got {width}x{height}")
if (bit_depth, color_type) != (8, 6):
    raise SystemExit(
        "Nova app icon must be an 8-bit RGBA PNG, "
        f"got bit depth {bit_depth}, color type {color_type}"
    )
print("Nova app icon PNG checks passed")
PY

python3 - "$WORKFLOW" <<'PY'
import pathlib
import subprocess
import sys

try:
    import yaml
except ImportError as exc:
    raise SystemExit("PyYAML is required to validate release.yml") from exc

workflow_path = pathlib.Path(sys.argv[1])
text = workflow_path.read_text(encoding="utf-8")
document = yaml.safe_load(text)
jobs = document.get("jobs", {})
if not isinstance(jobs, dict) or not jobs:
    raise SystemExit("release.yml has no jobs mapping")

def needs(job):
    value = jobs[job].get("needs", [])
    return [value] if isinstance(value, str) else list(value)

# Every dependency must exist, and the graph must be acyclic.
for job_name in jobs:
    unknown = sorted(set(needs(job_name)) - set(jobs))
    if unknown:
        raise SystemExit(f"{job_name} has unknown needs: {unknown}")

visiting: set[str] = set()
visited: set[str] = set()

def visit(job_name):
    if job_name in visiting:
        raise SystemExit(f"release job cycle includes {job_name}")
    if job_name in visited:
        return
    visiting.add(job_name)
    for dependency in needs(job_name):
        visit(dependency)
    visiting.remove(job_name)
    visited.add(job_name)

for name in jobs:
    visit(name)

required_pinned_jobs = {"build", "build-linux", "build-windows", "plugin-manifest", "npm"}
for job_name in required_pinned_jobs:
    if "release-meta" not in needs(job_name):
        raise SystemExit(f"{job_name} does not depend on the immutable release-meta job")
    checkout_steps = [
        step
        for step in jobs[job_name].get("steps", [])
        if step.get("uses") == "actions/checkout@v4"
    ]
    if len(checkout_steps) != 1:
        raise SystemExit(f"{job_name} must have exactly one source checkout")
    checkout_ref = str(checkout_steps[0].get("with", {}).get("ref", ""))
    if "needs.release-meta.outputs.commit" not in checkout_ref:
        raise SystemExit(f"{job_name} checkout is not pinned to release-meta's commit")

release_actions = [
    step.get("uses", "")
    for job in jobs.values()
    for step in job.get("steps", [])
    if str(step.get("uses", "")).startswith("softprops/action-gh-release@")
]
if not release_actions or set(release_actions) != {"softprops/action-gh-release@v3"}:
    raise SystemExit(f"all release uploads must use action-gh-release@v3: {release_actions}")

# Preserve the original CLI artifact outputs and prove the first upload includes
# the CLI, app ZIP, standalone disk image and all checksum sidecars.
build_outputs = jobs["build"].get("outputs", {})
expected_build_outputs = {
    "version": "${{ needs.release-meta.outputs.version }}",
    "sha256": "${{ steps.pkg.outputs.sha256 }}",
    "asset": "${{ steps.pkg.outputs.asset }}",
}
for output_name, expression in expected_build_outputs.items():
    if build_outputs.get(output_name) != expression:
        raise SystemExit(f"build output {output_name} no longer has the CLI contract")

primary_release = next(
    step
    for step in jobs["build"].get("steps", [])
    if step.get("uses") == "softprops/action-gh-release@v3"
)
uploaded_files = set(str(primary_release.get("with", {}).get("files", "")).splitlines())
expected_uploads = {
    "${{ steps.pkg.outputs.asset }}",
    "${{ steps.pkg.outputs.asset }}.sha256",
    "${{ steps.app_pkg.outputs.asset }}",
    "${{ steps.app_pkg.outputs.asset }}.sha256",
    "${{ steps.app_pkg.outputs.dmg }}",
    "${{ steps.app_pkg.outputs.dmg }}.sha256",
}
if uploaded_files != expected_uploads:
    raise SystemExit(f"primary release upload contract changed: {sorted(uploaded_files)}")

homebrew_formula = next(
    step
    for step in jobs["homebrew"].get("steps", [])
    if step.get("name") == "Write Formula/nova.rb"
)
if homebrew_formula.get("env", {}) != {
    "VERSION": "${{ needs.build.outputs.version }}",
    "SHA256": "${{ needs.build.outputs.sha256 }}",
    "ASSET": "${{ needs.build.outputs.asset }}",
}:
    raise SystemExit("Homebrew is no longer wired to the CLI build outputs")

plugin_manifest = next(
    step
    for step in jobs["plugin-manifest"].get("steps", [])
    if step.get("id") == "manifest"
)
plugin_script = str(plugin_manifest.get("run", ""))
for expression in (
    'VERSION="${{ needs.build.outputs.version }}"',
    'MACOS_SHA="${{ needs.build.outputs.sha256 }}"',
):
    if expression not in plugin_script:
        raise SystemExit("Bamboo manifest is no longer wired to the CLI build outputs")

required_text = (
    "nova-v${VERSION}-universal-apple-darwin.tar.gz",
    "nova-v${VERSION}-universal-apple-darwin-development-app.zip",
    'packaging/macos/package-development-dmg.sh app-dist "$VERSION"',
    'dmg=app-dist/${APP_ASSET%.zip}.dmg',
    "scripts/verify-release-tag.sh",
    "concurrency:",
    "Re-verify tag immediately before publishing",
    "DEVELOPMENT ONLY",
    "Developer ID",
    "notarized",
    "stapled",
    "--local-sign",
    "local_ad_hoc mode",
    "without keychain access",
    "not Apple-notarized",
)
for needle in required_text:
    if needle not in text:
        raise SystemExit(f"release.yml is missing required contract text: {needle}")

# Published asset bytes are immutable: the guard must run in `build`, which owns
# a release's first upload, and immediately before that upload. Later jobs
# legitimately attach to the release `build` just created, so running the guard
# there would reject their own published assets.
guard_jobs = [
    job_name
    for job_name, job in jobs.items()
    if any(
        step.get("name") == "Refuse to replace already-published assets"
        for step in job.get("steps", [])
    )
]
if guard_jobs != ["build"]:
    raise SystemExit(
        f"the immutability guard must run only in the build job: {guard_jobs}"
    )

build_steps = jobs["build"].get("steps", [])
guard_index = next(
    index
    for index, step in enumerate(build_steps)
    if step.get("name") == "Refuse to replace already-published assets"
)
upload_index = next(
    index
    for index, step in enumerate(build_steps)
    if str(step.get("uses", "")).startswith("softprops/action-gh-release@")
)
if guard_index > upload_index:
    raise SystemExit("the immutability guard must run before the first upload")

guard_step = build_steps[guard_index]
guard_env = guard_step.get("env", {})
if guard_env.get("RELEASE_VERIFY_REPO") != "${{ github.repository }}":
    raise SystemExit("the immutability guard is not scoped to this repository")
if "verify-release-immutable.sh" not in str(guard_step.get("run", "")):
    raise SystemExit("the immutability guard does not invoke its script")

# The guard shells out to `gh`, which does NOT reuse the checkout's git
# credentials, and this workflow configures no CLI host. Without a token every
# lookup fails, and the guard's fail-closed branch would then block publishing
# even a brand-new tag — so the token is part of the contract, not a detail.
if "GH_TOKEN" not in guard_env:
    raise SystemExit(
        "the immutability guard does not pass GH_TOKEN; gh would be unauthenticated"
    )
if "github.token" not in str(guard_env["GH_TOKEN"]):
    raise SystemExit(
        f"the immutability guard GH_TOKEN is not the workflow token: {guard_env['GH_TOKEN']}"
    )

# Parse-check every bash/default-shell run block. PowerShell blocks are skipped.
for job_name, job in jobs.items():
    for index, step in enumerate(job.get("steps", [])):
        script = step.get("run")
        shell = str(step.get("shell", "bash"))
        if not isinstance(script, str) or shell.startswith("pwsh"):
            continue
        result = subprocess.run(
            ["bash", "-n"], input=script, text=True, capture_output=True
        )
        if result.returncode:
            raise SystemExit(
                f"bash syntax error in {job_name} step {index}: {result.stderr.strip()}"
            )

print(f"release workflow YAML/DAG/shell checks passed ({len(jobs)} jobs)")
PY
# The development app is additive. These three existing distribution paths
# must continue to resolve the original universal CLI tarball name.
grep -F 'nova-v${VERSION}-universal-apple-darwin.tar.gz' "$ROOT/npm/install.js" >/dev/null
grep -F 'nova-v${VERSION}-universal-apple-darwin.tar.gz' "$ROOT/packaging/plugin/generate-manifest.sh" >/dev/null
grep -E 'nova-v[0-9.]+-universal-apple-darwin\.tar\.gz' "$ROOT/packaging/homebrew/nova.rb" >/dev/null
echo "Homebrew/npm/Bamboo CLI asset contract checks passed"

# The broad Chrome debugging sidecar must remain an explicit opt-in, and it
# must be routed through Nova's audited, pinned launcher rather than invoking
# an independently mutable npm package directly from the plugin manifest.
python3 - "$ROOT/packaging/plugin/plugin.json" <<'PY'
import json
import pathlib
import sys

manifest = json.loads(pathlib.Path(sys.argv[1]).read_text(encoding="utf-8"))
servers = {
    server.get("id"): server
    for server in manifest.get("provides", {}).get("mcp_servers", [])
}
sidecar = servers.get("nova-chrome-devtools")
if sidecar is None:
    raise SystemExit("plugin manifest omitted nova-chrome-devtools")
if sidecar.get("enabled") is not False:
    raise SystemExit("nova-chrome-devtools must remain disabled by default")
transport = sidecar.get("transport", {})
if transport != {
    "type": "stdio",
    "command": "${platform_bin}",
    "args": ["chrome-devtools"],
}:
    raise SystemExit(
        "nova-chrome-devtools must use the packaged Nova launcher: "
        f"{transport!r}"
    )

desktop = servers.get("nova")
if desktop is None or desktop.get("enabled") is not True:
    raise SystemExit("the primary Nova desktop server must remain enabled")
if desktop.get("transport") != {
    "type": "stdio",
    "command": "${platform_bin}",
    "args": ["mcp"],
}:
    raise SystemExit("the primary Nova server must use the managed cross-platform mcp entrypoint")

print("Bamboo managed MCP and Chrome DevTools opt-in launcher contract checks passed")
PY

TEST_DIRECTORY="$(mktemp -d)"
trap 'rm -rf "$TEST_DIRECTORY"' EXIT

# Exercise annotated-tag peeling, the Cargo version match, and immutable HEAD.
TAG_REPOSITORY="$TEST_DIRECTORY/tag-repository"
mkdir -p "$TAG_REPOSITORY"
git -C "$TAG_REPOSITORY" init -q
git -C "$TAG_REPOSITORY" config user.name "Nova release test"
git -C "$TAG_REPOSITORY" config user.email "release-test@invalid.example"
printf '[package]\nname = "fixture"\nversion = "1.2.3"\n' > "$TAG_REPOSITORY/Cargo.toml"
git -C "$TAG_REPOSITORY" add Cargo.toml
git -C "$TAG_REPOSITORY" commit -qm "fixture"
git -C "$TAG_REPOSITORY" tag -am "fixture tag" v1.2.3
TAG_REMOTE="$TEST_DIRECTORY/tag-remote.git"
git clone -q --bare "$TAG_REPOSITORY" "$TAG_REMOTE"

TAG_OBJECT="$(git -C "$TAG_REPOSITORY" rev-parse v1.2.3)"
TAG_COMMIT="$(git -C "$TAG_REPOSITORY" rev-parse 'v1.2.3^{commit}')"
META_OUTPUT="$TEST_DIRECTORY/meta-output"
GITHUB_OUTPUT="$META_OUTPUT" RELEASE_REPO_ROOT="$TAG_REPOSITORY" \
RELEASE_VERIFY_REMOTE="$TAG_REMOTE" \
  "$ROOT/scripts/verify-release-tag.sh" v1.2.3 "$TAG_OBJECT" >/dev/null
grep -Fx "tag=v1.2.3" "$META_OUTPUT" >/dev/null
grep -Fx "version=1.2.3" "$META_OUTPUT" >/dev/null
grep -Fx "commit=$TAG_COMMIT" "$META_OUTPUT" >/dev/null

printf 'newer commit\n' > "$TAG_REPOSITORY/after-tag"
git -C "$TAG_REPOSITORY" add after-tag
git -C "$TAG_REPOSITORY" commit -qm "after tag"
NEW_COMMIT="$(git -C "$TAG_REPOSITORY" rev-parse HEAD)"
if RELEASE_REPO_ROOT="$TAG_REPOSITORY" \
  "$ROOT/scripts/verify-release-tag.sh" v1.2.3 >/dev/null 2>&1; then
  echo "error: release tag verifier accepted a checkout past the tag" >&2
  exit 1
fi
git -C "$TAG_REPOSITORY" checkout -q --detach v1.2.3
if RELEASE_REPO_ROOT="$TAG_REPOSITORY" \
  "$ROOT/scripts/verify-release-tag.sh" v1.2.3 "$NEW_COMMIT" >/dev/null 2>&1; then
  echo "error: release tag verifier accepted a mismatched event commit" >&2
  exit 1
fi
# Keep the local tag at the verified commit but simulate a remote force-update.
git -C "$TAG_REPOSITORY" push -q "$TAG_REMOTE" "$NEW_COMMIT:refs/heads/force-target"
git --git-dir="$TAG_REMOTE" update-ref refs/tags/v1.2.3 "$NEW_COMMIT"
if RELEASE_REPO_ROOT="$TAG_REPOSITORY" RELEASE_VERIFY_REMOTE="$TAG_REMOTE" \
  "$ROOT/scripts/verify-release-tag.sh" v1.2.3 >/dev/null 2>&1; then
  echo "error: release tag verifier accepted a force-moved remote tag" >&2
  exit 1
fi
git -C "$TAG_REPOSITORY" tag v1.2.4
if RELEASE_REPO_ROOT="$TAG_REPOSITORY" \
  "$ROOT/scripts/verify-release-tag.sh" v1.2.4 >/dev/null 2>&1; then
  echo "error: release tag verifier accepted a Cargo version mismatch" >&2
  exit 1
fi
echo "release tag integrity checks passed"

# Assemble the complete archive with mocked macOS platform tools. The mocks do
# not weaken the real pipeline; they make the bundle layout and signing order
# regression-testable on the ordinary Linux CI runner.
MOCK_BIN="$TEST_DIRECTORY/mock-bin"
APP_OUTPUT="$TEST_DIRECTORY/app-output"
MOCK_SOURCE="$TEST_DIRECTORY/nova"
MOCK_LIPO_LOG="$TEST_DIRECTORY/lipo.log"
MOCK_CODESIGN_LOG="$TEST_DIRECTORY/codesign.log"
MOCK_SIPS_LOG="$TEST_DIRECTORY/sips.log"
THIN_SOURCE="$TEST_DIRECTORY/nova-thin"
THIN_OUTPUT="$TEST_DIRECTORY/thin-app-output"
THIN_LIPO_LOG="$TEST_DIRECTORY/thin-lipo.log"
THIN_CODESIGN_LOG="$TEST_DIRECTORY/thin-codesign.log"
THIN_SIPS_LOG="$TEST_DIRECTORY/thin-sips.log"
THIN_FAILURE="$TEST_DIRECTORY/thin-package.stderr"
mkdir -p "$MOCK_BIN"

printf '%s\n' \
  '#!/usr/bin/env bash' \
  'MOCK_ARCHS=arm64,x86_64' \
  'case "${1:-}" in' \
  '  --version) echo "nova ${MOCK_NOVA_VERSION}" ;;' \
  '  --help) echo "mock help" ;;' \
  '  mcp) [[ "$2" == --help ]] ;;' \
  '  *) exit 2 ;;' \
  'esac' > "$MOCK_SOURCE"
sed 's/^MOCK_ARCHS=.*/MOCK_ARCHS=arm64/' "$MOCK_SOURCE" > "$THIN_SOURCE"

printf '%s\n' \
  '#!/usr/bin/env bash' \
  'set -euo pipefail' \
  'if [[ $# -ne 3 ]]; then exit 2; fi' \
  'input="$1"' \
  'if [[ ! -f "$input" ]]; then exit 2; fi' \
  'if [[ "$2" != "-verify_arch" || ( "$3" != "arm64" && "$3" != "x86_64" ) ]]; then exit 2; fi' \
  'printf "%s\n" "$*" >> "$MOCK_LIPO_LOG"' \
  'if ! grep -Eq "^MOCK_ARCHS=([^,]+,)*$3(,[^,]+)*$" "$input"; then' \
  '  echo "error: mock lipo missing required $3 slice: $input" >&2' \
  '  exit 1' \
  'fi' > "$MOCK_BIN/lipo"
printf '%s\n' '#!/usr/bin/env bash' 'exit 0' > "$MOCK_BIN/plutil"
printf '%s\n' \
  '#!/usr/bin/env bash' \
  'printf "%s\n" "$*" >> "$MOCK_CODESIGN_LOG"' > "$MOCK_BIN/codesign"
printf '%s\n' \
  '#!/usr/bin/env bash' \
  'set -euo pipefail' \
  'source_path="${@: -2:1}"' \
  'destination="${@: -1}"' \
  'parent="$(dirname "$source_path")"' \
  'name="$(basename "$source_path")"' \
  '(cd "$parent" && zip -qry "$destination" "$name")' > "$MOCK_BIN/ditto"
printf '%s\n' \
  '#!/usr/bin/env bash' \
  'set -euo pipefail' \
  '[[ $# -eq 6 ]]' \
  '[[ "$1" == "-z" && "$2" == "$3" && "$5" == "--out" ]]' \
  '[[ -s "$4" ]]' \
  'printf "%s %s\n" "$2" "$(basename "$6")" >> "$MOCK_SIPS_LOG"' \
  'printf "mock png %s\n" "$2" > "$6"' > "$MOCK_BIN/sips"
printf '%s\n' \
  '#!/usr/bin/env bash' \
  'set -euo pipefail' \
  '[[ $# -eq 5 ]]' \
  '[[ "$1" == "-c" && "$2" == "icns" && "$3" == "-o" ]]' \
  'output="$4"' \
  'iconset="$5"' \
  'for icon_name in icon_16x16.png icon_16x16@2x.png icon_32x32.png icon_32x32@2x.png icon_128x128.png icon_128x128@2x.png icon_256x256.png icon_256x256@2x.png icon_512x512.png icon_512x512@2x.png; do' \
  '  [[ -s "$iconset/$icon_name" ]]' \
  'done' \
  'printf "mock icns\n" > "$output"' > "$MOCK_BIN/iconutil"
chmod +x "$MOCK_SOURCE" "$THIN_SOURCE" "$MOCK_BIN"/*

# Reject both historical combined-architecture spellings. The mock must not
# make the real toolchain's failure look like a successful universal check.
if MOCK_LIPO_LOG="$MOCK_LIPO_LOG" \
  "$MOCK_BIN/lipo" "$MOCK_SOURCE" -verify_arch arm64 x86_64 >/dev/null 2>&1; then
  echo "error: mock lipo accepted combined architecture verification" >&2
  exit 1
fi
if MOCK_LIPO_LOG="$MOCK_LIPO_LOG" \
  "$MOCK_BIN/lipo" -verify_arch arm64 x86_64 "$MOCK_SOURCE" >/dev/null 2>&1; then
  echo "error: mock lipo accepted the unsupported operation-first argument order" >&2
  exit 1
fi
[[ ! -e "$MOCK_LIPO_LOG" ]]

PATH="$MOCK_BIN:$PATH" \
MOCK_NOVA_VERSION="1.2.3-beta.1+build.7" \
MOCK_LIPO_LOG="$MOCK_LIPO_LOG" \
MOCK_CODESIGN_LOG="$MOCK_CODESIGN_LOG" \
MOCK_SIPS_LOG="$MOCK_SIPS_LOG" \
  "$ROOT/packaging/macos/package-development-app.sh" \
  "$MOCK_SOURCE" 1.2.3-beta.1+build.7 "$APP_OUTPUT" >/dev/null

APP="$APP_OUTPUT/Nova.app"
ASSET="$APP_OUTPUT/nova-v1.2.3-beta.1+build.7-universal-apple-darwin-development-app.zip"
[[ -x "$APP/Contents/MacOS/nova" ]]
[[ -s "$APP/Contents/Resources/Nova.icns" ]]
python3 - "$APP/Contents/Info.plist" <<'PY'
import pathlib
import plistlib
import sys

with pathlib.Path(sys.argv[1]).open("rb") as stream:
    info = plistlib.load(stream)
expected = {
    "CFBundleExecutable": "nova",
    "CFBundleIconFile": "Nova.icns",
    "CFBundleIdentifier": "com.zenith.nova",
    "CFBundlePackageType": "APPL",
    "CFBundleShortVersionString": "1.2.3",
    "CFBundleVersion": "1.2.3",
    "LSMinimumSystemVersion": "14.0",
    "LSMultipleInstancesProhibited": True,
    "LSUIElement": True,
}
for key, value in expected.items():
    if info.get(key) != value:
        raise SystemExit(f"unexpected Info.plist {key}: {info.get(key)!r}")
for key in ("NSMicrophoneUsageDescription", "NSSpeechRecognitionUsageDescription"):
    if not info.get(key):
        raise SystemExit(f"Info.plist is missing {key}")
if not info.get("NSAppleEventsUsageDescription"):
    raise SystemExit("Info.plist is missing NSAppleEventsUsageDescription")
if info.get("NovaReleaseVersion") != "1.2.3-beta.1+build.7":
    raise SystemExit("Info.plist did not preserve the complete release version")
PY
grep -A1 '<key>CFBundleIdentifier</key>' "$APP/Contents/Info.plist" | grep -F '<string>com.zenith.nova</string>' >/dev/null
grep -A1 '<key>CFBundleExecutable</key>' "$APP/Contents/Info.plist" | grep -F '<string>nova</string>' >/dev/null
grep -A1 '<key>CFBundleIconFile</key>' "$APP/Contents/Info.plist" | grep -F '<string>Nova.icns</string>' >/dev/null
grep -A1 '<key>LSMinimumSystemVersion</key>' "$APP/Contents/Info.plist" | grep -F '<string>14.0</string>' >/dev/null
grep -A1 '<key>LSMultipleInstancesProhibited</key>' "$APP/Contents/Info.plist" | grep -F '<true/>' >/dev/null
grep -A1 '<key>LSUIElement</key>' "$APP/Contents/Info.plist" | grep -F '<true/>' >/dev/null
grep -A1 '<key>NSAppleEventsUsageDescription</key>' "$APP/Contents/Info.plist" | grep -F 'Nova uses Apple Events' >/dev/null
! grep -F '@VERSION@' "$APP/Contents/Info.plist" >/dev/null
[[ -f "$ASSET" && -f "$ASSET.sha256" ]]
(cd "$APP_OUTPUT" && shasum -a 256 -c "$(basename "$ASSET").sha256" >/dev/null)
unzip -Z1 "$ASSET" | grep -Fx 'Nova.app/Contents/Resources/Nova.icns' >/dev/null
[[ "$(unzip -p "$ASSET" 'Nova.app/Contents/Resources/Nova.icns')" == "mock icns" ]]

EXPECTED_LIPO_LOG="$TEST_DIRECTORY/expected-lipo.log"
printf '%s\n' \
  "$MOCK_SOURCE -verify_arch arm64" \
  "$APP/Contents/MacOS/nova -verify_arch arm64" \
  "$MOCK_SOURCE -verify_arch x86_64" \
  "$APP/Contents/MacOS/nova -verify_arch x86_64" > "$EXPECTED_LIPO_LOG"
diff -u "$EXPECTED_LIPO_LOG" "$MOCK_LIPO_LOG"

EXPECTED_SIPS_LOG="$TEST_DIRECTORY/expected-sips.log"
printf '%s\n' \
  '16 icon_16x16.png' \
  '32 icon_16x16@2x.png' \
  '32 icon_32x32.png' \
  '64 icon_32x32@2x.png' \
  '128 icon_128x128.png' \
  '256 icon_128x128@2x.png' \
  '256 icon_256x256.png' \
  '512 icon_256x256@2x.png' \
  '512 icon_512x512.png' \
  '1024 icon_512x512@2x.png' > "$EXPECTED_SIPS_LOG"
diff -u "$EXPECTED_SIPS_LOG" "$MOCK_SIPS_LOG"

CODESIGN_CALL_COUNT="$(wc -l < "$MOCK_CODESIGN_LOG" | tr -d ' ')"
CODESIGN_CALL_1="$(sed -n '1p' "$MOCK_CODESIGN_LOG")"
CODESIGN_CALL_2="$(sed -n '2p' "$MOCK_CODESIGN_LOG")"
CODESIGN_CALL_3="$(sed -n '3p' "$MOCK_CODESIGN_LOG")"
[[ "$CODESIGN_CALL_COUNT" == 3 ]]
[[ "$CODESIGN_CALL_1" == *'/Nova.app/Contents/MacOS/nova' ]]
[[ "$CODESIGN_CALL_1" != *'--deep'* ]]
[[ "$CODESIGN_CALL_2" == *'/Nova.app' ]]
[[ "$CODESIGN_CALL_2" != *'--deep'* ]]
[[ "$CODESIGN_CALL_3" == '--verify --deep --strict --verbose=2 '* ]]

# A thin executable must fail at the source-binary architecture check, before
# the script signs code or emits an archive. This exercises the same supported
# input-file-first invocation as the success path without weakening the gate.
if PATH="$MOCK_BIN:$PATH" \
  MOCK_NOVA_VERSION="1.2.3" \
  MOCK_LIPO_LOG="$THIN_LIPO_LOG" \
  MOCK_CODESIGN_LOG="$THIN_CODESIGN_LOG" \
  MOCK_SIPS_LOG="$THIN_SIPS_LOG" \
    "$ROOT/packaging/macos/package-development-app.sh" \
    "$THIN_SOURCE" 1.2.3 "$THIN_OUTPUT" >/dev/null 2>"$THIN_FAILURE"; then
  echo "error: development app packaging accepted a thin executable" >&2
  exit 1
fi
grep -F "missing required x86_64 slice: $THIN_SOURCE" "$THIN_FAILURE" >/dev/null
printf '%s\n' \
  "$THIN_SOURCE -verify_arch arm64" \
  "$THIN_OUTPUT/Nova.app/Contents/MacOS/nova -verify_arch arm64" \
  "$THIN_SOURCE -verify_arch x86_64" > "$TEST_DIRECTORY/expected-thin-lipo.log"
diff -u "$TEST_DIRECTORY/expected-thin-lipo.log" "$THIN_LIPO_LOG"
[[ ! -s "$THIN_CODESIGN_LOG" ]]
[[ ! -e "$THIN_OUTPUT/nova-v1.2.3-universal-apple-darwin-development-app.zip" ]]

echo "mock Nova.app assembly/signing/archive and thin-binary rejection checks passed"

# Package the exact same bundle for Finder. The actual macOS release job uses
# hdiutil create and verify, with no need for a GUI or a mounted disk image.
cat > "$MOCK_BIN/ditto" <<'MOCK'
#!/usr/bin/env bash
cp -R "$1" "$2"
MOCK
cat > "$MOCK_BIN/plutil" <<'MOCK'
#!/usr/bin/env bash
python3 -c 'import plistlib,sys;print(plistlib.load(open(sys.argv[2],"rb"))[sys.argv[1]])' "$2" "$4"
MOCK
cat > "$MOCK_BIN/hdiutil" <<'MOCK'
#!/usr/bin/env bash
set -euo pipefail
case "$1" in
  create)
    [[ "$5" == -srcfolder ]]
    [[ "$(readlink "$6/Applications")" == /Applications ]]
    diff -r "$6/Nova.app" "$MOCK_APP"
    printf 'mock dmg\n' > "${@: -1}"
    ;;
  verify) [[ "$3" == *.dmg && -s "$3" && "${FAIL_VERIFY:-0}" == 0 ]] ;;
  *) exit 2 ;;
esac
MOCK
chmod +x "$MOCK_BIN/hdiutil"
package_dmg() {
  PATH="$MOCK_BIN:$PATH" MOCK_APP="$APP" MOCK_NOVA_VERSION="1.2.3-beta.1+build.7" \
  MOCK_LIPO_LOG="$MOCK_LIPO_LOG" MOCK_CODESIGN_LOG="$MOCK_CODESIGN_LOG" \
    "$ROOT/packaging/macos/package-development-dmg.sh" "$APP_OUTPUT" "$1"
}
DMG="${ASSET%.zip}.dmg"
if package_dmg 1.2.3 >/dev/null 2>&1 || FAIL_VERIFY=1 package_dmg 1.2.3-beta.1+build.7 >/dev/null 2>&1; then
  echo "error: disk image packaging accepted a mismatch or failed verification" >&2
  exit 1
fi
[[ ! -e "$DMG" && ! -e "$DMG.sha256" ]]
package_dmg 1.2.3-beta.1+build.7 >/dev/null
(cd "$APP_OUTPUT" && shasum -a 256 -c "$(basename "$DMG").sha256" "$(basename "$ASSET").sha256")
echo "mock standalone disk image checks passed"

# ── Published release assets are immutable ────────────────────────────────
# Consumers (Bamboo, Homebrew, npm, plugin manifests) pin asset bytes by
# SHA-256. Replacing an asset on an existing release silently breaks every one
# of them, which is exactly what happened when v0.3.1's assets were re-uploaded
# on 2026-10-25. Exercise the guard hermetically by stubbing `gh`.
IMMUTABLE_BIN="$TEST_DIRECTORY/immutable-bin"
mkdir -p "$IMMUTABLE_BIN"
cat > "$IMMUTABLE_BIN/gh" <<'MOCK_GH'
#!/usr/bin/env bash
case "${1:-}" in
  api) printf '%s' "$MOCK_GH_BODY"; exit "${MOCK_GH_EXIT:-0}" ;;
  *) echo "mock gh: unsupported invocation: $*" >&2; exit 64 ;;
esac
MOCK_GH
chmod +x "$IMMUTABLE_BIN/gh"

# expect_immutable_exit <expected-exit> <body> <gh-exit> [args...]
expect_immutable_exit() {
  local expected="$1" body="$2" gh_exit="$3"
  shift 3
  local stderr_file="$TEST_DIRECTORY/immutable-stderr"
  local actual=0
  PATH="$IMMUTABLE_BIN:$PATH" \
  MOCK_GH_BODY="$body" MOCK_GH_EXIT="$gh_exit" \
  RELEASE_VERIFY_REPO="bigduu/Nova" \
    "$ROOT/scripts/verify-release-immutable.sh" "$@" >/dev/null 2>"$stderr_file" || actual=$?
  if [[ "$actual" != "$expected" ]]; then
    echo "error: verify-release-immutable.sh $* exited $actual, expected $expected" >&2
    cat "$stderr_file" >&2
    exit 1
  fi
}

# A brand-new tag has nothing to overwrite.
expect_immutable_exit 0 'gh: Not Found (HTTP 404)' 1 v9.9.9
# A draft is not published yet, so resuming one is legitimate.
expect_immutable_exit 0 '{"draft":true,"assets":[{"name":"a.tar.gz"}]}' 0 v9.9.9
# Published with no assets: nothing to replace.
expect_immutable_exit 0 '{"draft":false,"assets":[]}' 0 v9.9.9

# The regression: a published release whose assets already exist must refuse.
expect_immutable_exit 1 \
  '{"draft":false,"assets":[{"name":"nova-v9.9.9-universal-apple-darwin.tar.gz"},{"name":"nova-v9.9.9-universal-apple-darwin-development-app.zip"}]}' \
  0 v9.9.9
grep -F "already published with 2 asset(s); refusing to replace them" "$TEST_DIRECTORY/immutable-stderr" >/dev/null
grep -F "nova-v9.9.9-universal-apple-darwin.tar.gz" "$TEST_DIRECTORY/immutable-stderr" >/dev/null
grep -F -- "--allow-asset-replace" "$TEST_DIRECTORY/immutable-stderr" >/dev/null

# Deliberate replacement stays possible, but announces the breakage.
expect_immutable_exit 0 \
  '{"draft":false,"assets":[{"name":"nova-v9.9.9-universal-apple-darwin.tar.gz"}]}' \
  0 v9.9.9 --allow-asset-replace
grep -F "explicitly allowed" "$TEST_DIRECTORY/immutable-stderr" >/dev/null
grep -F "now broken" "$TEST_DIRECTORY/immutable-stderr" >/dev/null

# An unverifiable lookup must fail closed rather than authorize a publish.
expect_immutable_exit 1 'gh: Bad credentials (HTTP 401)' 1 v9.9.9
grep -F "could not determine" "$TEST_DIRECTORY/immutable-stderr" >/dev/null

# A missing token must be diagnosed as an authentication problem, not reported
# as a policy refusal — otherwise a misconfigured workflow silently blocks every
# release, including brand-new tags. `gh` emits this when GH_TOKEN is unset.
expect_immutable_exit 1 \
  'To get started with GitHub CLI, please run:  gh auth login
Alternatively, populate the GH_TOKEN environment variable with a GitHub API authentication token.' \
  1 v9.9.9
grep -F "could not authenticate; publishing is blocked" "$TEST_DIRECTORY/immutable-stderr" >/dev/null
grep -F "GH_TOKEN" "$TEST_DIRECTORY/immutable-stderr" >/dev/null
grep -F "does not authenticate the CLI" "$TEST_DIRECTORY/immutable-stderr" >/dev/null

# Usage errors are distinct from a policy refusal.
expect_immutable_exit 2 '{}' 0
expect_immutable_exit 2 '{}' 0 v9.9.9 --bogus-flag
echo "published-asset immutability guard checks passed"
