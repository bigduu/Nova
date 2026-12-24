# Nova

[Install](#install) · [Quick start](#quick-start) · [MCP setup](#use-it-from-an-mcp-client) · [Benchmarks](#macos-desktop-benchmark) · [Releases](https://github.com/bigduu/Nova/releases/latest) · [简体中文](README.zh-CN.md)

Nova gives AI agents access to the apps on your desktop. Ask **Nova Live** to find a button, confirm the click, and check the result. Or connect an existing agent over **MCP** to inspect windows, read text, and operate controls.

![Illustration of Nova Live locating Start in a demo window, waiting for confirmation and checking the Ready status.](docs/demos/live-preview-en.svg)

*Illustration of a local task with an explicit status check. Nova Live waits for confirmation before clicking.*

## Install

With Node.js 18+ on macOS 14+ (Apple Silicon or Intel), Windows or Linux (x64 or ARM64), install the CLI. Linux also needs [desktop packages for X11 or Wayland](#linux-desktop).

```sh
npm install --global @bigduu/nova@latest
nova --version
```

On macOS you can also run `brew install bigduu/tap/nova`. Desktop actions affect your current session. Close sensitive windows and review the permissions your host requests.

## Quick start

**Preview a task in the terminal.** This example uses local matching. Nova proposes opening Chrome and exits without launching the browser.

```sh
nova live "Open Chrome"
```

To launch it, run `nova live --execute "Open Chrome"` and confirm in the terminal. For the floating assistant, run `nova settings` to choose a model, then `nova live` to open the orb.

**Try the illustrated task.** Use a test window with a unique button name. Replace `Demo`, `Start` and `Ready` with its title, button and expected status. Preview first. Add `--execute` only when ready to approve the action.

```sh
nova live --window "Demo" --local-only --expect "Ready" "Click Start"
```

`--local-only` keeps the task on your machine. With a model, even previews may send button labels or a window image to the configured provider.

## Use it from an MCP client

For Cursor or Claude Desktop, add this entry to the client's MCP configuration. Connect only trusted clients. Direct MCP calls follow the client's approval policy.

```json
{
  "mcpServers": {
    "nova": { "command": "npx", "args": ["-y", "@bigduu/nova"] }
  }
}
```

Try a read-only request first.

> Use Nova to list the buttons in my Demo window. Don't click or type anything.

Prefer `ax_read` to find a control and `ax_activate` to act on it. A control snapshot is single-use. Read again after every activation attempt or window change. Use OCR or a screenshot when accessibility data is insufficient.

## Browser demonstration

![Nova checks three release items, creates a summary and reads back the final status.](docs/demos/browser-checklist-en.gif)

Nova 0.3.7 used Chrome DevTools MCP 1.8.0 to navigate, click and verify the result in an isolated Chromium window. The [local demo page](docs/demos/fixture.html) uses sample release data, including the test results.

[Still image](docs/demos/browser-checklist-en.png) · [Recording script](docs/demos/record-browser.mjs) · [MCP log](docs/demos/browser-evidence.json)

## macOS desktop benchmark

For explicit commands such as “Open Dictionary, search for bamboo”, Bamboo can
launch the app while the model plans the remaining steps. In six paired trials,
median time from Send to process creation fell **from 3.97 s to 0.97 s**.
All six parallel launches preceded the first model response. Three started
within one second. The first captured window frame took a median of **1.61 s**.

| Median time or count | Wait for streamed app name | Launch in parallel | Pairs |
| --- | ---: | ---: | ---: |
| Prepare request in Bamboo | 1.41 s | 0.70 s | 6 |
| Model request to first text or tool output | 1.65 s | 1.67 s | 6 |
| Send to first Nova call | 3.39 s | 0.73 s | 6 |
| Send to app process creation | 3.97 s | 0.97 s | 6 |
| Send to first captured window frame | 4.45 s | 1.61 s | 5 |
| Send to final reply | 10.54 s | 9.40 s | 5 |
| Tasks completed with a verified reply | 5/6 | 6/6 | 6 |

<details>
<summary>Tasks, test conditions and missing observations</summary>

Each mode ran three tasks twice from a new Lotus chat with the target app
closed. Calculator had to press seven buttons and display 68 for 7 × 8 + 12.
Dictionary had to look up 竹子, 月亮 and 天空 in order and return their pinyin
and first definitions. App Store had to search for Keynote, open the product
page and verify the title and developer without downloading anything.

We alternated the order after one warm-up per mode on a single Apple Silicon
Mac running macOS 15.4.1. Both modes used the same Bamboo development build,
Nova release builds and DeepSeek Flash with reasoning disabled. The parallel
mode also deferred optional skill suggestions and used a faster lookup for
localized app names. Background builds ran during some trials.

The [12 run timings](docs/demos/desktop-task-macos.csv) are milliseconds from
Send. Preparation spans the browser chat request through the model request.
Model wait includes transport until Bamboo reads the first text or tool delta.
Each median uses pairs with both measurements. One Calculator recording lost
its window stream. One baseline App Store run reached the right page but
timed out after 78 seconds without a reply. It counts as a failure.
Supplemental recordings and stop tests are excluded.

</details>

## Reference

<details>
<summary>Models, the floating assistant and Nova Agent</summary>

## Model center

Choose **Models & Connections** from the Nova menu on Mac or run `nova settings`.
From the Live field press **⌘ + comma** on Mac or **Ctrl + comma** on Windows.
The native NSH window manages files and connections directly. It opens without a
browser or a local HTTP server. Keep the window open during downloads.
The next Live request uses the saved settings.

- Choose **Bamboo** to follow the default or pin a specific chat model for Nova.
  Vision still follows Bamboo's separate selection. A missing pin stops the request.
- Choose an **OpenAI-compatible API** to enter a base URL and model ID or fetch
  the provider's model list. Local Ollama and LM Studio presets are available.
  Use HTTPS outside loopback. New keys go into the OS credential store. Enable
  image sharing separately. **Test connection** sends a short text request.
  Choose a base URL to append `/chat/completions`, or a full POST URL to use
  an exact path. The latter requires entering the model ID. **SSE** streams
  OpenAI Chat Completions events through `[DONE]`. **JSON** requests a single
  response. **Auto** keeps the existing behavior (streaming chat, JSON probes
  and decisions). Nova does not retry a request using another response mode.
- **Local models** includes download, resume, cancel and SHA-256 verification.
  Installed means the expected files and sizes are present. Click **Verify** for
  a full hash check. The default directory is `~/.nova/models`. To use another
  existing directory, set `NOVA_MODELS_DIR` to its absolute path before launch.
  If a linked drive is offline, Nova stops instead of using the internal drive.

On Apple silicon run `inference/setup-macos.sh` once, then click **Use** on an
installed model. The next Live request runs locally without Bamboo. **Qwen**
answers text questions. Start with “Locate” for a local window preview.
**Dexter** locates controls and **VLX** checks a goal against the foreground
window. These previews do not click. Whisper handles voice automatically on
supported builds. The first request reads weights from disk. Nova keeps one
worker warm for up to ten idle minutes. Selecting a model requires a separate
action after download. For manual configuration set `type = "on-device"` and
`model = "qwen"`, `"dexter"` or `"vlx"` under `[backend]`. Local models do not provide
tool planning for `nova agent`.

Use `nova models list`, `nova models pull dexter`, `nova models verify dexter`
or `nova models infer dexter --image screenshot.png "Find Search"`.

## Floating desktop assistant (development preview)

Run `nova live` to open the floating orb. The original `nova overlay` command
still works. On macOS you can also choose **Show / Hide Nova Live** from the Nova.app menu.
Drag the orb or logo to move the translucent panel above ordinary windows. Click it
to expand or collapse. Type in the single-line field and press Enter. Replies appear
above the field and scroll if needed. Esc stops a turn or collapses an idle panel.
Close it with ⌘W or Alt+F4.

After submission, the ring around the star turns while Nova analyzes your request, waits for a model or performs an action. The caption shows the current step and elapsed wait time. The ring stops for approval. Press ⌘Enter (Ctrl+Enter on Windows and Linux) to approve just that step, or Esc to stop. Stopping leaves earlier actions in effect. With reduced motion enabled, the status text and elapsed time still update.

In the panel with the default backend, press Enter once for `Open Chrome` or
`Open Chrome and search Bing for Hangzhou weather`. Clear launch and public search
commands run locally without another approval. A search sends the terms to the
selected engine in your regular Chrome profile and may appear in browser history.
Specify Google, Baidu or Bing, or let Nova use `NOVA_SEARCH_ENGINE` and then the
region default (Baidu in China, Google elsewhere). Other window controls still
require approval.

With Bamboo, try a conversational lookup like `Could you look up Rust & C++?`
Nova checks that the model kept your exact terms and engine choice, then asks for
confirmation before opening Chrome. If a detail is missing, include it in your next request.

**Voice input**  On macOS, right-click the logo or press ⌘D in the field. On
Windows, press Ctrl+D in the field. Speak one request, then pause to send it.
Esc cancels. Listening stops after at most 20 seconds. Only the final transcript
is submitted, using the same routing as typed text. Audio stays on the device.
Allow microphone access when prompted. Windows uses the installed desktop speech
language. Win+H is also available for system dictation with manual submission.

On Mac, Nova uses on-device Apple speech recognition in the panel language
(Chinese or English). Enable Dictation and allow Speech Recognition if prompted.
For offline Whisper, build with `--features local-speech` (requires CMake) and place
[the multilingual Base Q5_1 model](https://huggingface.co/ggerganov/whisper.cpp/blob/main/ggml-base-q5_1.bin)
at `~/.nova/models/whisper/ggml-base-q5_1.bin`. Nova checks its SHA-256 before
loading it. With that model installed only microphone permission is required.

To interact with a window, switch to the app first, then open the field and try `Click Search`.
Nova detects the active window and marks the proposed location with a virtual cursor.
Approve each action with ⌘Enter on macOS or Ctrl+Enter on Windows. Nova rechecks the
window, frame and named control before dispatch. Editing stops the turn. Stopping
leaves earlier actions in effect.

On macOS the standalone **✦ Nova Live** status menu hides, restores or quits the
panel. Hiding stops the current task. Nova.app uses its existing menu. NSH Core
lays out the shared panel while native fields handle text editing and IME input.

The panel, `nova live` and `nova agent` discover Bamboo at `127.0.0.1:9562` when
inference is needed. Nova checks the default chat account and model against the
catalog on each request. Without a saved selection it can use the account's only
available model. With multiple candidates or a stale selection, set the chat
default in Bamboo. Only a separately admitted Vision route may receive images.
Older servers without the defaults endpoint retain their pinned Vision route.
Exact local button actions work offline.

Nova reads connection changes from `~/.nova/config.toml` on the next request.
Restart after changing `NOVA_CONFIG` (an absolute path), environment credentials or
the configured ACP command. Replace the URL and model ID with your service.

```toml
[backend]
type = "openai-compatible"
base_url = "http://127.0.0.1:3425/v1"
model = "your-model-id"
api_key_env = "NOVA_API_KEY"
vision = false
transport = "auto"  # auto, sse, json
endpoint = false    # true for a full POST URL

[desktop]
floating_ball = true

[semantic]
mode = "auto"
```

- Use HTTPS or loopback HTTP. Omit `api_key_env` for unauthenticated endpoints. Otherwise name an environment variable ending in `_KEY` or `_TOKEN`, or specify `"keychain"`. Use macOS service `Nova Live` with the URL without a trailing slash as account, or Windows generic credential `Nova Live/<url>`. Keep secrets out of the file.
- Chat sends entered text. The panel asks before sharing button labels or images for a desktop task. Compatible services can only receive images with `vision = true`. CLI previews can share data too. Use `--local-only` for offline window actions.
- For Bamboo, replace the full `[backend]` section with just `type = "bamboo"` (loopback port 9562). Use `type = "local"` for offline matching. Bamboo can still use `nova mcp` to operate the desktop.
- For ACP, replace the backend fields with `type = "acp"`, `command = "/absolute/path/to/agent"` and the appropriate `args = ["--acp"]`. Use an .exe on Windows. Each panel request or `nova acp "Hello"` starts a fresh text session in a temporary workspace. Nova delegates no tools, file or screen access. Only run trusted executables as they retain their own OS permissions.
- `floating_ball` controls visibility at Nova.app startup only. Set `language = "en"` or `"zh"` under `[desktop]` to override the system language. Semantic modes are `auto`, `shared` and `local`. Auto can reuse a configured Bamboo MiniLM session. Local lookup tries `~/.nova/models/minilm-zh-en-v1`, then `~/.bamboo/models/minilm-zh-en-v1`, then `models/minilm-zh-en-v1` beside the executable.

## Nova Agent on macOS and Windows (v0.3.3 preview)

Use `nova agent --list-tools` to inspect the local semantic controls and Bamboo's
published MCP tools. Listing skips inference. Only the Bamboo backend needs a running host. Other backends list native tools only.
For example, with a calendar service connected to Bamboo, try

```sh
nova agent "What meetings do I have tomorrow?"
nova agent --execute "明天的第一场会议在哪里？"
nova agent --mcp-server calendar --execute "List tomorrow's meetings"
```

Replace `calendar` with the server ID shown by the listing. The filter excludes
all other tools, including local controls. Select the default chat model in Bamboo. Use
`--model` to require an exact catalog ID. Planning sends the task, local time, platform and
tool definitions to the model. The default preview stops at the first proposal.
With `--execute`, review each tool and its arguments before typing `yes`.
This authorizes both execution and returning the result to the model. Window
titles, calendar data and other private content may be included. Only connect
trusted servers. MCP tools can change data. Press Return to decline.
Agent stops on MCP image results. Check the tool before retrying, since
the approved action may already have run.

The agent refreshes the catalog between calls. When proposing a native
`ax_activate`, it prepares a verification read with the same window selector,
filters and limits as the previous `ax_read`. After a successful activation
it asks for separate approval of that read without another planning request.
Activation requires a stable window ID. Nova withholds stale snapshots and results from a different window, application or process.
The default limit is six calls. A timeout can leave an action in flight.
Check the target before retrying. Calendar and weather data depend on an
authorized tool or accessible desktop content. Use the matching Bamboo source
build for direct loopback MCP execution. An older host may list a tool and
return HTTP 404 on execution.

</details>

<details>
<summary>Live commands, local matching and status checks</summary>

## Nova Live in the terminal

With `--window`, Live selects a route automatically. Omit `--execute` for preview.

1. **Local controls.** A complete instruction such as `click Start Demo` or
   `点击“开始”` can select a unique enabled button without contacting Bamboo.
   Preview skips image capture. Execution still checks the window and control
   around each individual confirmation.
2. **Text planning.** For semantic matching across languages, the configured provider receives
   the goal, step limit and up to 48 eligible button names. These names may be
   sensitive. The model selects numbered buttons. The text request omits
   screenshots and editable field values. On macOS, a complete named button
   plan uses Accessibility without capturing pixels. Live outlines the proposed
   control and rechecks its identity and surrounding text after approval. A
   moved button can still be pressed. Replacement or ambiguity stops the action.
3. **Visual planning.** Live may send the selected window image if no usable
   names are available, the text planner requests vision or the expected
   status needs visual verification. A rejection, invalid reply or cancellation
   stops the task. Nova never retries clicks automatically.

For tasks that depend on the window layout, add `--vision`. After local
matching, Nova skips the text request and prepares the screenshot while
discovering the model. This can save one model round trip. Even a preview
may send the window image. Execution still checks the window again after
confirmation.

Use `--local-only` to keep the task and images on this device. For connected
enterprise tools such as calendars use `nova agent`.

Without `--window`, Nova recognizes explicit Chrome launch requests such as
`nova live "打开 Chrome"` locally. When planning a search with a model, Nova sends
only the task text. The model can propose one public web search, ask for a missing
detail or stop. Check the engine and keywords before approving. Use
`--search` for literal keywords without contacting Bamboo.

Use `--stream` to see the search intent as it arrives. Nova validates the full
response before showing the query. Desktop requests prompt you to specify
`--window`. With DeepSeek Flash selected in Bamboo, Nova requests
`reasoning_effort=none`. The first preview below pins the selected chat model.

```sh
nova live --stream --model remote-magpie/auto/deepseek-flash 'Look up Rust async programming on Bing'
nova live --stream --window Demo 'Go to the next page, then finish the wizard'
```

Name Google, Baidu or Bing in your request or use `--engine`. Conflicting
selections stop the search. Set `NOVA_SEARCH_ENGINE` to `google`, `baidu` or
`bing` to choose a default. Without a preference, Nova uses Baidu when the
system region is mainland China (CN) and Google otherwise. This uses the
system setting without IP geolocation. Nova never retries with another engine.

```sh
nova live 'Could you look up the latest AI news for me?'
nova live '最近のAIニュースを調べてくれますか？'
nova live --execute 'Please look up Rust programming language'
nova live --engine bing --search --execute 'Rust programming language'
NOVA_SEARCH_ENGINE=baidu nova live "Look up today's weather in Shanghai"
```

On Windows a confirmed search opens an encoded HTTPS search URL in the
default browser. This may leave browser history. Nova reports the browser
handoff only. Use `--engine bing` to select Bing explicitly.

On macOS search requires Google Chrome in Applications and Accessibility
permission. After you type `yes`, Nova opens a temporary Chrome profile,
fills the selected search box, checks its contents and presses Return. It
verifies the query and looks for a result heading inside a link. Nova leaves
the results for you to read. Press Ctrl-C to close the temporary browser.
Without `--execute` the browser stays closed and no query goes to the search engine.
Network errors, consent pages and layout changes can stop the task.
If a city is missing for weather, rerun with the city included. The search
route has no access to personal calendars and cannot schedule meetings.

On Windows, keep the target visible and uncovered. Live requires Windows
Graphics Capture and uses UI Automation patterns for clicks and scrolling.
Text entry requires an empty, writable, focused, non-password edit control.
A missing pattern or unverified target stops execution. Live never falls back
to global input. After a debug build, run `.\scripts\test-live-windows.ps1`
in an interactive PowerShell terminal to test preview and one confirmed press.

Use a unique visible window title. On macOS Nova needs Screen Recording for window
checks and Accessibility for native controls. With `--window`, visual actions
are restricted to that window. The goal and the interface may use different
languages. Execution requires `yes` in the terminal before each input.

```sh
nova live --window "Demo" 'デモを開始してください'
nova live --window "Demo" --vision 'Click the large button at the bottom center'
nova live --window "Demo" --execute --expect "Demo — Complete" 'click "Start Demo"'
nova live --window "Demo" --local-only --execute --expect "Demo — Complete" 'click "Start Demo" then click "Finish Demo"'
```

### Stream button plans and remember verified routines

These opt-in flags apply to `nova live --window` on macOS and Windows. Start with a preview.
Replace the sample paths with an absolute path to a trusted Jiandu 0.9+ executable
(`jiandu.exe` on Windows) and a private directory. Use separate directories for
different accounts or workspaces in the same application.

```sh
nova live --window Demo --stream 'Press Start Demo, followed by Finish Demo.'
nova live --window Demo --match --shared --prewarm '安排会议'
nova live --window Demo --stream --execute --expect "Demo Complete" --jiandu /path/to/jiandu --routines-dir /private/path/demo --similar-routines 'Press Start Demo, followed by Finish Demo.'
nova live --window Demo --local-only --expect "Demo Complete" --jiandu /path/to/jiandu --routines-dir /private/path/demo 'Press Start Demo, followed by Finish Demo.'
```

- `--stream` overlaps Bamboo model discovery with native control discovery. For a multi-button text plan, Nova can propose and dispatch an individually approved press while later steps arrive. The final step and a switch to vision require a complete response. Image requests keep Bamboo's non-streaming vision checks. A host returning a buffered JSON reply can still work. On a rejected or interrupted stream Nova stops without retrying. Earlier approved actions remain in effect. Omit the flag for the original protocol.
- `--prewarm` with `--match --shared` sends a fixed warmup string to the authenticated loopback encoder while locating the window. This is optional on a warm server.
- `--jiandu` and `--routines-dir` require `--expect`. Only an actual run with one to four distinct named button presses and native proof of the exact status can be learned. Nova prefers explicit button commands, then matches the OS, executable path, window selector, goal and status. It checks each button again and asks for `yes` before each press. A stale routine stops. Omit the routine flags to plan again.
- `--similar-routines` also stores a MiniLM vector for a short goal. Use it when learning and searching. A similar goal in the same app, window selector and status can suggest a sequence. Check the entire proposal and type `reuse` before the individual confirmations. Similarity can miss negation. MiniLM uses the configured shared session or the local pack as described below.
- The directory `nova-routines-v1` contains readable button labels, hashed identifiers and optional vectors. Treat them as private. Nova keeps screenshots, typed values and raw goals out of this store. An unavailable store disables reuse. Ordinary planning may then contact Bamboo unless you pass `--local-only`. A replay that lacks native proof stops without uploading a screenshot.

With MiniLM available, `--stream` can resolve short requests like `点击搜索`
against an English Search button without a large-model call. Exact labels
skip inference. For a sequence like `请先按搜索，进入下一页以后按保存。`,
the planner prefers visible button IDs that match your intent. If the model
finds two plausible buttons, Nova shows their actual names and stops so you can
specify one. For a later button that is not yet visible, Bamboo can stream a
short label from your request for Nova to match on the next page. An ambiguous or weak match
stops the sequence. A configured shared session takes priority over local
weights. Without either, Nova retains ID-based planning. To forbid remote
planning and image sharing, use `--match --local-only` with a single label.

For a button on the next page, quote its exact name in your goal, for example
`nova live --window Demo --stream 'Please press "Start Demo", then "Finish Demo" on the next page.'`
The first button must already be visible. Nova can prepare the next name while
you review the current press. After dispatch, it checks the new page locally
while planning continues. A complete control snapshot showing a transition can
shorten the wait. Each press still requires a unique enabled target, a fresh
window check and its own approval. Missing or ambiguous targets stop the sequence.

### Find one target offline

```sh
nova live --window "Demo" --match '安排会议'
nova live --window "Demo" --ocr 'Create Meeting'
nova live --window "Demo" --ocr --match '安排会议'
```

Without a configured session these commands run offline. Supply one short target label. Similarity
ranking cannot reliably interpret negation, conditions or multiple steps.
Preview first and check the proposed target before confirming with `--execute`.

- `--match` ranks native buttons. If there are no named buttons or the
  accessibility snapshot is incomplete, Nova uses system OCR.
- `--ocr` finds one exact line of visible text without a model pack. Add
  `--match` for cross-language matching. Windows needs the relevant OCR
  language pack. A text location may have no action. Windows still requires
  an actionable UIA control.
- Exact matches skip model loading. Semantic matching compares up to 48
  candidates and stops on weak or close scores, missing files or a bad
  checksum. For icons or complex instructions, use `--vision` separately.

### Share one resident model with Jiandu

Install the 66.9 MB Chinese and English MiniLM INT8 model and tokenizer on
the Bamboo host. Extract `minilm-zh-en-v1.zip` under `~/.bamboo` or
`%USERPROFILE%\.bamboo` on Windows. The files live in
`models/minilm-zh-en-v1/`. Keep older packs in their original directory.
The [upstream model](https://huggingface.co/sentence-transformers/paraphrase-multilingual-MiniLM-L12-v2)
was trimmed to 106,185 tokens, which can reduce quality in other languages.

For a local Mac preview in the Zenith checkout, build Nova in release mode,
Bamboo in debug mode and Jiandu in debug mode with `local-semantic`. Open
[`shared-minilm-macos.command`](scripts/shared-minilm-macos.command).
It starts a temporary loopback Bamboo server and warms the pack with a
disposable Jiandu query. In this terminal run `minilm_demo` or
`nova live --window Demo --match 安排会议`. Type `exit` to close the
temporary server. It does not replace a running desktop installation.

For other launches, give Bamboo and trusted clients the same fresh `BAMBOO_MINILM_KEY`
(32 random bytes encoded as 64 hex digits). Keep it out of arguments and
logs. Set `BAMBOO_MINILM_PORT` on both clients for custom HTTP ports
(default 9562). Nova's explicit `--port` overrides this setting.
In this session `nova live --window Demo --match 安排会议` and Jiandu
`passages` with `local-semantic` and `"semantic":true` use one Bamboo
encoder. It loads on demand. A missing or invalid key in a configured session
prevents semantic inference. Use `--shared` to require a session explicitly.

For standalone operation omit both session variables, or explicitly use
`--local-only --match` in Nova. Nova checks its home pack first and then
the directory beside the binary if the home pack is absent. Every loader
checks size and SHA-256 before parsing and never downloads a missing file.

Exact matches skip inference. For semantic matching Nova sends the target
and candidate labels, including OCR text if used, to Bamboo on loopback.
Screenshots stay in Nova. Shared mode stops on connection or inference failure.
The packaging flag below only controls which files are included.
Run `bash scripts/test-live-macos.sh shared` with the three binaries built
to verify reuse and offline behavior using a disposable window.
Run `bash scripts/test-live-macos.sh bench-shared` to sample process RSS in
standalone and shared modes. RSS counts shared pages in each process.

To package the program and model separately, run these commands. On Windows
use the path to the built `nova.exe`.

```sh
python3 scripts/package-live-local.py --shared target/release/nova nova-shared.zip
python3 scripts/package-live-local.py --model-only minilm-zh-en-v1.zip
```

Building the trimmed pack from upstream files requires Python with
`onnx==1.23.2` and `numpy==2.5.5` on the packaging machine only.
An already trimmed, verified pack also works without those dependencies.
Omit both mode flags for a standalone ZIP with bundled weights. When packaging
the model, `--assets` accepts a local directory containing `model.onnx`,
`tokenizer.json` and `LICENSE-2.0.txt`. On macOS set `NOVA_BIN` to the extracted
binary and run `bash scripts/test-live-macos.sh bench-local` for all three offline previews.

### Execution and verification

On its own, `--local-only` keeps screenshots on the device and skips Bamboo. Button names
must match exactly. Nova resolves each button again in the current window
and stops on an ambiguous or stale target. Use `--expect` for exact visible
status text. When that text is already present, Nova skips input. Without
a status check, local and text plans only confirm dispatch of the requested
presses. Move the pointer or press Ctrl-C to stop.

With Bamboo, text planning uses the default chat model. Visual planning uses the
model selected through Bamboo Vision discovery. Configure an OpenAI-compatible account for Magpie (for example
`http://127.0.0.1:3425/v1`), admit the exact gateway ID such as
`remote-magpie/auto/dashscope.deepseek-v4.1-flash-1214`, and select it
for Vision. Use `--model` to pin the exact ID or `account/model`, and
`--port` to change the Bamboo port (9562). DeepSeek Flash requests use
`reasoning_effort=none`. Actual reasoning depends on the gateway.

Close sensitive content first. Visual decisions send the goal, expected
status, attempts, available button centers and selected window image to
the model, including in preview mode. A final status check may use a crop of
the changed region. Crops cannot authorize input. One decision can queue
one to four named presses. Nova also supports individual clicks, scrolling
and single-line typing. The default limit is six actions and a final check.
Verify model-reported success yourself.

After a debug build, run `bash scripts/test-live-macos.sh bench` to measure
ten default local runs. The script immediately confirms one press in its own
disposable window. Each measurement runs from process start through status
readback, excluding fixture setup and human response time. The first run starts
a capture daemon and the remaining nine reuse it. Use `sequence` for an
interactive offline test. The `text`, `vision` and `vision-sequence` modes
use the configured model and may incur charges.

With Bamboo running, `bash scripts/test-live-macos.sh bench-model` measures
five text and five direct visual previews on the same disposable window.
It uses the configured model and may incur charges. It checks the selected
button and request count, then reports median latency and the fraction
under two seconds from process start to preview exit. Timing excludes
confirmation, input and status verification. Set `BAMBOO_PORT` for a custom port.

</details>

<details>
<summary>Installation by platform, Linux dependencies and release history</summary>

| Platform | Install source |
| --- | --- |
| macOS 14+ (standalone app) | [Nova.app development preview](#novaapp-development-preview) for Apple Silicon and Intel |
| macOS 14+ (Homebrew) | `brew install bigduu/tap/nova` |
| macOS 14+ (manual) | [`nova-v0.3.8-universal-apple-darwin.tar.gz`](https://github.com/bigduu/Nova/releases/download/v0.3.8/nova-v0.3.8-universal-apple-darwin.tar.gz) |
| Windows x86_64 | [`nova-v0.3.8-x86_64-pc-windows-msvc.zip`](https://github.com/bigduu/Nova/releases/download/v0.3.8/nova-v0.3.8-x86_64-pc-windows-msvc.zip) |
| Windows ARM64 | [`nova-v0.3.8-aarch64-pc-windows-msvc.zip`](https://github.com/bigduu/Nova/releases/download/v0.3.8/nova-v0.3.8-aarch64-pc-windows-msvc.zip) |
| Linux | [x64](https://github.com/bigduu/Nova/releases/download/v0.3.8/nova-v0.3.8-x86_64-unknown-linux-gnu.tar.gz) · [ARM64](https://github.com/bigduu/Nova/releases/download/v0.3.8/nova-v0.3.8-aarch64-unknown-linux-gnu.tar.gz) · [Setup](#linux-desktop) |

### Linux desktop

The prebuilt archives target Ubuntu 24.04 or compatible systems. Install GTK 4.14+, OpenSSL 3 and the runtime dependencies below. Extract the archive and run `./nova --selftest`.

Use Rust 1.97+, GTK 4.14+ and an active desktop session. On Debian 13 or
Ubuntu 24.04 run these commands from the Nova source directory.

```sh
sudo apt install build-essential pkg-config libgtk-4-dev libssl-dev libglib2.0-bin \
  xdotool xclip libsecret-tools at-spi2-core python3-gi gir1.2-atspi-2.0 tesseract-ocr
cargo install --locked --path . --features linux-desktop
nova settings
nova live
```

- **Model center** runs in a native NSH GTK window. Download, resume or verify model files and select Bamboo or an OpenAI-compatible HTTP endpoint (SSE or JSON). For local inference connect a local server. The Apple silicon inference scripts and voice input are unavailable on Linux. Saving keys requires a D-Bus session and an unlocked Secret Service keyring. You can also configure an environment variable name.
- **Floating panel** supports dragging, click to expand, Enter to submit and Esc to cancel or fold. Right-click the logo for settings or quit. Ctrl+Enter approves one step and Ctrl+Q quits. Nova requests always-on-top from the X11 window manager.
- **X11** requires XTEST and an EWMH window manager. Run `nova --selftest` to check capture, windows and pointer. Input uses the foreground desktop. Live rechecks window ownership before input and requires a verified editable field for typing. AT-SPI reads controls and activates buttons via system Python bindings. Install Tesseract language packs for OCR. Preview with `nova live --window "Window title" --local-only "Click Save"`.
- **Wayland accessibility** uses AT-SPI to inspect windows, activate buttons and fill ordinary text fields in apps exposing accessible controls. The panel uses the active window reported by the app. If it is unavailable, preview with `nova live --window "Window title" --local-only "Click Save"` and add `--execute` to approve each step. Live operates on named buttons. AT-SPI bounds are relative to the window and cannot be used for screen clicks.
- **Wayland capture and input** require PipeWire and the XDG Desktop Portal backend for your desktop. Install the packages below. Run `nova --selftest` for an independent check. In `nova mcp`, call `screenshot` without `window` and with `marks=false`, then select one monitor in the system dialog. Each MCP session uses its own grant. Screenshot results report pointer and keyboard availability. ScreenCast alone enables capture, zoom and OCR.
- **Input scope** follows the grant. Move, click and scroll in the latest image's pixels. Keyboard events go to the focused app. Prefer `ax_set_value` for complex text because key handling depends on the layout and compositor. Named window capture, global pointer queries and background key or pointer injection are unavailable on Wayland. The compositor controls stacking. Stop sharing via the desktop indicator. Nova does not persist grants or fall back to XWayland.

```sh
sudo apt install xdg-desktop-portal pipewire wl-clipboard gstreamer1.0-pipewire \
  gstreamer1.0-plugins-base python3-gst-1.0 gir1.2-gstreamer-1.0 gir1.2-gst-plugins-base-1.0
```

- **Headless servers** can omit the feature. The Docker image still builds without GTK.

### Other platforms

**Homebrew (macOS):**

```sh
brew tap bigduu/tap
brew install bigduu/tap/nova
nova --version
```

The formula installs the CLI from the release archive. It does not configure an
MCP client or grant macOS permissions. Run `which nova` to find the path to use
below: usually `/opt/homebrew/bin/nova` on Apple Silicon and
`/usr/local/bin/nova` on Intel Macs.

**npm on macOS, Windows and Linux**

Starting with 0.3.8, the CLI and compatible Bamboo hosts install **`@bigduu/nova`**.
It includes the universal macOS executable, Windows and Linux x64 and ARM64
executables, and the signed Bamboo integration. The CLI selects the bundled
program for this computer without install scripts or a second download.
The MCP Registry name is `io.github.bigduu/nova`.

In Bamboo, use the Nova card to install or update. Bamboo verifies the signed
release and manages the host executable separately from a global CLI install.
Older hosts can keep their existing Nova installation until the host updates.
The macOS managed MCP service still requires a separate Nova.app installation.

```sh
npm install --global @bigduu/nova@latest
nova --version
nova live
```

An MCP client that cannot answer an install prompt should call `npx` with `-y`:

```json
{
  "mcpServers": {
    "nova": { "command": "npx", "args": ["-y", "@bigduu/nova"] }
  }
}
```

The macOS binary is ad-hoc signed, not notarized. Windows binaries
are not Authenticode-signed, so SmartScreen may warn on first run.

**Manual download:** download the matching `.sha256` file from the same release
and verify the archive before extracting it. On macOS:

```sh
tar -xzf nova-v*-universal-apple-darwin.tar.gz
xattr -dr com.apple.quarantine ./nova  # only if Gatekeeper blocks the download
sudo install -m 0755 nova /usr/local/bin/nova
```

On Windows, extract the archive for the machine's architecture and invoke
`nova.exe` directly or place its directory on `PATH`. The Windows binaries are
not Authenticode-signed, so SmartScreen may warn on first run. The macOS binary
is ad-hoc signed, not notarized.

**Published release assets never change.** Every consumer pins these files by
SHA-256 — Homebrew and npm formulas, Bamboo's plugin catalogue (bundle, manifest,
per-platform executable and app archive digests), and any manual `--sha256`
install. Re-uploading a same-named asset to an existing release would silently
break all of them, so the release workflow refuses to publish when the tag
already has assets:

```
error: v0.3.1 was already published with 2 asset(s); refusing to replace them.
```

A re-cut ships a **new version tag** (bump the patch version) rather than
replacing bytes under the old one. Deliberately replacing an existing release's
assets requires `scripts/verify-release-immutable.sh <tag>
--allow-asset-replace`, which warns that every pinned consumer is now broken.
Because a tag's assets are immutable, an already-published release can no longer
be re-run to add missing files: if a partial publish happened, ship the next
patch version. Draft releases are exempt, since a draft is not published yet.

**Build from source:**

```sh
git clone https://github.com/bigduu/Nova.git
cd Nova
cargo build --release --locked
```

The result is `target/release/nova` on macOS or `target/release/nova.exe` on
Windows. Do not use `cargo install nova`: that crates.io name belongs to an
unrelated project. The npm package is `@bigduu/nova` (see above).

## Choose a version

| Path | What you get |
| --- | --- |
| [Published v0.3.0](https://github.com/bigduu/Nova/releases/tag/v0.3.0) (Homebrew and release archives) | Screenshots, `zoom_region`, OCR, numbered marks with `click_mark`, mouse/keyboard input, AX/UIA actions including `ax_read` / `read_ui` / `ax_activate`, `inspect_app`, managed `nova mcp`, Nova.app development preview, optional Chrome DevTools sidecar, consent-based [Chrome bridge](chrome/README.md), windows/apps, clipboard, `batch_actions` (64-step limit + structured failure), `wait`. |
| [v0.3.8](https://github.com/bigduu/Nova/releases/tag/v0.3.8) | One npm package for Nova Live, the CLI and Bamboo. |
| [v0.3.7](https://github.com/bigduu/Nova/releases/tag/v0.3.7) | Run `nova live` to open the floating orb or pass a task for a terminal preview. `nova overlay` remains available. |
| [v0.3.6](https://github.com/bigduu/Nova/releases/tag/v0.3.6) | Ships Linux x64 and ARM64 desktop builds with the native model center, floating panel, X11, Wayland screen sharing and accessible actions. |
| [v0.3.5](https://github.com/bigduu/Nova/releases/tag/v0.3.5) | Adds the native NSH model center, verified downloads, local inference, HTTP streaming and voice input in Nova Live. |
| [v0.3.4](https://github.com/bigduu/Nova/releases/tag/v0.3.4) | Signs plugin release metadata so Bamboo can verify npm updates independently. |
| [v0.3.3](https://github.com/bigduu/Nova/releases/tag/v0.3.3) | Adds streaming button plans across pages, verified Jiandu routines and a separate Agent verification step without another planning request. |
| [v0.3.2](https://github.com/bigduu/Nova/releases/tag/v0.3.2) | Adds `nova live` and `nova agent`. Shared semantic matching requires a compatible Bamboo host and a separate MiniLM pack. |
| `master` (tip of development) | Build from source for unreleased work. |

Nova.app remains a **development preview** (ad-hoc signed, not notarized). Menu-bar status and virtual cursor are labelled **Preview** pending live-device acceptance ([#34](https://github.com/bigduu/Nova/issues/34), [#70](https://github.com/bigduu/Nova/issues/70)).

</details>

<details>
<summary>Codex, Claude Code, desktop permissions and browser tools</summary>

These snippets use **direct stdio** (no arguments). They work with the v0.3.0
release and with a `master` build. Replace the path with your own `which nova`
output, the extracted binary or `target/release/nova`. GUI clients do not
always inherit your shell `PATH`, so use an absolute path.

**Claude Desktop:** edit
`~/Library/Application Support/Claude/claude_desktop_config.json` on macOS or
`%APPDATA%\Claude\claude_desktop_config.json` on Windows.
**Cursor:** edit `~/.cursor/mcp.json` (all projects) or `.cursor/mcp.json` in
one project.

```json
{
  "mcpServers": {
    "nova": { "command": "/opt/homebrew/bin/nova", "args": [] }
  }
}
```

**Claude Code:**

```sh
claude mcp add --scope user nova -- /opt/homebrew/bin/nova
```

**Codex:** add to `~/.codex/config.toml`, or run
`codex mcp add nova -- /opt/homebrew/bin/nova`:

```toml
[mcp_servers.nova]
command = "/opt/homebrew/bin/nova"
args = []
```

On Windows, use the full path to `nova.exe`, escaped in JSON
(`"C:\\Tools\\nova\\nova.exe"`) or as a TOML literal string
(`'C:\Tools\nova\nova.exe'`).

**macOS permissions:** in direct stdio mode, macOS usually attributes Nova to the
app that launches it. Grant **Accessibility** (input and UI control) and
**Screen Recording** (`screenshot`, `ocr`, `list_windows`) to Claude Desktop,
Cursor, or the terminal/IDE that runs Claude Code or Codex. If that does not
work, add the `nova` binary itself. Then restart or reconnect the MCP server.
You can instead let [Nova.app](#novaapp-development-preview) own the
permissions; see [Managed mode](#managed-mode-with-novaapp).

Try: *"Use Nova to list my open windows, take a screenshot of the frontmost one
and tell me which buttons you can see."*

### Managed mode with Nova.app

`nova mcp` is the cross-platform managed entrypoint used by the Bamboo plugin
(v0.3.0+):

```json
{
  "mcpServers": {
    "nova": { "command": "/absolute/path/to/nova", "args": ["mcp"] }
  }
}
```

Windows and Linux builds serve ordinary stdio MCP. On macOS, `mcp`
only connects to the independent Nova.app, launching it through LaunchServices
when needed. Install the app separately, open it once, and grant
**Accessibility** to Nova; **Screen Recording** is needed for capture, OCR, and
`list_windows` (the app menu requests it only when you explicitly choose that
action). The bundled executable can also be used as the connector:

```json
{
  "mcpServers": {
    "nova": {
      "command": "/Applications/Nova.app/Contents/MacOS/nova",
      "args": ["mcp"]
    }
  }
}
```

The explicit `--connect` command remains supported and uses the same transport
as macOS `mcp`. It carries MCP bytes over a private per-user Unix socket. The
connector does not call desktop APIs or request macOS permissions;
the app process owns the MCP handlers and TCC responsibility. The socket lives
under `/tmp/nova-app-<uid>/` with a mode-0700 directory, mode-0600 socket, and a
same-UID peer check.

If Nova.app is unavailable, the managed command exits with installation and
reconnection guidance. It never falls back to desktop operations inside the MCP
host. `NOVA_APP_SOCKET` is for isolated development/tests; when set it disables
automatic app launch. Unset it for the normal installed-app setup. Unbundled
`nova` with no arguments still offers the legacy direct stdio mode.

When the app service closes its connection, the CLI connector finishes
forwarding responses and exits even if the host keeps its stdin pipe open.
Closing host stdin normally still half-closes the request stream and drains
the service's final response, including its last buffered bytes. Standard
stdout backpressure still applies: the host must keep reading responses.
Reconnect only the Nova MCP server after replacing/restarting the service;
Bodhi can stay open. No interrupted request is replayed and no replacement
MCP session is created automatically.

This exit behavior is specific to the terminating CLI connector process.
Its dedicated runtime is released after forwarding completes, and process
exit reclaims an outstanding blocking stdin read. It does not make the
`connect_stdio` library function's stdin cancellable inside a resident or
embedded runtime.

### Bundled Chromium extension

On macOS, start Nova.app and run `nova browser open`. Nova opens an installed
copy of Chrome for Testing or Chromium in a temporary profile with the Nova
extension and native host already set up. Enable the intended page and confirm
the pairing request from the extension. [Browser setup and tests](chrome/README.md)

### Chrome DevTools MCP sidecar

For advanced Chrome page automation and debugging, Nova can launch the official
[Chrome DevTools MCP](https://github.com/ChromeDevTools/chrome-devtools-mcp)
next to the desktop server. This is a transparent stdio sidecar, not a second
browser implementation inside Nova. It requires npm/`npx`, Node.js
`^20.19.0`, `^22.12.0`, or `>=23`, and current stable Chrome (or newer). Nova
pins the reviewed upstream package to `chrome-devtools-mcp@1.8.0`.

Application-level integrations should accept an app selector (name or bundle ID)
and use `inspect_app` discovery internally. Discovery alone does not grant CDP
control; automatic app-to-provider routing remains a separate integration slice.
Endpoint copying and the separate MCP configuration below are advanced transport
compatibility. On macOS:

```json
{
  "mcpServers": {
    "nova": {
      "command": "/Applications/Nova.app/Contents/MacOS/nova",
      "args": ["--connect"]
    },
    "nova-chrome-devtools": {
      "command": "/Applications/Nova.app/Contents/MacOS/nova",
      "args": ["chrome-devtools"]
    }
  }
}
```

For a standalone binary from the v0.3.0 release or current source, use its absolute path and
`["chrome-devtools"]`. If a GUI client cannot find `npx`, add
`"--npx", "/absolute/path/to/npx"` after the subcommand.

The default launches a new temporary, isolated Chrome profile. Usage
statistics, package update checks, CrUX URL lookups, and sensitive network
headers are disabled/redacted by default. Requests made by attached DevTools
targets can be guarded by repeating `--allowed-url-pattern`, for example:

```json
"args": [
  "chrome-devtools",
  "--allowed-url-pattern", "https://example.com/*",
  "--allowed-url-pattern", "https://*.example.net/*"
]
```

URL allow patterns require Chrome 149+. They apply only to DevTools targets
while the MCP server is attached and are not a complete network sandbox; use
an OS/VM sandbox when full network isolation is required, as described by the
[upstream security policy](https://github.com/ChromeDevTools/chrome-devtools-mcp/security/policy).

To work with an already running signed-in Chrome profile instead, first open
`chrome://inspect/#remote-debugging` in Chrome and enable remote debugging,
then configure:

```json
"args": ["chrome-devtools", "--profile", "existing"]
```

Automatic connection requires Chrome 144+. If several Chrome profiles are
active, Chrome chooses the profile it considers the default; select and verify
the connected pages before acting.

> [!WARNING]
> Existing-profile mode can inspect and control every open window in the
> selected Chrome profile, including authenticated pages. Enable it only for a
> trusted local MCP client, and disable remote debugging when finished.

An internal consumer or advanced caller can attach to an explicitly selected,
already-running browser instead of relying on stable Chrome's default profile:

```sh
nova chrome-devtools --browser-url http://127.0.0.1:9222
nova chrome-devtools --ws-endpoint 'ws://[::1]:9222/devtools/browser/<id>'
```

Use one endpoint, without `--profile` (including explicit `isolated`) or
`--headless`. `--browser-url` accepts HTTP(S) at the browser root, with an optional
trailing `/`; `--ws-endpoint` accepts WS(S) at `/devtools/browser/<id>`, where the
ID uses letters, digits, hyphen or underscore. Both require an original literal
loopback IP and explicit port 1–65535. Hostnames, abbreviated/integer/hex IPs,
credentials, query strings and fragments are rejected before starting npx.
Nova forwards the selected address literally and adds no Chrome launch flags
or automatic connection fallback. HTTPS/WSS use upstream's certificate checks.

These inputs are **trusted local endpoints**, not network confinement. Pinned
[Puppeteer HTTP discovery](https://github.com/puppeteer/puppeteer/blob/puppeteer-v25.8.0/packages/puppeteer-core/src/common/BrowserConnector.ts#L180-L195)
uses the returned `webSocketDebuggerUrl`, and its
[WebSocket transport follows redirects](https://github.com/puppeteer/puppeteer/blob/puppeteer-v25.8.0/packages/puppeteer-core/src/node/NodeWebSocketTransport.ts#L19-L29).
A local service can therefore lead the connection to another address. The
[pinned options](https://github.com/ChromeDevTools/chrome-devtools-mcp/blob/chrome-devtools-mcp-v1.8.0/src/config/mcp-options.ts)
and [ownership cleanup](https://github.com/ChromeDevTools/chrome-devtools-mcp/blob/chrome-devtools-mcp-v1.8.0/src/browser.ts#L276-L300)
distinguish attachment from launch: disconnect, stdin EOF or SIGTERM detach from
an attached browser, while upstream closes a browser it launched itself.

After connecting, call `list_pages` and choose by the expected title/URL. Use the
returned `pageId` explicitly on every page-scoped read/action. For two windows,
if the intended pages have IDs 7 and 12, first `take_snapshot({pageId: 7})` and
`fill({pageId: 7, uid: "<field from that snapshot>", value: "example"})`; then
`take_snapshot({pageId: 12})` and `click({pageId: 12, uid: "<button from that snapshot>"})`.
Obtain fresh page IDs and element UIDs after pages close or change; do not rely
on whichever window is focused.

The endpoint must expose **browser-level CDP**, covering the app's pages/windows.
The WS path check excludes renderer-only `/devtools/page/...` sockets and Node/V8
main-process inspector WebSocket URLs. HTTP root syntax alone cannot establish
the advertised service's identity. Upstream officially targets
Chrome/Chrome for Testing; Electron/CEF attachment is experimental and unverified
for each runtime until reads/actions are tested in its own windows. A successful
MCP `tools/list` alone does not establish application compatibility. On setup or
connection failure, check the selected app's supported debugging setup and
refresh its discovery metadata before retrying this transport. Keep Bodhi open;
Nova's native AX and separately paired extension capabilities remain available.

Use `--enable-webmcp` to expose upstream's experimental WebMCP tools. Nova adds
Chrome's required `--enable-features=WebMCP` launch argument in isolated mode;
for an existing profile or endpoint, the browser must already have started with that
feature enabled. WebMCP requires Chrome 150+. `--expose-network-headers` and
`--enable-performance-crux` are explicit privacy opt-ins. The pinned 1.8.0
package does not support a
`--disable-javascript-evaluation` option, so Nova does not advertise or pass it.

The sidecar and Nova's optional [Secure Chrome Bridge](chrome/README.md) serve
different trust models: DevTools MCP is the broad, full-featured choice for
normal browser automation, DOM/network inspection, and performance debugging;
the Secure Chrome Bridge requires explicit per-page pairing and is preferable
when least-privilege page scoping matters. Nova's desktop tools remain the path
for browser chrome, native dialogs, and non-web UI.

Use the absolute path to the extracted release binary or the source-build
output. On Windows, use an escaped executable path such as
`"C:\\absolute\\path\\nova.exe"`. Use the source-build output for the
AX-first workflow below. If its directory is already on `PATH`, the command can
be `"nova"`.

Reconnect/reload the Nova MCP server in the client; Bodhi's main window can stay
open. See
[Permissions & code signing](#permissions--code-signing-macos) for legacy
direct-stdio and development-binary cases.

**HTTP clients** — run Nova as a server and connect over Streamable HTTP:

```sh
nova --http                       # 127.0.0.1:3100/mcp
nova --http --addr 127.0.0.1:8080 # custom loopback port
```

HTTP mode is currently a local transport: it keeps rmcp's default loopback
Host allowlist and does not configure remote-access authentication. Binding all
interfaces is not a supported LAN setup.

For rendered text on a canvas or complex page, `ocr(window="Demo", locate="Details", below="Plan B")` narrows an exact match to the column below a unique heading. It only locates text. Ambiguous or low-confidence matches stop the lookup.

For macOS window content, use `ax_read(target="window", window="Demo")`.
This skips the application menu and returns node IDs without marks or bounds.
Only unique enabled buttons with AXPress can be activated in this mode. After
each action, read again to verify its effect. To exercise this path and Live
against disposable AppKit windows, run `bash scripts/test-live-macos.sh locator`.

**First calls (current source build).** Call `ax_read` (optionally
`ax_read(window="<name>", mode="all")`) for semantic content and controls, then
`ax_activate(snapshot_id, node_id)` on an exact actionable node. Re-run
`ax_read` after the action to verify semantic state. If AX/UIA coverage is
absent or partial, use focused-window `ocr` for rendered text; use
`screenshot(window=...)` / `zoom_region` only when pixels are necessary
(layout, icon, color, image, canvas, or visual verification). All pointer tools
use the pixel space of the most recent screenshot; `cursor_position` instead
reports OS-global logical coordinates.

Semantic reads (`ax_read` and its `read_ui` alias) include supported control
state and identify scroll containers with `scrollable=true` in `all`/`content`
mode, including unnamed containers. Containers alone receive no action mark.
The target includes its window title and, when the selected macOS window
exposes `AXDocument`/`AXURL`, an optional `url`. Unsupported URL/state attributes
are omitted; Windows uses supported cached UIA states and ScrollPattern metadata.

Windows reads preserve cached ValuePattern text, including Unicode and multiline
values, for controls that expose the pattern. Empty, unsupported, failed, or
non-string values are absent; password fields and unknown password status stay
redacted. Controls exposing only TextPattern have no value fallback.

Native text writes (`type_text`, `write_clipboard`, batch typing, and
`ax_set_value`) omit the submitted text from tracing and acknowledgements.
Write diagnostics retain character/UTF-8 byte counts and native operation
details without echoing the value. Explicit reads such as `read_clipboard`
and `ax_read` still return the requested content.

</details>

<details>
<summary>System requirements, MCP tools and startup flags</summary>

## Requirements

- **Linux** See [Linux desktop](#linux-desktop).
- **macOS 14+** for the macOS desktop backend. The release archive is universal
  and runs on Apple Silicon and Intel Macs.
- **Windows x86_64 or ARM64** for the Windows desktop backend. GitHub Releases
  provide a native archive for each architecture.
- On Windows, `ocr` uses installed Windows OCR language packs. Use
  `nova --ocr-langs` to inspect available languages; install the needed pack if
  recognition reports that it is unavailable.
- Building on macOS requires the macOS 15 SDK / Xcode 16+ because of a
  transitive `apple-metal` build dependency; that is a build-time requirement,
  not Nova's minimum macOS runtime version.
- On macOS, **Screen Recording** permission is required for `screenshot`, `ocr`,
  and `list_windows`; **Accessibility** is required for `ax_read`, semantic
  activation, and input.

> macOS grants these permissions to the process it identifies as responsible
> for Nova. The managed `nova mcp` entrypoint and Bamboo plugin use the
> independent Nova.app on macOS. Direct stdio/HTTP can use the host app, terminal, or
> directly launched binary as the permission subject. See
> [Permissions & code signing](#permissions--code-signing-macos).

## Tools


| Tool | What it does |
| --- | --- |
| `desktop_task` | macOS only, separately authorized. When asked to open an app and perform a fixed task, send its name in `app` with `action` and an ordered `items` array. Use `press` for 1–8 explicit same-panel buttons or `search` for 1–3 independent native queries. One query may include `result` for an exact visible title in a matching result list. Nova checks each step locally. Stop on error and inspect before another decision. Never combine conditional or consequential actions. |
| `window_action` | macOS only. Read the foreground window or use `press` for one exact control name or `search` to submit the unique search field. For visible web labels use `rendered=true` and optionally `below` a heading. Check the returned observation before continuing. For a fixed series of 2–8 button names the user specified on one native panel, use `sequence`. All buttons must be visible before the first press. Nova checks each control again and stops if the panel changes unexpectedly or no response is observed. For navigation or conditional steps, inspect each result separately. |
| `ax_read` | Canonical `ax:read`: read semantic labels, text, values, roles, actions, state, and optional bounds through macOS Accessibility or Windows UIA, without a screenshot. Returns an ephemeral snapshot/node protocol and explicit coverage/status. |
| `read_ui` | Compatibility alias backed by the same `ax_read` traversal and cache generation. |
| `ax_activate` | Activate an exact actionable node from a fresh `ax_read`; rejects stale snapshot IDs and reports `route=ax\|uia\|web_dom\|element_center`. Every attempt consumes its generation before provider dispatch. |
| `screenshot` | Capture the whole display or a single `window=` — use for layout, icons, colors, images, canvas, and visual verification after semantic/OCR paths. |
| `zoom_region` | Magnify a rectangle of the last screenshot at native resolution — reads small targets on surfaces with no Accessibility tree. |
| `ocr` | Recognize on-screen text with Apple Vision on macOS or Windows Media OCR on Windows. `mode=auto` uses Accurate for languages outside Vision Fast's coverage or for weak Fast results. `mode=fast\|accurate` forces either policy on macOS. An optional strict `roi={x,y,width,height}` re-captures a rectangle from the current image through the native region path. Returns each line with a clickable center. |
| `click_mark` | Compatibility action for the latest numbered mark; prefer generation-safe `ax_activate`. |
| `left_click` / `right_click` / `double_click` / `mouse_move` / `scroll` | Pointer input in the pixel space of the last screenshot. |
| `cursor_position` | Read the cursor in OS-global logical coordinates; it is not converted into the last screenshot's pixel space. |
| `type_text` / `key_combo` | Keyboard input (full Unicode, incl. CJK + emoji). |
| `list_windows` / `list_applications` / `open_application` | Window & app introspection. |
| `inspect_app` | Optional macOS app capability discovery. Accepts an app name/bundle ID, or discovers running Chromium candidates when omitted; no caller-supplied port or permission prompt. |
| `read_clipboard` / `write_clipboard` | Clipboard access. |
| `ax_click` / `ax_set_value` / `ax_focus` | Drive controls by Accessibility role/label. |
| `dump_ax` | Read the raw AX/UIA tree for diagnostics and coverage debugging. |
| `batch_actions` | Run a sequence of input actions in one call. |
| `wait` | Pause for a specified number of seconds. |

With a compatible Bamboo host and the updated Nova preset, Bamboo preloads the authorized `desktop_task` tool. For a direct command such as “Open Dictionary, search for bamboo”, Bamboo can send an input-free `launch` alongside the model request. The streaming fallback waits for the model to emit the exact user-named app. After the full plan matches the launch, Bamboo passes the process and window IDs in `resume`. Nova rechecks the foreground window before sending input. Switching windows or cancelling stops subsequent input. Already dispatched actions remain in effect. Other hosts can still use one complete call.

`batch_actions` runs at most 64 actions sequentially and stops at the first
failure, without retry or rollback. Success keeps the newline-separated status
lines. Failure sets MCP `isError=true` and returns the same JSON in text content
and `structuredContent`: `completed: [{index, result}]`, `failed_index`, `reason`,
and `not_executed: {start, end_exclusive}`. Indices are zero-based; the half-open
range includes only actions after the failed step, which may already have partial
side effects. More than 64 actions is rejected before any action runs, with
`failed_index: null` and the whole batch marked unexecuted. Each acknowledgement
or reason is limited to 512 Unicode characters, retaining its beginning and end
with `…` in the middle when shortened. Typed text keeps character/UTF-8 byte
counts rather than plaintext. Inspect progress and obtain fresh `ax_read` state
before deciding what to retry; replaying the whole batch could repeat completed
side effects.

## Run

```sh
cargo run                      # stdio transport (default)
cargo run -- mcp                # managed MCP: Nova.app on macOS, stdio elsewhere
cargo run -- --http            # Streamable HTTP on 127.0.0.1:3100
cargo run -- --http --addr 127.0.0.1:8080
```

> The Swift runtime that ScreenCaptureKit links is located via an `LC_RPATH`
> baked in by `build.rs`, so no `DYLD_*` environment variable is needed for
> `cargo run`/`cargo test` or the standalone binary.

</details>

<details>
<summary>Nova.app, macOS permissions and code signing</summary>

## Nova.app development preview

Nova.app runs from the macOS menu bar and includes the matching MCP executable.
You can use it without installing Bamboo, Bodhi, Homebrew or a separate CLI.

> [!WARNING]
> The DMG and ZIP contain the same **DEVELOPMENT ONLY** app. It is ad-hoc
> signed, without Developer ID signing, notarization or stapling. Gatekeeper
> may block it. Updates can require granting permissions again.

1. In [Releases](https://github.com/bigduu/Nova/releases/latest), download
   `nova-v<version>-universal-apple-darwin-development-app.dmg` and its
   `.sha256` file. For releases with only a development app ZIP, use that
   archive and its checksum instead.
2. Verify the download with `shasum -a 256 -c <filename>.sha256`. Open the
   disk image or extract the ZIP. Drag Nova.app to Applications. If you
   already use `~/Applications/Nova.app`, keep a single copy in that location.
   Quit the running app before replacing it and eject the disk image.
3. Open the installed Nova.app. Look for **Nova** in the menu bar. Use
   **Models & Connections** to configure a model or **Show / Hide Nova Live**
   to bring up the floating panel. Grant Accessibility and Screen Recording
   to Nova as needed.
4. To connect an MCP client, set its command to
   `/Applications/Nova.app/Contents/MacOS/nova` with arguments `["mcp"]`.
   Use the absolute installation path if you chose your own Applications folder.

The ZIP remains the input for `nova app install`. Homebrew and the Bamboo
plugin still use the universal CLI `.tar.gz`. Updating that CLI does not
update the app. Keep any separate connector on the same version as Nova.app.

To package a local universal binary, run
`packaging/macos/package-development-app.sh ./nova <version> app-dist` followed
by `packaging/macos/package-development-dmg.sh app-dist <version>`.

#### Initial app setup and explicit local signing

Use the app archive and connector from the same release.

```sh
nova app status
nova app install --archive /absolute/path/to/nova-v0.3.8-universal-apple-darwin-development-app.zip \
  --sha256 <64-hex-digits-from-a-trusted-release-or-catalogue>
```

Both commands print one JSON report with `state`, `success`, `message`, and
`next_action`; valid apps also report their path, version, signing type,
`development`, and `connector_compatible`. Status checks the current account's
`~/Applications/Nova.app`, then `/Applications/Nova.app`, without creating
directories, starting the app, capturing the desktop, or requesting permissions.
States are `missing`, `installed`, `already_installed`, `unsupported`, and
`error`; refused or unsupported installation exits unsuccessfully.

Installation accepts a local ZIP and independently supplied SHA256. It checks
the archive, bundle identity, both Mac CPU architectures and code signature,
and requires the app version to match this connector. It publishes only an
absent `~/Applications/Nova.app`, refusing any existing canonical app, symlink,
or unsafe installation directory. Source ZIP bytes stay unchanged. By default,
app metadata and download quarantine are retained, and no signing identity is
accessed. SHA256 verifies the selected bytes; obtain it from a trusted publisher.
There is no replacement or update command, automatic launch, or privacy grant.

For the explicitly selected `local_ad_hoc` distribution path, add
`--local-sign` to the same install command. After hash, ZIP, app identity,
architecture, original signature and version checks pass, setup removes only
the private staged app's download quarantine and ad-hoc signs its executable
and app, inside out, with the fixed `com.zenith.nova` identifier. It then verifies
the signatures before initial publication. The supported app's only executable
is `Contents/MacOS/nova`; unexpected nested executables are rejected.

This mode never accesses a keychain, creates a certificate, changes certificate
trust, or grants privacy permissions. Signing or quarantine errors return an
`error` JSON report with manual guidance and clean up the private stage. The
original archive and any existing canonical app remain unchanged.

Both the original development archive and a `local_ad_hoc` installation report
`signing: "ad_hoc"` and `development: true`. Neither is Developer ID signed or
Apple-notarized. Ad-hoc signatures depend on the app's bytes: the fixed bundle
identifier does **not** establish TCC continuity across app updates. Status stays
passive. Open Nova.app through macOS and grant the permissions you need, then
reconnect only Nova MCP; Bodhi can remain open. Existing apps, including
`/Applications/Nova.app`, remain untouched even with `--local-sign`. Production
Apple signing, upgrades and real TCC acceptance remain separate work tracked in
[#36](https://github.com/bigduu/Nova/issues/36).

## Permissions & code signing (macOS)

### Inspect an application's interaction options

Use `inspect_app` when setting up an application or checking which interaction
route is available. It is optional; ordinary native interaction still starts
with `ax_read`.

```json
{"app": "Slack"}
```

The selector accepts a running application's name or bundle identifier. Exact
matches take priority over partial matches. Omit `app` to discover running
Electron, Chromium, and CEF candidates, including applications with no discovered
debugging connection. Names alone do not confirm a runtime: Nova checks known
framework containers and their executable evidence. Unknown or unreadable
bundles remain unknown.

The default result contains application identity, runtime, inspection status,
the currently available native route, and a next step. Nova finds process-owned
local connection candidates internally; callers do not need to find or supply
ports. For diagnostics only, use:

```json
{"app": "com.example.application", "details": true}
```

Detailed output includes bundle/runtime evidence, process start identities,
endpoint provenance, and metadata verification. Nova checks the selected app's
owned listeners, recognized debugging flags, and the exact `DevToolsActivePort`
file only when a `--user-data-dir` flag evidences the profile location. It does
not scan profile contents or return full arguments/environment. Programmatically
enabled ports can be discovered through listener ownership even when a flag is
absent from the OS argument list.

`browser_endpoint_available` means a metadata-only browser handshake succeeded;
it does **not** attach browser tools, grant authorization, or verify the full
Chrome DevTools MCP toolset. Native `ax_read` still uses Accessibility, and the
result reports when that permission is needed. Node inspector endpoints,
incompatible endpoints, stale evidence, and incomplete inspection remain
distinct. No discovered port is not proof that debugging is disabled. Enablement
and whether a particular application can support a restart-based change remain
unknown until verified for that application.

Discovery does not launch, focus, quit, or restart applications, request
permissions, modify bundles/arguments, or open a debugging service. Network
requests stay on verified process-owned loopback sockets: `/json/version`,
`Browser.getVersion`, and `Target.getBrowserContexts` only. There is no page
enumeration, script evaluation, input, or `Browser.close`. HTTP proxies and
redirects are disabled; advertised WebSockets must keep the same owned address
and port. Ownership/start identity is checked before and after probing.

An investigation allows 8 seconds overall, 16 result apps, 32 processes per app,
4 helper generations, 8 endpoint probes per app, and 2 evidenced profiles. Each
metadata probe has a 900 ms deadline; HTTP bodies and WebSocket messages are
limited to 32 KiB, the WebSocket exchange to 128 KiB and 16 frames per reply.
Framework lookup is limited to 64 entries in an app's `Contents/Frameworks`,
plus at most four version directories in each recognized framework. Limits
or unavailable evidence are reported as incomplete, rather than silently
claiming that an application has no debugging support. Concurrent calls receive
a busy result. Windows/Linux return an explicit unsupported result; their
existing native tools are unchanged.

On macOS, resident desktop transports keep the process main run loop active,
so applications launched or quit after the first inspection appear or disappear
without restarting Nova or its MCP host. Relaunching an application triggers
fresh process/start-time and endpoint ownership checks. This inventory refresh
does not require Screen Recording or Accessibility permission. The `mcp` and
`--connect` byte proxies return before this desktop event loop and bootstrap.

The automated tests use fake bundles, process records, and loopback services.
The ignored `own_listener_and_process_start_identity_match` test inspects only
its own process/listener. The ignored `e2e_app_inspection` acceptance test requires
an explicitly prepared app with a `dev.nova.acceptance.*` bundle identifier and
`NOVA_TEST_APP_BUNDLE_ID`; it never defaults to inspecting the user's running
applications.

`cargo test --test e2e_resident_app_inspection` runs a separate macOS regression
whose test binary owns the real process main thread. In one resident process it
seeds discovery, launches a unique temporary AppKit app, checks appearance,
quits it, checks disappearance, and checks a new process identity on relaunch.
It repeats this with an internally allocated random listener that simulates
the narrow CDP handshake; the fixture is not Chromium and is reported as an
unknown runtime. It creates no windows and requests no permissions. Real
Electron/Chromium lifecycle acceptance remains a separate check. The test-only
`--without-main-loop` argument is a negative control that reproduces the old
stale-inventory failure; it is expected to fail.

### Permission ownership

*The Nova.app menu is a **Preview** in v0.3.0; real-desktop acceptance is tracked in [#34](https://github.com/bigduu/Nova/issues/34).* The packaged macOS app has a **Nova** menu-bar entry. It shows the local
service's **Starting**, **Ready**, or **Failed** state separately from
**Accessibility** and **Screen Recording**. Ready means the local service is
listening; it does not imply either permission is granted or Chrome is paired.
If startup fails, the menu stays available with a failed state. A duplicate
launch exits and leaves the existing service owner running.

Startup and **Refresh Status** only check current permissions. They do not
capture anything, open Settings, request a permission, or wait on the Chrome
pairing queue. **Request Accessibility…** asks only for reading and operating
native application controls. **Request Screen Recording…** asks only for
screenshots and screen text recognition. Each section also has its own
**Open … Settings** action. A “Not granted” result may mean permission has not
been requested yet; it does not distinguish that case from denial.

After changing a permission, choose **Refresh Status** and retry the Nova tool;
Bodhi can remain open. Capture continues to use the existing helper and its
permission-change recovery on the next capture request; refresh itself neither
starts nor restarts a capture helper. **Quit Nova** ends the service and its
connections. Reopen Nova and reconnect only the Nova MCP server in the client
when needed. There is no automatic request replay or restart control.

The menu is available only in the macOS app service. Direct stdio/HTTP and
connector processes keep their existing transports and have no status menu.
This UI does not guarantee that permissions survive replacing/signing Nova or
an OS update; those remain separate installation and release checks.

The independent app transport is the preferred permission model: grant
**Screen Recording** and **Accessibility** to `Nova.app`, then use
`nova mcp` (or explicit `nova --connect`). The connector never initializes
CoreGraphics or Accessibility, so Bamboo, Claude Desktop, and terminals no
longer need Nova's desktop permissions.

Keep Nova.app installed independently and unchanged when upgrading Bodhi. The
new Bodhi/plugin connector connects to the same app-owned service, so its own
build/signing identity does not become Nova's permission subject. This is an
architectural guarantee about where desktop calls execute; signed installation
and real TCC upgrade acceptance remain separate release gates. Replacing Nova.app
itself, changing its signature, or an OS permission decision can still require
granting permissions again. The development preview is ad-hoc signed.

After granting Nova permissions in System Settings, retry the tool. If macOS
requires a restart for the change, quit/reopen **Nova.app**, then reconnect only
the **Nova MCP server** in the client. Keep Bodhi's main window open. The
connector does not replay interrupted requests or automatically restore an MCP
session after Nova exits. Do not remove/re-add Bodhi's grants to repair this
managed Nova path.

Two details still matter for direct stdio/HTTP and source-development modes:

**Grant the responsible process for the way Nova is launched.** macOS TCC may
attribute a child process to its responsible parent app. For legacy direct
stdio MCP (an empty argument list), grant Claude Desktop, Bamboo, or the
terminal/IDE that launches Nova. For a directly launched CLI/HTTP process, macOS may instead use the Nova
binary. If granting the expected host does not work, add the installed `nova`
binary (or `target/release/nova`) as a fallback under *System Settings → Privacy
& Security → Screen Recording* and *Accessibility*.

**Keep the identity of whichever process receives the grant stable.** If Nova
itself is the permission subject, `cargo build` produces an ad-hoc,
*linker-signed* binary whose code-signing identity is a content hash
(`nova-<hash>`). It changes every build, so a direct binary grant stops applying.
Sign Nova with a stable self-signed identity when developing in that mode:

```sh
cargo build --release
./scripts/dev-codesign.sh --release   # re-sign after EVERY build
```

The first run creates a `Zenith Nova Code Signing` identity in your login keychain
(click **Always Allow** once if codesign prompts) and signs the binary with a
fixed identifier (`com.zenith.nova`). A direct Nova grant then survives rebuilds
that are re-signed with the same certificate. Host-app grants likewise depend on
the host keeping a stable signing identity.

> **Troubleshooting — `screenshot` fails with a "wedged" / "busy" capture error.**
> All captures (and window enumeration) run in ONE shared per-user daemon
> (`nova --capture-daemon`, flock-elected, socket `/tmp/nova-capture-<uid>-<hash>.sock`),
> because `replayd` keys clients by **executable path** — two same-binary
> ScreenCaptureKit clients evict each other's XPC identity and wedge every new
> stream start. The daemon kills itself if a capture exceeds its 8s watchdog,
> and the client auto-recovers: kill+respawn the daemon, then (second failure)
> SIGKILL all nova capture processes and `killall -9 replayd` — wedges self-heal
> without manual action. If they don't: `nova --selftest` (probes ScreenCaptureKit
> in a sacrificial subprocess, then the daemon path) and read
> `/tmp/nova-capture-worker.log` (step trace) + `/tmp/nova-capture-daemon.log`
> (daemon stderr). Manual remedy = kill the processes holding streams
> (`pkill -f -- --capture-daemon`), NOT replayd: plain `killall replayd` is a
> no-op (replayd ignores SIGTERM), and even `killall -9 replayd` doesn't cure a
> wedge while a stream-holding client survives — it just reconnects and re-wedges
> the fresh replayd.

</details>

<details>
<summary>Coordinates, testing and releases</summary>

## Coordinate grounding

*The virtual cursor below is part of the Nova.app **Preview** in v0.3.0; real-desktop acceptance is tracked in [#70](https://github.com/bigduu/Nova/issues/70).* In macOS **Nova.app**, coordinate-backed mouse movement, clicks and scrolls
also show a purple virtual arrow at the supplied logical point. Click rings
and scroll direction cues fade after 400 ms; the arrow clears after 1.2 seconds
of inactivity. The panel passes through mouse input and cannot take keyboard
focus. Foreground input still moves the real pointer; PID/background delivery
keeps its existing behavior. Batch uses the same native backend. Internal
pointer restoration after element-center fallback leaves the cue at that click.
Feedback marks an input attempt; it does not confirm the target accepted it.
Semantic-only AX actions and browser DOM actions do not infer cursor positions;
direct no-UI transports and pure connectors do not create this overlay.

Display and region captures exclude the reserved cursor window only when its
owner resolves to the same Nova executable, including updates to a warm capture
stream. Other-app single-window captures keep their existing filter. Rendering,
click-through, focus/pointer behavior, batch, cold/warm screenshot exclusion and
Quit cleanup still require controlled real desktop acceptance; automated tests
do not establish those GUI results. Multi-display and full-screen behavior also
need live verification on the available setup.

A general LLM judging pixel coordinates off a downscaled screenshot is the main
source of mis-clicks — so the primary path avoids pixels entirely.

- **`ax_read` first (no image)** — returns actionable controls and
  non-actionable readable content in deterministic tree order. A successful
  macOS read requires Accessibility but does not contact ScreenCaptureKit.
  `permission_denied` means fix that grant; it is not an instruction to take a
  screenshot.
- **Fresh semantic action** — call `ax_activate` with the returned snapshot and
  node IDs. Native AX/UIA and the browser DOM bridge are tried before a freshly
  revalidated element-center click. Stale generations fail closed; every
  activation attempt consumes its generation before provider dispatch, so read
  again after any result.
- **OCR second** — when coverage is absent/partial and the missing information
  is rendered text, use focused-window OCR and its returned text center with
  `left_click(..., source="ocr_center")`.
- **Screenshot/zoom last** — use pixels for visual-only state or a surface with
  no semantic/text representation; coordinate clicks report
  `route=visual_coordinate`. Screenshot marks and `click_mark` remain available
  for compatibility.

When a screenshot *is* needed, **all click/move/scroll tools work in the pixel space
of the last screenshot** — the server remembers that frame and maps clicks back to
the real screen, so the model just "clicks what it sees":
- `screenshot(window: "<name>")` — capture a single window (substring of its
  title or app name) instead of the whole display. Smaller, sharper image → less
  context and far less downscaling → better precision. Later clicks map into
  that window.
- `zoom_region(x, y, w, h)` — magnify a rectangle of the last screenshot at
  native resolution (capturing only that rectangle). For reading small targets
  on surfaces that expose no Accessibility tree (canvas, games, custom views),
  where coordinates are the only option. A labeled coordinate grid is overlaid
  so the model reads positions straight off the axes.

## Testing

The suite is split into fast, hermetic tests (run by default) and side-effecting
end-to-end tests (opt-in, `#[ignore]`d).

### Default — unit + hermetic integration tests

```sh
cargo test
```

Runs everything that has no side effects and needs no special permission:

- unit tests for coordinate scaling, the key/char keystroke maps, combo parsing,
  batch (de)serialization, and MCP tool registration;
- `tests/e2e_interaction.rs` — screenshot→logical coordinate mapping (via
  `CGDisplay`, no permission needed) and a **non-destructive** clipboard
  round-trip (snapshots and restores the clipboard).

This is what the macOS `test` job runs in CI (see `.github/workflows/ci.yml`;
the workflow also has Windows cross-check and Linux headless jobs).

### End-to-end tests (`#[ignore]`d)

These either post **real input events** (they move the cursor, click, scroll, or
type into the focused window) or require **Screen Recording** permission, so they
are excluded from `cargo test` and must be opted into. Run them on a desktop
session where that's acceptable:

```sh
# all of them
cargo test -- --include-ignored

# or a single one
cargo test --test e2e_input mouse_move_roundtrips_through_cursor_position -- --ignored
```

| Test (file) | What it does | Needs |
| --- | --- | --- |
| `semantic_snapshot_reads…` (`e2e_ax_read`) | Resolves and reads a focused or `NOVA_AX_WINDOW` app through AX/UIA without pixel capture | Accessibility / logged-in UIA desktop |
| `mouse_move_roundtrips…` (`e2e_input`) | Moves the cursor, reads it back via `cursor_position`, asserts the position — restores the cursor | Accessibility |
| `click_events_post…` (`e2e_input`) | Left/right/double click on the empty desktop corner (Esc dismisses the menu) | Accessibility |
| `scroll_events_post…` (`e2e_input`) | Posts vertical scroll events | Accessibility |
| `type_text_posts…` (`e2e_input`) | **Types into the focused window** | Accessibility |
| `open_application_launches…` (`e2e_input`) | Launches/focuses System Settings | — |
| `list_windows_returns…` (`e2e_input`) | Enumerates on-screen windows | Screen Recording |
| `e2e_capture_display_returns_valid_jpeg` (`e2e_screenshot`) | Captures the display, checks the JPEG | Screen Recording |
| `e2e_capture_dims_match_target_dims_contract` (`e2e_screenshot`) | Asserts capture dims match the click-coordinate mapping | Screen Recording |
| `e2e_window_screenshot_produces_view_frame` (`e2e_screenshot`) | Captures a window and validates its view-frame metadata | Screen Recording |
| `ocr_recognizes_text_on_the_display` (`e2e_ocr`) | Runs Apple Vision OCR on a live capture; asserts text + in-bounds line centers | Screen Recording |
| `daemon_*` / `client_*` / `concurrent_*` (`e2e_capture_worker`) | Shared capture daemon: capture, kill→respawn recovery, concurrent clients, clean-error survival | Screen Recording |
| `legacy_pipe_protocol_still_served` (`e2e_worker`) | Old `--capture-worker` pipe protocol, proxied into the daemon | Screen Recording |
| `stdio_server_completes_handshake_and_lists_tools` (`e2e_stdio`) | Exercises the stdio (JSON-RPC) transport end-to-end | — |
| `safari_opens_google_and_nova_reads_the_homepage` (`e2e_safari_google`) | Launches Safari, opens Google, and reads the page through Nova | Network + Screen Recording + Accessibility |

> `mouse_move_roundtrips…` proves the macOS pointer post and cursor read-back
> round-trip using logical coordinates. The non-ignored interaction test covers
> screenshot→logical coordinate arithmetic, while the live screenshot tests
> cover captured-dimension contracts.
>
> Run `e2e_capture_worker` **single-threaded** (`-- --ignored --test-threads=1`):
> the tests share one daemon/socket.

`list_applications_returns_app_bundles` (in `e2e_input`) is **not** ignored — it
only reads Spotlight and is tolerant of a Spotlight-less CI host.

### Lint & format

```sh
cargo fmt --all -- --check
cargo clippy --all-targets
```

## Releasing (maintainers)

A version tag drives everything via `.github/workflows/release.yml`. The
workflow resolves the tag once, verifies it against `Cargo.toml` and the event
commit, and makes every source-building job check out that immutable commit. It
builds and smoke-tests the universal macOS CLI and development-only Nova.app,
creates the Release with those assets, then sequenced jobs attach native Windows
x86_64/ARM64 archives and the Bamboo plugin bundle. The CLI `.tar.gz` name and
checksum outputs stay unchanged for Homebrew and the Bamboo plugin
manifest.

### Publishing Nova to npm

After signing the release, the release workflow dispatches [Publish Nova to npm](https://github.com/bigduu/Nova/actions/workflows/publish-cli-npm.yml)
on `master`. A read-only job verifies the immutable tag, commit, signed bundle,
release receipt and all five native programs. It packages them with the tagged
launcher and README. The `npm-cli` job uses GitHub OIDC to publish this single
archive with provenance. The workflow verifies the exact tarball and `latest`.
The old `@bigduu/nova-plugin` package stays available for existing hosts through
0.3.7 and receives no further releases.

**One-time setup.** Restrict the GitHub environment `npm-cli` to the `master`
branch. In [npm package settings](https://www.npmjs.com/package/@bigduu/nova/access),
add a [GitHub Actions trusted publisher](https://docs.npmjs.com/trusted-publishers/)
for `bigduu/Nova`, workflow filename `publish-cli-npm.yml`, environment `npm-cli`.
Allow direct `npm publish`. Keep account 2FA enabled. No npm token is needed in
GitHub. Keep the workflow filename and environment aligned with the trusted publisher.

**Verify or retry.** Run the Nova workflow on `master` with the stable version,
its full tag commit and `operation=verify`. To publish, change the operation to
`publish`. This reuses the signed GitHub Release without rebuilding it.

```sh
version=0.3.8
gh workflow run publish-cli-npm.yml --repo bigduu/Nova --ref master \
  -f version="$version" -f release_commit="$(git rev-parse "v$version^{commit}")" -f operation=verify
```

The command queues verification only. After a successful `publish` run, check
`npm view @bigduu/nova dist-tags.latest`. A retry for an existing version fails
if `latest` is missing or behind. Check registry propagation before retrying.

Run the hermetic release checks before tagging:

```sh
scripts/test-release-workflow.sh
```

The release tag must match the manifest version. Release tags must be protected from force updates;
the workflow also serializes runs by tag and re-verifies the tag before its first
upload. The Nova.app asset must remain labeled
**DEVELOPMENT ONLY** until all production distribution gates are complete:

- sign nested code and the outer app, in that order, with a Developer ID
  Application identity and the hardened runtime;
- submit the distribution artifact to Apple's notary service and verify the
  accepted ticket;
- staple the ticket to the app and validate it with `codesign` and `spctl`;
- authenticate local MCP and Chrome bridge peers with macOS audit tokens and
  designated code requirements, rather than relying on same-UID sockets alone;
- run the packaged native host and extension against a real Chrome install,
  including pairing, navigation revocation, stale snapshots, and disconnects;
- pin third-party GitHub Actions by full commit SHA before treating the release
  workflow as a production supply-chain boundary;
- smoke-test launch, upgrade, `nova --connect`, Screen Recording, and
  Accessibility grants on clean Apple Silicon and Intel macOS 14+ machines.

Do not describe the ad-hoc-signed app preview as a production-ready macOS app.

</details>

## License

[MIT](LICENSE) © bigduu · [Bodhi](https://github.com/bigduu/Bodhi-AI) · [Zenith](https://github.com/bigduu/Zenith)

[![Listed on Rustyard](https://rustyard.store/badge.svg)](https://rustyard.store/apps/nova/)
