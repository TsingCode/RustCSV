# RustCSV

基于 **Rust + GPUI** 的本地 CSV 大文件查看与编辑工具，视觉与交互参考自 Figma Make 设计稿原型。
文件只在本机处理，不联网、不上传。

![RustCSV 深色主题](docs/screenshot-dark.png)

<details>
<summary>浅色主题</summary>

![RustCSV 浅色主题](docs/screenshot-light.png)

</details>

## 下载

到 [Releases](../../releases/latest) 页面下载最新版本，无需安装 Rust：

| 系统 | 文件 | 用法 |
|---|---|---|
| Windows 10 / 11 | `RustCSV-x.y.z-windows-x64.exe` | 单文件，双击即可运行 |
| macOS 10.15+（Apple 芯片与 Intel 通用） | `RustCSV-x.y.z-macos-universal.dmg` | 打开后把 RustCSV 拖进「应用程序」 |

首次打开：Windows 若提示「Windows 已保护你的电脑」，点「更多信息」→「仍要运行」；macOS 若提示「无法打开 RustCSV.app，因为 Apple 无法检查其是否包含恶意软件」，点「好」，然后打开「系统设置 → 隐私与安全性」，滚到最下面点 RustCSV 旁边的「仍要打开」并输入开机密码；或在「终端」执行 `xattr -dr com.apple.quarantine /Applications/RustCSV.app`。只需操作一次。

## 与常见软件的对比

同一台电脑、同一批文件实测（不是估算）。RustCSV 打开 5GB 文件约 2 秒、内存不到 400MB；Excel 只能加载前 104 万行，VS Code 则拒绝显示或内存耗尽崩溃。

| 测试文件 | RustCSV | Microsoft Excel | VS Code |
|---|---|---|---|
| 100 万行 / 117MB | **1.3 秒 · 178MB** | 20.5 秒 · 459MB | 10.2 秒 · 1.5GB |
| 870 万行 / 1GB | **0.9 秒 · 225MB** | 25.2 秒 · 478MB，弹出「此数据集对 Excel 网格而言太大」，只加载前 1,048,576 行（约 12%） | 19.2 秒 · 3.1GB，按纯文本显示，并自动关闭高亮、折叠等功能 |
| 4,350 万行 / 5GB | **2.0 秒 · 384MB** | 24.2 秒 · 491MB，同样提示太大，只加载前 1,048,576 行（约 2.4%） | 默认拒绝显示（文件过大）；强制打开 37 秒后**内存耗尽崩溃**（峰值 4.7GB） |
| 真实业务导出：50 万行 / 4.97GB，单元格最长 4.5 万字 | **3.3 秒 · 244MB** | **130 秒 · 15GB**，其中约 22 秒窗口「未响应」；仍提示数据太大、未完整加载 | 未测 |

- 表中为「打开耗时 · 内存峰值」。打开耗时 = 从启动程序到数据显示完毕、CPU 回到空闲；内存峰值 = 进程私有内存（任务管理器中的「提交大小」），多进程软件按整个进程树合计。
- Excel 单表最多 1,048,576 行、单元格最多 32,767 个字符，超过的部分不会显示；以上 Excel 结果都是本机 80GB 内存下的表现。最后一个文件 Excel 峰值用了 15GB 内存，超过一般 16GB 内存电脑的可用内存，这类电脑上很容易直接卡死。
- RustCSV 列出的内存包含界面本身（约 100MB）；数据按需从磁盘读取，内存不随文件大小线性增长。

<details>
<summary>测试环境与复现方法</summary>

- 硬件：Intel Core i7-13700（24 线程）、80GB 内存、NVMe SSD；系统 Windows 11 专业版
- 软件：RustCSV 0.1.0、Microsoft 365 Excel 16.0.20625、VS Code 1.102.1（全新配置、禁用扩展）
- 每次测试前先把文件完整读一遍放进系统缓存，排除磁盘速度差异；每 200ms 采样一次 CPU 和内存；Excel 弹出的提示框由脚本自动点「确定」，然后继续计时
- 测试数据（订单表，含中文、引号和逗号字段）：`python scripts/gen_bench_csv.py`，生成 100 万行、1GB、5GB 三档文件
- 测量：`python scripts/bench_compare.py <rustcsv|excel|vscode|vscode-force> <csv 路径> [超时秒数]`，结果写入 `target/bench/results.jsonl`，结束时的窗口和弹窗截图保存在 `target/bench/shots/`

</details>

## 功能

- **内存映射，几十 GB 也不吃内存**：文件用 mmap 映射，**不把单元格载入内存**，只为每行记一个 4 字节偏移（分块存放），显示 / 搜索 / 排序时才按需从映射区解析；整表扫描后把扫过的文件页移出进程工作集（Windows `VirtualUnlock`、Unix `madvise(DONTNEED)`），交给系统缓存管理。实测 504,212 行 / 4.97GB CSV：**私有内存约 105MB、工作集约 70MB**（旧版整份载入约 4.6GB），约 1–1.7 秒建完索引，首屏约 0.3 秒；50GB 级文件常驻内存约为「行数 × 4 字节」。
- **分段流式加载**：按引号外换行把文件切成约 64MB 的块（首块 4MB 保证首屏），多线程并行建索引，按文件顺序逐块推给界面（状态栏「加载中 xx%」与进度条）；虚拟滚动（`uniform_list`）只渲染可见行，最近访问的行有缓存。
- **大文件搜索 / 筛选 / 排序**：多线程并行扫描映射区；关键词先在原始字节里匹配（`memchr::memmem`，英文按 ASCII 折叠大小写，GB18030 按原编码字节），UTF-8 文件逐字段字节匹配、不解码不分配，只有无法字节匹配的情况才解码校验。4.97GB 文件上中文搜索约 0.56 秒、英文不区分大小写约 1.2 秒、列筛选约 0.5 秒、50 万行排序约 0.6 秒（多线程归并排序，排序键取前 256 字符）；输入时 150ms 防抖。
- **RustCSV 视觉**：深色 / 浅色两套主题（右上角太阳/月亮按钮或「视图」菜单切换），薄荷绿强调色，品牌 Logo、导航菜单、工具栏、标签页、底部状态栏均按设计稿还原。
- **一体化标题栏**：隐藏系统标题栏，应用头部即标题栏——空白处拖动移动窗口、双击最大化、右侧自绘最小化 / 最大化（还原）/ 关闭按钮（支持 Win11 贴靠布局与顶边缩放）；任务栏标题显示「当前文件名 - RustCSV」。
- **中英双语界面（Chinese / English）**：首次启动跟随系统语言（中文系统为中文，其余为英文）；标题栏的「EN / 中文」按钮、「视图」菜单或 macOS 菜单栏「RustCSV → Switch to English」随时切换，立即生效并记住选择（保存在系统应用配置目录的 `RustCSV/settings.ini`）。命令行可用环境变量 `RUSTCSV_LANG=en` / `zh` 指定。已打开的文件内容不受影响；`--demo` 示例数据按启动时的语言生成。
- **多标签页**：可同时打开多个 CSV，标签显示未保存标记 `*`，`+` 打开新文件。标签过多时标签栏可横向滚动（鼠标滚轮或 `‹ ›` 按钮），切换 / 新开的标签自动滚入视野；右侧「N ▾」下拉列出全部标签（勾选当前、显示行数），`Ctrl+Tab` / `Ctrl+Shift+Tab` 轮换，`Ctrl+1…8` 直达、`Ctrl+9` 到最后一个。
- **搜索 / 筛选 / 排序**：工具栏搜索框全局搜索（`Ctrl+F`）；「筛选」按列包含匹配；「排序」支持自然排序（数字按数值比较）升降序；三者可叠加，结果在后台线程计算。
- **列管理**：隐藏 / 显示列、恢复默认列宽；拖动表头右缘调整列宽；点击表头弹出该列的排序 / 筛选 / 隐藏菜单。
- **多选**：拖动选择区域（拖到表格上下边缘外自动滚动）、Shift+点击、Shift+方向键扩展选区；点行号选整行（拖动 / Shift+点击选多行）；表头菜单或右键「选中整列」；`Ctrl+A` 全选。选区高亮，对应行号与表头同步高亮；状态栏显示区域地址、行列数以及**计数 / 求和 / 平均 / 最小 / 最大**（后台统计，类似 Excel）。
- **复制 / 粘贴 / 清空**：`Ctrl+C` 以制表符格式复制选区（直接粘贴到 Excel / WPS / 飞书 / 企业微信表格即成表格；含换行、制表符的单元格按 Excel 规则加引号）；`Ctrl+Shift+C` 连表头一起复制；单个单元格复制原文。编辑模式下 `Ctrl+V` 把剪贴板表格按位置粘贴到选区左上角（超出表格的部分忽略），单个值粘贴到多格选区时整片填充；`Delete` 清空选区。粘贴、清空都算**一步撤销**。单次最多复制 200 万、修改 20 万个单元格。
- **右键菜单**：复制选区 / 复制（含表头）/ 复制为 Markdown 表格 / 粘贴 / 清空内容；筛选「列」包含「该值」、清除筛选与搜索、按此列升序 / 降序；选中整行 / 选中整列 / 全选 / 隐藏此列。行号上同样可右键。
- **编辑模式**：工具栏开关（`Ctrl+E`）。短的单行单元格双击或按 `Enter` 在格内编辑（`Enter` 提交、`Esc` 取消）；多行或超过 120 字节的单元格自动改到底部预览面板编辑。修改过的单元格高亮，支持撤销 / 重做（`Ctrl+Z` / `Shift+Ctrl+Z`）。
- **预览面板编辑**：编辑模式下，底部面板直接是多行编辑器（自动换行、滚动条、上下键 / Home / End / Shift 选区、IME 输入）：`Enter` 换行，`Ctrl+Enter` 或「应用」写回单元格，`Esc` 或「还原」放弃；未应用时显示「未应用」，切换单元格 / 标签页 / 保存 / 退出编辑模式会自动应用。原值为 `\r\n` 换行的单元格写回时保持 `\r\n`。256KB 以上的单元格只读预览。
- **保存**：`Ctrl+S` 或「保存」按钮覆盖写回原文件（先写 `.csv.tmp` 再原子替换）。修改只存在内存覆盖层里，保存时**未修改的行从映射区按原字节整段拷贝**（保留原编码、BOM、换行符和空行），修改过的行按原分隔符、原编码（UTF-8 / GB18030）重新序列化；1.4GB 文件改两处保存约 1.9 秒。保存后自动切换到新文件的映射，保存过程中继续做的修改不会丢。
- **关闭前确认**：关闭有未保存修改的标签页（含格内 / 预览面板里尚未应用的编辑）时弹出确认框：「取消」/「不保存」/「保存并关闭」（保存成功后才关闭，失败则保留标签并在状态栏显示错误）。
- **编码与分隔符探测**：自动识别 UTF-8 / GB18030（GB18030 同样走内存映射，按行解码），逗号 / 制表符 / 分号 / 竖线分隔符。「文件信息」显示常驻内存。
- **视图**：紧凑 / 标准行高、70%–160% 缩放、自绘横纵滚动条、选中单元格地址显示在状态栏。
- **弹窗**：文件信息、快捷键、关于 RustCSV。
- **多行 / 长文本预览**：单元格内把换行折叠为 `⏎` 并显示「N 行」标签；单击任意单元格，底部弹出详情面板，按原始换行完整显示内容（可滚动、可复制），只读模式下超长内容（如几万字的 JSON 字段）只预览前 6000 字符，复制可得全文。面板上边缘可上下拖拽调整高度（至少给表格留 3 行），双击边缘恢复默认 190px。
- **其它**：拖拽文件到窗口打开、命令行/拖到图标打开；空白页不再显示示例入口，需要时用命令行 `--demo` 打开内置示例数据（129,015 行客服会话数据）。

## 快捷键

| 操作 | 快捷键 |
|---|---|
| 打开文件 | `Ctrl+O` |
| 保存 | `Ctrl+S` |
| 搜索 | `Ctrl+F` |
| 编辑模式 | `Ctrl+E` |
| 撤销 / 重做 | `Ctrl+Z` / `Shift+Ctrl+Z`（或 `Ctrl+Y`） |
| 复制选中单元格 | `Ctrl+C` |
| 移动选中 | 方向键 |
| 编辑选中单元格 | `Enter` |
| 多选 | 拖动、`Shift`+点击、`Shift`+方向键；点行号选整行 |
| 全选 / 复制 / 复制含表头 / 粘贴 / 清空 | `Ctrl+A` / `Ctrl+C` / `Ctrl+Shift+C` / `Ctrl+V` / `Delete` |
| 右键菜单 | 单元格或行号上点右键 |
| 预览面板：换行 / 应用 / 还原 | `Enter` / `Ctrl+Enter` / `Esc` |
| 切换标签页 | `Ctrl+Tab` / `Ctrl+Shift+Tab`，`Ctrl+1…9` |
| 关闭弹层 / 取消选中 | `Esc` |

macOS 上 `Ctrl` 自动对应 `⌘`（KeyBinding 使用 `cmd-`）。

## 构建与运行

需要 Rust stable（MSVC 工具链）与 Windows SDK：

```bash
cargo build --release
./target/release/RustCSV.exe [file1.csv file2.csv ...]
```

- `--demo`：启动时打开内置示例数据
- 环境变量 `RUSTCSV_LIGHT=1`：以浅色主题启动（便于测试 / 截图）
- 测试：`cargo test --workspace`；启动耗时基准：`python scripts/bench_startup.py target/release/RustCSV.exe`
- 大文件基准：`RUSTCSV_BENCH=<只读大文件> RUSTCSV_BENCH_SAVE=<可写副本> cargo test --release -p rustcsv-core bench_big -- --ignored --nocapture`（加载 / 搜索 / 筛选 / 排序 / 保存耗时与校验）；进程内存采样：`python scripts/bench_memory.py <exe> <csv> [秒数] [截图名] [搜索词]`
- 截图 / 自动化驱动脚本：`scripts/shot.py`、`scripts/drive.py`
- UI 回归：`python scripts/verify_select.py`（拖动多选、右键复制、含表头复制、粘贴 2×2 / 单值填充、一步撤销、Delete 清空、整行多选，读回剪贴板与文件校验）；`python scripts/verify_scroll.py`（滚过顶部 / 底部后行号列与表格对齐）；`python scripts/verify_close.py`（未保存关闭确认：取消 / 保存并关闭 / 不保存，读回文件校验）；`python scripts/verify_ui.py`（标题栏命中测试、标签溢出、面板编辑 / 拖拽、撤销、保存往返、最大化，截图输出到 `target/uishots/`）

## macOS 版

代码已适配 macOS（Apple 芯片与 Intel 均可），但 **macOS 程序只能在 Mac 上编译**（需要苹果的 Metal 着色器编译器与链接工具，Windows 无法交叉编译）。两种方式：

**方式一：GitHub 自动编译（推荐，不需要 Mac）**——仓库已带 `.github/workflows/release.yml`。代码推到 GitHub 后，推送一个版本标签即可：

```bash
git tag v0.2.0
git push origin v0.2.0
```

GitHub 会在它的 Windows 和 macOS 机器上分别编译，约 15–20 分钟后，Release 页面出现 `RustCSV-x.y.z-windows-x64.exe`、`RustCSV-x.y.z-macos-universal.dmg`、`.zip`。公开仓库免费。也可在 Actions 页面手动运行，只生成构建产物不发版。

**方式二：在 Mac 上自己编译**

```bash
xcode-select --install                                   # 命令行工具
curl --proto '=https' --tlsv1.2 -sSf https://sh.rustup.rs | sh   # Rust
bash scripts/bundle_macos.sh                             # 通用版（两种芯片）
ARCHS=native bash scripts/bundle_macos.sh                # 只编本机芯片，更快
```

产物在 `target/macos/`（`RustCSV.app`、`.dmg`、`.zip`）。没装完整 Xcode 时脚本自动改用运行时编译着色器（`--features runtime-shaders`）。

macOS 上的差异：标题栏左侧是系统红黄绿按钮；快捷键用 `⌘`（⌘O / ⌘S / ⌘F / ⌘Z / ⌘C / ⌘V / ⌘A / ⌘←→ / ⌘Enter 应用面板编辑）；顶部菜单栏有「RustCSV / 文件 / 编辑」，⌘Q 退出；可在 Finder 里右键 CSV →「打开方式」→ RustCSV，或拖到 Dock 图标打开；界面字体为系统字体（苹方 / San Francisco）。

**首次打开被拦截（「Apple 无法检查其是否包含恶意软件」/「无法验证开发者」）**：程序只有临时签名，没有经过 Apple 公证（需要付费开发者账号）。解决办法任选其一，只需做一次：

1. 点「好」关掉提示 → 打开「系统设置 → 隐私与安全性」→ 滚到最下面「安全性」处，点 RustCSV 旁边的「仍要打开」→ 输入开机密码 → 在再次弹出的提示里点「仍要打开」。（macOS 15 Sequoia 起，右键「打开」已不能跳过这个提示，只能用这种方式。）
2. 打开「终端」，执行 `xattr -dr com.apple.quarantine /Applications/RustCSV.app`，然后正常双击。

若要彻底消除提示，需要 Apple 开发者账号（99 美元/年）做签名和公证，脚本支持 `SIGN_IDENTITY="Developer ID Application: …"`。

## 代码结构

| 文件 | 职责 |
|---|---|
| `src/main.rs` | 入口（release 下 `windows_subsystem = "windows"` 无黑框） |
| `src/theme.rs` | 设计令牌：深/浅两套 `Palette`、布局尺寸常量、`Theme` 全局状态 |
| `src/icons.rs` | 内嵌 Lucide 风格 SVG 图标（按颜色着色的 alpha 蒙版）与内嵌 PNG 品牌 Logo |
| `core/src/lib.rs`（`rustcsv-core` 包，程序内以 `crate::data` 引用） | 数据层：mmap + 分块行索引（并行建索引、流式推送）、零拷贝字段解析、覆盖层编辑、并行搜索/筛选/排序（字节预筛 + 归并排序）、按原字节保存、编码/分隔符探测、示例数据、单元测试 |
| `src/document.rs` | 每个标签页的文档状态：视图顺序（未筛选时不存数组）、行缓存、筛选/排序参数、隐藏列、列宽、撤销重做栈、保存后切换映射 |
| `src/settings.rs` | 用户设置（界面语言）的读取 / 保存，首次启动按系统语言选择 |
| `src/input.rs` | 通用文本输入组件（IME、选区、复制粘贴、Enter/Esc 事件）；`multiline()` 多行模式：软换行、纵向滚动与滚动条、上下键、按行裁剪绘制 |
| `src/app.rs` | `CsvViewer` 视图：标题栏（含窗口按钮）、可滚动标签栏、工具栏、虚拟表格、滚动条、可拖拽 / 可编辑预览面板、状态栏、弹层与对话框 |
| `assets/rustcsv.svg` | 品牌 Logo 矢量源文件 |
| `assets/logo.png` | 由 `assets/rustcsv.svg` 栅格化的品牌 Logo（96×96，界面内使用） |
| `assets/icon.ico` | 同一 Logo 生成的多尺寸图标（16–256），由 `build.rs` 嵌入 exe 资源 |
| `build.rs` / `assets/rustcsv.rc` | 构建脚本：Windows 下通过 `embed-resource` 把图标写入可执行文件 |
| `assets/icon.icns` / `assets/macos/Info.plist` | macOS 图标（`scripts/make_icns.py` 生成）与应用包配置（含 CSV「打开方式」关联） |
| `scripts/bundle_macos.sh` | 在 Mac 上编译并打包 `.app` / `.dmg` / `.zip` |
| `.github/workflows/release.yml` | 推送 `v*` 标签时自动编译 Windows + macOS 并发布 Release |

## 与设计稿 / AI 建议的取舍

- 技术栈保留 **GPUI 原生**（未采用 Tauri 2 + React）：单 exe、无 WebView 依赖、启动约 0.25s、内存占用低；因此 AI 建议里的 Tauri 相关条目（IPC、Tauri 图标生成、原生对话框封装等）不适用，文件对话框与拖放直接使用 GPUI 的 `prompt_for_paths` 与 `ExternalPaths`。
- 视觉与交互按设计稿还原：品牌名 RustCSV、深/浅主题、薄荷绿 `#58dfbe`（浅色 `#008b70`）、导航栏、标签页、工具栏、表格行高 42px、状态栏布局、图标风格、弹窗样式。
- 保存语义沿用本项目的「覆盖原文件」而非设计稿的「下载副本」；渠道标签与状态圆点样式仅在示例数据上启用。
- 示例数据体积为按 CSV 文本估算的等价大小。

## 体积

release 版 exe 约 **6.5MB**（原 9.5MB）：界面部分（本程序与 GPUI 等依赖）按 `opt-level = "z"` 体积优先编译；数据层拆成独立的 `core/`（`rustcsv-core` 包）并与 `memchr` 一起保持 `opt-level = 3`，所以 5GB 文件的加载 / 搜索 / 筛选 / 排序耗时与全 O3 版本一致。另有 fat LTO、`codegen-units = 1`、`strip`、`panic = "abort"`。未使用 UPX 压缩（可再小约一半，但容易被杀毒软件误报、启动多一步解压）。

## 已知限制

- 文件被映射期间请勿用其他程序截断或改写它（内存映射的通用限制，可能导致读取异常）；本程序自己保存时会先写临时文件再替换，不受影响。
- 排序会为参与排序的每行生成一个排序键（最多 256 字符），几亿行排序时这部分内存与耗时随行数增长。
- 单条记录不能超过 4GB；Windows 上保存依赖系统支持替换仍被映射的文件（Windows 10 及以上）。

## 许可证与致谢

本项目以 [MIT License](LICENSE) 开源。

- UI 框架：[GPUI](https://github.com/zed-industries/zed)（Zed 编辑器的 GPU UI 框架，Apache-2.0），通过 `gpui-unofficial` 发布包引入
- 图标：[Lucide](https://lucide.dev)（ISC License）
- CSV 解析：[csv](https://github.com/BurntSushi/rust-csv)（MIT / Unlicense）