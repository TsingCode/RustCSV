<p align="center">
  <img src="assets/logo.png" width="88" alt="RustCSV">
</p>

<h1 align="center">RustCSV</h1>

<p align="center">
  基于 <b>Rust + GPUI</b> 的本地 CSV 大文件查看与编辑工具<br>
  <b>仅约 6 MB · GB 级文件秒开 · 内存占用极低 · 文件仅在本机处理</b>
</p>

<p align="center">
  <a href="https://github.com/TsingCode/RustCSV/releases/latest"><img src="https://img.shields.io/github/v/release/TsingCode/RustCSV?color=58dfbe" alt="Release"></a>
  <img src="https://img.shields.io/badge/platform-Windows%20%7C%20macOS-lightgrey" alt="Platform">
  <img src="https://img.shields.io/badge/size-~6%20MB-58dfbe" alt="Size">
  <a href="LICENSE"><img src="https://img.shields.io/github/license/TsingCode/RustCSV" alt="License"></a>
</p>

<p align="center">
  <b>简体中文</b> | <a href="README.en.md">English</a>
</p>

![RustCSV 深色主题](docs/screenshot-dark.png)

<details>
<summary>浅色主题</summary>

![RustCSV 浅色主题](docs/screenshot-light.png)

</details>

## 下载

到 [Releases](../../releases/latest) 页面下载最新版本，无需安装任何运行库：

| 系统                                    | 文件                                | 用法                              |
| --------------------------------------- | ----------------------------------- | --------------------------------- |
| Windows 10 / 11                         | `RustCSV-x.y.z-windows-x64.exe`     | 单文件，双击即可运行              |
| macOS 10.15+（Apple 芯片与 Intel 通用） | `RustCSV-x.y.z-macos-universal.dmg` | 打开后把 RustCSV 拖进「应用程序」 |

首次打开会被系统拦一下（软件没有付费签名），只需处理一次：

- **Windows**：提示「Windows 已保护你的电脑」时，点「更多信息」→「仍要运行」。
- **macOS**：提示「Apple 无法检查其是否包含恶意软件」时，点「好」，打开「系统设置 → 隐私与安全性」，滚到最下面点 RustCSV 旁边的「仍要打开」并输入开机密码；或在「终端」执行 `xattr -dr com.apple.quarantine /Applications/RustCSV.app`。

## 与常见软件的对比

同一台电脑、同一批文件实测（不是估算）。RustCSV 打开 5GB 文件约 1.6–2 秒、内存不到 400MB；Excel 只能加载前 104 万行，VS Code 则拒绝显示或内存耗尽崩溃。

| 测试文件                                                                 | RustCSV            | Microsoft Excel                                                                         | VS Code                                                                  |
| ------------------------------------------------------------------------ | ------------------ | --------------------------------------------------------------------------------------- | ------------------------------------------------------------------------ |
| 100 万行 / 117MB                                                         | **1.3 秒 · 178MB** | 20.5 秒 · 459MB                                                                         | 10.2 秒 · 1.5GB                                                          |
| 870 万行 / 1GB                                                           | **0.9 秒 · 225MB** | 25.2 秒 · 478MB，弹出「此数据集对 Excel 网格而言太大」，只加载前 1,048,576 行（约 12%） | 19.2 秒 · 3.1GB，按纯文本显示，并自动关闭高亮、折叠等功能                |
| 4,350 万行 / 5GB                                                         | **2.0 秒 · 384MB** | 24.2 秒 · 491MB，同样提示太大，只加载前 1,048,576 行（约 2.4%）                         | 默认拒绝显示（文件过大）；强制打开 37 秒后**内存耗尽崩溃**（峰值 4.7GB） |
| [公开样例](#下载对比样例)：50 万行 / 5GB，JSON 长文本单元格最长 4.5 万字 | **1.6 秒 · 188MB** | **300 秒 · 16GB**，其中约 56 秒窗口「未响应」；仍提示数据太大、未完整加载               | 默认拒绝显示（文件过大）                                                 |

- 表中为「打开耗时 · 内存峰值」。打开耗时 = 从启动程序到数据显示完毕、CPU 回到空闲；内存峰值 = 进程私有内存（任务管理器中的「提交大小」），多进程软件按整个进程树合计。
- Excel 单表最多 1,048,576 行、单元格最多 32,767 个字符，超过的部分不会显示；以上 Excel 结果都是本机 80GB 内存下的表现。最后一个文件 Excel 峰值用了 16GB 内存，超过一般 16GB 内存电脑的可用内存，这类电脑上很容易直接卡死。
- 公开样例一行的「1.6 秒」是 RustCSV 状态栏显示的文件加载耗时（「打开 1612 ms」）；若按上面的口径从启动程序算起，约 2.0 秒。
- RustCSV 列出的内存是**加载过程中的峰值**（多线程建索引的临时内存），包含界面本身；数据按需从磁盘读取，内存不随文件大小线性增长。加载完成后，任务管理器「进程」页显示的内存约 **50MB**（打开公开样例实测）。

<details>
<summary>测试环境与复现方法</summary>

- 硬件：Intel Core i7-13700（24 线程）、80GB 内存、NVMe SSD；系统 Windows 11 专业版
- 软件：RustCSV 0.1.0、Microsoft 365 Excel 16.0.20625、VS Code 1.102.1（全新配置、禁用扩展）
- 每次测试前先把文件完整读一遍放进系统缓存，排除磁盘速度差异；每 200ms 采样一次 CPU 和内存；Excel 弹出的提示框由脚本自动点「确定」，然后继续计时
- 测试数据（订单表，含中文、引号和逗号字段）：`python scripts/gen_bench_csv.py`，生成 100 万行、1GB、5GB 三档文件
- 测量：`python scripts/bench_compare.py <rustcsv|excel|vscode|vscode-force> <csv 路径> [超时秒数]`，结果写入 `target/bench/results.jsonl`，结束时的窗口和弹窗截图保存在 `target/bench/shots/`

</details>

### 下载对比样例

想自己对比，可以直接下载上表最后一行用的样例文件（全部为虚构数据：一个不存在的「示例商城」的订单日志）：

- 下载：[rustcsv_sample_5GB.zip](https://github.com/TsingCode/RustCSV/releases/download/sample-data/rustcsv_sample_5GB.zip)（650MB，解压后 5GB）
- 内容：50 万行 × 7 列——时间 `2026-01-01 00:00:00`、16–20 位数字 ID、中文短标题、JSON 长文本（中位数约 4 千字符，最长约 4.5 万字符，约 2% 为带换行的多行单元格）、`true` / `false`、32 位十六进制、40–48 位追踪 ID
- 也可以本地生成，结果逐字节相同：`python scripts/gen_sample_csv.py`（约 2 分钟）；`--rows 100000` 可生成约 1GB 的小份
- SHA-256：zip `0aa6e1196aa6062debc8b982ce0ced441b1558926bab7d99b25a419202b36a59`；csv `9b313d69590082249523b6b5bdd49cc16c406f36dd213c207da46e5e592e1127`

## 功能

**快，而且不吃内存**

- **大文件秒开**：内存映射 + 多线程建索引，5GB 文件首屏约 0.3 秒、约 1.6 秒加载完；虚拟滚动，几千万行也流畅。
- **内存几乎不随文件变大**：单元格不载入内存，每行只记一个 4 字节的位置；打开 5GB 文件，加载完成后任务管理器里只显示约 50MB。
- **全表搜索 / 筛选 / 排序**：多核并行扫描，5GB 文件约 0.5–1.2 秒出结果；数字按数值自然排序。

**像 Excel 一样顺手**

- **多选与统计**：拖动、Shift+点击、整行 / 整列 / 全选；状态栏实时显示计数、求和、平均、最小、最大。
- **复制粘贴互通**：复制的内容直接粘贴到 Excel、WPS、飞书、企业微信表格即成表格；也可复制为含表头的表格或 Markdown 表格。
- **右键菜单**：复制、粘贴、清空、按当前值筛选、按列排序、选中整行 / 整列、隐藏列。
- **行列增删与排序**：点行号选中整行；按住行号上下拖动调整行顺序，按住列标题左右拖动调整列顺序；行号右键可在上方 / 下方插入 N 行、删除或隐藏行；列标题菜单可在左 / 右侧插入 N 列、删除列。都能撤销，改完提示保存。
- **关于**：「帮助 → 关于 RustCSV」里有 GitHub 仓库和「下载新版本」按钮，点击用系统浏览器打开。
- **长文本友好**：多行单元格显示「N 行」标签；底部预览面板完整显示内容，可拖拽调整高度，编辑模式下直接在面板里改。

**编辑放心**

- **编辑模式开关**：默认只读，打开后才能修改；支持撤销 / 重做，粘贴和清空都算一步。
- **保存不破坏原文件**：只重写改过的行，原编码（UTF-8 / GB18030）、换行符和空行都保留；关闭未保存的文件会提醒。
- **另存为 / 导出筛选结果**：改完不想覆盖原文件，用「另存为」存成新文件（`Ctrl+Shift+S`）；搜索或筛选生效后，工具栏出现「导出筛选结果」，把当前看到的行和列直接存成新的 CSV。

**细节**

- **中英双语、深 / 浅主题**：首次启动跟随系统的语言和深浅色外观，标题栏一键切换，并记住你的选择。
- **多标签页**：同时打开多个文件，标签栏可滚动，`Ctrl+Tab` / `Ctrl+1…9` 快速切换。
- **自动识别**编码与分隔符（逗号 / 制表符 / 分号 / 竖线）；缩放、紧凑行高。
- **打开方式**：「打开文件」按钮、拖入窗口、拖到程序图标、命令行参数；`--demo` 打开内置示例数据。

## 快捷键

| 操作                                   | 快捷键                                                     |
| -------------------------------------- | ---------------------------------------------------------- |
| 打开 / 保存 / 搜索                     | `Ctrl+O` / `Ctrl+S` / `Ctrl+F`                             |
| 另存为                                 | `Ctrl+Shift+S`                                             |
| 编辑模式                               | `Ctrl+E`                                                   |
| 撤销 / 重做                            | `Ctrl+Z` / `Ctrl+Shift+Z`（或 `Ctrl+Y`）                   |
| 多选                                   | 拖动、`Shift`+点击、`Shift`+方向键；点行号选整行           |
| 调整行 / 列顺序                        | 按住行号上下拖动 / 按住列标题左右拖动                      |
| 全选 / 复制 / 复制含表头 / 粘贴 / 清空 | `Ctrl+A` / `Ctrl+C` / `Ctrl+Shift+C` / `Ctrl+V` / `Delete` |
| 移动选中 / 编辑选中单元格              | 方向键 / `Enter`                                           |
| 预览面板：换行 / 应用 / 还原           | `Enter` / `Ctrl+Enter` / `Esc`                             |
| 切换标签页                             | `Ctrl+Tab` / `Ctrl+Shift+Tab`，`Ctrl+1…9`                  |
| 右键菜单                               | 单元格上点右键；行号右键插入 / 删除 / 隐藏行；点列标题插入 / 删除列 |
| 关闭弹层 / 取消选中                    | `Esc`                                                      |

macOS 上 `Ctrl` 对应 `⌘`。

## 从源码构建

需要 Rust stable（Windows 上为 MSVC 工具链）：

```bash
cargo build --release
./target/release/RustCSV.exe [file1.csv file2.csv ...]
```

- `--demo`：打开内置示例数据；环境变量 `RUSTCSV_LIGHT=1` 以浅色主题启动，`RUSTCSV_LANG=en` / `zh` 指定界面语言
- 测试：`cargo test --workspace`

**macOS**：macOS 程序只能在 Mac 上编译（需要苹果的 Metal 着色器编译器和链接工具）。推送 `v*` 标签时，GitHub Actions（`.github/workflows/release.yml`）会自动编译 Windows 与 macOS 版本并发布到 Release；也可以在 Mac 上执行：

```bash
xcode-select --install                                           # 命令行工具
curl --proto '=https' --tlsv1.2 -sSf https://sh.rustup.rs | sh   # Rust
bash scripts/bundle_macos.sh                                     # 生成 target/macos/RustCSV.app、.dmg、.zip
```

<details>
<summary>性能基准与界面回归脚本</summary>

- 大文件基准：`RUSTCSV_BENCH=<只读大文件> RUSTCSV_BENCH_SAVE=<可写副本> cargo test --release -p rustcsv-core bench_big -- --ignored --nocapture`
- 启动耗时：`python scripts/bench_startup.py target/release/RustCSV.exe`；进程内存采样：`python scripts/bench_memory.py <exe> <csv>`
- 与其他软件对比：`python scripts/gen_bench_csv.py` 生成测试数据，`python scripts/bench_compare.py <rustcsv|excel|vscode> <csv>`
- 界面回归（Windows）：`scripts/verify_ui.py`、`verify_select.py`、`verify_scroll.py`、`verify_close.py`、`verify_rows.py`（行列增删 / 拖动排序 / 另存为 / 导出，需要 `pip install pywinauto`），截图输出到 `target/uishots/`

</details>

## 代码结构

| 文件                                                                | 职责                                                                                                                                                                                          |
| ------------------------------------------------------------------- | --------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------- |
| `src/main.rs`                                                       | 入口（release 下 `windows_subsystem = "windows"` 无黑框）                                                                                                                                     |
| `src/theme.rs`                                                      | 设计令牌：深/浅两套 `Palette`、布局尺寸常量、`Theme` 全局状态                                                                                                                                 |
| `src/icons.rs`                                                      | 内嵌 Lucide 风格 SVG 图标（按颜色着色的 alpha 蒙版）与内嵌 PNG 品牌 Logo                                                                                                                      |
| `core/src/lib.rs`（`rustcsv-core` 包，程序内以 `crate::data` 引用） | 数据层：mmap + 分块行索引（并行建索引、流式推送）、零拷贝字段解析、覆盖层编辑、并行搜索/筛选/排序（字节预筛 + 归并排序）、按原字节保存、编码/分隔符探测、界面语言（i18n）、示例数据、单元测试 |
| `src/document.rs`                                                   | 每个标签页的文档状态：视图顺序（未筛选时不存数组）、行缓存、筛选/排序参数、隐藏列、列宽、撤销重做栈、保存后切换映射                                                                           |
| `src/settings.rs`                                                   | 用户设置（界面语言、深 / 浅主题）的读取 / 保存，首次启动跟随系统；保存在系统应用配置目录的 `RustCSV/settings.ini`                                                                             |
| `src/input.rs`                                                      | 通用文本输入组件（IME、选区、复制粘贴、Enter/Esc 事件）；`multiline()` 多行模式：软换行、纵向滚动与滚动条、上下键、按行裁剪绘制                                                               |
| `src/app.rs`                                                        | `CsvViewer` 视图：标题栏（含窗口按钮）、可滚动标签栏、工具栏、虚拟表格、滚动条、可拖拽 / 可编辑预览面板、状态栏、弹层与对话框                                                                 |
| `assets/rustcsv.svg`                                                | 品牌 Logo 矢量源文件                                                                                                                                                                          |
| `assets/logo.png`                                                   | 由 `assets/rustcsv.svg` 栅格化的品牌 Logo（96×96，界面内使用）                                                                                                                                |
| `assets/icon.ico`                                                   | 同一 Logo 生成的多尺寸图标（16–256），由 `build.rs` 嵌入 exe 资源                                                                                                                             |
| `build.rs` / `assets/rustcsv.rc`                                    | 构建脚本：Windows 下通过 `embed-resource` 把图标写入可执行文件                                                                                                                                |
| `assets/icon.icns` / `assets/macos/Info.plist`                      | macOS 图标（`scripts/make_icns.py` 生成）与应用包配置（含 CSV「打开方式」关联）                                                                                                               |
| `scripts/bundle_macos.sh`                                           | 在 Mac 上编译并打包 `.app` / `.dmg` / `.zip`                                                                                                                                                  |
| `.github/workflows/release.yml`                                     | 推送 `v*` 标签时自动编译 Windows + macOS 并发布 Release                                                                                                                                       |

## 已知限制

- 文件被映射期间请勿用其他程序截断或改写它（内存映射的通用限制，可能导致读取异常）；本程序自己保存时会先写临时文件再替换，不受影响。
- 排序会为参与排序的每行生成一个排序键（最多 256 字符），几亿行排序时这部分内存与耗时随行数增长。
- 行号列按行数自动加宽（上千万行也能完整显示），单条记录不能超过 4GB；Windows 上保存依赖系统支持替换仍被映射的文件（Windows 10 及以上）。
- 第一次插入 / 删除 / 移动行时会生成一份行顺序表（每行 4 字节，2500 万行约 100MB），撤销记录只存操作本身。含行列结构修改的保存需要按新顺序整表重写，大文件会比只改单元格的保存慢；保存后行列结构的撤销记录会清空。
- 按列排序时不能拖动行号调整顺序（显示顺序由排序决定），请先取消排序；搜索 / 筛选 / 隐藏行状态下可以拖动，按目标位置前后的可见行换算到文件中的位置。

## 许可证与致谢

本项目以 [MIT License](LICENSE) 开源。

- UI 框架：[GPUI](https://github.com/zed-industries/zed)（Zed 编辑器的 GPU UI 框架，Apache-2.0），通过 `gpui-unofficial` 发布包引入
- 图标：[Lucide](https://lucide.dev)（ISC License）
- CSV 解析测试对照：[csv](https://github.com/BurntSushi/rust-csv)（MIT / Unlicense）