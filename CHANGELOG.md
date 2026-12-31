# 更新记录

## 0.5.1 — 2026-12-31（改为 NSIS setup 安装包）

学习 Argus / Tauri 的打包思路，把发布从「裸 exe + zip」改为「**NSIS setup 安装包 + 便携 zip**」，并把应用内自动更新重新规划为「setup 静默安装 + SHA-256 校验 + 节流检查」。

- **新增 `installer.nsi`**：MUI2 向导，per-user 安装到 `%LOCALAPPDATA%\Programs\mihome-gpui`（免 UAC），打包 exe + `assets/brand` + `assets/tools`（含 go2rtc.exe）+ LICENSE + README，写开始菜单快捷方式、卸载器与 HKCU 控制面板注册表项；支持 `/S` 静默安装。已用 NSIS 3.13 本地编译验证。
- **自动更新重新规划（`src/update.rs`）**：
  - `parse_release` 优先挑名字含 `setup` / `install` 的 `.exe`（`is_installer`），并识别同名 `.sha256` 边车（`sha256_url`）。
  - **完整性校验**：下载后若存在 `.sha256` 边车，`fetch_and_verify_sha256` 取回并比对 SHA-256，不匹配则拒绝安装。
  - **安装策略**：更新器脚本改为等本进程退出后静默运行 `setup /S`（**不再传 `/D`**，由 NSIS 依注册表 `InstallLocation` 就地覆盖，连 exe + assets 一起更新），再重启、自删。裸 exe / zip 仍走 copy / 解出 exe 的历史路径。
  - **节流**：新增 `should_auto_check`，自动检查每 12 小时最多一次（`settings.update_last_check_ms` 持久化）；手动「检查更新」不受限并刷新时间戳。
- **发布 CI**：`release.yml` 增加 `choco install nsis` + `makensis`，并生成 `mihome-gpui-setup-<版本>.exe.sha256` 边车；上传 setup 安装包 + sha256 + 便携 zip 三个资产（不再单独上传裸 exe）。
- **macOS 构建 CI（`.github/workflows/macos.yml` + `scripts/package_macos.sh`）**：学习 [YunZiA/xiaomi-interconnect](https://github.com/YunZiA/xiaomi-interconnect) 的 macOS 打包思路，可在 Actions 手动选择 `both` / `arm64` / `x86_64`；推送 `v*` 标签或手动指定 `release_tag` 时，构建成功后会把 `.zip` / `.dmg` / SHA-256 产物上传到已有 GitHub Release。CI 在 `macos-latest` 上构建 `MiHomeDevice.app`，自动下载对应架构的 go2rtc macOS tar.gz 并改名成 `Contents/Resources/assets/tools/go2rtc`；未配置 Developer ID 时使用 ad-hoc 签名。
- **macOS 跨平台适配**：`dpapi.rs` 的非 Windows 路径改为返回 None，调用方回退本机明文存储；`build.rs` 的 `tauri-winres` 移到 Windows-only build-dependency；`main.rs` 的 `windows_subsystem` 仅在 Windows release 生效；`store.rs` 使用 `~/Library/Application Support/mihome-app`；`camera.rs` / UI 资源查找兼容 macOS `.app` 的 `Contents/Resources/assets/...` 与非 `.exe` 的 `go2rtc`；浏览器 / 文件定位 / 剪贴板在 macOS 上改用 `open` 与 `pbcopy`。
- **发布收敛**：删除旧的 v0.5.0（裸 exe+zip 版），只保留 v0.5.1 作为 setup 版。
- 测试：根库 **57 passed**（新增 setup 优先级 / sha256 边车解析 / sha256 文本与节流 / copy+installer 两种更新器脚本测试）。

## 0.5.0 — 2026-12-31（下拉框浮层修复 · 应用自动更新 · 发布 CI）

### 修复

- **AI 设置页下拉框滚动 bug**：「获取可用模型」与「类型预设」两个下拉列表原来是内联在设置右列滚动容器里，滚轮翻列表时会连带整段设置一起滚动。现改为**根级浮层**（`ai_dropdown_overlay`）：用 `canvas` 抓取触发行窗口坐标，把列表作为脱离滚动容器的绝对定位浮层渲染，滚轮只翻列表本身、背景不再跟着动；点击浮层外部自动收起。两张浮层截图见 `src-gpui/screens/dropdown-open.png` / `dropdown-scrolled.png` / `dropdown-preset.png`。

### 新增

- **应用自动更新（`src/update.rs`）**：设置页新增「自动更新」卡片。进入设置页（或点「检查更新」）时查询 GitHub `repos/{repo}/releases/latest`，用点分数字版本比较是否有新版本；有新版可一键「下载并更新」：下载 exe（或 zip，zip 会解出其中的 exe）到数据目录 `update/`，校验大小与 MZ/PK 文件头后，生成脱离本进程的更新器批处理（等待当前 PID 退出 → 覆盖 exe → 重启 → 自删），随后应用退出完成替换。
  - 只访问 `api.github.com` 与 release 资产域名，**不上传任何本机数据**；不读取账号 / 会话 / Cookie / Key。
  - 可用环境变量 `MIHOME_UPDATE_REPO` 覆盖目标仓库（默认 `qingkong9579/mihome-app`），便于镜像 / 自测。
  - 自动检查可在卡片里开关（`settings.auto_update`，默认开）；关闭后仍可手动检查。
  - 单测覆盖版本比较、发布资产解析（优先 gpui exe、回退 zip）、更新器脚本内容、以及本地 mock 的 `fetch_release_at` 与「非 https 下载被拒绝」；已在真实仓库跑通「已是最新」路径。
  - **发布 CI（`.github/workflows/release.yml`）**：推送 `v*` 标签或手动触发即在 `windows-latest` 上 `cargo build --release`，用 `gh release create --generate-notes` 发布，并上传两个资产：裸 `mihome-gpui.exe`（自动更新就地替换，命名得分最高）与 `mihome-gpui-win-x86_64.zip`（全新安装完整包，含 exe + `assets/brand` + `assets/tools` + LICENSE + README）。资产命名与 `src/update.rs` 的解析规则对齐，详见 README「发布（Release / 自动更新）」。
  - **CI 自动补 go2rtc.exe**：因 `.gitignore` 排除 `*.exe`，`assets/tools/go2rtc.exe` 不在仓库；工作流在构建前按 `go2rtc-VERSION.txt` 记录的版本从 `AlexxIT/go2rtc` 下载 `go2rtc_win64.zip`、解出 `go2rtc_windows_amd64.exe` 改名成 `go2rtc.exe` 一并打进 zip，让全新安装包的摄像头预览开箱即用（放在 build 之前，拉取失败秒级报错不浪费构建）。

## 0.5.0 — 2026-12-30（通用设备页 · AI 动态适配 · 官方插件摘要 · 摄像头 · 官方设备图片 · 诊断包）

在 v0.4.0 基础上新增「其他设备」的通用控制页：确定性规则基线 + 可选的 AI 声明式适配档，不生成代码、不绕过协议。

### 新增

- **通用设备页（`Role::Other`）**：设备页选中空调 / 灯 / 风扇 / 温湿度计等非预置设备时，右侧切换为通用控制面板：适配档来源徽标（规则基线 / AI 适配 · 未真机验证）、分区控件（toggle / segmented / stepper / readout）、查看适配 JSON、重新读取、AI 生成 / 重新生成；离线、数据缺失、生成中、写入中控件置灰，缺失读数显示 `—` 不补 0。
- **确定性规则基线**：`profile::rule_profile` 按 MIoT 规格的属性 key / format / range / values / access 生成基线适配档，不依赖 AI 或额外网络即可使用；最多 4 个分区、每区 8 个控件、总计 14 个。
- **AI 自适应（可选，默认关闭）**：设置页新增 AI 面板（开关 / OpenAI 兼容接口地址 / 模型名 / API Key / 清除 Key）；支持 DeepSeek、OpenAI 或本地 Ollama 等 `/chat/completions` 端点。AI 仅输出声明式 profile JSON，经 `profile::validate_profile` 严格校验后才能生效：未知属性丢弃、不可写属性降级 readout、枚举值必须在规格 value-list 内、数值区间收紧到规格范围、去重与限额；解析 / 校验失败带错误反馈重试 1 次，仍失败保留旧档并显示原因。
- **适配档缓存**：`profiles/<model>-<firmware>.json`，按 `model + firmware + spec_hash` 复用；AI 生成成功覆盖规则档，可随时重新生成。
- **通用写入链路**：`Cmd::GenericSetProp` 二次确认属性属于当前档可写控件，并用 `profile::accepts_value` 校验值类型 / 枚举 / 区间 / 步长，随后走 `auth::do_set_prop`，等待 1.2 s 后 `do_prop_get` 回读，以设备回读为准。
- **API Key 安全**：Key 单独用 Windows DPAPI 加密存 `ai_key.bin`，不写进 `settings.json`、不进 prompt / 日志；输入框保存后清空。发往 AI 的内容只含裁剪后的规格（最多 160 个属性）、设备名、固件与当前适配档属性的读数样本，不含 DID、账号、Cookie、serviceToken。
- **MIoT 规格增强**：`spec::normalize` 提取 `value-list` 为 `values`（value + label），并计算 `hash`（urn + model + services 的 SHA-256 前 16 位）；0.4.x 缺少 `values` 的旧缓存会尝试联网刷新，网络失败再退回旧缓存。
- **演示模式**：演示快照新增第 5 台设备「客厅空调」（`xiaomi.aircondition.mt6`），通用页由内置演示规格生成并明确标注「演示适配档 / 演示数据」，点击控件只更新本机演示读数；总览仍只展示 4 个栏位并提示「另有 1 台设备」。
- **文档与截图**：`shots.ps1` 新增第二轮独立演示数据（`target/demo-data-ai`，预置 `ai_enabled=true`）生成 `devices-generic.png`、`settings-ai.png`、`compact-devices-generic.png`；原有 23 张演示截图随 5 台设备快照重新生成。

### 追加：官方插件摘要、产品图、摄像头与未适配 Issue

- **通用设备规则基线扩展**：补充窗帘（`motor-control` / `current-position` / `target-position`）、风扇（`fan-level` / `speed-level` 无级调速）、灯（亮度 / 色温按规格量程）与多路开关等常见 MIoT 属性；同名属性按规格描述或服务名自动消歧（如室内温度 / 目标温度），新增 `illuminance / voc / soil-*` 等读数标签。演示快照新增第 6 台设备「客厅摄像头」，AI 适配仍只作用于 `Role::Other`。
- **官方 RN 插件动态获取（`mihome-app::plugin`）**：**无需 accessKey**：对照米家 Android 官方 APK 与 RN SDK 确认请求体只含 `is_car_mihome / latest_req / backup_req`；设置页仅保留可选「插件 key」/ 环境变量 `MIHOME_PLUGIN_ACCESS_KEY` 作为排查附加字段；通用面板「获取官方插件」经 `auth::api_call` 调 `/v2/plugin/fetch_plugin`（`api_version=10120`，Android）解析 `latest_info[0]`，下载官方 zip 校验 `size` 与 MD5，缓存到 `plugins/<model>/v<version>/`；自行解析 ZIP 中央目录（store / deflate）解出 `android/project.json` 与 `android/main.bundle`，正则提取页面组件名、`siid.piid` 引用与中文文案样本写入 `digest.json`。只静态读取，不执行插件代码。
- **插件摘要作为 AI 参考**：`ai::generate_profile` 新增可选 `plugin_hints` 参数，把 `official_plugin_hints` 放入用户 payload；system prompt 明确其不可信、只能辅助命名 / 分组，读写与属性合法性仍由 MIoT 规格和 `validate_profile` 决定。重新生成 AI 适配档时自动附带已缓存摘要，未获取插件时行为与之前一致。
- **米家官方设备图片（`src/artwork.rs`，替代原来的单一 `pd_id` CDN 路径）**：`auth::do_devices` 从设备列表原始条目提取 `devPicInfo.logo` / `icon` / `icon_real` / `deviceIcon` / `iconUrl` 与 `subclass_id`（写入 `DeviceRecord.icon_url / subclass_id`）；加载设备列表后为每个 `Role::Other` 设备后台解析并推送 `BackendEvent::DeviceImage`。回退顺序：设备列表封面 → `/v2/device/switch_subclass`（内置换图标目录）→ `/v2/productconfig/single_pull` 的 `icon_real` → `pd_id` 公开 CDN。图片校验 http(s) / 魔数 / 8 MB 上限，缓存到 `cache/artwork/`；界面同时更新设备列表行缩略图与详情头部，取不到才回退 MI 图标。演示预览 bundle 支持 `image_path`，AI 适配预览截图已用小米公开产品库 / CDN 的官方设备图重新生成（列表行与头部均显示真实设备图）。
- **未适配设备一键提 Issue + 本地诊断包（`src/diagnostics.rs` + 丰富模板）**：点击后先在 `issue-reports/<model>-<timestamp>/` 导出 `issue-diagnostics.zip`（STORE ZIP，真实 CRC32）及散文件，再预填 GitHub Issue，并把 zip 完整路径复制到剪贴板（粘贴到资源管理器地址栏即可定位）。诊断包按可用情况包含 `issue.md`（完整正文 + 完整 profile JSON）、`profile.json`、公开规格缓存 `spec.json`、已下载官方插件的 `plugin/plugin.zip` / `project.json` / `main.bundle` / `digest.json`。预填正文扩充为设备信息（含在线状态）、规格统计（URN / 服务 / 属性 / 可读可写 / spec_hash）、适配档（标题 / 分区 / 控件数 / 逐控件清单 / 枚举区间 / JSON）、官方插件元数据与提取样本、附件清单；URL 超 7600 字符自动降级（先省略内嵌 JSON，再转精简摘要），完整内容保留在附件。GitHub 不支持 URL 自动附件，需用户把 `issue-diagnostics.zip` 拖入附件区并自行提交；不会自动上传或提交。测试用 `MIHOME_ISSUE_DRY_RUN=1` 可跳过浏览器 / 资源管理器 / 剪贴板，仅导出诊断包并把 URL 写入 `issue-url.txt`。自动打开方式学自 Argus：`launch_browser_url` 先 `AllowSetForegroundWindow(ASFW_ANY)` 再 `ShellExecuteW`（让已运行的浏览器 / 资源管理器真正置前，否则只是后台标签）；`reveal_in_explorer` 优先 shell API `SHOpenFolderAndSelectItems`（不新建 explorer.exe），回退 `ShellExecuteW(文件夹)`，再兜底剪贴板；移除会弹错误框的 `explorer.exe /select` spawn，并修掉源码里一处被误替换成占位符的字符串。 另加 `open_url_direct_browser`（注册表读默认浏览器命令直接启动，ShellExecute 失败时兜底）；**根因定位（用户真实会话 launch-debug.txt 实证）**：`browser_opened=true` 但浏览器无反应——预填 URL 长达 ~5000 字符，Firefox/Zen 对超长 URL 静默拒绝（Argus 开的是短 URL 所以正常）。改为预填 **精简正文**（实测 1404 字符），完整正文写进 issue.md 并复制到剪贴板；`reveal_in_explorer` 只用 shell API（SHOpenFolderAndSelectItems → ShellExecuteExW 打开文件夹），彻底不再 spawn explorer.exe——实测该机会话里 explorer.exe 子进程恒以 0xc0000142 弹错误框（截图复现）；真正根因（cua 实测 zen 出现「New issue」窗口但停在后台）：ShellExecute 交给已运行的浏览器走 DDE，DDE 的「带到前台」需要调用线程持续抽取消息才完成；后台线程无消息循环 → 地址开成后台标签、窗口不置前，用户看着像没打开（Argus 的命令线程有消息泵所以正常）。修复：shell_execute_open 在 ShellExecuteExW 成功后于同一 STA 线程 pump_messages 约 1.2 秒（PeekMessage/Translate/Dispatch）让 DDE 完成、浏览器真正置前；ShellExecuteExW 恢复为主路径，删除 open_url_direct_browser：它会 spawn 第二个 zen.exe 进程，浏览器已在运行时触发 "Zen is already running, but is not responding" 模态框（用户截图复现）。launch_browser_url 现在只用 ShellExecuteExW（把 URL 交给已运行浏览器经 DDE 开标签，不新建进程）+ focus_default_browser_window 置前。**最终定位**：反复出现的 "Zen is already running, but is not responding" 并非本程序 bug——实测连 Windows 自带的 Start-Process 打开 URL 也会弹此框,根因是此前多次测试 spawn 出多个卡住的 zen.exe 实例争抢 profile 锁。结束全部 zen.exe 恢复单实例后,再次打开 URL 干净无框,本程序端到端点击「提 Issue」也正常打开浏览器、零 panic。结论:代码正确,前提是 zen 处于干净单实例状态。补充防级联守卫 `browser_busy_dialog_present`：发起打开前先 EnumWindows 检测是否已有 "Close Zen / already running / 无响应" 模态,若有则不再叠加新的打开(返回 false,交给卡片+剪贴板),避免程序反过来加剧 zen 的多实例级联死锁。**真正的代码级根因（已修）**：shell_execute_open 之前带 SEE_MASK_NOASYNC(0x100)，它会让 ShellExecuteExW 同步阻塞、等待「已运行浏览器」的 DDE 应答；而 zen 常常不回，于是调用挂死、链接永远打不开（用独立 ox.exe 复现：加 NOASYNC 则卡住，去掉则秒回）。现改为只留 SEE_MASK_FLAG_NO_UI(0x400) 的异步调用（与 Windows「打开」/Start-Process 一致，实测能开第二个标签），并在置前前 sleep 900ms 等 DDE 完成。**修复"点了没反应"（用 Argus/cua 独立验证定位）**：run_issue_export 原先在返回卡片前先调 launch_browser_url，而 ShellExecuteExW 在浏览器卡死时会长时间阻塞,导致剪贴板与卡片都被拖住、界面无反应。现改为：run_issue_export 只做「导出诊断包 + 复制完整正文到剪贴板 + 返回」,open_unadapted_issue 的后台线程**先发 IssueExportDone 让卡片立即出现**,再在同一后台线程尽力打开浏览器/资源管理器(阻塞也不影响 UI 与卡片),完成后二次更新卡片文案。诊断日志随之移到打开之后。另加 `focus_default_browser_window`：打开后按进程名（注册表 UserChoice 默认浏览器 exe）枚举顶层窗口，对浏览器窗口 `ShowWindow(SW_RESTORE)+BringWindowToTop+SetForegroundWindow` 主动置前——因为已运行浏览器常只开后台标签、不置前，光靠 AllowSetForegroundWindow/消息泵不足以把它拉到最前。`desktop_probe` 已确认进程在 WinSta0、能访问交互桌面（46 个可见顶层窗口），排除沙箱/窗口站因素。 **修复兜底卡片按钮崩溃（c0000409）**：卡片上的「打开浏览器 / 打开文件夹 / 复制链接 / 复制路径」按钮原先在 UI 主线程直接调用 `launch_browser_url`/`reveal_in_explorer`/`copy_text_to_clipboard`（ShellExecute / explorer.exe），与最初同一类主线程 OS 调用崩溃；现改为发送 `Cmd::IssueOpenUrl / IssueReveal / IssueCopy`，由 worker 再各起后台线程执行，UI 主线程零 OS 调用。go2rtc「在浏览器打开」同样改为 `Cmd::OpenUrlInBrowser` 后台执行。驱动连点 4 个卡片按钮零 panic 验证通过。`Cmd::IssueExportDone` 改为结构化 `IssueOutcome` → 新增 `BackendEvent::IssueReady` → 通用页底部渲染兜底卡片（打开浏览器 / 复制链接 / 打开文件夹 / 复制路径 四按钮 + 完整 URL），自动打开被环境拦截时用户仍可一键复制 / 重试。注：agent 沙箱本身禁止启动 explorer / 置前（实测 CreateProcessW bInheritHandles=FALSE 仍 0xc0000142、SHOpenFolderAndSelectItems 返回拒绝访问），故须由用户自行双击 exe 才能验证自动打开，与 Argus 同理。
- **小米摄像头（`mihome-app::camera` + `assets/tools/go2rtc.exe` v1.11.0）**：按 model 识别摄像头 / 猫眼 / 家庭屏 / 电池摄像机（`mxiang.camera.mwc11*` 借用 `mwc10*` 室内机的地址并带 `subdid`）；校验局域网私网地址，生成仅监听 `127.0.0.1` 随机端口的 go2rtc 配置（`xiaomi://<uid>:cn@<ip>?did=…&model=…&audio=0`）。`Cmd::CameraStart` 从内存会话取 `passToken` 写运行期临时 yaml 并起子进程（无窗口），`/api/streams` 就绪后启动 `mihome-camera-frames` 轮询约每秒一帧 JPEG 快照写 a / b 交替文件并通过 `CameraFrame` 推送；`CameraWarn` 在连续失败时提示等待摄像机。停止预览、切换设备 / 页面、退出登录或 `CameraRuntime` Drop 都会结束进程并删除含令牌的 yaml / pid；`go2rtc.yaml` 永不进日志或事件。摄像头面板提供占位 / 连接中 / 快照 / 错误 / 演示画布、停止预览、「在浏览器打开实时画面」（仅回环地址）。
- **内置第三方组件**：新增 `assets/tools/go2rtc.exe`（v1.11.0 windows/amd64，原版未修改）、`go2rtc-LICENSE.txt`（MIT）、`go2rtc-VERSION.txt`；摄像头上游协议知识参考 Feiyudevs/MiHomeHub（GPL-3.0-only）但未复制其代码。新增品牌图标 `assets/brand/camera.png`。
- **新增依赖**：根库 `flate2`（ZIP deflate 解压）、`regex`（bundle 摘要提取）；`src-gpui` 直接声明 `reqwest`（摄像头 / 插件 HTTP 轮询，已在原锁内）。

### 追加：AI 类型预设（只填类型）+ 独立「获取可用模型」按钮（含 Magpie）

- 设置页「AI 自适应」新增「类型」行：右侧「预设 ▾」只列服务商类型（Magpie / DeepSeek / OpenAI / Ollama / 通义千问 / 智谱 GLM / Kimi / 硅基流动 / OpenRouter / Gemini），内嵌搜索框输入文字实时筛选（空格分隔多关键词 AND），回车应用首个匹配项；选择后**只填接口地址（及 Magpie 固定 Key `magpie`，仍走 DPAPI）并保存，不填写 / 不覆盖模型**。
- 模型行右侧新增独立的「获取可用模型」按钮：后台线程 `Cmd::FetchAvailableModels` 请求当前接口地址的 OpenAI 兼容 `GET {base_url}/models`（输入 Key 为空时回退已保存的 DPAPI Key；http/https 校验、2.5 s 连接超时 / 8 s 总超时 / 8 MB 上限），`BackendEvent::AvailableModels` 返回结果后在模型行下方展开可输入文字筛选的模型列表；点击或回车选中模型后只更新模型并保存。Magpie / Ollama / DeepSeek 等 OpenAI 兼容 `GET /models` 的服务通用；错误在列表内显示（本地未启动 / HTTP 状态码 / 非 JSON 等）。
- 移除之前内置的固定模型清单：预设不再包含任何模型名；Magpie 的 `auto/deepseek-v4.1-flash` 等 255 个模型只在点击「获取可用模型」后从本机网关动态读取，列表可输入 `deepseek` / `qwen 7b` 等筛选，最多显示前 60 个（紧凑 24 个）并提示剩余匹配数。
- 右列在 AI 面板展开时支持滚轮滚动，紧凑布局可访问下方 API Key / 插件 key / 会话；`shots.ps1` 第二轮新增 `settings-ai-presets.png`（类型预设筛选 magpie）与 `settings-ai-models.png`（获取 Magpie 可用模型并筛选 deepseek）。单测覆盖服务商仅类型且不含模型名、可用模型 URL 构造 / 解析去重 / 坏输入拒绝。

### 协议层新模块

- `src/profile.rs`：适配档类型、规则基线、校验清洗、写入值约束、能力摘要与缓存。
- `src/ai.rs`：OpenAI 兼容客户端、prompt、JSON 提取、重试、DPAPI 存取 Key。
- `src/spec.rs`：`values` / `hash` 与旧缓存迁移。
- `src/settings.rs`：`ai_enabled / ai_base_url / ai_model`（带默认值，旧 settings.json 自动兼容）。

### 验证

- `cargo test --lib --offline`：**48 passed**（含规格规范化、规则基线、校验清洗、写入约束、AI prompt / loopback mock、官方设备图片解析与诊断 ZIP 导出测试）。
- `cargo test --manifest-path src-gpui/Cargo.toml --offline`：**38 passed**（含 AI 预设 / 可用模型 / 单位符号 / 官方图片字段 / Issue 丰富模板测试）。
- **修复点「未适配？提 Issue」卡住后崩溃**：`open_unadapted_issue` 原先在主线程事件派发（App 可变借用）里同步做文件 IO、打包 zip、`ShellExecuteW` 开浏览器、`clip.exe` 写剪贴板、`explorer.exe` 打开资源管理器；这些阻塞 / 泵消息的调用会冻结界面并让后台轮询的 `this.update` 撞同一借用崩溃。现改为「主线程克隆数据 + 起 `mihome-issue-export` 后台线程跑全部重活与 OS 调用」，完成后经新增 `Cmd::IssueExportDone` → `BackendEvent::Notice` 回发轻提示；连点 3 次提 Issue 零 panic、UI 不冻结。
- **修复启动后鼠标划过总览图表偶发崩溃**：`chart_bind` 悬停回调原本在 `on_mouse_move` 事件派发（已持有 App 可变借用）里同步 `entity.update + cx.notify`，会泵动执行器让后台轮询任务的 `this.update` 撞上同一借用 → `RefCell already borrowed`（gpui-0.3.0 `ApplicationHandle::update` 明确禁止重入）。现改用 `App::defer` 把悬停写入推迟到安全点执行；驱动压测 200 次跨图表 mouse-move 零 panic。
- `pwsh -File src-gpui/shots.ps1`：第一轮 23 张 + 第二轮 5 张（含 `settings-ai-presets.png` / `settings-ai-models.png`）+ 第三轮摄像头演示 2 张 = 30 张，三轮 `exit=0`、`errors=0`。
- 真实 AI 适配档界面预览：新增开发用 `MIHOME_DEMO_PREVIEW` 注入真实 AI profile（演示读数仍为合成并明确标注「演示适配档 / 演示数据」）；新增 `friendly_unit` 把 MIoT 英文单位码显示为 `°C / % / h / μg/m³`。生成并截取 `ai-adapted-purifier.png`、`ai-adapted-purifier-2.png`、`ai-adapted-purifier-compact.png`、`ai-adapted-water.png`、`ai-adapted-sensor.png` 5 张真实适配档预览图。
- 无头 driver 实测：演示通用页开关 / 模式 / 步进 / JSON 查看；设置页编辑 AI 接口、模型、API Key 并验证 `settings.json` 与 `ai_key.bin` 落盘；1440×900 与 1000×680 布局。
- **真实 AI 适配实测**：新增 `examples/ai_adapt_probe.rs`，通过 Magpie 网关 `http://127.0.0.1:3425/v1` 的 `wukefenggao/deepseek-v4.1-flash` 对 3 个未预置公开 MIoT 规格（`zhimi.airpurifier.mb3` 57 属性、`yunmi.waterpuri.lx9` 13 属性、`miaomiaoce.sensor_ht.t6` 8 属性）调用与后台一致的 `ai::generate_profile` + `validate_profile`：3/3 成功、`attempts=1`、`source=ai`、无校验丢弃项，分别生成 12 / 9 / 3 个控件（4 / 2 / 2 个分区），耗时约 5.4 / 3.0 / 2.2 s。仅生成并校验适配档，未连接真实设备或写入设备。

### 已知边界

- 摄像头 / 官方插件没有用真实账号、真实摄像机或真实插件接口做联网端到端实测：摄像头验证了 `go2rtc.exe -version`、本机 `/api/streams` 与 `/stream.html` 启动、配置模板与 loopback 快照轮询单测；官方插件验证了历史 ap01 v69 zip 的真实解包与摘要提取、元数据解析与单测，请求体与官方 APK / RN SDK / 公开实现交叉验证（无需 accessKey），但联网查询仍未实测。
- 摄像头仅约 1 fps 快照预览 + 浏览器 go2rtc 播放器；仅标准 go2rtc 支持型号，不含云台 / 录像 / 对讲；`go2rtc` 配置和快照留在数据目录 `camera/`，停止时只删 yaml / pid，日志与帧保留（无账号凭据）。
- 可选插件 key 若填写会明文存 `settings.json`（官方接口不需要它，默认不发送）；摘要是正则启发式，可能包含通用文案，不是完整官方页面语义；设备产品图依赖外网公开 CDN，离线时回退图标。
- 一键 Issue 不会自动创建或上传附件，只打开预填链接与调出本地诊断包文件夹；GitHub 不支持通过 URL 预填附件，需要用户手动把 `issue-diagnostics.zip` 拖入 Issue 附件区并提交。诊断包包含已下载的官方插件文件（可能数 MB，原样缓存未修改）与 profile JSON，上传前请自行确认。

- 未用真实小米账号、真实「其他设备」或真实 AI 服务做端到端走查；真实设备上的属性读写与模型输出质量需自行验证。
- 仅支持标准 MIoT 规格且只覆盖四类控件；MIoT action、颜色 / 字符串写入未实现。
- AI 适配档一律标「未真机验证」；AI 不可用时保留规则基线 / 上一次成功的档。
- v0.4.1 计划的插座缺失属性显示 `—`、多插座 / `plug_did_of` 修复未包含在本轮改动内（通用页的缺失读数原则已实现）。

## v0.4.0 — 2026-12-26

首个公开发布版本：Windows x64 原生 GPUI 客户端（mihome-gpui）。

### 包含

- **GPUI 原生界面**：总览 / 设备 / 健康 / 能源 / 设置五页，1000×680 紧凑布局，Mica 云母背景与立即生效开关，图表悬停读数。
- **登录与会话**：扫码登录、账号密码 + 短信 / 邮箱验证码（支持重发与回车提交）、启动自动恢复；退出登录二次确认。
- **设备能力**：充电站四口状态与场景读写、智慧屏设置（官方插件 `com.cuktech.ap01` v69 选项：熄屏、屏保、轮播、主题、亮度、蜂鸣器）、计量插座读写、手环健康汇总与 7/30/90 天图表、10 号 Ultra BLE / 本机桥读取。
- **电量监控自动刷新**：真实会话默认 5 秒，可选 关 / 3 / 5 / 10 / 30 秒；只重读充电站与插座，顶栏徽标可点击立即刷新。
- **功率曲线**：充电站与插座双边云端历史可用时显示近 30 分钟云端曲线（每分钟一格），否则整图回退本机采样并明确标注；插座卡片 / 聚焦图可独立使用插座云端历史。
- **会话策略**：记住登录会话 / DPAPI 加密在真实会话下立即应用到当前 `session.json`；设置页与总览显示真实落盘状态；关闭自动恢复不再删除已保存会话。

### 修复与改进

- 移除假搜索框、不生效的网格 / 列表 / 筛选图标、设备栏 `+`、状态摘要「全部 ›」等占位控件；置顶按钮接入 `SetWindowPos` 真实生效。
- 充电站端口 / 场景与插座写入增加离线、缺数据、写入进行中门控；智慧屏写入期间点击给出明确提示。
- 演示模式关闭端口 / 插座后可恢复原功率，曲线随演示状态同步变化。
- 扫码轮询支持真正取消：切到密码页或重新获取二维码后，在途旧轮询返回 `done` 也不会写入会话。
- 插座 DID 从当前账号设备列表解析，移除硬编码 DID 与硬编码账号。
- 在线数按真实设备列表统计，BLE 状态单独读取；充电器不可用显示 `—`；健康卡更新时间改用健康数据自身时间戳；在线点阵覆盖最多 9 台；设备列表可滚动。
- 发布包从 exe 所在目录及父目录解析 `assets/brand`，不再依赖构建机绝对路径。
- 移除废弃的旧版网页客户端及其 WebView 框架依赖，协议层成为纯 Rust 库，由 GPUI 客户端独占使用。

### 验证

- `cargo test --manifest-path src-gpui/Cargo.toml`：27 passed
- `cargo test --lib`：11 passed
- 无头 driver 演示截图：23 张，`errors=0`
- 发布 zip 解压到独立目录、临时移走仓库 `assets` 后，演示总览仍能加载品牌与产品图。
- 详见 [GPUI 说明与验证记录](src-gpui/README.md)。

## 更早

- 0.1.0–0.3.x：内部迭代（未发布）。完成协议层与 GPUI「原生仪器台」界面、真实数据接入、演示视图与数据口径修复。
