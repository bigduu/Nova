# Nova

[安装](#安装) · [快速开始](#快速开始) · [接入 MCP](#在-mcp-客户端中使用) · [性能实测](#macos-桌面操作实测) · [下载](https://github.com/bigduu/Nova/releases/latest) · [English](README.md)

Nova 让 AI 助手操作你电脑上的应用。用 **Nova Live** 找到指定按钮，确认点击后再核对结果。也可以通过 **MCP** 接入已有的助手，让它查看窗口、识别文字、操作控件。

![流程示意。Nova Live 在演示窗口找到开始按钮，等待用户确认后点击，核对窗口是否显示已就绪。](docs/demos/live-preview-zh.svg)

*本地任务示意。这里指定了要核对的状态，Nova Live 会等你确认后再点击。*

## 安装

使用 Node.js 18 及以上版本安装命令行工具。支持 macOS 14 及以上版本（Apple Silicon 或 Intel）、Windows 和 Linux（x64 或 ARM64）。Linux 还需要安装 [X11 或 Wayland 桌面依赖](#linux-桌面版)。

```sh
npm install --global @bigduu/nova@latest
nova --version
```

Mac 也可以用 `brew install bigduu/tap/nova` 安装。桌面操作会影响当前会话，请先关闭含有敏感信息的窗口，并核对宿主请求的权限。

## 快速开始

**先在终端预览。** 下面的指令会在本地匹配，显示打开 Chrome 的计划后退出，浏览器不会启动。

```sh
nova live "打开 Chrome"
```

需要实际启动时，运行 `nova live --execute "打开 Chrome"` 并在终端确认。想用桌面悬浮球，可以运行 `nova settings` 选择模型，再运行 `nova live`。

**试试图中的任务。** 选一个按钮名称唯一的测试窗口，把「演示」「开始」「已就绪」换成实际的窗口标题、按钮名称和预期状态。先预览，确认目标后再加上 `--execute` 并按提示批准。

```sh
nova live --window "演示" --local-only --expect "已就绪" "点击 开始"
```

`--local-only` 让任务留在本机。使用模型时，即使只预览，也可能向配置的模型服务发送按钮名称或窗口截图。

## 在 MCP 客户端中使用

在 Cursor 或 Claude Desktop 的 MCP 配置中添加下面的条目。只连接可信客户端。直接调用 MCP 工具时，审批方式由客户端决定。

```json
{
  "mcpServers": {
    "nova": { "command": "npx", "args": ["-y", "@bigduu/nova"] }
  }
}
```

先试一个只读任务。

> 用 Nova 列出「演示」窗口中的按钮。不要点击或输入任何内容。

针对网页和自绘界面的可见文字，`ocr(window="Demo", locate="详情", below="方案 B")` 可以在唯一标题下方同一列查找完整文字。只定位，不点击。遇到重名或低置信度会停止。

在 macOS 上用 `ax_read(target="window", window="Demo")` 只读取目标窗口，跳过全局菜单。返回节点 ID，不返回编号标记或坐标。只有名称唯一、已启用且支持 AXPress 的按钮能在此模式下激活。执行后重新读取窗口核对结果。可用 `bash scripts/test-live-macos.sh locator` 在临时 AppKit 窗口中验证 MCP 和 Live。

优先用 `ax_read` 查找控件，再用 `ax_activate` 操作。每次尝试激活后，快照就会失效。再次操作前需要重新读取。无障碍信息不足时再考虑 OCR 或截图。

## 浏览器操作实录

![Nova 逐项确认三条发布检查项，生成摘要并读取最终状态。](docs/demos/browser-checklist-zh.gif)

Nova 0.3.7 通过 Chrome DevTools MCP 1.8.0 在独立的 Chromium 窗口中操作[本地演示页](docs/demos/fixture.html)。录屏展示真实的导航、点击和状态核对。测试结果和发布内容均为示例数据。

[静态图](docs/demos/browser-checklist-zh.png) · [录制脚本](docs/demos/record-browser.mjs) · [MCP 调用记录](docs/demos/browser-evidence.json)

## macOS 桌面操作实测

收到「打开词典，查询竹子」这类明确指令时，Bamboo 可以一边启动应用，一边让模型规划后续步骤。六组配对测试中，从点击发送到创建应用进程的中位耗时从 **3.97 秒降至 0.97 秒**。新版六次都在模型首次响应前启动应用，其中三次在一秒内启动。录到窗口首帧的中位耗时为 **1.61 秒**。

| 耗时中位数或完成次数 | 等待模型输出应用名 | 并行启动 | 配对数 |
| --- | ---: | ---: | ---: |
| Bamboo 准备请求 | 1.41 秒 | 0.70 秒 | 6 |
| 请求模型到收到首段文本或工具参数 | 1.65 秒 | 1.67 秒 | 6 |
| 发送到首次调用 Nova | 3.39 秒 | 0.73 秒 | 6 |
| 发送到创建应用进程 | 3.97 秒 | 0.97 秒 | 6 |
| 发送到窗口首帧被捕获 | 4.45 秒 | 1.61 秒 | 5 |
| 发送到最终回复 | 10.54 秒 | 9.40 秒 | 5 |
| 完成任务且回复经核验 | 5/6 | 6/6 | 6 |

<details>
<summary>测试任务、环境与缺失数据</summary>

两种模式各执行三项任务，每项两次。每次新建 Lotus 对话并关闭目标应用。计算器要实际按七个按钮，核对 7 × 8 + 12 的显示结果为 68。词典要依次查「竹子」「月亮」「天空」，返回拼音和第一条释义。App Store 要搜索 Keynote，进入详情页并核对标题和开发者，全程不下载。

测试在同一台运行 macOS 15.4.1 的 Apple 芯片 Mac 上完成。两种模式各预热一次，再交替执行，使用同一份 Bamboo 开发构建、Nova 的 release 构建和关闭思考的 DeepSeek Flash。并行模式还推迟了可选技能推荐，并加快了本地化应用名查找。部分测试期间有其他编译任务在后台运行。

[12 次逐项计时](docs/demos/desktop-task-macos.csv)以点击发送为起点，单位为毫秒。准备时间从浏览器发出聊天请求算到 Bamboo 调用模型服务。模型等待时间包含传输，止于 Bamboo 读到首段文本或工具参数。每项中位数只使用两边都有该项数据的配对。一次计算器窗口录屏中断，缺少首帧时间。旧版有一次已进入 App Store 正确详情页，但等到 78 秒仍未收到最终回复，计为失败。补录和中断测试不计入统计。

</details>

## 参考手册

<details>
<summary>模型中心、桌面浮窗和 Nova Agent</summary>

## 模型中心

在 Mac 状态栏的 Nova 菜单选择**模型与连接**，也可以运行 `nova settings`。
在悬浮框中，Mac 按 **⌘ + 逗号**，Windows 按 **Ctrl + 逗号**。
模型中心使用独立的 NSH 原生窗口，直接管理模型和连接，无需浏览器或本地 HTTP 服务。
下载时请保持窗口开启。保存的设置会在下次向 Nova Live 提交指令时生效。

- 选择 **Bamboo** 可以跟随默认对话模型，也可以单独为 Nova 指定模型。指定的模型不可用时会停止请求。
  视觉模型仍由 Bamboo 独立管理。
- 选择 **OpenAI 兼容接口** 后可以填写地址和模型 ID，也可以获取模型列表。窗口提供 Ollama、
  LM Studio 等本机地址。远程地址须使用 HTTPS。新密钥存入系统凭据库。发送图像需要另行开启，
  测试连接只会发送一条简短的文本请求。基础地址会自动追加 /chat/completions，
  完整 POST 地址按原路径调用，需要手动填写模型 ID。SSE 流式接收 OpenAI Chat Completions
  事件，直到 [DONE]。JSON 一次返回。自动模式沿用原有行为，对话流式输出，测试和决策用 JSON。
  Nova 不会切换响应方式重试同一个请求。
- **本地模型**支持下载、取消、断点续传和 SHA-256 校验。已安装表示文件和大小符合预期，
  点击校验会检查全部文件的哈希值。默认目录为 `~/.nova/models`，也可以在启动前将
  `NOVA_MODELS_DIR` 设为现有目录的绝对路径。已链接的外置磁盘离线时会停止下载。

在 Apple 芯片 Mac 上首次运行 `inference/setup-macos.sh` 安装推理环境。下载后点模型右侧的**使用**，
下次在悬浮框输入时直接在本机推理，无需连接 Bamboo。**Qwen** 支持文字问答，以「定位」开头可查看当前窗口。
**Dexter** 定位控件，**VLX** 判断当前窗口中的任务是否完成。视觉预览不会点击。支持 Whisper 的版本会自动使用它转写语音。
首次使用需从磁盘加载权重，Nova 会保留一个推理进程，空闲十分钟释放。手动配置时在 `[backend]` 下填
`type = "on-device"`，将 model 设为 "qwen"、"dexter" 或 "vlx"。这些模型不提供 `nova agent` 工具规划。

命令行也支持 `nova models list`、`nova models pull dexter`、`nova models verify dexter`
和 `nova models infer dexter --image screenshot.png "找到搜索按钮"`。

## 桌面浮窗（开发预览）

运行 `nova live` 打开悬浮球。原有命令 `nova overlay` 仍然可用。
macOS 也可在 Nova.app 菜单中选择 **Show / Hide Nova Live**。
拖动小球或左侧 Logo 移动浮窗，单击切换收起和展开。浮窗在普通应用上方，展开时只有
Logo 和一行输入框。按回车提交，回答显示在上方，长回答可以滚动。按 Esc 停止，
空闲时按 Esc 收起。用 ⌘W 或 Alt+F4 关闭浮窗。

提交后，星标周围的加载环会转动，提示框显示正在分析、等待模型或执行操作。等待超过一秒会显示已等时间。需要你确认时，加载环停下，界面显示具体操作。按 ⌘Enter（Windows 和 Linux 上按 Ctrl+Enter）只确认当前这一步，按 Esc 停止。停止不会撤销已经执行的操作。开启系统的“减少动态效果”时，状态文字和等待时间仍会更新。

在浮窗中使用默认后端时，输入 `打开 Chrome` 或 `打开 Chrome，然后用 Google 搜索杭州天气` 并回车即可。
明确的启动和公开搜索指令在本机直接处理，无需再次确认。搜索会在常用的 Chrome 配置中打开，
将关键词交给所选搜索引擎，可能留下浏览记录。可以指定百度、Google 或 Bing。未指定时优先使用
`NOVA_SEARCH_ENGINE`，否则按系统地区选择（中国用百度，其他地区用 Google）。

使用 Bamboo 时，浮窗也能理解“帮我用必应查一下杭州天气”这样的口语请求。Nova 会核对模型返回的搜索词和引擎是否与原话一致，并在打开 Chrome 前请你确认。缺少城市等关键信息时，可补全指令再提交。

**语音输入**　在 Mac 上右键点击小球或在输入框按 ⌘D，Windows 在输入框按 Ctrl+D。
说完一句并停顿，Nova 就会发送，按 Esc 可取消。每次最多听 20 秒。音频只在本机处理，
识别完成的文字与键盘输入走相同流程。首次使用请允许麦克风访问。Windows 使用已安装的
系统语音语言，也可以按 Win+H 听写后手动回车。

Mac 默认使用与浮窗语言对应的本机听写（中文或英文），请按系统提示开启听写并允许语音识别。
如需离线 Whisper，可安装 CMake 后用 `--features local-speech` 构建，并把
[多语言 Base Q5_1 模型](https://huggingface.co/ggerganov/whisper.cpp/blob/main/ggml-base-q5_1.bin)
放到 `~/.nova/models/whisper/ggml-base-q5_1.bin`。Nova 会在加载前校验 SHA-256。
模型就位后只需麦克风权限。

要操作窗口里的控件，先切到该应用，再打开输入框，例如输入 `点击“搜索”`。Nova 自动识别前台窗口，
显示虚拟光标。每次操作都需按 ⌘回车（Windows 为 Ctrl+Enter）确认。修改指令会停止当前任务。
Nova 在确认后再次核对窗口、画面和控件。停止不会撤销已发出的操作。

独立运行时，macOS 状态栏的 **✦ Nova Live** 菜单可以隐藏、恢复或退出浮窗。
隐藏会停止当前操作。常驻 Nova.app 沿用已有菜单。两端通过 NSH Core 计算浮窗布局，
由系统原生控件处理文本编辑和输入法。

无需重复配置模型。浮窗、`nova live` 和 `nova agent` 需要推理时，会向本机
`127.0.0.1:9562` 的 Bamboo 查询默认聊天账号和模型，并与可用模型目录核对。
默认账号未指定模型时，仅在该账号只有一个可用模型时自动选用。有多个候选或所选模型
不可用时，请在 Bamboo 设置默认聊天模型。下一次请求会重新查询。只有 Bamboo 明确授权
的视觉模型可以接收截图。旧版不提供默认设置接口时，沿用已授权的视觉模型。
不需要推理的精确按钮点击可离线使用。

保存在 `~/.nova/config.toml` 的连接设置会在下次请求时生效。
修改 `NOVA_CONFIG` 指向的绝对路径、环境变量密钥或 ACP 命令后请重启。
以下示例直连兼容 OpenAI 的服务，请替换地址和模型 ID。

```toml
[backend]
type = "openai-compatible"
base_url = "http://127.0.0.1:3425/v1"
model = "your-model-id"
api_key_env = "NOVA_API_KEY"
vision = false
transport = "auto"  # auto、sse 或 json
endpoint = false    # 完整 POST 地址填 true

[desktop]
floating_ball = true

[semantic]
mode = "auto"
```

- 只允许 HTTPS 或本机回环 HTTP。无需鉴权时删掉 `api_key_env`。需鉴权时指定以 `_KEY` 或 `_TOKEN` 结尾的环境变量名，或填 `"keychain"`。macOS 使用服务 `Nova Live`，账户为去掉尾部斜杠的地址。Windows 使用通用凭据 `Nova Live/<地址>`。请勿把密钥写进配置文件。
- 问答将文本交给模型。浮窗需要发送按钮名或窗口图时会先征求本次任务授权。兼容服务只在 `vision = true` 时能接收截图。命令行预览也可能发送数据，离线执行请使用 `--local-only`。
- 使用 Bamboo 时将整个 `[backend]` 替换为仅含 `type = "bamboo"` 的配置，默认连接本机 9562 端口。仅本机匹配用 `type = "local"`。Bamboo 仍可通过 `nova mcp` 操作桌面。
- 使用 ACP 时将 `[backend]` 替换为 `type = "acp"`、`command = "/absolute/path/to/agent"` 和 `args = ["--acp"]`，按实际程序修改。Windows 需使用 .exe。浮窗或 `nova acp "你好"` 每次启动一个独立文本会话。Nova 使用临时工作目录，不授予工具、文件或屏幕访问。程序自身仍有系统权限，请仅使用可信程序。
- `floating_ball` 只控制 Nova.app 启动时是否显示浮窗。可在 `[desktop]` 添加 `language = "zh"` 或 `"en"` 覆盖系统语言。语义匹配支持 `auto`、`shared` 和 `local`。自动模式可复用已配置的 Bamboo MiniLM 会话。本地模型依次从 `~/.nova/models/minilm-zh-en-v1`、`~/.bamboo/models/minilm-zh-en-v1` 和程序旁的 `models/minilm-zh-en-v1` 查找。

## Nova Agent（macOS 和 Windows v0.3.3 预览）

运行 `nova agent --list-tools` 查看本机语义操作和 Bamboo 已发布的 MCP 工具。
只有使用 Bamboo 后端时才需要启动 Bamboo，其他后端只列出原生工具。列出工具无需调用模型。接入日历服务后可以尝试以下指令。

```sh
nova agent "明天有哪些会议？"
nova agent --execute "明天第一场会议在哪儿？"
nova agent --mcp-server calendar --execute "List tomorrow's meetings"
```

把 `calendar` 换成列表里的服务 ID。指定服务后只使用该服务的工具，本机操作也会排除。
在 Bamboo 中设置默认聊天模型，可用 `--model` 固定模型 ID。
规划会把目标、本机时间、平台和工具定义发给模型，默认只预览第一步。
加 `--execute` 后，每次输入 `yes` 都会授权执行该步并向模型回传结果，直接回车可拒绝。
窗口标题、日程等内容可能包含隐私。只接入可信服务，部分 MCP 工具能修改数据。
如果 MCP 返回图片，Agent 会停止。已批准的操作可能已经生效，重试前请先核对。

每步后都会刷新工具列表。准备激活本机控件时，Nova 会沿用上一次 `ax_read` 的窗口选择词、
筛选条件和读取上限，提前准备复查。激活成功后直接请你单独确认复查，省去一次模型规划。
只有能识别窗口 ID 时才可激活。快照没有更新、应用、进程或窗口 ID 发生变化时，复查结果不会发给模型。
默认最多调用 6 次。超时后操作可能还在进行，重试前请先检查目标状态。
日程和天气取决于已授权的工具或可读的桌面内容。请配套使用支持本机 MCP 调用的
Bamboo 源码版本，旧版本可能列得出工具，执行时返回 HTTP 404。

</details>

<details>
<summary>Live 命令、本地匹配和结果核验</summary>

## 在终端使用 Nova Live

指定 `--window` 时，Live 默认按以下顺序选择操作方式。省略 `--execute` 只预览。

1. **本地匹配**。完整指令如 `点击“开始”` 或 `click Start Demo` 命中唯一可用按钮时，
   直接在本机规划。预览无需截图。执行前后仍核对窗口和控件，每次输入都需确认。
2. **文本规划**。需要语义理解时，所配置的模型服务收到任务、步骤上限和最多 48 个可用按钮名。
   模型按编号跨语言选择按钮，文本请求不含截图或输入框内容。按钮名本身可能包含隐私。
   macOS 能完整识别具名按钮时，Live 会框出待确认的控件，执行过程无需截图。
   确认后再次核对控件身份及周围文字。同一按钮移位仍可执行，遇到替换或重名时停止。
3. **视觉规划**。没有可用按钮名、模型明确需要看图，或本地无法核验指定状态时，
   可发送所选窗口的截图。模型拒绝、无效响应或用户取消都会停止。不会自动重试点击。

明确需要根据位置或画面操作时，可加 `--vision`。本地匹配未命中后，Nova 跳过文本请求，
并行查找模型和截取窗口，可节省一次模型往返。预览也可能上传窗口图，执行时仍会在确认后重新核对。

如需保证任务和截图都不离开本机，请加 `--local-only`。使用企业工具查日程等任务请用 `nova agent`。

省略 `--window` 时，Nova 会在本机识别明确的 Chrome 启动请求，例如 `nova live "打开 Chrome"`。
需要模型规划搜索时，Nova 只发送任务文字。模型可提出一次公开网页搜索、询问缺失信息或停止。
确认前请核对搜索引擎和关键词。已有确切关键词时，可加 `--search` 跳过模型。

加上 `--stream` 后，Nova 会边接收结果边识别搜索意图，完整校验通过后才显示搜索词。桌面操作会提示你指定 `--window`。如果 Bamboo 当前聊天模型是 DeepSeek Flash，Nova 会请求关闭思考（`reasoning_effort=none`）。以下示例固定本机 Bamboo 已选择的模型，默认只预览。

```sh
nova live --stream --model remote-magpie/auto/deepseek-flash '用必应帮我查一下 Rust 异步编程'
nova live --stream --window Demo '先到下一页，再结束向导'
```

可以在指令里点名百度、必应或 Google，也可以用 `--engine` 指定。
两处选择冲突时会停止。用环境变量 `NOVA_SEARCH_ENGINE` 设置默认引擎，
可选 `baidu`、`bing` 或 `google`。没有偏好时，系统地区为中国大陆（CN）
默认用百度，其他地区默认用 Google。Nova 不查询 IP 位置，搜索失败也不会自动换引擎。

```sh
nova live '帮我查查最近有什么 AI 新闻'
nova live 'Could you look up the latest AI news for me?'
nova live --execute '帮我搜一下 Rust 编程语言'
nova live --engine bing --search --execute 'Rust 编程语言'
NOVA_SEARCH_ENGINE=baidu nova live '帮我查一下上海今天的天气'
```

Windows 确认搜索后，用默认浏览器打开编码后的 HTTPS 搜索地址，可能留下浏览历史。
Nova 只报告地址已交给浏览器。可用 `--engine bing` 指定必应。

macOS 执行搜索需要在“应用程序”目录安装 Google Chrome，并授予终端辅助功能权限。
输入 `yes` 后，Nova 用临时配置打开 Chrome，填写所选引擎的搜索框，核对文字后回车。
它会核验查询词并检查结果链接中的标题，留在搜索结果页供你阅读。
查看完按 Ctrl-C 关闭临时浏览器。省略 `--execute` 不会打开浏览器，也不会向
搜索引擎发送查询。网络问题、同意页面和网页结构变化都可能中断执行。
如果天气查询提示缺少城市，请补充城市后重新运行。公开搜索不能读取个人日历或安排会议。

指定 `--window` 后，操作限于选中的窗口。指令和界面可以使用不同语言。
请使用唯一的可见窗口标题。macOS 需要给终端授予录屏和辅助功能权限。
Windows 使用 Windows Graphics Capture 截取窗口，通过 UI Automation 点击和滚动。
请保持窗口可见且未被遮挡。文字只能写入已聚焦、可写、为空的非密码编辑框。
无法核对目标或控件不支持所需操作时会停止，不会改用全局输入。
构建调试版后，可在 PowerShell 运行 `.\scripts\test-live-windows.ps1`，
在临时窗口测试预览、确认点击和结果回读。
执行时，每次操作前都需要在终端输入 `yes`。

```sh
nova live --window "Demo" 'デモを開始してください'
nova live --window "演示" --vision '点击画面底部中间的大按钮'
nova live --window "演示" --execute --expect "已完成" '点击“开始”'
nova live --window "演示" --local-only --execute --expect "已完成" '点击“开始”，然后点击“完成”'
```

### 流式按钮计划和 Jiandu 流程记忆

macOS 和 Windows 的 `nova live --window` 均可按需开启以下功能。建议先预览。
将示例路径换成可信的 Jiandu 0.9 或更高版本的可执行文件和私有目录的绝对路径。
Windows 使用 `jiandu.exe`。在同一应用内切换账号或工作区时，请分开使用不同的目录。

```sh
nova live --window Demo --stream '按下 Start Demo，然后按下 Finish Demo。'
nova live --window Demo --match --shared --prewarm '安排会议'
nova live --window Demo --stream --execute --expect "Demo Complete" --jiandu /path/to/jiandu --routines-dir /private/path/demo --similar-routines '按下 Start Demo，然后按下 Finish Demo。'
nova live --window Demo --local-only --expect "Demo Complete" --jiandu /path/to/jiandu --routines-dir /private/path/demo '按下 Start Demo，然后按下 Finish Demo。'
```

- `--stream` 并行获取 Bamboo 模型信息和原生控件。多步文字计划可在后续步骤生成时先显示并执行已确认的步骤。最后一步和转入视觉判断前必须收到完整响应。截图继续使用 Bamboo 的非流式视觉校验。兼容返回完整 JSON 的服务。流中断或校验失败就停止，不重试，先前确认的操作不会撤销。去掉此参数可使用原有协议。
- `--match --shared --prewarm` 在选取窗口时用固定文本预热已认证的本机共享模型。模型已常驻时可省略 `--prewarm`。
- `--jiandu` 和 `--routines-dir` 需要搭配 `--expect`。只有实际执行 1 到 4 个互不重复的具名按钮操作，且原生界面读到指定完成状态，才能记录流程。优先执行用户明确指定的按钮，再按系统、应用程序路径、窗口选择词、目标和预期状态匹配流程。每一步都会重新定位并要求输入 `yes`。控件变化时停止，去掉流程参数可重新规划。
- 学习和检索时加上 `--similar-routines`，可用 MiniLM 为短目标保存语义向量。在相同应用、窗口选择词和预期状态下，换一种说法也可得到建议。相似度可能忽略否定或条件，请核对完整流程，输入 `reuse` 后再逐步确认。优先使用下文配置的共享会话，无会话时使用本地模型包。
- `nova-routines-v1` 目录包含明文按钮名称、散列标识和可选的语义向量，请妥善保管。流程库不会保存截图、输入内容和原始目标。存储不可用时禁用复用，常规规划仍可能访问 Bamboo。只允许本机处理时加上 `--local-only`。复用结束后如果没有读到预期状态，Nova 会停止，不会上传截图。

配置 MiniLM 后，`--stream` 可在本机把“点击搜索”匹配到英文 Search 按钮，无需大模型推理。
名称完全相同时可跳过所有推理。对于“请先按搜索，进入下一页以后按保存。”这样的多步任务，
模型优先按语义选择当前可见的按钮编号。如果模型认为两个按钮同样合适，Nova 会列出它们的实际名称并停止，等你明确目标后再提交。对于下一页才会出现的按钮，Bamboo 可以发来用户原话里的短目标，Nova 再在本机匹配。分数低或目标不唯一就停止。
优先使用已配置的共享会话，没有会话时可用本地模型包。两者都未配置时仍可按编号规划。
如需禁止远程规划和截图上传，使用 `--match --local-only` 并提供一个目标名称。

如果按钮在下一页才出现，可以在目标中用引号写出准确名称，例如
`nova live --window Demo --stream '请先按“Start Demo”，在下一页按“Finish Demo”。'`
第一步必须是已显示的按钮。你确认当前操作时，模型可以继续规划下一步。
点击后，Nova 会在本机检查新页面，完整的控件列表能证明页面已切换时可缩短等待。
每一步仍需在新画面中唯一定位可用按钮、单独确认并重新核对窗口。按钮缺失或有歧义时停止。

### 离线查找单个目标

```sh
nova live --window "Demo" --match '安排会议'
nova live --window "Demo" --ocr 'Create Meeting'
nova live --window "Demo" --ocr --match '安排会议'
```

没有配置共享会话时，上面三条命令在本机独立运行。参数只写要找的按钮名或短语。模型按文字相似度排序，
无法可靠判断否定、条件和多步指令。先预览，核对目标后再加 `--execute` 并逐次确认。

- `--match` 优先匹配原生按钮。没有具名按钮或控件树不完整时，改用系统 OCR。
- `--ocr` 精确匹配窗口中的一行文字，无需模型包。加 `--match` 可跨语言匹配。
  Windows 需要相应的 OCR 语言包。文字所在位置未必可点击，Windows 仍要求 UIA 支持操作。
- 精确匹配无需读取权重。语义匹配最多比较 48 个候选，得分过低、候选过近、
  模型缺失或校验失败就停止。纯图标或复杂任务可单独使用 `--vision`。

### 与 Jiandu 共用一个常驻模型

将 `minilm-zh-en-v1.zip` 解压到 Bamboo 所在用户的 `~/.bamboo`，
Windows 使用 `%USERPROFILE%\.bamboo`。中英版 INT8 模型和分词器共 66.9 MB，
位于 `models/minilm-zh-en-v1/`。旧版保留在原目录。
[原始模型](https://huggingface.co/sentence-transformers/paraphrase-multilingual-MiniLM-L12-v2)
的词表和向量表同步裁剪到 106,185 个词元，其他语言的效果可能下降。

在 Zenith 工作区的 Mac 上，构建 release 版 Nova、debug 版 Bamboo 和带
`local-semantic` 的 debug 版 Jiandu 之后，打开
[`shared-minilm-macos.command`](scripts/shared-minilm-macos.command)。
它启动独立的临时 Bamboo 服务，用一条临时 Jiandu 查询预热模型。在该终端内运行
`minilm_demo`，或用 `nova live --window Demo --match 安排会议` 预览按钮。
输入 `exit` 关闭服务。现有桌面安装保持不变。

其他启动方式下，每次启动会话时随机生成 32 字节，编码成 64 位十六进制字符串，通过环境变量
`BAMBOO_MINILM_KEY` 传给 Bamboo 和两个受信任的客户端，避免写入命令行或日志。
Bamboo HTTP 端口默认为 9562。自定义端口时将两个客户端的
`BAMBOO_MINILM_PORT` 设为同一端口。Nova 显式传入的 `--port` 优先。

配置后，`nova live --window Demo --match 安排会议` 和启用 `local-semantic`
的 Jiandu `passages` 在建索引时指定 `"semantic":true`，即可自动复用 Bamboo
按需加载的同一模型。加 `--shared` 可明确要求共享会话。共享配置不完整或服务断开时，
Nova 停止语义匹配，Jiandu 保留词法检索，两者都不会自动另载模型。

独立使用时不设置这两个变量，也可以在 Nova 指定 `--local-only --match`。
Nova 优先读取用户主目录的版本化模型目录，目录不存在时才读取程序旁的同名目录。
所有加载路径均校验大小和 SHA-256，不自动下载文件。

精确匹配跳过推理。语义匹配只向本机 Bamboo 发送目标和候选标签，使用 OCR 时包括识别出的文字。
截图留在 Nova。共享模式下连接或推理失败会停止。下方打包命令的 `--shared` 只控制包的内容。
构建三个程序后，可用 `bash scripts/test-live-macos.sh shared` 在临时窗口验证复用和断线行为。
用 `bash scripts/test-live-macos.sh bench-shared` 对比独立模式与共享模式的进程常驻内存（RSS）。
各进程的 RSS 相加可能重复计算共享内存页。

开发者可分别打包程序和模型。Windows 将程序路径换成 `nova.exe` 的实际位置。

```sh
python3 scripts/package-live-local.py --shared target/release/nova nova-shared.zip
python3 scripts/package-live-local.py --model-only minilm-zh-en-v1.zip
```

从原版文件构建裁剪包时，打包机需要 `onnx==1.23.2` 和 `numpy==2.5.5`。
已有裁剪包时可直接复用，运行时无需 Python。
省略两个模式参数可制作包含模型的独立离线包。构建模型包时可用 `--assets` 指向已有的
`model.onnx`、`tokenizer.json` 和 `LICENSE-2.0.txt` 所在目录。macOS 上将 `NOVA_BIN`
设为解压后的程序路径，运行 `bash scripts/test-live-macos.sh bench-local` 测试三种离线预览。

### 执行与核验

单独使用 `--local-only` 不连接 Bamboo，截图留在本机。按钮名必须完全匹配，Nova 每一步
都会重新定位，目标有歧义或确认期间画面变化就停止。用 `--expect` 指定需要核验的
完整状态文字，若已出现就不再操作。未指定时，本地或文本按钮计划只确认已发出点击。
移动鼠标或按 Ctrl-C 可停止。

使用 Bamboo 时，文字规划使用默认聊天模型。需要看图时请单独选择视觉模型。使用支持视觉模型发现的 Bamboo 版本，
添加兼容 OpenAI 的 Magpie 服务（例如 `http://127.0.0.1:3425/v1`），把实际模型 ID
（例如 `remote-magpie/auto/dashscope.deepseek-v4.1-flash-1214`）加入可用模型并设为
视觉模型。可用 `--model` 固定所选模型 ID 或 `账号/模型`，用 `--port` 修改 Bamboo
端口（默认 9562）。Nova 对 DeepSeek Flash 请求设置 `reasoning_effort=none`，
是否关闭思考取决于网关。

请先关闭敏感内容。进入视觉规划后，即使在预览模式下，也会发送任务、预期状态、
已尝试的动作、可用按钮中心坐标和窗口截图。最终核验状态时可只发变化区域，
局部截图不能触发操作。模型可一次规划 1 到 4 个具名按钮，也支持单步点击、
滚动和单行输入。默认最多执行 6 步，再检查一次结果。请复核模型报告的完成状态。

构建调试版后，可用 `bash scripts/test-live-macos.sh bench` 测试默认本地路径。
脚本只自动确认自己创建的临时窗口里的单次点击。共运行 10 次，计时从启动 Nova 到
回读完成，包含确认提示和执行，不包含建窗和人工等待。首次启动单列，后九次复用截图服务。
用 `sequence` 测试离线多步操作。`text`、`vision` 和 `vision-sequence` 使用已配置的模型，可能产生费用。

启动 Bamboo 后，用 `bash scripts/test-live-macos.sh bench-model` 在同一个临时窗口
各测 5 次文本预览和直达视觉预览。脚本调用已配置的模型，可能产生费用。
每次检查按钮和请求次数，统计从启动 Nova 到预览退出的中位耗时和两秒内完成的比例，
不含人工确认、点击和结果核验。可用 `BAMBOO_PORT` 指定端口。

</details>

<details>
<summary>各平台安装方式、Linux 依赖和版本记录</summary>

| 平台 | 安装来源 |
| --- | --- |
| macOS 14+（独立桌面应用） | [Nova.app 开发预览版](#novaapp-开发预览版)，支持 Apple 芯片与 Intel |
| macOS 14+（Homebrew） | `brew install bigduu/tap/nova` |
| macOS 14+（手动） | [`nova-v0.3.8-universal-apple-darwin.tar.gz`](https://github.com/bigduu/Nova/releases/download/v0.3.8/nova-v0.3.8-universal-apple-darwin.tar.gz) |
| Windows x86_64 | [`nova-v0.3.8-x86_64-pc-windows-msvc.zip`](https://github.com/bigduu/Nova/releases/download/v0.3.8/nova-v0.3.8-x86_64-pc-windows-msvc.zip) |
| Windows ARM64 | [`nova-v0.3.8-aarch64-pc-windows-msvc.zip`](https://github.com/bigduu/Nova/releases/download/v0.3.8/nova-v0.3.8-aarch64-pc-windows-msvc.zip) |
| Linux | [x64](https://github.com/bigduu/Nova/releases/download/v0.3.8/nova-v0.3.8-x86_64-unknown-linux-gnu.tar.gz) · [ARM64](https://github.com/bigduu/Nova/releases/download/v0.3.8/nova-v0.3.8-aarch64-unknown-linux-gnu.tar.gz) · [配置说明](#linux-桌面版) |

### Linux 桌面版

预编译包适用于 Ubuntu 24.04 或兼容系统。解压后运行 `./nova --selftest`。需要 GTK 4.14+、OpenSSL 3 及下文的运行时依赖。

需要 Rust 1.97+、GTK 4.14+ 和桌面会话。在 Debian 13 或 Ubuntu 24.04 的 Nova 源码目录执行以下命令。

```sh
sudo apt install build-essential pkg-config libgtk-4-dev libssl-dev libglib2.0-bin \
  xdotool xclip libsecret-tools at-spi2-core python3-gi gir1.2-atspi-2.0 \
  tesseract-ocr tesseract-ocr-chi-sim fonts-noto-cjk
cargo install --locked --path . --features linux-desktop
nova settings
nova live
```

- **模型中心**使用 NSH 的 GTK 窗口。可下载、续传和校验模型，连接 Bamboo 或兼容 OpenAI 的 HTTP 服务（SSE 或 JSON）。在 Linux 上运行本地模型需连接本机推理服务。Apple Silicon 推理脚本和语音听写不适用。保存密钥需要会话 D-Bus 和已解锁的 Secret Service 密钥环，也可在配置文件中指定环境变量名。
- **浮窗**支持拖动、单击展开、回车发送、Esc 停止或收起。右键点图标打开模型中心或退出。Ctrl+Enter 确认当前步骤，Ctrl+Q 退出。X11 下 Nova 请求窗口管理器置顶。
- **X11 桌面操作**需要 XTEST 和支持 EWMH 的窗口管理器。用 `nova --selftest` 检查截图、窗口和指针。键鼠事件发给前台窗口。Live 每次执行前复核目标，输入文字还需通过 AT-SPI 验证焦点。无障碍控件读取和按钮操作使用系统 Python 的 AT-SPI 绑定，OCR 使用 Tesseract。可先用 `nova live --window "窗口标题" --local-only "点击 保存"` 预览。
- **Wayland 无障碍操作**通过 AT-SPI 读取窗口和控件、激活按钮、填写普通输入框。应用需要提供无障碍信息。浮窗使用应用报告的活动窗口。无法识别时，用 `nova live --window "窗口标题" --local-only "点击 保存"` 预览，增加 `--execute` 后逐步确认。Live 只按按钮名称操作。无障碍坐标相对于窗口，不能用于屏幕点击。
- **Wayland 截图和键鼠**需要 PipeWire 和桌面对应的 XDG Desktop Portal 后端。安装下方依赖，用 `nova --selftest` 单独检查一次。实际使用时启动 `nova mcp`，首次调用 `screenshot` 时省略 `window` 并设 `marks=false`，在系统弹窗选择一台显示器。每个 MCP 会话单独申请权限。截图结果会说明键盘和鼠标各自是否可用。只提供 ScreenCast 时仍可截图、缩放和 OCR。
- **操作范围**由系统授权决定。点击、移动和滚动使用最新截图的像素坐标，键盘发给当前焦点应用。复杂文字优先用 `ax_set_value`，按键效果取决于键盘布局和合成器。Wayland 不提供任意窗口截图、全局指针查询或后台键鼠注入。置顶由合成器决定。可通过桌面共享指示器停止共享，Nova 不保存授权，也不会改用 XWayland。

```sh
sudo apt install xdg-desktop-portal pipewire wl-clipboard gstreamer1.0-pipewire \
  gstreamer1.0-plugins-base python3-gst-1.0 gir1.2-gstreamer-1.0 gir1.2-gst-plugins-base-1.0
```

- **无界面构建**省略 `--features linux-desktop` 即可。现有 Docker 镜像仍只提供无界面模式。

### 其他平台

**Homebrew（macOS）：**

```sh
brew tap bigduu/tap
brew install bigduu/tap/nova
nova --version
```

这个 formula 从 release 压缩包安装命令行程序，不会帮你配置 MCP 客户端，也不会授予 macOS
权限。用 `which nova` 查看下面配置要填的路径：Apple Silicon 通常是
`/opt/homebrew/bin/nova`，Intel Mac 通常是 `/usr/local/bin/nova`。

**通过 npm 安装（macOS、Windows 和 Linux）**

从 0.3.8 起，终端和支持统一安装的 Bamboo 都使用 **`@bigduu/nova`**。
包内包含 macOS 通用程序、Windows 和 Linux 的 x64 与 ARM64 程序，以及通过签名验证的 Bamboo 集成文件。
CLI 直接运行当前平台对应的程序，不需要安装脚本或二次下载。MCP Registry 名称为 `io.github.bigduu/nova`。

在 Bamboo 中通过 Nova 卡片安装或更新即可。Bamboo 会验证签名并单独管理本机程序，终端的全局安装互不影响。
旧版 Bamboo 可以保留已有安装，等宿主升级后再更新 Nova。macOS 托管 MCP 仍需单独安装 Nova.app。

```sh
npm install --global @bigduu/nova@latest
nova --version
nova live
```

MCP 客户端如果不能回答安装提示，请给 `npx` 加上 `-y`：

```json
{
  "mcpServers": {
    "nova": { "command": "npx", "args": ["-y", "@bigduu/nova"] }
  }
}
```

macOS
二进制是 ad-hoc 签名，没有公证。Windows 二进制没有 Authenticode 签名，首次运行时
SmartScreen 可能会提示。

**手动下载：**从同一个 release 下载对应的 `.sha256` 文件，校验压缩包后再解压。macOS 上：

```sh
tar -xzf nova-v*-universal-apple-darwin.tar.gz
xattr -dr com.apple.quarantine ./nova  # 仅在 Gatekeeper 拦截下载文件时需要
sudo install -m 0755 nova /usr/local/bin/nova
```

Windows 上解压与本机架构对应的压缩包，直接运行 `nova.exe`，或把所在目录加入 `PATH`。
Windows 二进制没有 Authenticode 签名，首次运行时 SmartScreen 可能会提示。macOS
二进制是 ad-hoc 签名，没有公证。

**从源码构建：**

```sh
git clone https://github.com/bigduu/Nova.git
cd Nova
cargo build --release --locked
```

macOS 上产物是 `target/release/nova`，Windows 上是 `target/release/nova.exe`。不要用
`cargo install nova`：crates.io 上的这个名字属于另一个不相关的项目。npm 包名是
`@bigduu/nova`（见上文）。

## 选择版本

| 途径 | 能用到什么 |
| --- | --- |
| [已发布的 v0.3.0](https://github.com/bigduu/Nova/releases/tag/v0.3.0)（Homebrew 和 release 压缩包） | 截图、`zoom_region`、OCR、编号标记与 `click_mark`、鼠标键盘输入、含 `ax_read` / `read_ui` / `ax_activate` 的 AX/UIA 操作、`inspect_app`、托管的 `nova mcp`、Nova.app 开发预览版、可选 Chrome DevTools 旁路服务、需逐页配对的 [Chrome 桥](chrome/README.md)、窗口/应用、剪贴板、`batch_actions`（64 步上限 + 结构化失败）、`wait`。 |
| [v0.3.8](https://github.com/bigduu/Nova/releases/tag/v0.3.8) | Nova Live、CLI 和 Bamboo 使用同一个 npm 包。 |
| [v0.3.7](https://github.com/bigduu/Nova/releases/tag/v0.3.7) | 运行 `nova live` 打开悬浮球，附带任务时在终端预览。保留 `nova overlay`。 |
| [v0.3.6](https://github.com/bigduu/Nova/releases/tag/v0.3.6) | 发布 Linux x64 和 ARM64 桌面版，支持原生模型中心、悬浮球、X11、Wayland 屏幕共享与无障碍操作。 |
| [v0.3.5](https://github.com/bigduu/Nova/releases/tag/v0.3.5) | 新增 NSH 原生模型中心、模型下载校验、本地推理、HTTP 流式连接和 Nova Live 语音输入。 |
| [v0.3.4](https://github.com/bigduu/Nova/releases/tag/v0.3.4) | 对插件发布信息签名，Bamboo 可独立验证 npm 更新。 |
| [v0.3.3](https://github.com/bigduu/Nova/releases/tag/v0.3.3) | 支持跨页按钮流式规划、复用经核验的 Jiandu 流程，Agent 激活控件后可少用一次模型请求来复查。 |
| [v0.3.2](https://github.com/bigduu/Nova/releases/tag/v0.3.2) | 新增 `nova live` 和 `nova agent`。共享语义匹配需要兼容的 Bamboo 主机和单独安装的 MiniLM 模型包。 |
| `master`（开发前沿） | 尚未发版的改动需要从源码构建。 |

Nova.app 仍是**开发预览版**（ad-hoc 签名，未公证）。菜单栏状态和虚拟光标标为**预览**，真机验收尚未完成（[#34](https://github.com/bigduu/Nova/issues/34)、[#70](https://github.com/bigduu/Nova/issues/70)）。

</details>

<details>
<summary>Codex、Claude Code、桌面权限与浏览器工具</summary>

下面的配置都使用**直连 stdio**（不带参数），v0.3.0 发布版和 `master` 构建都适用。把路径
换成你自己 `which nova` 的输出、解压出的二进制或 `target/release/nova`。图形界面客户端不一定
继承你 shell 的 `PATH`，所以请写绝对路径。

**Claude Desktop**：macOS 上编辑
`~/Library/Application Support/Claude/claude_desktop_config.json`，Windows 上编辑
`%APPDATA%\Claude\claude_desktop_config.json`。
**Cursor**：编辑 `~/.cursor/mcp.json`（对所有项目生效），或某个项目里的 `.cursor/mcp.json`。

```json
{
  "mcpServers": {
    "nova": { "command": "/opt/homebrew/bin/nova", "args": [] }
  }
}
```

**Claude Code：**

```sh
claude mcp add --scope user nova -- /opt/homebrew/bin/nova
```

**Codex**：写进 `~/.codex/config.toml`，或者运行
`codex mcp add nova -- /opt/homebrew/bin/nova`：

```toml
[mcp_servers.nova]
command = "/opt/homebrew/bin/nova"
args = []
```

Windows 上请写 `nova.exe` 的完整路径：JSON 里要转义（`"C:\\Tools\\nova\\nova.exe"`），
TOML 里可以用字面量字符串（`'C:\Tools\nova\nova.exe'`）。

**macOS 权限**：直连 stdio 模式下，macOS 通常把 Nova 算在启动它的应用名下。请给 Claude
Desktop、Cursor，或运行 Claude Code / Codex 的终端或 IDE 授予**辅助功能**（输入和界面控制）
和**屏幕录制**（`screenshot`、`ocr`、`list_windows`）权限。如果不起作用，再把 `nova`
二进制本身加进去。授权后重启或重新连接 MCP 服务。也可以改由
[Nova.app](#novaapp-开发预览版) 持有权限，见[托管模式](#通过-novaapp-的托管模式)。

试试对 agent 说：*“用 Nova 列出我打开的窗口，给最前面的窗口截个图，告诉我能看到哪些按钮。”*

### 通过 Nova.app 的托管模式

`nova mcp` 是 Bamboo 插件使用的跨平台托管入口（v0.3.0+）：

```json
{
  "mcpServers": {
    "nova": { "command": "/absolute/path/to/nova", "args": ["mcp"] }
  }
}
```

Windows 和 Linux 构建提供普通的 stdio MCP。macOS 上 `mcp` 只会连接独立的 Nova.app，
需要时通过 LaunchServices 启动它。请单独安装这个应用，打开一次，并给 Nova 授予**辅助功能**
权限；截图、OCR 和 `list_windows` 需要**屏幕录制**权限（只有你在应用菜单里明确选择时才会
请求）。应用内附带的可执行文件也可以直接当连接器用：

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

显式的 `--connect` 命令仍然支持，和 macOS 上的 `mcp` 用同一种传输方式：通过私有的、按用户
隔离的 Unix socket 转发 MCP 字节。连接器本身不调用桌面 API，也不请求 macOS 权限；由应用进程
负责 MCP 处理和 TCC 权限归属。socket 位于 `/tmp/nova-app-<uid>/`，目录权限 0700、socket
权限 0600，并校验对端是同一 UID。

如果 Nova.app 不可用，托管命令会退出，并给出安装和重连提示。它绝不会退回到在 MCP 宿主进程里
直接做桌面操作。`NOVA_APP_SOCKET` 只用于隔离的开发和测试；设置后会禁用自动启动应用。正常
安装使用时请不要设置。不在应用包内的 `nova` 不带参数运行时，仍然是旧的直连 stdio 模式。

当应用服务关闭连接时，CLI 连接器会转发完剩余响应后退出，即使宿主仍保持 stdin 管道打开。
宿主正常关闭 stdin 时，仍会半关闭请求流，并把服务最后的响应（包括最后缓冲的字节）读完。
标准输出的背压照常存在：宿主必须持续读取响应。替换或重启服务后，只需重连 Nova 这一个 MCP
服务，Bodhi 可以保持打开。被中断的请求不会重放，也不会自动建立新的 MCP 会话。

这种退出行为只针对会终止的 CLI 连接器进程。转发完成后它专用的运行时会被释放，进程退出也会
回收尚未完成的阻塞 stdin 读取。它并不会让 `connect_stdio` 库函数在常驻或嵌入式运行时中的
stdin 变得可取消。

### Nova 内置 Chromium 扩展

在 macOS 上，启动 Nova.app，再运行 `nova browser open`。Nova 会在独立临时
配置中打开已安装的 Chrome for Testing 或 Chromium，并自动加载内置扩展和
Native Messaging 桥。打开目标网页后，在扩展中选择 **Use this tab**，然后确认
Nova 发出的配对请求。[使用方式与验证步骤](chrome/README.md)

### Chrome DevTools MCP sidecar

如果需要更高级的 Chrome 页面自动化和调试，Nova 可以在桌面
服务旁边启动官方的 [Chrome DevTools MCP](https://github.com/ChromeDevTools/chrome-devtools-mcp)。
它是一个透明的 stdio 旁路服务，不是 Nova 内部的第二套浏览器实现。需要 npm/`npx`、Node.js
`^20.19.0`、`^22.12.0` 或 `>=23`，以及当前稳定版（或更新）的 Chrome。Nova 把审阅过的上游包
固定为 `chrome-devtools-mcp@1.8.0`。

应用级集成应接受应用选择器（名称或 bundle ID），并在内部使用 `inspect_app` 发现机制。仅靠
发现并不会授予 CDP 控制权；自动把应用路由到对应 provider 是另一项单独的集成工作。复制
endpoint 和下面单独的 MCP 配置属于高级传输兼容用法。macOS 上：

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

如果是从当前源码构建的独立二进制，就写它的绝对路径和 `["chrome-devtools"]`。已发布的
如果图形界面客户端找不到 `npx`，在子命令后面加上
`"--npx", "/absolute/path/to/npx"`。

默认会启动一个全新的、临时的隔离 Chrome 配置文件。默认关闭使用统计、包更新检查和 CrUX URL
查询，并屏蔽敏感的网络请求头。已附加的 DevTools 目标发出的请求可以用重复的
`--allowed-url-pattern` 加以限制，例如：

```json
"args": [
  "chrome-devtools",
  "--allowed-url-pattern", "https://example.com/*",
  "--allowed-url-pattern", "https://*.example.net/*"
]
```

URL 允许规则需要 Chrome 149+。它只在 MCP 服务已附加时对 DevTools 目标生效，并不是完整的
网络沙箱；如果需要完全的网络隔离，请按[上游安全策略](https://github.com/ChromeDevTools/chrome-devtools-mcp/security/policy)
使用操作系统或虚拟机沙箱。

如果要改用一个已经在运行、已登录的 Chrome 配置文件，先在 Chrome 里打开
`chrome://inspect/#remote-debugging` 并启用远程调试，然后配置：

```json
"args": ["chrome-devtools", "--profile", "existing"]
```

自动连接需要 Chrome 144+。如果同时有多个 Chrome 配置文件在运行，Chrome 会选择它认为的默认
配置文件；操作前请先选定并确认已连接的页面。

> [!WARNING]
> 现有配置文件模式可以查看并控制所选 Chrome 配置文件中所有打开的窗口，包括已登录的页面。
> 只对可信的本地 MCP 客户端启用，用完后请关闭远程调试。

内部调用方或高级用户可以连接一个明确选定、已经在运行的浏览器，而不依赖稳定版 Chrome 的默认
配置文件：

```sh
nova chrome-devtools --browser-url http://127.0.0.1:9222
nova chrome-devtools --ws-endpoint 'ws://[::1]:9222/devtools/browser/<id>'
```

只能使用一个 endpoint，且不能同时带 `--profile`（包括显式的 `isolated`）或 `--headless`。
`--browser-url` 接受指向浏览器根路径的 HTTP(S) 地址，末尾 `/` 可选；`--ws-endpoint` 接受
`/devtools/browser/<id>` 形式的 WS(S) 地址，其中 ID 只能包含字母、数字、连字符或下划线。两者
都要求原始的字面量回环 IP 和显式端口 1–65535。主机名、缩写/整数/十六进制 IP、凭据、查询
字符串和片段都会在启动 npx 之前被拒绝。Nova 原样转发所选地址，不额外添加 Chrome 启动参数，
也没有自动连接回退。HTTPS/WSS 使用上游的证书校验。

这些输入是**可信的本地 endpoint**，并不是网络隔离。固定版本的
[Puppeteer HTTP 发现](https://github.com/puppeteer/puppeteer/blob/puppeteer-v25.8.0/packages/puppeteer-core/src/common/BrowserConnector.ts#L180-L195)
会使用返回的 `webSocketDebuggerUrl`，其
[WebSocket 传输会跟随重定向](https://github.com/puppeteer/puppeteer/blob/puppeteer-v25.8.0/packages/puppeteer-core/src/node/NodeWebSocketTransport.ts#L19-L29)。
因此本地服务可以把连接引到其他地址。固定版本的
[选项](https://github.com/ChromeDevTools/chrome-devtools-mcp/blob/chrome-devtools-mcp-v1.8.0/src/config/mcp-options.ts)
和[归属清理逻辑](https://github.com/ChromeDevTools/chrome-devtools-mcp/blob/chrome-devtools-mcp-v1.8.0/src/browser.ts#L276-L300)
区分了“附加”和“启动”：断开连接、stdin EOF 或 SIGTERM 时只会从附加的浏览器上分离，而上游
自己启动的浏览器会被关闭。

连接后先调用 `list_pages`，按预期的标题/URL 选择页面。每个针对页面的读取或操作都显式传入返回的
`pageId`。例如有两个窗口，目标页面 ID 分别是 7 和 12：先 `take_snapshot({pageId: 7})`，再
`fill({pageId: 7, uid: "<该快照里的输入框>", value: "example"})`；然后
`take_snapshot({pageId: 12})`，再 `click({pageId: 12, uid: "<该快照里的按钮>"})`。页面关闭或
变化后要重新获取页面 ID 和元素 UID；不要依赖当前聚焦的是哪个窗口。

endpoint 必须提供**浏览器级 CDP**，覆盖应用的所有页面/窗口。WS 路径检查会排除仅渲染进程的
`/devtools/page/...` socket，以及 Node/V8 主进程的 inspector WebSocket URL。仅凭 HTTP 根路径
语法无法确认对外提供服务的到底是谁。上游官方支持的是 Chrome / Chrome for Testing；附加到
Electron/CEF 属于实验性用法，在该运行时自己的窗口里实测读取和操作之前都视为未验证。MCP
`tools/list` 成功本身并不能证明应用兼容。如果设置或连接失败，请检查所选应用支持的调试方式，
并刷新其发现元数据后再重试这种传输。Bodhi 可以保持打开；Nova 的原生 AX 能力和单独配对的
扩展能力仍然可用。

使用 `--enable-webmcp` 可以暴露上游实验性的 WebMCP 工具。在隔离模式下，Nova 会添加 Chrome
必需的 `--enable-features=WebMCP` 启动参数；对于现有配置文件或 endpoint，浏览器必须已经带着
这个特性启动。WebMCP 需要 Chrome 150+。`--expose-network-headers` 和
`--enable-performance-crux` 是需要显式开启的隐私选项。固定的 1.8.0 版本不支持
`--disable-javascript-evaluation` 选项，所以 Nova 不会宣称支持或传递它。

这个旁路服务和 Nova 可选的[安全 Chrome 桥](chrome/README.md)适用于不同的信任模型：DevTools
MCP 功能全面，适合常规浏览器自动化、DOM/网络检查和性能调试；安全 Chrome 桥要求逐页显式配对，
在需要按页面最小授权时更合适。浏览器自身界面、原生对话框和非网页界面仍然使用 Nova 的桌面工具。

请使用解压出的 release 二进制或源码构建产物的绝对路径。Windows 上使用转义后的可执行文件路径，
例如 `"C:\\absolute\\path\\nova.exe"`。下面的 AX 优先流程请使用源码构建产物。如果所在目录
已经在 `PATH` 中，命令可以直接写 `"nova"`。

在客户端里重连/重新加载 Nova MCP 服务即可，Bodhi 主窗口可以保持打开。直连 stdio 和开发版
二进制的情况，见[权限与代码签名](#权限与代码签名macos)。

**HTTP 客户端**：把 Nova 作为服务运行，通过 Streamable HTTP 连接：

```sh
nova --http                       # 127.0.0.1:3100/mcp
nova --http --addr 127.0.0.1:8080 # 自定义回环端口
```

HTTP 模式目前只是本地传输：保留 rmcp 默认的回环 Host 白名单，不配置远程访问认证。绑定所有
网卡不属于支持的局域网用法。

**第一次调用（当前源码构建）。**先调用 `ax_read`（可选
`ax_read(window="<name>", mode="all")`）获取语义内容和控件，再对确切的可操作节点调用
`ax_activate(snapshot_id, node_id)`。操作后再运行一次 `ax_read` 验证语义状态。如果 AX/UIA
覆盖缺失或不完整，用聚焦窗口的 `ocr` 读取渲染出的文字；只有确实需要像素时（布局、图标、颜色、
图片、画布或视觉验证）才用 `screenshot(window=...)` / `zoom_region`。所有指针工具都使用最近
一次截图的像素空间；`cursor_position` 则返回操作系统全局逻辑坐标。

语义读取（`ax_read` 及其别名 `read_ui`）会包含受支持的控件状态，并在 `all`/`content` 模式下
用 `scrollable=true` 标出滚动容器，包括没有名称的容器。容器本身不会获得操作标记。目标信息
包含窗口标题；如果所选 macOS 窗口提供 `AXDocument`/`AXURL`，还会包含可选的 `url`。不支持的
URL/状态属性会省略；Windows 使用受支持的缓存 UIA 状态和 ScrollPattern 元数据。

Windows 读取会保留缓存的 ValuePattern 文本（包括 Unicode 和多行内容），前提是控件提供这个
pattern。空值、不支持、读取失败或非字符串的值会省略；密码框和未知密码状态始终脱敏。只提供
TextPattern 的控件没有值的回退。

原生文本写入（`type_text`、`write_clipboard`、批量输入和 `ax_set_value`）不会在日志和确认信息
里包含提交的文字。写入诊断只保留字符数/UTF-8 字节数和原生操作细节，不回显内容。显式读取，
例如 `read_clipboard` 和 `ax_read`，仍会返回请求的内容。

</details>

<details>
<summary>系统要求、MCP 工具和启动参数</summary>

## 系统要求

- **Linux** 参见 [Linux 桌面版](#linux-桌面版)。
- **macOS 14+**：macOS 桌面后端的最低版本。release 压缩包是 universal 版本，Apple Silicon
  和 Intel Mac 都能运行。
- **Windows x86_64 或 ARM64**：Windows 桌面后端。GitHub Releases 为两种架构分别提供原生
  压缩包。
- Windows 上的 `ocr` 使用系统已安装的 Windows OCR 语言包。可以用 `nova --ocr-langs` 查看
  可用语言；如果识别时提示不可用，请安装对应语言包。
- 在 macOS 上构建需要 macOS 15 SDK / Xcode 16+，原因是间接依赖 `apple-metal`；这只是构建
  时的要求，不是 Nova 运行所需的最低 macOS 版本。
- macOS 上，`screenshot`、`ocr` 和 `list_windows` 需要**屏幕录制**权限；`ax_read`、语义
  激活和输入需要**辅助功能**权限。

> macOS 会把这些权限授予它认定为对 Nova “负责”的那个进程。托管的
> `nova mcp` 入口和 Bamboo 插件在 macOS 上使用独立的 Nova.app。直连 stdio/HTTP
> 可能以宿主应用、终端或直接启动的二进制作为权限主体。见
> [权限与代码签名](#权限与代码签名macos)。

## 工具


| 工具 | 作用 |
| --- | --- |
| `desktop_task` | macOS 单独授权。明确要求打开应用并执行固定任务时，在一次调用内传入应用名 `app` 、操作 `action` 和有序列表 `items`。`press` 用于同面板的 1–8 个明确按键，`search` 用于 1–3 个独立搜索词。单个搜索词可配合 `result` 打开结果列表中完整标题唯一匹配的链接。每步在本地重新核对，遇错停止。条件判断或有重要后果的动作不能合并。 |
| `window_action` | macOS 前台窗口。可只读，也可用 `press` 按完整名称操作单个控件，或用 `search` 在唯一搜索框中搜索。网页文字可指定 `rendered=true`，再用 `below` 指定同列标题。根据操作后的新观察决定下一步。 用户明确给出了同一面板的 2 到 8 个按键时，可通过 `sequence` 提交固定序列。所有按键都须事先可见，每一步重新检查，界面意外变化或未观察到响应会停止。导航或条件操作仍逐步读取结果。 |
| `ax_read` | 标准的 `ax:read`：通过 macOS Accessibility 或 Windows UIA 读取语义标签、文本、值、角色、可执行动作、状态和可选的边界框，不需要截图。返回临时的快照/节点协议，以及明确的覆盖范围和状态。 |
| `read_ui` | 兼容别名，底层使用同一套 `ax_read` 遍历和缓存代际。 |
| `ax_activate` | 激活最新一次 `ax_read` 中某个确切的可操作节点；拒绝过期的快照 ID，并报告 `route=ax\|uia\|web_dom\|element_center`。每次尝试都会在分发给 provider 之前消耗掉对应代际。 |
| `screenshot` | 截取整个显示器或单个 `window=`：用于布局、图标、颜色、图片、画布，以及在语义/OCR 路径之后做视觉验证。 |
| `zoom_region` | 以原生分辨率放大上一张截图中的一个矩形区域，用于在没有无障碍树的界面上看清小目标。 |
| `ocr` | macOS 上用 Apple Vision、Windows 上用 Windows Media OCR 识别屏幕文字。`mode=auto` 先用 Fast，置信度不够时回退到 Accurate；`mode=fast\|accurate` 强制使用其中一种。可选的严格 `roi={x,y,width,height}` 会通过原生区域路径重新截取当前图像中的一个矩形。返回每一行文字及其可点击的中心点。 |
| `click_mark` | 针对最新编号标记的兼容操作；推荐使用代际安全的 `ax_activate`。 |
| `left_click` / `right_click` / `double_click` / `mouse_move` / `scroll` | 在上一张截图像素空间中的指针输入。 |
| `cursor_position` | 读取鼠标在操作系统全局逻辑坐标中的位置；不会换算到上一张截图的像素空间。 |
| `type_text` / `key_combo` | 键盘输入（完整 Unicode，包括中日韩文字和 emoji）。 |
| `list_windows` / `list_applications` / `open_application` | 窗口和应用信息查询与启动。 |
| `inspect_app` | 可选的 macOS 应用能力发现。接受应用名称/bundle ID；省略时会发现正在运行的 Chromium 类候选应用。不需要调用方提供端口，也不会弹出权限请求。 |
| `read_clipboard` / `write_clipboard` | 剪贴板读写。 |
| `ax_click` / `ax_set_value` / `ax_focus` | 按无障碍角色/标签操作控件。 |
| `dump_ax` | 读取原始 AX/UIA 树，用于诊断和排查覆盖问题。 |
| `batch_actions` | 一次调用中执行一系列输入操作。 |
| `wait` | 暂停指定的秒数。 |

使用兼容的 Bamboo 和新版 Nova 预设时，Bamboo 会预加载已授权的 `desktop_task`。对于「打开词典，查询竹子」这样的直接指令，Bamboo 可在请求模型的同时发起不带输入的 `launch`。回退到流式启动时，则等待模型输出与用户指令完全匹配的应用名。完整计划与启动目标匹配后，Bamboo 通过 `resume` 传入进程和窗口编号。Nova 再次核对前台窗口后才发送输入。切换窗口或取消会阻止后续输入，已经执行的操作会保留。其他宿主仍可使用单次完整调用。

`batch_actions` 最多按顺序执行 64 个操作，遇到第一个失败就停止，不重试也不
回滚。成功时保留按行分隔的状态信息。失败时设置 MCP `isError=true`，并在文本内容和
`structuredContent` 中返回同样的 JSON：`completed: [{index, result}]`、`failed_index`、
`reason` 和 `not_executed: {start, end_exclusive}`。索引从 0 开始；这个左闭右开区间只包含失败
步骤之后的操作，而失败的那一步可能已经产生了部分副作用。超过 64 个操作会在执行任何操作之前
被拒绝，此时 `failed_index: null`，整批都标记为未执行。每条确认或原因最长 512 个 Unicode
字符，超长时保留首尾、中间用 `…` 省略。输入的文字只保留字符数/UTF-8 字节数，不保留明文。
决定重试什么之前，请先查看进度并重新 `ax_read` 获取最新状态；整批重放可能会重复已完成步骤的
副作用。

## 运行

```sh
cargo run                      # stdio 传输（默认）
cargo run -- mcp                # 托管 MCP：macOS 上走 Nova.app，其他平台走 stdio
cargo run -- --http            # Streamable HTTP，监听 127.0.0.1:3100
cargo run -- --http --addr 127.0.0.1:8080
```

> ScreenCaptureKit 链接的 Swift 运行时通过 `build.rs` 写入的 `LC_RPATH` 定位，所以
> `cargo run`/`cargo test` 和独立二进制都不需要设置 `DYLD_*` 环境变量。

</details>

<details>
<summary>Nova.app、macOS 权限和代码签名</summary>

## Nova.app 开发预览版

Nova.app 在 macOS 菜单栏独立运行，内置配套的 MCP 可执行文件。无需安装 Bamboo、Bodhi、Homebrew 或单独的命令行工具。

> [!WARNING]
> DMG 和 ZIP 内的应用相同，**仅供开发使用**。应用使用 ad-hoc 签名，未使用 Developer ID 签名，未经 Apple 公证或装订公证票据。Gatekeeper 可能会拦截，更新后可能需要重新授权。

1. 在 [Releases](https://github.com/bigduu/Nova/releases/latest) 下载
   `nova-v<version>-universal-apple-darwin-development-app.dmg` 和对应的 `.sha256` 文件。
   如果该版本只提供开发版应用 ZIP，请下载 ZIP 和对应的校验文件。
2. 用 `shasum -a 256 -c <文件名>.sha256` 核对下载文件。打开磁盘映像或解压 ZIP，
   将 Nova.app 拖入「应用程序」。如果已使用 `~/Applications/Nova.app`，请在原位置保留一份即可。
   替换前先退出旧版，复制后推出磁盘映像。
3. 打开已安装的 Nova.app，在屏幕顶部菜单栏找到 **Nova**。选择「模型与连接」配置模型，
   或选择 **Show / Hide Nova Live** 打开浮窗。按需为 Nova 授予辅助功能和屏幕录制权限。
4. 如需连接 MCP 客户端，命令填写 `/Applications/Nova.app/Contents/MacOS/nova`，
   参数填写 `["mcp"]`。如果装在用户目录下，请填写对应的绝对路径。

`nova app install` 继续使用 ZIP。Homebrew 和 Bamboo 插件使用 universal CLI 的 `.tar.gz`，
更新命令行工具不会更新应用。使用单独的连接程序时，请让它与 Nova.app 保持同一版本。

从本地 universal 二进制打包时，先运行 `packaging/macos/package-development-app.sh ./nova <version> app-dist`，
再运行 `packaging/macos/package-development-dmg.sh app-dist <version>`。

## 权限与代码签名（macOS）

### 检查应用可用的交互方式

在设置某个应用或检查有哪些交互路径可用时，可以使用
`inspect_app`。它是可选的；普通的原生交互仍然从 `ax_read` 开始。

```json
{"app": "Slack"}
```

选择器接受正在运行的应用名称或 bundle identifier。完全匹配优先于部分匹配。省略 `app` 时，
会发现正在运行的 Electron、Chromium 和 CEF 候选应用，包括没有发现调试连接的应用。仅凭名称
不能确认运行时：Nova 会检查已知的框架目录及其可执行文件证据。未知或无法读取的应用包保持为
unknown。

默认结果包含应用身份、运行时、检查状态、当前可用的原生路径以及下一步建议。Nova 在内部查找
进程拥有的本地连接候选，调用方不需要查找或提供端口。仅用于诊断时可以使用：

```json
{"app": "com.example.application", "details": true}
```

详细输出包括应用包/运行时证据、进程启动身份、endpoint 来源和元数据校验。Nova 会检查所选应用
拥有的监听端口、能识别的调试参数；只有当 `--user-data-dir` 参数证明了配置文件位置时，才会
检查确切的 `DevToolsActivePort` 文件。它不会扫描配置文件内容，也不会返回完整的参数或环境变量。
即使操作系统参数列表里没有相应参数，以编程方式启用的端口也可以通过监听归属被发现。

`browser_endpoint_available` 表示只读元数据的浏览器握手成功；它**并不**附加浏览器工具、授予
授权，也不验证完整的 Chrome DevTools MCP 工具集。原生 `ax_read` 仍然使用辅助功能权限，结果会
在需要该权限时注明。Node inspector endpoint、不兼容的 endpoint、过期证据和不完整的检查都会
分别标明。没发现端口不能证明调试已关闭。某个应用能否启用调试、能否支持基于重启的改动，在针对
该应用验证之前都是未知的。

发现过程不会启动、聚焦、退出或重启应用，不会请求权限，不会修改应用包或参数，也不会开启调试
服务。网络请求只发往经过验证、由进程拥有的回环 socket，且只有 `/json/version`、
`Browser.getVersion` 和 `Target.getBrowserContexts`。不会枚举页面、执行脚本、发送输入或调用
`Browser.close`。HTTP 代理和重定向都被禁用；对外公布的 WebSocket 必须保持在同一个归属地址和
端口上。探测前后都会检查归属和启动身份。

一次调查总共允许 8 秒、16 个结果应用、每个应用 32 个进程、4 代辅助进程、每个应用 8 次
endpoint 探测、2 个有证据的配置文件。每次元数据探测的截止时间是 900 毫秒；HTTP 正文和
WebSocket 消息最大 32 KiB，WebSocket 交换总量最大 128 KiB、每次回复最多 16 帧。框架查找最多
检查应用 `Contents/Frameworks` 中的 64 个条目，以及每个已识别框架中最多 4 个版本目录。达到
限制或证据不可用时会报告为不完整，而不是悄悄声称应用不支持调试。并发调用会收到 busy 结果。
Windows/Linux 返回明确的 unsupported 结果；它们已有的原生工具不受影响。

在 macOS 上，常驻的桌面传输会保持进程主 run loop 运行，因此第一次检查之后启动或退出的应用会
出现或消失，无需重启 Nova 或其 MCP 宿主。重新启动某个应用会触发新的进程/启动时间和 endpoint
归属检查。这种清单刷新不需要屏幕录制或辅助功能权限。`mcp` 和 `--connect` 字节代理会在这个
桌面事件循环和初始化之前返回。

自动化测试使用伪造的应用包、进程记录和回环服务。被忽略的
`own_listener_and_process_start_identity_match` 测试只检查它自己的进程/监听端口。被忽略的
`e2e_app_inspection` 验收测试需要明确准备一个 bundle identifier 为 `dev.nova.acceptance.*` 的
应用，并设置 `NOVA_TEST_APP_BUNDLE_ID`；它永远不会默认去检查用户正在运行的应用。

`cargo test --test e2e_resident_app_inspection` 会运行一个单独的 macOS 回归测试，其测试二进制
拥有真正的进程主线程。在同一个常驻进程中，它先建立发现基线，启动一个唯一的临时 AppKit 应用，
检查其出现，退出它，检查其消失，再在重新启动时检查新的进程身份。随后它用一个内部随机分配的
监听端口模拟狭窄的 CDP 握手，再重复一遍；这个测试替身不是 Chromium，会被报告为未知运行时。
它不创建窗口，也不请求权限。真实 Electron/Chromium 生命周期的验收仍然是另一项检查。仅用于
测试的 `--without-main-loop` 参数是一个负面对照，用来复现旧的清单过期问题，预期会失败。

### 权限归属

*Nova.app 菜单在 v0.3.0 中为**预览**；真机验收记录在 [#34](https://github.com/bigduu/Nova/issues/34)。*
打包的 macOS 应用有一个 **Nova** 菜单栏入口。它把本地服务的 **Starting**、**Ready** 或
**Failed** 状态与**辅助功能**和**屏幕录制**权限分开显示。Ready 表示本地服务正在监听，并不代表
任一权限已授予或 Chrome 已配对。如果启动失败，菜单仍然可用并显示失败状态。重复启动会直接退出，
保留已有的服务进程。

启动和 **Refresh Status** 只检查当前权限，不会截图、打开设置、请求权限，也不会等待 Chrome
配对队列。**Request Accessibility…** 只请求读取和操作原生应用控件的权限。**Request Screen
Recording…** 只请求截图和屏幕文字识别的权限。每一部分还有各自的 **Open … Settings** 操作。
“Not granted” 可能表示还没有请求过权限，它无法区分这种情况和被拒绝。

修改权限后，选择 **Refresh Status** 并重试 Nova 工具；Bodhi 可以保持打开。截图会在下一次截图
请求时继续使用现有的辅助进程及其权限变更恢复机制；刷新本身既不会启动也不会重启截图辅助进程。
**Quit Nova** 会结束服务及其连接。需要时重新打开 Nova，并在客户端里只重连 Nova 这一个 MCP
服务。不会自动重放请求，也没有重启控制。

这个菜单只在 macOS 应用服务中提供。直连 stdio/HTTP 和连接器进程保持原有的传输方式，没有状态
菜单。这个界面并不保证替换/重新签名 Nova 或系统更新后权限仍然有效；那些仍属于单独的安装和
发布检查。

独立应用传输是推荐的权限模型：把**屏幕录制**和**辅助功能**授予 `Nova.app`，然后使用
`nova mcp`（或显式的 `nova --connect`）。连接器从不初始化 CoreGraphics 或 Accessibility，
因此 Bamboo、Claude Desktop 和终端都不再需要 Nova 的桌面权限。

升级 Bodhi 时，请保持 Nova.app 独立安装且不做改动。新的 Bodhi/插件连接器连接的是同一个由
应用持有的服务，所以连接器自己的构建/签名身份不会成为 Nova 的权限主体。这是关于桌面调用在哪里
执行的架构保证；签名安装和真实的 TCC 升级验收仍是单独的发布关卡。替换 Nova.app 本身、改变它的
签名，或者操作系统的权限决定，仍然可能需要重新授权。开发预览版是 ad-hoc 签名。

在系统设置中给 Nova 授权后，重试工具即可。如果 macOS 要求重启才能生效，退出并重新打开
**Nova.app**，然后在客户端里只重连 **Nova MCP 服务**，Bodhi 主窗口保持打开。连接器不会重放
被中断的请求，也不会在 Nova 退出后自动恢复 MCP 会话。不要为了修复这条托管的 Nova 路径去删除或
重新添加 Bodhi 的授权。

对于直连 stdio/HTTP 和源码开发模式，还有两点需要注意：

**按 Nova 的启动方式给负责的进程授权。**macOS TCC 可能把子进程算在负责它的父应用名下。旧的
直连 stdio MCP（参数列表为空）请给 Claude Desktop、Bamboo，或启动 Nova 的终端/IDE 授权。直接
启动的 CLI/HTTP 进程，macOS 则可能使用 Nova 二进制本身。如果给预期的宿主授权不起作用，请把
已安装的 `nova` 二进制（或 `target/release/nova`）作为后备，添加到*系统设置 → 隐私与安全性 →
屏幕录制*和*辅助功能*中。

**保持接受授权的那个进程的身份稳定。**如果 Nova 本身是权限主体，`cargo build` 产出的是 ad-hoc、
*由链接器签名*的二进制，其代码签名身份是内容哈希（`nova-<hash>`）。每次构建都会变化，所以直接
给二进制的授权会失效。在这种模式下开发时，请用一个稳定的自签名身份给 Nova 签名：

```sh
cargo build --release
./scripts/dev-codesign.sh --release   # 每次构建后都要重新签名
```

第一次运行会在你的登录钥匙串中创建 `Zenith Nova Code Signing` 身份（如果 codesign 弹窗，点一次
**始终允许**），并用固定的标识符（`com.zenith.nova`）给二进制签名。之后用同一证书重新签名的
构建，都能沿用直接给 Nova 的授权。给宿主应用的授权同样取决于宿主保持稳定的签名身份。

> **故障排查：`screenshot` 报 “wedged” / “busy” 截图错误。**
> 所有截图（以及窗口枚举）都在**同一个**按用户的守护进程中运行
> （`nova --capture-daemon`，通过 flock 选举，socket 为 `/tmp/nova-capture-<uid>-<hash>.sock`），
> 因为 `replayd` 是按**可执行文件路径**区分客户端的：两个同一二进制的 ScreenCaptureKit 客户端
> 会互相挤掉对方的 XPC 身份，导致每次新建流都卡死。截图超过 8 秒看门狗时守护进程会自行退出，
> 客户端会自动恢复：先杀掉并重启守护进程，第二次失败时 SIGKILL 所有 nova 截图进程并执行
> `killall -9 replayd`，卡死会自愈，无需手动处理。如果没有恢复：运行 `nova --selftest`（先在
> 一个牺牲子进程里探测 ScreenCaptureKit，再测试守护进程路径），并查看
> `/tmp/nova-capture-worker.log`（步骤跟踪）和 `/tmp/nova-capture-daemon.log`（守护进程
> stderr）。手动处理方法是杀掉持有流的进程（`pkill -f -- --capture-daemon`），而不是 replayd：
> 普通的 `killall replayd` 没有作用（replayd 会忽略 SIGTERM），而只要还有持有流的客户端存活，
> 即使 `killall -9 replayd` 也治不好卡死，客户端会重新连接并让新的 replayd 再次卡住。

</details>

<details>
<summary>坐标定位、测试和发布</summary>

## 坐标定位

*下面的虚拟光标属于 v0.3.0 中 Nova.app 的**预览**功能；真机验收记录在 [#70](https://github.com/bigduu/Nova/issues/70)。*在 macOS **Nova.app** 中，基于坐标的鼠标
移动、点击和滚动还会在给定的逻辑坐标处显示一个紫色虚拟箭头。点击光圈和滚动方向提示会在 400
毫秒后淡出；无操作 1.2 秒后箭头消失。这个面板会让鼠标输入穿透，也无法获得键盘焦点。前台输入
仍会移动真实指针；按 PID/后台投递保持原有行为。批量操作使用同一个原生后端。元素中心回退后的
内部指针还原，会让提示停留在那次点击处。这个反馈只表示进行了一次输入尝试，不代表目标确实接受
了输入。纯语义的 AX 操作和浏览器 DOM 操作不会推断光标位置；不带界面的直连传输和纯连接器不会
创建这个覆盖层。

只有当保留的光标窗口的所有者解析为同一个 Nova 可执行文件时，显示器和区域截图才会把它排除，
包括对已预热截图流的更新。其他应用的单窗口截图保持原有过滤。渲染、点击穿透、焦点/指针行为、
批量操作、冷/热截图排除和退出清理，仍需要在受控的真实桌面上验收；自动化测试无法证明这些图形
界面结果。多显示器和全屏行为也需要在实际设备上验证。

通用 LLM 根据缩小后的截图判断像素坐标，是误点的主要来源，所以主路径完全避开像素：

- **先 `ax_read`（不用图片）**：按确定的树顺序返回可操作的控件和不可操作的可读内容。macOS 上
  成功读取需要辅助功能权限，但不会接触 ScreenCaptureKit。`permission_denied` 表示需要修复这项
  授权，而不是让你去截图。
- **用新鲜的语义结果操作**：用返回的快照 ID 和节点 ID 调用 `ax_activate`。会先尝试原生 AX/UIA
  和浏览器 DOM 桥，再尝试重新验证过的元素中心点击。过期的代际会直接失败；每次激活尝试都会在
  分发给 provider 之前消耗代际，所以无论结果如何都请重新读取。
- **其次是 OCR**：当覆盖缺失或不完整、而缺的信息是渲染出的文字时，用聚焦窗口的 OCR，并用返回的
  文字中心点调用 `left_click(..., source="ocr_center")`。
- **最后才是截图/放大**：只对纯视觉状态或没有语义/文字表示的界面使用像素；坐标点击会报告
  `route=visual_coordinate`。截图标记和 `click_mark` 仍为兼容而保留。

当*确实*需要截图时，**所有点击/移动/滚动工具都使用上一张截图的像素空间**：服务会记住那一帧，
并把点击映射回真实屏幕，所以模型只需要“点它看到的地方”：
- `screenshot(window: "<name>")`：只截取单个窗口（匹配标题或应用名的子串），而不是整个显示器。
  图片更小更清晰，占用的上下文更少、缩放更少，精度更高。之后的点击会映射到这个窗口。
- `zoom_region(x, y, w, h)`：以原生分辨率放大上一张截图中的一个矩形（只截取这个矩形）。用于在
  不提供无障碍树的界面（画布、游戏、自定义视图）上看清小目标，这些地方只能靠坐标。图上会叠加
  带刻度的坐标网格，模型可以直接从坐标轴读出位置。

## 测试

测试分为快速、无副作用的测试（默认运行），以及有副作用的端到端测试（需手动开启，标记为
`#[ignore]`）。

### 默认：单元测试和无副作用的集成测试

```sh
cargo test
```

运行所有没有副作用、也不需要特殊权限的测试：

- 坐标缩放、按键/字符映射、组合键解析、批量操作（反）序列化和 MCP 工具注册的单元测试；
- `tests/e2e_interaction.rs`：截图到逻辑坐标的映射（通过 `CGDisplay`，不需要权限），以及一次
  **不破坏数据**的剪贴板往返测试（先保存再恢复剪贴板）。

CI 中的 macOS `test` 任务运行的就是这些（见 `.github/workflows/ci.yml`；该工作流还有 Windows
交叉检查和 Linux 无界面任务）。

### 端到端测试（`#[ignore]`）

这些测试要么会发送**真实的输入事件**（移动光标、点击、滚动，或向当前聚焦的窗口输入文字），要么
需要**屏幕录制**权限，所以不包含在 `cargo test` 中，必须手动开启。请在可以接受这些操作的桌面
会话中运行：

```sh
# 全部运行
cargo test -- --include-ignored

# 或者只运行一个
cargo test --test e2e_input mouse_move_roundtrips_through_cursor_position -- --ignored
```

| 测试（文件） | 作用 | 需要 |
| --- | --- | --- |
| `semantic_snapshot_reads…`（`e2e_ax_read`） | 通过 AX/UIA 解析并读取当前聚焦或 `NOVA_AX_WINDOW` 指定的应用，不截取像素 | 辅助功能 / 已登录的 UIA 桌面 |
| `mouse_move_roundtrips…`（`e2e_input`） | 移动光标，再通过 `cursor_position` 读回并断言位置；会还原光标 | 辅助功能 |
| `click_events_post…`（`e2e_input`） | 在空白的桌面角落左键/右键/双击（用 Esc 关闭菜单） | 辅助功能 |
| `scroll_events_post…`（`e2e_input`） | 发送垂直滚动事件 | 辅助功能 |
| `type_text_posts…`（`e2e_input`） | **向当前聚焦的窗口输入文字** | 辅助功能 |
| `open_application_launches…`（`e2e_input`） | 启动/聚焦“系统设置” | — |
| `list_windows_returns…`（`e2e_input`） | 枚举屏幕上的窗口 | 屏幕录制 |
| `e2e_capture_display_returns_valid_jpeg`（`e2e_screenshot`） | 截取显示器并检查 JPEG | 屏幕录制 |
| `e2e_capture_dims_match_target_dims_contract`（`e2e_screenshot`） | 断言截图尺寸与点击坐标映射一致 | 屏幕录制 |
| `e2e_window_screenshot_produces_view_frame`（`e2e_screenshot`） | 截取一个窗口并校验其 view-frame 元数据 | 屏幕录制 |
| `ocr_recognizes_text_on_the_display`（`e2e_ocr`） | 对实时截图运行 Apple Vision OCR，断言识别到文字且行中心点在范围内 | 屏幕录制 |
| `daemon_*` / `client_*` / `concurrent_*`（`e2e_capture_worker`） | 共享截图守护进程：截图、杀掉后重启恢复、多客户端并发、出错后仍能存活 | 屏幕录制 |
| `legacy_pipe_protocol_still_served`（`e2e_worker`） | 旧的 `--capture-worker` 管道协议，经代理转入守护进程 | 屏幕录制 |
| `stdio_server_completes_handshake_and_lists_tools`（`e2e_stdio`） | 端到端测试 stdio（JSON-RPC）传输 | — |
| `safari_opens_google_and_nova_reads_the_homepage`（`e2e_safari_google`） | 启动 Safari、打开 Google，并通过 Nova 读取页面 | 网络 + 屏幕录制 + 辅助功能 |

> `mouse_move_roundtrips…` 证明 macOS 指针事件发送和光标读回在逻辑坐标下能往返一致。未被忽略
> 的交互测试覆盖截图到逻辑坐标的计算，实时截图测试则覆盖截图尺寸约定。
>
> `e2e_capture_worker` 请**单线程**运行（`-- --ignored --test-threads=1`）：这些测试共用一个
> 守护进程/socket。

`list_applications_returns_app_bundles`（在 `e2e_input` 中）**没有**被忽略：它只读取 Spotlight，
在没有 Spotlight 的 CI 主机上也能容错。

### 代码检查与格式化

```sh
cargo fmt --all -- --check
cargo clippy --all-targets
```

## 发布（维护者）

版本 tag 通过 `.github/workflows/release.yml` 驱动整个流程。工作流只解析一次 tag，核对它与
`Cargo.toml` 和触发事件的提交是否一致，并让每个从源码构建的任务都检出这个不可变的提交。它构建
并冒烟测试 universal macOS CLI 和仅供开发的 Nova.app，用这些资产创建 Release，然后按顺序由
后续任务附加 Windows x86_64/ARM64 原生压缩包和 Bamboo 插件包。CLI `.tar.gz` 的文件名和校验值
输出保持不变，供 Homebrew 和 Bamboo 插件清单使用。

### 发布 Nova 到 npm

稳定版签名完成后，Release 在 `master` 上触发
[Publish Nova to npm](https://github.com/bigduu/Nova/actions/workflows/publish-cli-npm.yml)。
只读任务核对版本标签、提交、签名内包、发布凭据和五个原生程序，与对应标签下的启动器和说明文件一起打包。
发布任务在 `npm-cli` 环境中通过 GitHub OIDC 发布这一份压缩包并附带来源证明。
已有版本会核对内容并跳过发布。新版本发布后会回读压缩包并核对 `latest`。
旧的 `@bigduu/nova-plugin` 保留到 0.3.7，供旧版宿主使用，后续版本只发布 `@bigduu/nova`。

**首次配置**。将 GitHub 的 `npm-cli` 环境限制为仅允许 `master` 分支。在
[npm 包设置](https://www.npmjs.com/package/@bigduu/nova/access)中添加
[GitHub Actions Trusted Publisher](https://docs.npmjs.com/trusted-publishers/)，
仓库填 `bigduu/Nova`，工作流文件名填 `publish-cli-npm.yml`，环境填 `npm-cli`，
授权直接执行 `npm publish`。保留账号二次验证，GitHub 无需配置 npm 令牌。

**验证或重试**。在 `master` 上指定稳定版版本号、标签对应的完整提交和 `operation=verify`。
正式发布时将操作改为 `publish`。重试会复用已签名的 GitHub Release，无需重新构建。

```sh
version=0.3.8
gh workflow run publish-cli-npm.yml --repo bigduu/Nova --ref master \
  -f version="$version" -f release_commit="$(git rev-parse "v$version^{commit}")" -f operation=verify
```

以上命令只提交验证任务。等待 `publish` 任务成功后，用
`npm view @bigduu/nova dist-tags.latest` 检查默认版本。
重试发布已有版本时，如果 `latest` 缺失或落后，任务会报错。请先检查 npm 是否已同步。

打 tag 之前先运行无副作用的发布检查：

```sh
scripts/test-release-workflow.sh
```

发布 tag 必须与版本号一致。发布 tag
必须禁止强制更新；工作流也会按 tag 串行运行，并在第一次上传前重新校验 tag。在所有正式分发关卡
完成之前，Nova.app 资产必须一直标注为**仅供开发使用（DEVELOPMENT ONLY）**：

- 先签内嵌代码、再签外层应用，使用 Developer ID Application 身份并启用 hardened runtime；
- 把分发制品提交给 Apple 公证服务，并验证返回的公证票据；
- 把票据 staple 到应用上，并用 `codesign` 和 `spctl` 验证；
- 用 macOS audit token 和指定的代码要求来认证本地 MCP 和 Chrome 桥的对端，而不是只依赖同 UID
  的 socket；
- 在真实安装的 Chrome 上运行打包好的原生宿主和扩展，覆盖配对、导航撤销、过期快照和断开连接；
- 在把发布工作流视为正式的供应链边界之前，把第三方 GitHub Actions 固定到完整的提交 SHA；
- 在干净的 Apple Silicon 和 Intel macOS 14+ 机器上冒烟测试启动、升级、`nova --connect`、
  屏幕录制和辅助功能授权。

不要把 ad-hoc 签名的应用预览版描述为可用于生产的 macOS 应用。

</details>

## 许可证

[MIT](LICENSE) © bigduu · [Bodhi](https://github.com/bigduu/Bodhi-AI) · [Zenith](https://github.com/bigduu/Zenith)

[![Listed on Rustyard](https://rustyard.store/badge.svg)](https://rustyard.store/apps/nova/)
