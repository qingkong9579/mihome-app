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

产物为 `target\debug\mihome-gpui.exe` 或 `target\release\mihome-gpui.exe`。运行时界面图片从 `assets\brand` 读取：开发时自动向上查找仓库的 `assets\brand`，发布 zip 中则把它放在 exe 同级的 `assets\brand`。不要只拷贝 exe 而漏掉素材目录。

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
| 设备 | 设备列表（可滚动）+ 详情面板（类型、位置、固件、来源、当前读数、短设备 ID），可跳转对应页面 |
| 健康 | 四格核心指标 + 7 / 30 / 90 天范围切换 + 步数 / 心率 / 睡眠 / 体重 2×2 图表与区间统计，无记录时给出空态 |
| 能源 | 充电站功率分配 + 功率图 + 插座卡 + 10 号 Ultra 充电器卡；充电器不可用时读数显示 `—` |
| 设置 | Mica 开关、自动恢复登录、记住登录会话、DPAPI 加密、电量监控自动刷新间隔；当前会话与真实文件状态；退出登录（确认）；关于与数据目录 |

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

## 验证（截至 2026-12-26）

- `cargo check --manifest-path src-gpui/Cargo.toml`：通过，本包零 warning。
- `cargo test --manifest-path src-gpui/Cargo.toml`：**27 passed**，覆盖演示快照 / 开关重算与演示恢复功率、写入门控、云端历史聚合与主图双边来源判定、插座 DID 动态解析、`session.json` 真实加密状态判断、健康 / 设备 / 云端历史解析、智慧屏选项规则与本机采样时间标签等。
- `cargo test --lib`（根库）：**11 passed**（含 `auth::tests::cancelled_qr_poll_is_a_noop` 验证已取消的扫码轮询不写会话、USB-A 空载 / 输出判定、MIoT 协议解析等）。
- `.\src-gpui\shots.ps1`：无头 driver 生成 23 张演示模式截图，`exit=0`、`errors=0`。
- 仓库只包含演示模式截图；真实账号的设备名、账号 ID、DID、健康读数截图均未提交。

> 真实设备的部分历史验证（自动恢复、设备读取、可逆写入等）在早期版本上进行过，但本轮 0.4.0 修复后没有重新用真实账号执行扫码 / 验证码 / 插座开关等端到端操作，相关路径以单元测试与编译为主。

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
| 健康页 | [screens/health.png](screens/health.png) |
| 健康页 · 步数悬停 | [screens/health-hover.png](screens/health-hover.png) |
| 健康页 · 7 天 | [screens/health-7.png](screens/health-7.png) |
| 健康页 · 90 天 | [screens/health-90.png](screens/health-90.png) |
| 能源页 | [screens/energy.png](screens/energy.png) |
| 设置页 | [screens/settings.png](screens/settings.png) |
| 紧凑总览 1000×680 | [screens/compact-overview.png](screens/compact-overview.png) |
| 紧凑总览 · 主图悬停 | [screens/compact-overview-hover.png](screens/compact-overview-hover.png) |
| 紧凑聚焦手环 | [screens/compact-focus-band.png](screens/compact-focus-band.png) |
| 紧凑设备页 | [screens/compact-devices.png](screens/compact-devices.png) |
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
