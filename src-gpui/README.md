# mihome-gpui · 「原生仪器台」GPUI Kit 实现

用 **Rust + GPUI Kit 1.0**（GPUI 0.3 系列）实现的原生 Windows 桌面客户端。界面代码在本目录，协议层（登录、设备、充电站、插座、健康、BLE、本机存储）在仓库根目录的库 crate `mihome_app`。

- 当前版本：**0.4.0**
- Windows 10/11 x64；窗口默认 1440×900，最小 1000×680
- 不依赖 WebView2

## 运行与构建

```powershell
# 仓库根目录
.\src-gpui\run.ps1

# 或手动运行 / 构建（run.ps1 会把 CARGO_TARGET_DIR 指到仓库根 target）
$env:PATH = "$env:USERPROFILE\.cargo\bin;$env:PATH"
$env:CARGO_TARGET_DIR = (Join-Path (Get-Location) 'target')
cargo run   --manifest-path src-gpui\Cargo.toml
cargo build --release --manifest-path src-gpui\Cargo.toml
cargo test  --manifest-path src-gpui\Cargo.toml
```

产物为 `target\debug\mihome-gpui.exe` 或 `target\release\mihome-gpui.exe`（macOS 为 `target/debug/mihome-gpui` / `target/release/mihome-gpui`）。运行时界面图片从 `assets/brand` 读取：开发时自动向上查找仓库的 `assets/brand`，macOS `.app` 还会查找 `Contents/Resources/assets/brand`。不要只拷贝 exe 而漏掉素材目录。摄像头取流还需要 go2rtc：Windows 为 `assets/tools/go2rtc.exe`，macOS 为 `assets/tools/go2rtc`；程序依次查找 `MIHOME_GO2RTC`、数据目录 `camera/<go2rtc>`、exe 各祖先目录的 `<go2rtc>` / `tools/<go2rtc>` / `assets/tools/<go2rtc>` / `Resources/assets/tools/<go2rtc>` / `bin/<go2rtc>` 以及当前目录的 `assets/tools/<go2rtc>`。

macOS 可通过 `.github/workflows/macos.yml` 手动构建 `MiHomeDevice.app`、`.zip` 与 `.dmg`。脚本为 `scripts/package_macos.sh`，支持 `--arch arm64|x86_64`；CI 会按 `assets/tools/go2rtc-VERSION.txt` 下载对应 go2rtc macOS tar.gz 并放入 `.app`。未配置 Apple Developer ID 时使用 ad-hoc 签名，下载后可能需要右键「打开」或清除 quarantine。

### 环境变量

| 变量 | 作用 |
| --- | --- |
| `MIHOME_DATA_DIR` | 显式指定数据目录（设置、会话、缓存都放这里）。自动化测试/多环境切换时使用 |
| `MIHOME_GPUI_NO_MICA=1` | 强制不透明背景，不调用 Mica；此模式下设置页的 Mica 开关禁用并说明原因 |
| `GPUI_KIT_DRIVER=stdin` + `GPUI_KIT_DRIVER_SIZE` | 仅 `--features driver` 构建的无头驱动，用于 `shots.ps1` 生成截图；日常运行不需要 |

数据目录逻辑沿用根库 `store::dir()`：`MIHOME_DATA_DIR` → `%LOCALAPPDATA%\mihome-app` → `%TEMP%\mihome-app` → exe 旁 `data\`，取第一个可写目录并在进程内缓存。请勿同时运行多个实例登录并交替写同一份 `session.json`。

## 功能

### 1. 会话与登录

- **扫码登录**：`auth::do_qr_start` 获取二维码（服务端 base64 PNG 落盘后由 GPUI `img()` 显示）；后台线程用自己的 `lp` 调用 `auth::do_qr_poll_cancellable` 长轮询。切到密码页或重新获取二维码会立即推进代号，在途旧轮询即使返回 `done` 也不会写会话或触发登录。
- **账号密码 + 验证码**：`do_pwd_login` → 邮箱/短信验证码 → `do_submit_code`。验证码步骤提供「重发验证码」（`auth::do_resend_otp`），并隐藏普通「登录」按钮，避免误触重新发码。密码框 `masked(true)`；输入框支持回车提交。
- **自动恢复**：启动时若有保存会话且设置 `auto_restore` 开启，执行 `auth::do_restore` 并加载数据；失败则停在登录页展示原因。**关闭自动恢复只跳过本次恢复，不删除磁盘上的 `session.json`**。
- **退出登录**：设置页按钮弹出二次确认；确认后调用 `auth::do_logout` 清除本地会话并回到登录页。
- **演示视图**：登录页「先看演示」进入 2026-12-01 快照，可预览全部页面；标题栏 / 状态栏 / 设置页明确标注演示模式，不读取或写入账号数据。

### 2. 真实设备数据

后台线程持有 `Arc<mihome_app::App>` 和 tokio runtime，命令 / 事件经通道与 UI 线程交互；JSON 先解析为模型再更新界面。

| 区块 | 真实来源 | 说明 |
| --- | --- | --- |
| 设备列表 | `auth::do_devices` | 名称、型号、在线、固件、家庭 / 房间；按型号前缀归类充电站 / 插座 / 手环 / 充电器 / 其他 |
| 充电站 | `station::state` | 总功率、场景、四口开关 / 在输出状态 / 功率 / 协议 / 电压电流、屏幕设置摘要；只有 `status != 0` 且电流 > 0 的口才计为「输出中」，USB-A 空载不误报 |
| 充电站写入 | `auth::do_set_prop` | 端口 `(4, 2/5/8/10)`、场景 `(4, 1)`、智慧屏属性 `siid=3`；写入后回读，以设备状态为准 |
| 插座 | `auth::do_prop_get` | 读 `2.1` / `4.1` / `4.2` / `4.3` / `4.4` / `7.1`；优先 `7.1`，有负载 / 电流时强制为开；规范换算单位（Wh→kWh、mA→A）。**插座 DID 从当前账号设备列表解析**（`plug_did_of`），不写死；账号下没有计量插座时如实提示 |
| 插座写入 | `auth::do_set_prop` | 读取结果存在 `7.1` 时双写 `(7, 1)` 与 `(2, 1)` 后回读；只读到数据时才允许开关 |
| 手环健康 | `mihome_app::health::Health::with_cookies(...).summary(days)` | 今日步数 / 最近心率 / 睡眠 / 体重；7 / 30 / 90 天切换时重新请求并丢弃过期响应 |
| 10 号 Ultra | `mihome_app::charger::state()` | BLE 优先、本机桥保底；未连接 / 不可用时显示 `—` 与诊断，不伪造读数 |
| 功率云端历史 | `auth::do_user_device_data` | 插座 `4.2`、充电站 `4.16`，近 30 分钟；自动轮询期间最多每 60 秒取一次 |
| 功率曲线 | 云端历史优先，本机采样回退 | 见下节 |
| 通用设备（其他） | `spec::spec_for` → `profile` / `ai::generate_profile` → `auth::do_prop_get` | 仅 `Role::Other`：读标准 MIoT 规格（缓存 `cache/spec-<model>.json`）→ 复用缓存适配档或生成规则基线（`profiles/<model>-<firmware>.json`）→ 分批读属性值。开启 AI 自适应后可由 AI 生成声明式 profile（OpenAI 兼容接口，解析 / 校验失败自动带错误反馈重试 1 次，仍失败保留规则基线）。控件四类：toggle / segmented / stepper / readout；缺失属性不在 `values` 里，界面显示 `—`，不补 0 |
| 通用设备写入 | `auth::do_set_prop` | 只允许写入当前适配档里 `writable` 的控件属性；提交前用 `profile::accepts_value` 校验类型 / 枚举选项 / 区间与步长；等待 1.2 s 后调用 `do_prop_get` 回读，以设备回读为准；写入 / 回读期间控件置灰 |

#### 功率曲线口径

- **云端历史**：只有充电站与插座**两边**都有可用的云端 30 分钟点时，主图才使用云端序列并标「云端历史 · 近 30 分钟 · 每分钟一格」。每边按 1 分钟聚合成 30 格（格内均值；空格沿用上一非空格，首格前沿用最早值）；合计 = 充电站 + 插座。
- **本机采样回退**：任一边缺少可用云端点时，整张主图回退本机采样，标题改为「本机采样功率」，X 轴 / 悬停标签用「最早采样 / 采样 #i/n / 最新采样 / 当前采样」，统计项为「采样均值」。不足 2 个点不画假曲线。
- 插座卡片 / 插座聚焦图可单独使用插座自己的云端序列；没有时显示本机采样并明确标注。插座关闭时采样为 0，开启并重新有读数后继续累积。
- 界面统一用「站 + 插座」表示这两者的合计（不含 BLE 直连的 10 号 Ultra）。

### 3. 页面

| 页面 | 内容 |
| --- | --- |
| 登录 | 品牌 / 产品图左栏 + 右侧扫码 / 账号密码双模式；启动检查本机会话；验证码步骤、错误提示与重发 |
| 总览 | 5 格概况带（站+插座功率 / 设备在线 / 充电站 / 手环今日 / 插座）+ 可点击设备栏 + 中间区域（充电站：功率分配、场景与端口开关、功率图；其他设备：聚焦视图）+ 右栏（手环、插座、由当前快照派生的状态摘要）；离线 / 写入中控件置灰禁用 |
| 设备 | 设备列表（可滚动）+ 详情面板（类型、位置、固件、来源、当前读数、短设备 ID），可跳转对应页面；选中真实会话里的「其他设备」时右侧切换为通用设备面板：规则 / AI 适配档徽标、AI 生成 / 重新生成、查看适配 JSON、重新读取、按分区的四类控件；AI 未开启时提供「去设置开启」入口。演示快照内置一台演示空调展示该面板（明确标注「演示适配档」，不调用 AI、不改真实数据） |
| 健康 | 四格核心指标 + 7 / 30 / 90 天范围切换 + 步数 / 心率 / 睡眠 / 体重 2×2 图表与区间统计，无记录时给出空态 |
| 能源 | 充电站功率分配 + 功率图 + 插座卡 + 10 号 Ultra 充电器卡；充电器不可用时读数显示 `—` |
| 设置 | Mica 开关、自动恢复登录、记住登录会话、DPAPI 加密、电量监控自动刷新间隔、AI 自适应（开关、接口地址、模型名、API Key、清除 Key）；当前会话与真实文件状态；退出登录（确认）；关于与数据目录。紧凑窗口 + AI 面板展开时省略「关于」以保证会话面板完整 |

### 4. 智慧屏设置

入口：总览 / 能源页充电站卡底部「屏幕 … 调整 ›」→ 覆盖式面板（`occlude`）。选项、取值与官方文案取自米家官方插件 `com.cuktech.ap01` v69 的 `ScreenSettingPage` / `ScreenSaverSettingPage`。

| 面板项 | 属性 | 可选值 |
| --- | --- | --- |
| 熄屏时间 | 3.2 | 无操作 1 / 10 / 30 分钟、常亮（写 1 / 2 / 3 / 0） |
| 屏幕保护（开关 + 时间） | 3.3 | 关 0；开 = 3 / 10 / 30 分钟（写 1 / 2 / 3） |
| 屏幕保护设置 | 3.10 | 功率动画 / Coolbot 动画 / 屏幕轮播（仅屏保开启时显示） |
| 轮播间隔时间 | 3.12 | 3 / 5 / 10 / 30 秒、1 分钟（仅轮播模式） |
| 轮播画面选择 | 3.11 | 位掩码 bit0..4：功率 / 时间 / 天气 / 萌宠 / 日历界面，至少选 2 个（仅轮播模式） |
| 功率界面主题 | 3.14 | 功率主题 1 / 2（0 = 未设置） |
| 屏幕亮度 | 3.1 | 10 档 10%–100% |
| 蜂鸣器开关 | 3.9 | 关 / 开 |

写入链路：`Cmd::StationSetProp` → `auth::do_set_prop` → 成功后等待 2.5 秒 → `fetch_station` 回读 → `Station` + `ScreenWritten`。写入期间 `screen_busy` 禁用控件并提示「正在写入并等待云端回读…」；此时点击会明确提示稍候，不会静默丢失。演示视图、充电站离线时只读。夜间屏幕模式（米家定时场景）与天气位置未接入。

### 5. 电量监控自动刷新

- 真实会话默认每 5 秒只重读充电站 + 插座；设置页可选 `关 / 3 / 5 / 10 / 30 秒`，写入共享 `settings.json` 的 `power_refresh_secs`。
- 触发条件：真实会话、非登录页、间隔开启、无全量刷新、无在途轮询。轮询结束由 `PowerPolled` 标记；异常卡死 30 秒后释放并标记失败。
- 顶栏徽标显示 `自动刷新 N 秒`（紧凑模式 `自动 N 秒`），圆点区分正常（绿）/ 请求中（青）/ 失败（红）；点击徽标可立即触发一次电量轮询。处于全量刷新或有请求在途时点击会给出提示。
- 轮询失败只把徽标标红，不弹 toast；下一次成功自动恢复。不重拉设备列表、健康与 BLE。

### 6. 会话与设置的真实行为

- **自动恢复登录**开关控制下次启动是否用本地会话静默换票；关闭后再开启仍可恢复原会话文件。
- **记住登录会话**：真实会话下关闭会立即移除当前 `session.json`（本次运行不受影响），开启会立即写入；登录 / 恢复完成后若关闭则兜底确保不留在磁盘。
- **DPAPI 加密会话**：真实会话下切换会立即按新策略重写当前 `session.json`（需先有可用的已登录会话；无会话时仅保存设置）。
- 会话面板与总览安全区显示的是读取 `session.json` 后得出的**真实落盘状态**（未保存 / 明文 JSON / DPAPI 加密），不再只凭开关推断。
- 闲置自动锁定尚未实现，界面不再展示为生效中的安全项；`auto_lock_min` 仅保留在 `settings.json` 中兼容旧配置。
- 演示模式只保存设置，不读写真实账号文件。

### 7. Mica 云母与紧凑布局

- Win11 22H2+（build ≥ 22621）且设置 `mica` 开启时使用 `MicaBackdrop`；运行时开关立即调用 `set_background_appearance` 并补写 `DwmSetWindowAttribute(38, ...)` 以确保关闭时清除 DWM backdrop。
- 系统不支持或 `MIHOME_GPUI_NO_MICA=1` 时强制不透明并禁用开关，不再出现「开关显示开、背景却纯色」。
- 视口宽度 < 1220 或高度 < 760 进入紧凑布局：概况带变矮、隐藏 sparkline/部分说明与总览右栏，双栏 / 三栏收紧间距与字号，保证 1000×680 下可用。
- 窗口置顶按钮调用 `SetWindowPos(HWND_TOPMOST / HWND_NOTOPMOST)` 并高亮状态。
- 界面为浅色主题；深色模式尚未实现。

### 8. 图表悬停读数

主图、概况带 sparkline、健康页 2×2 图表、插座卡片 / 聚焦图、手环聚焦图与能源页主图都支持十字游标 / 采样点高亮与数值浮层；浮层跟随指针，离图或切换页面自动消失。只有拥有至少 2 个真实采样 / 有效数据点的图表才启用悬停。主图 / 聚焦大图浮层显示读数与时间（演示 `HH:MM`，云端历史 `−N 分 / 现在`，本机采样为采样序号）；sparkline 使用右上方紧凑胶囊。

## 结构

| 文件 | 作用 |
| --- | --- |
| `main.rs` | 入口；产物版本号、窗口 1440×900 / 最小 1000×680、Mica 启动选择 |
| `model.rs` | 快照结构、演示数据、页面 / 登录 / 设置状态、写操作门控、云端历史聚合、单元测试 |
| `backend.rs` | 命令 / 事件通道、worker 线程、扫码线程、`load_all` / `poll_power`、JSON 解析、设置与会话文件策略、单元测试 |
| `ui.rs` | `InstrumentApp`：事件处理、标题栏 / 导航 / 状态栏、总览、设备聚焦视图、登录页、智慧屏面板、退出确认弹窗 |
| `pages.rs` | 设备 / 健康 / 能源 / 设置四页、充电器卡片、设置开关行、DWM backdrop 补写 |
| `charts.rs` | 概况带 sparkline、主曲线画布、悬停游标与浮层 |
| `icons.rs` | 内置线性 SVG 图标 |
| `theme.rs` | 语义色、字族 |
| `build.rs` | 把 `icons/icon.ico` 嵌入 exe 资源 |
| `run.ps1` | 设置 cargo PATH 与共享 target 后 `cargo run` |
| `shots.ps1` | 用 `--features driver` 无头生成 `screens/` 演示截图（独立 `target\demo-data`，不碰真实账号） |
| `capture.ps1` | 启动应用并用 `PrintWindow` 截客户区（桌面调试用） |

`capture.ps1` / `shots.ps1` 中的屏幕坐标与鼠标脚本是开发验证脚本，界面布局变化后需同步调整。

协议层新增的两个模块（根库 `mihome_app`）：

| 文件 | 作用 |
| --- | --- |
| `src/profile.rs` | 适配档 `Profile / Section / Control / Widget`；`rule_profile` 确定性基线；`validate_profile` 允许列表校验与降级；`accepts_value` 写入约束；`capability_brief` 裁剪发给 AI 的规格；缓存读写 |
| `src/ai.rs` | OpenAI 兼容 Chat Completions 客户端（`chat_url` / `generate_profile`）、system prompt、JSON 提取、校验失败重试 1 次、`ai_key.bin` 的 DPAPI 存取 |

## 通用设备页与 AI 动态适配

- **角色边界**：只处理 `Role::Other`。充电站 / 插座 / 手环 / 充电器仍走各自更精细的专用页面；`Role::Other` 不会出现在总览的 4 个设备栏位里（超过 4 台时总览显示「另有 N 台设备 · 到「设备」页查看」）。
- **规格是唯一事实来源**：`spec::spec_for` 规范化时提取每个属性的 `key / name / format / unit / range / values（value-list）/ readable / writable`，并计算 `hash`（urn + model + services 的 SHA-256 前 16 位）。0.4.x 旧缓存缺 `values` 时会尝试联网刷新，失败才退回旧缓存。
- **规则基线（不依赖 AI）**：按属性 key 与格式启发式生成——可写 bool → toggle；≤8 个枚举值的可写枚举 → segmented；常见控制型数值（brightness / color-temperature / target-temperature / fan-level / speed / volume …）且有 `[min,max,step]` → stepper；常见传感器 / 只读数值 → readout。最多 4 个分区、每区 8 个控件、总计 14 个。
- **AI 类型预设（可输入筛选）+ 独立「获取可用模型」按钮**：设置页「AI 自适应」新增「类型」行：右侧「预设 ▾」展开服务商**类型**预设列表，内置 Magpie（本地网关 `http://127.0.0.1:3425/v1`，Key 固定 `magpie`）、DeepSeek、OpenAI、Ollama（`http://localhost:11434/v1`，无需 Key）、通义千问、智谱 GLM、Kimi、硅基流动、OpenRouter、Gemini。内嵌搜索框输入文字实时筛选（大小写不敏感、空格分隔多关键词 AND，如 `magpie`、`deepseek`、`ollama`、`127.0.0.1`），回车应用第一个匹配类型。选择类型预设**只填接口地址（及 Magpie 的固定 Key）并保存，绝不填写 / 覆盖模型**；原「模型」输入框仍可手动输入。模型行右侧是独立的「获取可用模型」按钮：点击后由后台线程 `Cmd::FetchAvailableModels { base_url, api_key }` 请求 `GET {接口地址去掉末尾斜杠}/models`（当前输入 Key 优先，空时回退 DPAPI 已保存的 Key，无 Key 服务可留空；仅允许 http/https；连接超时 2.5 s、总超时 8 s、响应 ≤ 8 MB），返回 `BackendEvent::AvailableModels`。结果以下拉列表展开在模型行下方：搜索框实时筛选（对 Magpie 模型按 id / display_name / owned_by，最多显示前 60 个，紧凑 24 个，并提示剩余匹配数），点击或回车选中模型后只更新模型并保存。Magpie 当前本机 255 个模型可全部检索（如 `magpie deepseek` / `qwen 7b`）；Ollama 返回已安装模型；对外部服务需该接口兼容 `GET /models` 并带有效 Key，否则在列表内显示可操作错误（本地服务提示先启动，HTTP 状态码提示检查 Key / 地址）。列表只来自当前接口的实时响应，不内置任何模型名。右列在 AI 面板展开时支持滚轮滚动，紧凑布局同样可访问 API Key / 插件 key / 会话。实现：`src-gpui/model.rs`（`AiProviderPreset / AI_PROVIDER_PRESETS / RemoteModel / available_models_url / parse_available_models / preset_matches`）、`backend.rs`（`Cmd::FetchAvailableModels` / `BackendEvent::AvailableModels`）、`pages.rs`（`ai_provider_preset_row / ai_preset_dropdown / fetch_ai_models / ai_available_models_panel / apply_ai_model_choice`）。
- **AI 只产出声明式 profile JSON**：不生成 Rust / 脚本，不直接写设备。请求体包含裁剪后的规格（最多 160 个属性）、设备名、固件、当前适配档属性的读数样本；**不含** DID、账号、Cookie、serviceToken。输出经 `serde` 解析 + `validate_profile`：未知属性丢弃、不可写属性降级 readout、枚举选项必须落在规格 value-list 内（AI 给的标签可保留，幻觉选项丢弃并记录）、数值区间收紧到规格范围、step 用规格步长、去重、限额；失败带错误反馈重试一次，仍失败保留旧档并在界面显示原因。AI 请求在独立线程 `mihome-ai-adapt` 中执行（最多 120 s/次），不阻塞 worker 的电量轮询与其他命令；等待期间若切换到别的设备，旧设备的结果到达后被丢弃，不会覆盖新设备。
- **缓存**：`profiles/<model>-<firmware>.json`；`load_cached` 只在 `spec_hash` 与 `model` 匹配且仍通过校验时复用。规则基线也写缓存（`source: rule`），AI 生成成功后覆盖（`source: ai`）；可随时点「AI 重新生成」。
- **写入安全**：后台在 `Cmd::GenericSetProp` 里二次确认该属性属于当前档的可写控件，且 `profile::accepts_value` 通过（toggle 必须 bool、segmented 必须是档内选项、stepper 必须在区间内并对齐步长），随后才调 `do_set_prop`；写入成功 / 失败都会等一拍回读。离线、适配档 / 规格未就绪、读数为缺失、生成中、写入中一律禁用控件。
- **隐私与配置**：AI 开关、接口地址、模型名存 `settings.json`（`ai_enabled / ai_base_url / ai_model`）；API Key 单独用 DPAPI 加密存 `ai_key.bin`，输入框失焦或回车时保存并清空。默认 `https://api.deepseek.com/v1` + `deepseek-chat`，可改为任意 OpenAI 兼容端点或本地 Ollama（如 `http://localhost:11434/v1`，Key 可留空）。未开启时不发任何 AI 请求；关闭 AI 后已生成的 AI 档仍可查看 / 使用，可点「AI 重新生成」需重新开启。
- **演示模式**：演示快照新增第 5 台设备「客厅空调」（`xiaomi.aircondition.mt6`），`State::enter_demo` 用内置演示规格经规则引擎生成后标记为演示适配档并配演示读数；界面明确标注「演示适配档 / 演示数据」，点击控件只更新本机演示读数；「重新读取」「AI 重新生成」仅给出演示提示，不发网络请求。真实会话绝不使用内置演示规格。

## 摄像头、官方插件摘要与未适配 Issue（2026-12-30 追加）

### 小米摄像头（`src/camera.rs` + 内置 go2rtc）

- **归类与角色**：`Role::Camera` 由 `camera::kind_of(model, name)` 判定：`chuangmi.camera.*` / `xiaomi.wifispeaker.x6a|x10a|x08c|x08e` 家庭屏、型号含 `.camera.` / `.ipc` / `.cateye.` 的摄像头、猫眼；电池套装室内机 `mxiang.camera.mwc10*` 仍归通用设备，配套电池摄像机 `mxiang.camera.mwc11*` 归摄像头并借用室内机的 `local_ip` / `did` / `model` 再带 `subdid`。纯门铃 `linp.doorbell.g04` 暂归其他设备。演示快照新增第 6 台设备「客厅摄像头」（`chuangmi.camera.ipc019`，演示数据，不取流）。
- **取流链路**：用户点「开始预览」→ UI 发送 `Cmd::CameraStart { did, pd_id, devices }` → worker 从内存会话取 `user_id` 与 Cookie 里的 `passToken` → `camera::resolve_target` 解析本机局域网可达地址（只接受私网单播，拒绝回环 / 公网 / 带端口）→ 分配 3 个 `127.0.0.1` 随机端口 → 生成 `camera/go2rtc.yaml`（只绑定回环，`xiaomi://<uid>:cn@<lan-ip>?did=…&model=…[&subdid=…]&audio=0`，`passToken` 只出现在 yaml 的 `xiaomi:` 段）→ 启动随包的 `assets/tools/go2rtc.exe -config …`（CREATE_NO_WINDOW）→ 轮询 `/api/streams` 就绪后推送 `CameraStatus { running, web_url }`。
- **预览刷新**：独立线程 `mihome-camera-frames` 用独立单线程 tokio runtime 每约 650 ms 请求 `GET http://127.0.0.1:<api>/api/frame.jpeg?src=<stream>`（20 s 超时，禁用连接池复用），校验 HTTP 2xx、长度 > 500 且以 JPEG `FF D8` 开头后，写 `camera/frames/frame-<did>-a.jpg` / `-b.jpg` 交替文件，经 `CameraFrame { path, seq, at_ms }` 推给 UI；路径变化触发 GPUI 重新加载图片。不伪造画面：连续 3 次失败才发 `CameraWarn`「正在等待摄像机应答…」，成功后清除。此轮询逻辑有本地 loopback mock 单测（`camera_poller_writes_alternating_frames_and_stops`）。
- **生命周期与凭证**：`CameraRuntime` 持有子进程、停止标志、yaml / pid 路径；`Drop` / `Cmd::CameraStop` / 重新开始 / `Cmd::Logout` / 切换到别的设备或非设备页都会 `kill` 子进程、删除 `go2rtc.yaml` 与 `go2rtc.pid`。启动前按旧 pid 文件 `taskkill /PID … /T /F` 清残留进程。错误信息与日志不包含 passToken / yaml。Web 播放器地址仅允许 `http://127.0.0.1:` 前缀才交给浏览器打开。
- **界面**：摄像头面板显示类型 / 在线 / 局域网可达 / go2rtc 可用徽标、官方设备图片（实时会话优先设备列表封面 / 内置替换图标目录 / 产品配置 icon_real，失败回退 `pd_id` CDN / 相机图标）、深色预览画布（待机 / 启动中 / 等待摄像机 / 快照帧 / 错误 / 演示占位）、停止预览、在浏览器打开实时画面、帧序号与提示。演示模式只显示占位并说明不启动子进程、不访问摄像机。

### 官方插件摘要（`src/plugin.rs` + AI 提示）与设备产品图

- **来源与逆向记录**：沿用历史记录 `tmp/archive/design/design-research/cuktech-ap01-official-plugin-v69.md`：`POST https://api.io.mi.com/app/v2/plugin/fetch_plugin` 与 miotspec 共用签名通道；请求 `is_car_mihome + latest_req { plugins:[{model}], app_platform:"Android", api_version:10120, package_type:"", region:"zh" } + backup_req`（**无 accessKey**）；响应 `latest_info[0]` 含 `plugin_id / version / sdk_version / md5sum / size / download_url / change_log / create_time`。官方插件 zip 内 `android/project.json` 与 `android/main.bundle` 都是可直接静态读取的文件。
- **不需要 accessKey**：反编译米家 Android 9.x 官方 APK（`classes5.dex` 中构造 `/v2/plugin/fetch_plugin` 的方法）与 RN SDK `assets/plugin_rn_sdk/sdk.bundle` 的 `fetchPluginInfo` / `fetchPluginInfos` 可确认：官方请求只含 `is_car_mihome / latest_req / backup_req`，没有 accessKey。公开的独立实现（`jgm240/PPPCompanion`、`fliptheweb/mi-portable-photo-printer` PR #6）同样只带已签名的小米会话即可查询。因此 `plugin::build_fetch_plugin_body` 默认不发送 `accessKey`，只要求已登录的 `auth::api_call` 签名会话。设置页「插件 key」/ 环境变量 `MIHOME_PLUGIN_ACCESS_KEY` 仅作为可选附加字段保留：主动填写时才透传（明文存 `settings.json`），通常留空即可。
- **下载与校验**：`plugin::fetch_plugin` 调 `auth::api_call`（签名逻辑未改）→ 独立 `mihome-plugin-fetch` 线程下载 zip（40 MB 上限、90 s 超时）→ 校验字节数与元数据 `size` 一致、MD5 与 `md5sum` 一致 → 写 `plugins/<model>/v<version>/plugin.zip`。解包器 `extract_zip_entries` 自行解析 ZIP 中央目录（store / deflate，经 `flate2`），限制单条目解压后 ≤ 64 MB；解出 `project.json`、`main.bundle` 并保存。**不执行**插件 JS；模型返回的摘要不视为可信内容。
- **摘要提取**：`extract_hints` 用 `regex` 扫描 bundle：`*Page / *View / *Panel / *Card / *Modal / *Dialog / *Screen` 页面组件名（上限 24）、`siid` / `piid` 组合引用（`3.1` 这类，含两种字段顺序，上限 120）、带引号的中文文案 2–24 字（上限 60）。`prompt_hints` 生成 ≤ 3600 字符、明确标注「不可信参考摘要」的文本；写入 `digest.json`。
- **接入 AI**：`ai::generate_profile(..., plugin_hints)` 把摘要放入用户 payload 的 `official_plugin_hints`；system prompt 明确要求它只用于命名 / 分组参考，不得据此引用规格外属性、不得改变读写权限，冲突时以 MIoT 规格为准；之后仍走原有 `validate_profile` 严格校验。`Cmd::LoadGenericDevice` 读取缓存摘要回显，`Cmd::FetchOfficialPlugin` 手动刷新；`Cmd::GenerateGenericProfile` 自动读取最新缓存摘要。
- **界面**：通用面板新增「官方插件」条：版本 / 包名 / 页面数 / 属性引用数 / 文案数 / bundle 大小 / 前 4 条中文文案样本，获取中 / 失败 / 未获取状态与「获取官方插件 / 重新获取插件」按钮；演示模式点按钮只 toast，不联网。
- **米家官方设备图片（`src/artwork.rs`）**：加载真实设备列表后，worker 为每个 `Role::Other` 设备后台调用 `artwork::resolve_official_artwork`（线程 `mihome-device-artwork`），来源依次为：① 设备列表原始条目的 `devPicInfo.logo` → `icon` / `icon_real` / `deviceIcon` / `iconUrl`（`auth::do_devices` 归一化时写入 `icon_url`，`pages` 解析到 `DeviceRecord.icon_url`）；② `subclass_id` → `/v2/device/switch_subclass` 的 `proxy_category_icon`（进程内缓存 10 分钟）；③ 型号 → `/v2/productconfig/single_pull`（`{"models":[model],"keys":["model","name","icon_real"]}`）的 `icon_real`；④ 兜底 `pd_id` 公开产品图 CDN。②③ 使用已签名 `auth::api_call`，不需要 accessKey。`artwork::download_cached` 只接受 http/https 地址，校验 PNG / JPEG / WebP / GIF 文件头魔数与 8 MB 上限，按来源写入 `cache/artwork/`（`direct-<hash>` / `subclass-<id>` / `model-<model>`）；已有缓存优先命中。结果通过 `BackendEvent::DeviceImage { did, path }` 推给界面，同时更新 `snapshot.devices[].image_path`（设备列表行）与 `GenericUi.image_path` / `CameraUi.image_path`（详情头部）。`Cmd::LoadGenericDevice` / `Cmd::CameraStart` 也携带 `icon_url / subclass_id / pd_id`，选中时若缓存未热可再次触发（很快命中缓存）。演示预览 bundle 可用 `"image_path"` 指定官方图片缓存路径；三张 AI 适配预览截图已改用从米家公开产品库 / 小米 CDN 获取的官方图片（空气净化器、净水器、温湿度计），列表行与详情头部均不再显示 MI 图标。

### 未适配设备一键提 Issue + 本地诊断包

- 通用面板底部「未适配？提 Issue」调用 `open_unadapted_issue(model, firmware, online, cx)`：
  - **先导出诊断包**到 `<数据目录>/issue-reports/<model>-<毫秒时间戳>/`：`issue-diagnostics.zip`（STORE 无压缩 ZIP，`src/diagnostics.rs` 写入真实 CRC32 / 大小，UTF-8 文件名），同目录保留同名散文件方便查看。包内按可用情况包含：
    - `issue.md`：完整 Markdown 诊断正文（总是包含完整美化后的 profile JSON、控件清单、规格统计、插件摘要与附件清单）；
    - `profile.json`：当前 AI / 规则适配档完整 JSON（有适配档时）；
    - `spec.json`：公开缓存规格 `cache/spec-<model>.json`（有缓存时）；
    - `plugin/plugin.zip`：已下载的米家官方插件原包；`plugin/project.json`、`plugin/main.bundle`、`plugin/digest.json`（从 `plugins/<model>/v<version>/` 缓存读取，有插件时）；没有下载插件时这些文件不会伪造。
  - **预填 GitHub 新建 Issue**（仓库 `qingkong9579/mihome-app`，标题 `[设备适配] <model> 未适配或适配不完整`，标签 `设备适配`）：展开更多诊断字段——设备信息（型号 / 固件 / 归类 / 在线状态 / 应用版本）、MIoT 规格（状态 / URN / 服务数 / 属性数 / 可读数 / 可写数 / spec_hash）、适配档（来源 / 标题 / 分区数 / 控件数 / 校验提示 / 最近错误 + 逐控件 `prop widget 标签 单位 区间 步进 枚举选项` 清单 + 可选内嵌 JSON）、官方插件（版本 / plugin_id / package_id / sdk_version / package / project_version / zip 大小 / MD5 / bundle 字节数 / 页面组件名 / 属性引用 / 中文文案样本 / 随包提供的文件列表）、附件清单、隐私声明。
  - **URL 长度自适应**：GitHub 新建 Issue GET URL 约 8 KB 上限；依次尝试「详细 + 紧凑 profile JSON」→「详细 + 不内嵌 JSON」→「精简摘要」，长度 > 7600 即降级。完整内容始终在 `issue.md` / `profile.json` 附件里。
  - **自动打开（学自 Argus）+ 剪贴板兜底**：`model::launch_browser_url` 先 `AllowSetForegroundWindow(ASFW_ANY)` 再 `ShellExecuteW(url)`——`AllowSetForegroundWindow` 是关键，否则已运行的浏览器只会把地址开成后台标签、窗口不置前，用户看着像"没打开"。`model::reveal_in_explorer` 优先 shell 命名空间 API `SHOpenFolderAndSelectItems`（等同双击打开文件夹，交给已注册 shell、不新建 explorer.exe 进程），失败回退 `ShellExecuteW(文件夹)`；两条都是纯 shell 调用，失败只返回错误码、不会弹 explorer.exe 的 0xc0000142 错误框。再把 zip 完整路径写入剪贴板（`clip.exe`）兜底。 浏览器打开还有一条兜底：`ShellExecuteExW` 失败时 `open_url_direct_browser` 从注册表读默认浏览器 `shell\open\command`（UserChoice ProgId → CommandLineToArgvW 解析），直接以不继承句柄方式启动浏览器进程（新开顶层窗口更易置前）。GitHub 不支持通过链接预填附件，用户把 `issue-diagnostics.zip` 拖入新 Issue 附件区后自行提交；**不会自动上传、不会自动提交**。
  - **脱敏**：正文与诊断包不读取 / 不传入设备名、DID、MAC、局域网 IP、账号、Cookie、passToken、serviceToken、AI Key、接口地址或真实读数；插件下载 URL（含临时签名）不进入正文，只保留下载下来的官方文件本身。
- **测试**：`src/diagnostics.rs` 单测覆盖 STORE ZIP 往返（真实 CRC）、拒绝 `..` / 盘符 / 空路径、导出散文件 + zip；`model.rs` 新增 `issue_spec_summary_counts_services_props_and_permissions`、`rich_issue_body_includes_profile_json_plugin_files_spec_and_attachments`，并保留 `unadapted_issue_url_is_prefilled_encoded_and_redacted` 验证标题 / 中文编码 / 标签 / 不含凭据键值与局域网 IP / 只允许 https GitHub 或回环地址。另支持测试用环境变量 `MIHOME_ISSUE_DRY_RUN=1`：不打开浏览器 / 资源管理器、不写剪贴板，只导出诊断包并把预填 URL 写入诊断包目录的 `issue-url.txt`。注意：DSH 受限作业或锁屏会话里 `ShellExecuteW` 会返回 5、`explorer.exe` 会以 0xc0000142 退出——这是宿主环境限制，不是代码缺陷；用计划任务（Task Scheduler）在用户会话内启动演示即可正常自动打开。

## 验证（截至 2026-12-31）

- `cargo check --manifest-path src-gpui/Cargo.toml`：通过，本包零 warning。
- 一键 Issue 的 `open_unadapted_issue` 改为「主线程只克隆数据 + 起后台线程 `run_issue_export`」：读缓存、打包 zip、`ShellExecuteW` 开浏览器、`SHOpenFolderAndSelectItems` 开资源管理器、`clip.exe` 写剪贴板全部在 `mihome-issue-export` 线程执行，完成后经 `Cmd::IssueExportDone` → `BackendEvent::Notice` 回发轻提示。 `Cmd::IssueExportDone` 现携带结构化 `IssueOutcome { url, zip, note }` → `BackendEvent::IssueReady`，界面在通用页底部渲染**兜底卡片**：显示状态说明 + 完整 URL，并提供「打开浏览器 / 复制链接 / 打开文件夹 / 复制路径」四个按钮，即使系统拦截自动打开，用户也能手动拿到链接与附件。此前这些阻塞 / 泵消息的 OS 调用在主线程事件派发里同步跑，导致点「提 Issue」卡住、随后与轮询 `this.update` 抢 App 借用而崩溃（连点 3 次零 panic、UI 不冻结验证通过）。
- 图表悬停回调（`chart_bind`）在鼠标移动事件派发内直接 `entity.update + cx.notify` 会与后台轮询任务的 `this.update` 抢同一 App 可变借用，触发 `RefCell already borrowed` panic；已改为 `cx.defer` 把悬停状态写入推迟到安全点，消除重入（200 次跨图表 mouse-move 压测零 panic）。，在原有 27 项之上新增通用设备页状态测试（切换设备清空、重载保留旧读数但禁用写入、缺失属性为未知而非 0 / false）与适配档属性去重 / 解析测试。
- `cargo test --lib`（根库）：**54 passed**（新增 `update` 自动更新 6 项：版本比较 / 发布资产解析 / 更新器脚本内容 / 本地 mock `fetch_release_at` / 非 https 下载拒绝；此前含 `artwork` 官方图片解析 4 项与 `diagnostics` 诊断 ZIP 导出 3 项），在原有 11 项之上新增：规格 `value-list` 提取与 `hash` 稳定性；规则基线（空调 / 纯传感器）；`validate_profile` 降级 / 丢弃 / 去重 / 收紧区间 / 幻觉枚举过滤 / 限额；`accepts_value`；AI prompt 不含敏感字段；本地 loopback mock 验证 Chat Completions 请求（URL、Bearer 头、无 Key 不发 Authorization、model / stream）、响应解析与校验、非法 JSON 重试一次及两次失败返回错误；AI 设置默认值与 sanitize。
- `cargo test --manifest-path src-gpui/Cargo.toml`：**38 passed**（含 Issue 丰富模板 / 规格统计 / 官方图片字段测试）。
- **下拉框浮层修复（2026-12-31）**：AI 设置页「类型预设」与「可用模型」两个下拉列表由内联改为**根级浮层**（`ai_dropdown_overlay` + `anchor_canvas` 用 `canvas` 抓触发行窗口坐标，绝对定位渲染），滚轮只翻列表本身、不再带动整段设置滚动；点击浮层外部自动收起。无头 driver 实测：打开后 `scroll` 列表，列表内容变化而背景与浮层头部位置不变（`screens/dropdown-open.png` / `dropdown-scrolled.png` / `dropdown-preset.png`）。
- **应用自动更新（2026-12-31，`src/update.rs`）**：设置页新增「自动更新」卡片，进入设置页或点「检查更新」时查询 GitHub `repos/{repo}/releases/latest`，点分数字版本比较；有新版可「下载并更新」：下载 exe / zip 到数据目录 `update/`，校验大小与 MZ/PK 文件头，zip 解出 exe，再 `build_updater_script` 生成脱离本进程的更新器批处理（等 PID 退出 → 覆盖 exe → 重启 → 自删），应用随后退出。只访问 `api.github.com` 与 release 资产域名，不上传任何本机数据；`MIHOME_UPDATE_REPO` 可覆盖仓库。真实仓库跑通「已是最新」路径（`screens/settings-update.png`）。
- `.\src-gpui\shots.ps1`（PowerShell 7 / `pwsh`）：第一轮生成 23 张演示截图；第二轮用独立 `target\demo-data-ai`（预置 `ai_enabled=true`）生成 `devices-generic.png`、`settings-ai.png`、`compact-devices-generic.png`；第二轮同时截取类型预设下拉（筛选 `magpie`）`settings-ai-presets.png`，选择 Magpie 类型后点「获取可用模型」并筛选 `deepseek` 生成 `settings-ai-models.png`；第三轮用独立 `target\demo-data-cam` 生成 `camera-demo.png`、`camera-demo-compact.png`。合计 30 张，三轮 `exit=0`、`errors=0`。
- 另用无头 driver 实测：演示通用页的开关 / 模式档位 / 步进 / JSON 查看交互；设置页开启 AI、修改接口与模型、保存 API Key 后 `settings.json` 写入 `ai_enabled / ai_base_url / ai_model`，`ai_key.bin` 生成（DPAPI 密文）；1440×900 与 1000×680 两种尺寸的 AI 面板与通用页布局。
- 仓库只包含演示模式截图；真实账号的设备名、账号 ID、DID、健康读数截图均未提交。

- **真实 AI 适配实测（2026-12-30，Magpie `wukefenggao/deepseek-v4.1-flash`）**：`examples/ai_adapt_probe.rs` 走与后台 `Cmd::GenerateGenericProfile` 相同的 `spec::spec_for → ai::generate_profile → validate_profile` 路径，请求本机 `http://127.0.0.1:3425/v1`（Key `magpie`）对 3 个未预置的公开 MIoT 设备规格生成声明式 profile：小米空气净化器 3 `zhimi.airpurifier.mb3`（57 属性 → AI 12 控件 / 4 分区，5.4 s）、云米净水器 `yunmi.waterpuri.lx9`（13 属性 → 9 只读控件 / 2 分区，3.0 s）、米家温湿度计 `miaomiaoce.sensor_ht.t6`（8 属性 → 3 只读控件 / 2 分区，2.2 s）。三次均 `attempts=1`、`source=ai`、校验通过且无被丢弃项；输出保存在测试数据目录的 `tmp/magpie-ai-test/*.profile.json`。此测试只生成并校验适配档，没有连接真实小米账号 / 真实设备，也没有向设备写入或读取真实读数。
- **真实 AI 适配档的界面预览**：新增仅开发 / 截图用的环境变量 `MIHOME_DEMO_PREVIEW=<bundle.json>`：`State::enter_demo` 在该变量存在时把演示通用页替换为 bundle 里的真实 AI profile（`device` + `profile` + 合成 `values`），界面仍显示「演示适配档 / 演示数据」并使用合成读数；未设置时演示始终是内置空调。用此方式把 Magpie `wukefenggao/deepseek-v4.1-flash` 生成的空气净化器 / 净水器 / 温湿度计 profile 在真实 GPUI 设备页渲染并截图（`screens/ai-adapted-purifier.png`、`ai-adapted-purifier-2.png`、`ai-adapted-purifier-compact.png`、`ai-adapted-water.png`、`ai-adapted-sensor.png`）。同时 `friendly_unit` 把 MIoT 规格的英文单位码（`celsius / percentage / hours / micrograms-per-cubic-meter…`）转成 `°C / % / h / μg/m³…` 显示，真实设备读数的单位不再裸露英文枚举。
> 真实设备的部分历史验证（自动恢复、设备读取、可逆写入等）在早期版本上进行过。本轮通用设备页 / AI 适配 / 摄像头 / 官方插件下载没有用真实账号、真实摄像头或真实 AI 服务做端到端走查：AI 仅本地 loopback mock；摄像头轮询仅 loopback mock + go2rtc v1.11.0 `-version` / 本机 API 启动与 `/stream.html` 冒烟；插件解包与摘要提取在历史官方 ap01 v69 zip 上验证，`/v2/plugin/fetch_plugin` 的请求体经官方 APK / RN SDK 与公开实现交叉验证，但真联网查询仍未用真实账号实测（无需 accessKey）。真实设备上的取流、属性读写、插件元数据与 AI 输出质量需自行验证。

## 截图（演示模式）

以下截图由 `shots.ps1` 在 1440×900 与 1000×680 下使用内置演示数据生成（`MIHOME_GPUI_NO_MICA=1`，不透明底）：

| 画面 | 文件 |
| --- | --- |
| 登录（扫码） | [screens/login.png](screens/login.png) |
| 登录（账号密码） | [screens/login-password.png](screens/login-password.png) |
| 总览 1440×900 | [screens/overview.png](screens/overview.png) |
| 总览 · 主图悬停 | [screens/overview-hover.png](screens/overview-hover.png) |
| 总览 · 概况带悬停 | [screens/overview-hover-vital.png](screens/overview-hover-vital.png) |
| 聚焦插座（悬停） | [screens/focus-plug-hover.png](screens/focus-plug-hover.png) |
| 聚焦插座 | [screens/focus-plug.png](screens/focus-plug.png) |
| 聚焦手环 | [screens/focus-band.png](screens/focus-band.png) |
| 聚焦充电器 | [screens/focus-charger.png](screens/focus-charger.png) |
| 设备页 | [screens/devices.png](screens/devices.png) |
| 设备页 · 通用设备（演示适配档） | [screens/devices-generic.png](screens/devices-generic.png) |
| 健康页 | [screens/health.png](screens/health.png) |
| 健康页 · 步数悬停 | [screens/health-hover.png](screens/health-hover.png) |
| 健康页 · 7 天 | [screens/health-7.png](screens/health-7.png) |
| 健康页 · 90 天 | [screens/health-90.png](screens/health-90.png) |
| 能源页 | [screens/energy.png](screens/energy.png) |
| 设置页 | [screens/settings.png](screens/settings.png) |
| 设置页 · AI 自适应展开 | [screens/settings-ai.png](screens/settings-ai.png) |
| 设置页 · 类型预设下拉（筛选 Magpie） | [screens/settings-ai-presets.png](screens/settings-ai-presets.png) |
| 设置页 · 获取可用模型（Magpie 模型筛选） | [screens/settings-ai-models.png](screens/settings-ai-models.png) |
| AI 适配预览 · 空气净化器（真实 profile，合成演示读数） | [screens/ai-adapted-purifier.png](screens/ai-adapted-purifier.png) |
| AI 适配预览 · 空气净化器（向下滚动：提示音 / 滤芯） | [screens/ai-adapted-purifier-2.png](screens/ai-adapted-purifier-2.png) |
| AI 适配预览 · 空气净化器（紧凑） | [screens/ai-adapted-purifier-compact.png](screens/ai-adapted-purifier-compact.png) |
| AI 适配预览 · 净水器 | [screens/ai-adapted-water.png](screens/ai-adapted-water.png) |
| AI 适配预览 · 温湿度计 | [screens/ai-adapted-sensor.png](screens/ai-adapted-sensor.png) |
| 紧凑总览 1000×680 | [screens/compact-overview.png](screens/compact-overview.png) |
| 紧凑总览 · 主图悬停 | [screens/compact-overview-hover.png](screens/compact-overview-hover.png) |
| 紧凑聚焦手环 | [screens/compact-focus-band.png](screens/compact-focus-band.png) |
| 紧凑设备页 | [screens/compact-devices.png](screens/compact-devices.png) |
| 紧凑设备页 · 通用设备 | [screens/compact-devices-generic.png](screens/compact-devices-generic.png) |
| 设备页 · 摄像头（演示占位） | [screens/camera-demo.png](screens/camera-demo.png) |
| 紧凑设备页 · 摄像头 | [screens/camera-demo-compact.png](screens/camera-demo-compact.png) |
| 紧凑健康页 | [screens/compact-health.png](screens/compact-health.png) |
| 紧凑能源页 | [screens/compact-energy.png](screens/compact-energy.png) |
| 紧凑设置页 | [screens/compact-settings.png](screens/compact-settings.png) |

## 已知限制

- 登录 OTP 无冷却倒计时（可点重发由云端决定）；没有闲置自动锁定；无深色主题。
- 未对接真实账号进行 0.4.0 端到端走查；自动刷新 / 二维码取消 / 设置立即落盘等逻辑有单元测试覆盖，但真实账号链路需自行验证。
- 智慧屏面板只覆盖可直接写属性的显示项；「夜间屏幕模式」（定时场景）和「天气位置」未接入。亮度为 10 档点选。
- 云端历史固定近 30 分钟、每分钟一格，不可切换 1 小时 / 24 小时；插座 `4.2` 变化上报约 80–95 点 / 30 分钟，充电站 `4.16` 约每 5 分钟一条，因此充电站曲线呈阶梯形；空格沿用上一值不代表设备未变化。
- 图表交互仅鼠标悬停，没有键盘 / 触控游标；健康等小图没有坐标轴刻度。
- 除设备列表外，其余页面没有整页滚动容器；窗口低于最小尺寸时会受系统约束，但超长设备名等依赖截断显示。
- 电量监控自动刷新只在应用运行时进行；默认每 5 秒两次云端读取（充电站 33 项 + 插座 6 项），可在设置中调大间隔或关闭。
- 旧版网页客户端方案已废弃并从仓库移除；插座 DID 从当前账号设备列表动态解析。
- 首次编译根库会构建 BLE / 网络 / 加密依赖树，耗时较长；运行时不依赖 WebView2。
- 通用设备页只覆盖标准 MIoT 设备（规格站有对应条目）；自定义插件 / 非标准协议设备会显示规格读取失败，不猜测属性。AI 适配只在标准规格基础上选择控件、分组与中文标签，不会补出规格里没有的能力；spec 站不可达且无缓存时无法加载。
- 通用设备页当前只支持 v1 四类控件（toggle / segmented / stepper / readout）；MIoT action（扫地机开始清扫、窗帘校准等）、颜色选择器、字符串写入等未实现。
- AI 适配以规格与读数样本为主；仅在用户手动获取过官方插件时附带 bundle 静态摘要作为参考（不是执行官方插件，也不保证摘要覆盖全部页面语义）；输出质量取决于所配模型；生成的 profile 一律标注「未真机验证」。AI 请求失败 / 超时 / 输出非法时保留原适配档（规则基线或上一次成功的档），界面给出原因。默认不开启 AI，未开启时不发任何外部请求。
- 摄像头仅支持 go2rtc 1.11.0 能握手的型号；应用内预览是约 1 fps 的 JPEG 快照轮询，不是实时视频流；实时画面 / 声音需打开 go2rtc 自带网页播放器。未实现云台、录像回放、对讲、多路同时预览；电池套装仅 `mxiang.camera.mwc11*` 借用 `mwc10*` 室内机的路径。真实账号会话若缺少 passToken 会直接提示重新登录。
- 官方插件下载只需要真实小米登录会话，**无需填写 accessKey**；设置页的可选 key 仅作兼容排查附加字段（填写时明文存 `settings.json`）。插件缓存不会自动清理。摘要提取是正则启发式（可能混入通用中文文案），只作 AI 命名参考，不会自动写回规格或缓存 profile。
- 一键 Issue 只打开系统默认浏览器的预填新建页，需用户自行确认并提交；GitHub 未登录 / 网络不可达需自行处理。未适配的设备（规格读取失败 / 规则基线覆盖不足 / AI 生成失败）都可使用该入口。
- 通用设备写入是乐观写入 + 延时回读：设备若拒绝属性写入但云端不报错，界面会回到回读到的旧值，不会伪造成功状态。
