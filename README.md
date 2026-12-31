# 米家设备 · 原生仪器台（mihome-gpui）

一个用 **Rust + GPUI Kit** 写的 Windows 原生米家设备桌面客户端：登录小米账号，在本机查看并控制充电站、计量插座、手环健康与 10 号 Ultra 充电器。全部请求由本机直连 `account.xiaomi.com` / `api.io.mi.com`，不经过任何第三方服务器。

> 本项目与小米 / 米家官方无关，仅使用账号自身权限访问自己的数据。仓库不包含任何真实账号会话、设备 DID 或真实健康数据截图。

![GPUI 总览（演示数据）](src-gpui/screens/overview.png)

> 截图使用内置演示数据，界面明确标注「演示模式」。真实账号的设备名、账号 ID、DID 与健康读数不会出现在仓库或 Release 中。

## 下载

前往 [Releases](https://github.com/qingkong9579/mihome-app/releases/latest) 下载 **v0.4.0 Windows x64** 预编译包：

| 资产 | 说明 |
| --- | --- |
| `mihome-gpui-0.4.0-win64.zip` | 原生 GPUI 版。解压后运行 `mihome-gpui.exe`；请保持 `assets` 目录与 exe 同级（界面图片从该目录读取）。 |
| `SHA256SUMS.txt` | 压缩包的 SHA-256 校验值。 |

系统要求：Windows 10/11 x64。不依赖 WebView2。若系统开启 125% 等缩放，窗口与位图素材会按 DPI 自动缩放。

## 功能

- **登录**：扫码登录（真实小米账号端点二维码 + 可取消的长轮询）、账号密码 + 短信 / 邮箱验证码（支持重发、回车提交）；关闭自动恢复登录不会删除已保存会话；退出登录带二次确认。
- **总览**：五格概况带（站 + 插座功率 / 设备在线 / 充电站 / 手环今日 / 插座）+ 可点击设备栏（充电站 / 插座 / 手环 / 充电器）+ 功率分配 + 功率曲线 + 手环 / 插座 / 状态摘要栏；点击设备栏切换到对应设备聚焦视图。
- **设备页**：真实设备列表（可滚动）+ 详情面板（类型、位置、固件、数据来源、当前读数），可跳转能源 / 健康 / 设备页。
- **通用设备页与 AI 动态适配**：不属于充电站 / 插座 / 手环 / 充电器的「其他设备」（如空调、灯、风扇、温湿度计）选中后在设备页右侧进入通用面板：按标准 MIoT 规格（`spec_for`：服务 / 属性 / 枚举 / 区间 / 读写权限）自动生成**规则基线**适配档，不联网也能用；在设置页开启「AI 自适应」并配置 OpenAI 兼容接口（DeepSeek / OpenAI / 本地 Ollama）后，可让 AI 只输出**声明式 profile JSON**，经允许列表校验（只允许规格内真实存在的属性、枚举值与区间；不可写属性自动降级为只读；未知属性丢弃并记录）后渲染为 开关 / 档位 / 步进 / 读数 四类控件。写入仍走 `auth::do_set_prop`，提交前按适配档校验取值，写入后等待设备回读；缺失读数显示 `—`。适配档按 `model + firmware + spec_hash` 缓存到 `profiles/`，可展开查看 JSON。设置页「预设 ▾」只用于按文字筛选并选择服务商类型（如 `magpie` / `ollama` / `deepseek`），只填接口地址与固定 Key；可用模型由单独的「获取可用模型」按钮拉取（`GET {接口地址}/models`），返回列表支持空格分隔多关键词筛选（如 `qwen 7b` / `magpie deepseek`），回车或点击选中模型后保存。AI 适配档在界面明确标注「未真机验证」。
- **官方插件摘要（AI 适配参考）**：通用设备面板可点「获取官方插件」：经米家签名通道 `/v2/plugin/fetch_plugin` 查询该型号的官方 RN 插件包，下载后校验大小与 MD5，解包 `android/project.json` 与 `android/main.bundle`，静态提取页面 / 组件名、bundle 中出现的 `siid.piid` 属性引用与官方中文文案，缓存到 `plugins/<model>/v<version>/`。重新生成 AI 适配档时，这些线索作为**不可信参考摘要**随请求发送，仅用于命名 / 分组；最终控件与读写权限仍以 MIoT 规格校验为准。不执行官方插件代码。**不需要 accessKey**：该接口只依赖已登录小米账号的签名会话（与官方 App / RN SDK 请求一致）；设置页的可选「插件 key」仅作为排查用附加字段保留。
- **米家官方设备图片（新增 `src/artwork.rs`）**：未适配的「其他设备」不再一律显示 MI 图标。加载真实设备列表后，后台为每个 `Role::Other` 设备解析官方图片并按序回退：① 设备列表原始条目自带的封面 `devPicInfo.logo`（用户上传的封面）→ `icon` / `icon_real` / `deviceIcon` / `iconUrl`；② `subclass_id` → 米家内置「更换图标」目录 `/v2/device/switch_subclass` 的 `proxy_category_icon`；③ 型号 → 米家产品配置 `/v2/productconfig/single_pull` 的 `icon_real`（开发者 / 官方拟物图）；④ `pd_id` → 公开产品图 CDN 兜底。②③ 与 miotspec 共用已签名会话（无需 accessKey）。图片下载校验 http/https、文件头魔数与大小后缓存到 `cache/artwork/`（模型 / 替换图标 / 直接封面分别缓存）；解析结果通过 `BackendEvent::DeviceImage` 同时更新「设备列表行」与通用 / 摄像头面板头部，全部失败才回退 MI 图标或相机图标。
- **未适配设备一键提 Issue + 诊断包附件**：通用设备面板底部「未适配？提 Issue」会先在 `<数据目录>/issue-reports/<model>-<时间戳>/` 导出 `issue-diagnostics.zip`（同目录保留散文件），再打开默认浏览器预填 GitHub 新建 Issue，并把 `issue-diagnostics.zip` 的完整路径复制到剪贴板（粘贴到资源管理器地址栏即可打开）。正文包含：型号 / 固件 / 归类 / 在线状态 / 应用版本；MIoT 规格状态、URN、服务数、属性数、可读 / 可写数、spec_hash；适配档来源 / 标题 / 分区数 / 控件数 / 校验提示 / 最近错误，以及逐控件清单（`prop`、widget、中文标签、主控件、单位、区间 / 步进、枚举选项）和紧凑适配档 JSON（URL 超 7.6 KB 时自动省略内嵌 JSON 或改精简版，完整内容始终在附件里）；官方插件版本、plugin_id / package_id / sdk_version / package / project_version、zip 大小 / MD5 / bundle 大小、页面组件名、属性引用、中文文案样本。**诊断包 `issue-diagnostics.zip` 内含**：`issue.md`（完整正文 + 完整美化 profile JSON）、`profile.json`（AI / 规则适配档完整 JSON）、`spec.json`（公开缓存规格）、`plugin/plugin.zip`（已下载的官方插件原包）、`plugin/project.json`、`plugin/main.bundle`、`plugin/digest.json`（有下载插件时）。GitHub 不能通过 URL 自动带附件，需要用户把 zip 拖入新 Issue 附件区再提交；不会自动提交。浏览器 / 资源管理器用 `AllowSetForegroundWindow` + `ShellExecuteW` / `SHOpenFolderAndSelectItems`（学自 Argus）唤起并置前，不再直接 spawn explorer.exe（受限会话里它会 0xc0000142 弹错误框）。正文与附件都不含设备名、DID / MAC、局域网 IP、账号、Cookie、令牌、AI Key / 接口地址或真实读数。
- **应用自动更新（`src/update.rs`）**：设置页「自动更新」卡片。进入设置页（或点「检查更新」）时查询 GitHub `repos/{repo}/releases/latest`，按点分数字版本比较是否有新版本；有新版可点「下载并更新」：下载 exe（或 zip，zip 会解出其中的 exe）到数据目录 `update/`，校验大小与 MZ/PK 文件头后，生成脱离本进程的更新器批处理（等待当前进程退出 → 覆盖 exe → 重启 → 自删），应用随后退出完成替换。只访问 `api.github.com` 与 release 资产域名，**不上传任何本机数据**，也不读取账号 / 会话 / Cookie / Key。可用环境变量 `MIHOME_UPDATE_REPO` 覆盖目标仓库（默认 `qingkong9579/mihome-app`）；自动检查可在卡片开关（`settings.auto_update`，默认开）。
- **AI 设置页下拉框浮层（修复）**：「类型预设」与「获取可用模型」两个下拉列表改为脱离滚动容器的**根级浮层**（`ai_dropdown_overlay` + `anchor_canvas` 用 `canvas` 抓触发行窗口坐标，绝对定位渲染），滚轮只翻列表本身、不再带动整段设置一起滚动；点击浮层外部自动收起。
- **小米摄像头**：`chuangmi.camera.*` / `*.camera.*` / `*.ipc*` / `xiaomi.wifispeaker.x*` 家庭屏等摄像头类设备在设备页选中后进入摄像头面板：展示类型（摄像头 / 猫眼 / 家庭屏 / 电池摄像机）、在线状态与局域网地址是否可用；点「开始预览」后由内置 `assets/tools/go2rtc.exe`（v1.11.0，MIT）在 `127.0.0.1` 随机端口经小米 P2P 握手取流，应用内约每秒 1 帧快照预览，「在浏览器打开实时画面」打开 go2rtc 自带播放器。电池套装 `mxiang.camera.mwc11*` 会借用室内机的局域网地址并带 `subdid`。停止预览 / 切换到别的设备或页面 / 退出登录会结束子进程并删除含 passToken 的临时配置。仅支持 go2rtc 1.11.0 能握手的型号，未接入云台 / 录像 / 对讲。
- **健康页**：今日步数 / 最近心率 / 睡眠 / 体重四格指标，7 / 30 / 90 天范围切换，步数 / 心率 / 睡眠 / 体重 2×2 图表与区间统计；无记录时显示具体空态。
- **能源页**：充电站功率分配 + 功率曲线 + 插座卡 + 10 号 Ultra 充电器卡。充电器未连接或不可用时读数显示 `—`，不伪造 0 W。
- **充电站**：四口开关 / 在输出状态 / 功率 / 电压电流 / 协议、充电场景（AI / 单口 / 均衡 / 自定义）。充电站离线、数据未加载或上一次写入仍在回读时对应控件禁用并置灰。
- **插座**：功率 / 电压 / 电流 / 累计电量 / 开关。兼容 `2.1` 与 `7.1` 的固件差异，有负载时按通电处理；开关状态以设备回读为准。插座 DID 从当前账号设备列表解析，不硬编码。
- **电量监控自动刷新**：真实会话默认每 5 秒只重读充电站与插座，可在设置页选择 关 / 3 / 5 / 10 / 30 秒；顶栏徽标可点击立即刷新，状态圆点区分正常 / 请求中 / 失败。
- **功率曲线**：充电站与插座两边都有云端近 30 分钟历史（每分钟一格）时才显示「云端历史」；否则整张主图回退本机采样并明确标注为「本机采样」，时间标签使用采样序号。支持悬停游标与读数浮层。
- **智慧屏设置**：充电站卡底部「调整 ›」打开，可改熄屏时间、屏幕保护开关 / 时间 / 样式、轮播间隔与画面（至少 2 个）、功率界面主题、10 档亮度、蜂鸣器。写入后等待并回读，以设备回读值为准；写入期间提示稍候并禁用控件。
- **设置与会话**：Mica 云母开关（立即生效；`MIHOME_GPUI_NO_MICA=1` 或系统不支持时自动禁用并说明）、自动恢复登录、记住会话 / DPAPI 加密（真实会话下立即应用到当前 `session.json`，界面显示真实文件状态）、自动刷新间隔、AI 自适应（开关 / 接口地址 / 模型名 / API Key，Key 单独 DPAPI 加密保存；新增「类型」行与可搜索的「预设 ▾」下拉：只选择服务商类型（内置 **Magpie 本地网关** `http://127.0.0.1:3425/v1`（Key `magpie`）、DeepSeek、OpenAI、Ollama、通义千问、智谱、Kimi、硅基流动、OpenRouter、Gemini），只填接口地址与所需固定 Key，**不填写模型**。模型输入框右侧是独立的「获取可用模型」按钮：请求当前接口地址的 OpenAI 兼容 `GET {接口地址}/models`，把返回的可用模型列成可输入文字筛选的列表（Magpie、Ollama、DeepSeek 等通用），点击或回车选中模型后保存；仍可手动输入任意模型名。可选插件 key 存 `settings.json`，通常留空）、退出登录、关于与数据目录。
- **紧凑布局**：窗口默认 1440×900，最小 1000×680；宽度 < 1220 或高度 < 760 自动切换紧凑布局。
- **窗口置顶**：标题栏图钉调用 `SetWindowPos` 真实切换置顶状态。

## 运行与从源码构建

需要 Rust stable（MSVC 工具链，实测 1.95+）与 Windows SDK。

```powershell
# 开发构建 + 运行
.\src-gpui\run.ps1

# 或手动构建（产物：target\debug\mihome-gpui.exe / target\release\mihome-gpui.exe）
$env:PATH = "$env:USERPROFILE\.cargo\bin;$env:PATH"
$env:CARGO_TARGET_DIR = (Join-Path (Get-Location) 'target')
cargo build --manifest-path src-gpui\Cargo.toml
cargo build --release --manifest-path src-gpui\Cargo.toml
cargo test  --manifest-path src-gpui\Cargo.toml
cargo test --lib

# 重新生成演示截图（无头 driver，不接触真实账号）
.\src-gpui\shots.ps1
```

首次构建需要编译协议层与 GPUI 依赖树，耗时约数分钟；之后增量构建很快。发布时请把仓库的 `assets\brand` 与 `assets\tools`（含 `go2rtc.exe` 及许可 / 版本说明）放在 exe 同级的 `assets\brand`、`assets\tools`（Release zip 需一并包含）；也可用环境变量 `MIHOME_GO2RTC` 指向 go2rtc.exe。

## 发布（Release / 自动更新）

仓库已内置 `.github/workflows/release.yml`：推送 `v*` 标签（或在 Actions 里手动运行 `Release`）即会在 `windows-latest` 上 `cargo build --release`，用 **NSIS**（`installer.nsi`，学习 Argus / Tauri 的打包思路）打成 setup 安装包，并把产物作为 release 资产上传，同时用 `--generate-notes` 依据提交历史生成发布说明。

**发布资产（应用内自动更新依赖命名，务必保持）**：
- `mihome-gpui-setup-<版本>.exe` —— **NSIS 安装程序**（主发布物）。装到 `%LOCALAPPDATA%\Programs\mihome-gpui`（per-user 免 UAC），带开始菜单快捷方式、卸载器与控制面板注册表项；支持 `/S` 静默安装。`src/update.rs` 解析 `releases/latest` 时优先挑名字含 `setup` / `install` 的 `.exe`，「下载并更新」会静默运行 `setup /S`（**不传 `/D`**，由 NSIS 依注册表 `InstallLocation` 就地覆盖）—— 因为 setup 连 `assets/`（含 `go2rtc.exe`）一起写，**老用户也能自动补齐资源**。
- `mihome-gpui-setup-<版本>.exe.sha256` —— SHA-256 边车。自动更新下载后会取回并比对，摘要不匹配则拒绝安装。
- `mihome-gpui-win-x86_64.zip` —— 便携包（exe + `assets/brand` + `assets/tools` + `LICENSE` + `README.md` 同目录），供不想用安装器的全新安装；解压后 exe 会向上找到同目录 `assets/brand`。

> 自动更新节流：进入设置页的自动检查每 12 小时最多一次（`settings.update_last_check_ms` 持久化）；手动「检查更新」不受限。
> go2rtc.exe：`.gitignore` 排除了 `*.exe`，仓库里没有；工作流在构建前按 `go2rtc-VERSION.txt` 记录的版本从 [AlexxIT/go2rtc](https://github.com/AlexxIT/go2rtc) 自动下载 `go2rtc_win64.zip`、解出并改名 `go2rtc.exe`，同时打进 setup 安装包与 zip（拉取失败秒级报错，不浪费构建）。

发版步骤：
1. 更新两处版本号：根 `Cargo.toml` 与 `src-gpui/Cargo.toml` 的 `version`（保持一致），并同步 `Cargo.lock`。
2. 提交后打标签并推送：`git tag v0.5.1 && git push origin main v0.5.1`。
3. 等 Actions 跑完，release 页面出现上面两个资产；旧版应用下次进设置页即可检测到新版并走 setup 静默升级。

手动补发（不新建标签，覆盖已有 release 的资产）：在 Actions 里运行 `Release`，填 `tag` 输入框即可（脚本对已存在的 release 走 `gh release upload --clobber`）。

> 本地打安装包：装好 NSIS 后 `makensis -DVERSION=0.5.1 -DSTAGE=installer-stage installer.nsi`（`installer-stage` 需含 exe、`assets/brand`、`assets/tools`、`icons/icon.ico`、`LICENSE`、`README.md`）。
> 想让某个仓库 / 分支单独自测：设环境变量 `MIHOME_UPDATE_REPO=owner/repo`（默认 `qingkong9579/mihome-app`）。自动更新只访问 `api.github.com` 与 release 资产域名，不上传任何本机数据。

## macOS 构建（GitHub Actions）

仓库新增 `.github/workflows/macos.yml`，可在 Actions 里手动运行 `macOS Build`，选择 `both` / `arm64` / `x86_64`。推送 `v*` 标签时也会自动触发 macOS 构建并上传到对应 GitHub Release。手动运行时可填写 `release_tag`（留空则使用 `Cargo.toml` 推导出的 `v<version>`），并可用 `upload_release=false` 只生成 Actions artifact、不上传 release。它学习 [YunZiA/xiaomi-interconnect](https://github.com/YunZiA/xiaomi-interconnect) 的 macOS 打包思路，用 `scripts/package_macos.sh` 生成：

```text
dist/mihome-gpui-<版本>-macos-<arch>.zip
dist/mihome-gpui-<版本>-macos-<arch>.zip.sha256
dist/mihome-gpui-<版本>-macos-<arch>.dmg
dist/mihome-gpui-<版本>-macos-<arch>.dmg.sha256
```

包内是标准 `MiHomeDevice.app`：

```text
MiHomeDevice.app/Contents/MacOS/mihome-gpui
MiHomeDevice.app/Contents/Info.plist
MiHomeDevice.app/Contents/Resources/AppIcon.icns
MiHomeDevice.app/Contents/Resources/assets/brand/...
MiHomeDevice.app/Contents/Resources/assets/tools/go2rtc
MiHomeDevice.app/Contents/Resources/assets/tools/go2rtc-LICENSE.txt
MiHomeDevice.app/Contents/Resources/assets/tools/go2rtc-VERSION.txt
```

说明：
- CI 使用 `macos-latest`，可原生构建 Apple Silicon `arm64`，并交叉构建 Intel `x86_64`。
- go2rtc 按 `assets/tools/go2rtc-VERSION.txt` 里的版本从 [AlexxIT/go2rtc](https://github.com/AlexxIT/go2rtc) 下载对应 macOS tar.gz，解出 `go2rtc_darwin_arm64` / `go2rtc_darwin_amd64` 后改名成 `go2rtc` 放进 `.app`。
- 未配置 Apple Developer ID 时使用 ad-hoc 签名（`codesign -`），能本机运行，但下载后可能被 Gatekeeper 拦截；首次打开可用右键「打开」或 `xattr -dr com.apple.quarantine /Applications/MiHomeDevice.app`。要正式发布仍需 Developer ID 签名 + Apple 公证。
- macOS 上自动更新目前仍只在 Windows 侧支持安装；macOS 产物用于构建验证与手动安装。

## 数据与隐私

| 内容 | 位置 |
| --- | --- |
| 设置 | `%LOCALAPPDATA%\mihome-app\settings.json` |
| 会话（可 DPAPI 加密） | `%LOCALAPPDATA%\mihome-app\session.json` |
| 设备标识 | `%LOCALAPPDATA%\mihome-app\device_id.txt` |
| 二维码临时图 | 同数据目录下 `gpui-qr-*.png` |
| 设备规格缓存 | `%LOCALAPPDATA%\mihome-app\cache\spec-<model>.json`（来自公开 MIoT 规格站） |
| 通用设备适配档 | `%LOCALAPPDATA%\mihome-app\profiles\<model>-<firmware>.json`（规则基线或 AI 生成，不含账号数据） |
| AI API Key（可选） | `%LOCALAPPDATA%\mihome-app\ai_key.bin`（DPAPI 加密，不写进 `settings.json`） |
| 官方插件包与摘要 | `%LOCALAPPDATA%\mihome-app\plugins\<model>\v<version>\`（`plugin.zip` / `project.json` / `main.bundle` / `digest.json`，仅来自米家官方插件 CDN） |
| 官方设备图片缓存 | `%LOCALAPPDATA%\mihome-app\cache\artwork\`（`model-*` / `subclass-*` / `direct-*`，来自米家设备列表封面、内置换图标目录、产品配置 icon_real 或公开产品图 CDN；仅图片文件） |
| 旧公开产品图缓存 | `%LOCALAPPDATA%\mihome-app\cache\img-<pd_id>.png`（兜底来源） |
| Issue 诊断包 | `%LOCALAPPDATA%\mihome-app\issue-reports\<model>-<timestamp>\issue-diagnostics.zip`（含 issue.md / profile.json / spec.json / 已下载的 plugin 文件；用户自行决定是否拖入 GitHub Issue 附件） |
| 自动更新安装包 | `%LOCALAPPDATA%\mihome-app\update\`（下载的 exe / zip 与更新器批处理；仅来自 GitHub release 资产域名，更新完成后可删） |
| 摄像头画面源 | 运行期间 `%LOCALAPPDATA%\mihome-app\camera\go2rtc.yaml`（含 passToken，仅本机回环监听，停止 / 切换设备 / 退出即删除）、`go2rtc.pid`、`go2rtc.log`、`frames\frame-<did>-a/b.jpg`（快照预览临时文件） |

数据目录按以下顺序取第一个可写位置：`MIHOME_DATA_DIR`（显式指定）→ `%LOCALAPPDATA%\mihome-app` → `%TEMP%\mihome-app` → exe 旁 `data\`。这些文件均已列入 `.gitignore`，不会进入仓库；清除本机数据可在设置中操作，或手动删除 `%LOCALAPPDATA%\mihome-app`（会同时退出登录）。

- 会话默认用当前 Windows 用户的 DPAPI 加密后再落盘；开关切换会立即按新策略重写或移除当前文件。
- 程序不保存明文密码；登录凭据只在本机使用。本客户端为非官方项目，登录频繁触发风控时请稍后再试。
- 开启 AI 自适应后，仅向你配置的接口发送裁剪后的设备 MIoT 规格、设备名 / 固件与当前适配档属性的读数样本；若手动获取过该型号的官方插件，还会附带从 `main.bundle` 提取的页面名 / 属性引用 / 中文文案摘要。**不发送**设备 DID、局域网 IP、小米账号、Cookie、passToken 或 serviceToken。可把接口指向本地 Ollama（如 `http://localhost:11434/v1`）实现完全离线；未开启时不会发出任何 AI 请求。
- 官方插件查询仅发往 `api.io.mi.com`，下载来自返回的 `iot-cdn.io.mi.com` 官方地址并校验 MD5；插件 zip / bundle 只落盘与静态提取，**不执行**其中的 JS。官方插件接口不需要 accessKey；设置页的可选「插件 key」若填写会以明文写入本机 `settings.json` 并作为附加字段透传，留空时不发送该字段。只有未登录小米账号时才无法查询插件，不影响规则基线 / AI 适配。
- 摄像头取流只在点「开始预览」后启动本机 go2rtc（只监听 `127.0.0.1` 的随机端口）；passToken 仅从内存会话写入运行期临时 `camera/go2rtc.yaml`，不进入日志、事件或界面；`go2rtc` 自带网页播放器也只在本机回环地址可访问。应用不保存摄像头录像。
- 一键 Issue 只生成本机诊断包与预填链接并用系统浏览器打开，**不会自动提交、不会自动上传任何附件**；诊断包保存在本机 `issue-reports/`，是否拖入 GitHub Issue 由用户在浏览器中确认。正文与诊断包只包含型号 / 固件 / 规格摘要与公开规格缓存 / 适配档 JSON / 官方插件包与摘要，不读取或写入设备名、DID、MAC、局域网 IP、账号、Cookie、令牌、AI Key、接口地址或真实读数；插件包的下载签名 URL 不会进入正文。

## 项目结构

```
Cargo.toml / Cargo.lock   协议层根库 mihome_app（rlib，不提供旧版网页客户端）
src/                      Rust 协议库：登录 / 设备 / 充电站 / 插座 / 健康 / BLE / 存储 / 通用适配
  auth.rs ble.rs camera.rs charger.rs dpapi.rs health.rs lib.rs plugin.rs settings.rs spec.rs station.rs store.rs
  ai.rs                   AI 适配层：OpenAI 兼容 Chat Completions 客户端、prompt、重试、DPAPI 存 Key
  profile.rs              通用适配档：从 MIoT 规格生成规则基线、校验 / 清洗 AI 输出、缓存与写入值校验
  camera.rs               摄像头型号归类、局域网地址校验、电池套装 target 解析、go2rtc 配置生成
  plugin.rs               官方 RN 插件元数据查询、下载 / MD5 校验、ZIP 解包与 bundle 摘要提取
assets/brand/             产品图与品牌素材（GPUI 运行时从 exe 上级目录的 assets/brand 读取）
assets/tools/go2rtc.exe   内置本机画面源 v1.11.0（随 MIT 许可与版本说明；见 go2rtc-LICENSE.txt）
icons/                    Windows exe 图标
src-gpui/                 GPUI 原生版（独立 Cargo 包，依赖根库 mihome_app）
  main.rs                 GPUI 入口 / 窗口选项 / Mica 启动选择
  model.rs                快照模型、演示数据、通用设备页状态、写操作门控与单元测试
  backend.rs              后台命令线程、数据解析、写入、设置与会话策略
  ui.rs pages.rs          总览 / 设备 / 健康 / 能源 / 设置 / 登录 / 智慧屏面板
  charts.rs icons.rs theme.rs
  screens/                演示模式截图（由 shots.ps1 无头生成）
  shots.ps1 run.ps1 capture.ps1
  README.md               详细实现、验证与已知限制
examples/                 协议层无界面探测示例（含 `ai_adapt_probe.rs`：经 OpenAI 兼容接口 / Magpie 的真实 AI 适配探针）
CHANGELOG.md              版本变更
LICENSE                   MIT
```

## 设备机型对照

| 设备 | model | 通道 | 页面 |
| --- | --- | --- | --- |
| 酷态科 10 号超级电能充 Ultra | `njcuk.fitting.ad1204` | 蓝牙（原生 BLE） | 充电器 |
| 酷态科桌面充电站显示屏 | `njcuk.enstor.ap01` | WiFi（云端 MIoT） | 充电站 |
| 禹泰电工智能插座计量版 | `yutai.plug.fsov8w` | WiFi（云端 MIoT） | 插座 |
| 小米手环 10 Pro | `miwear.watch.p67tc` | 云端（miothealth / zi4） | 手环 |
| 小米摄像头 King 标准版（示例） | `chuangmi.camera.ipc019` | 局域网 P2P（本机 go2rtc） | 摄像头 |

机型分流看 model 前缀：`njcuk.enstor.*` 是充电站，`njcuk.fitting.*` 是充电器；两者品牌前缀相同，只看名称会认错。
摄像头按 `camera::kind_of` 归类：model 含 `.camera.` / `.ipc` / `.cateye.` 或家庭屏 `xiaomi.wifispeaker.x*`；电池套装室内机 `mxiang.camera.mwc10*` 归通用设备、配套电池摄像机 `mxiang.camera.mwc11*` 归摄像头并借用室内机地址；纯门铃 `linp.doorbell.g04` 暂按其他设备处理。实际能否出画面取决于 go2rtc 1.11.0 对该型号的支持。
不在上表的设备（空调、灯、风扇、温湿度计等）归为「其他设备」：真实会话下选中后会进入通用设备页，由标准 MIoT 规格驱动（规则基线 / AI 适配档）；规格站没有条目的非标准设备会如实提示无法适配，不猜测属性。

## 说明

- 本项目是**非官方客户端**，只使用账号自身权限访问自己的数据；请勿用于批量、自动化登录他人账号。
- 内置 `go2rtc.exe` 来自 [AlexxIT/go2rtc](https://github.com/AlexxIT/go2rtc) v1.11.0（MIT），许可全文见 `assets/tools/go2rtc-LICENSE.txt`；仅作为独立本机子进程调用，未修改其代码。摄像头上游协议细节参考了 Feiyudevs/MiHomeHub（GPL-3.0-only），该项目代码未复制进本仓库。
- 详细实现、验证记录与已知限制见 [src-gpui/README.md](src-gpui/README.md)，版本变更见 [CHANGELOG.md](CHANGELOG.md)。
