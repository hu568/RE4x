# Changelog

## v3.0.0 (2026-12-19)

### ✨ 新功能

- **Native Shell + Rust 重写**：桌面应用由 Python(pywebview)+HTML 重写为 NSH 0.10.1 原生应用——TSX 界面（内嵌 QuickJS 执行，Win32 原生窗口 + Direct2D 绘制，不依赖 WebView2/浏览器），业务核心为随应用编译的 Rust 原生模块 `app/ext/re4x-native`（nshm，`nsh-core 0.10.1`）。发布产物为 `RE4x SD Enhance.exe` + `nsh/` 的便携目录，运行时不需要 Python、Node、.NET 或网络
- **原生界面与四页工作流**：保留中文界面、WinUI 风格与单张图片 / 批量处理 / 目录批量 / 视频处理四页；四页共享放大设置（1–8x 比例或目标尺寸、contain/cover、第二模型混合、输出格式随页面切换）；全部改用 NSH 原生基元（View/Text/Scroll/Image/Input/Slider/Switch/Combobox/Dialog/InfoBar 等）与 NSH 样式/主题令牌，不引入 React/Vue/DOM/HTML；深浅主题跟随系统并可手动切换，选择经 NSH Storage 持久化
- **原生文件与结果操作**：图片/视频/目录/另存为对话框改由 Rust `rfd` 提供；新增拖拽（`onFileDrop`，前后端共用同一份扩展名列表，GIF 不再被当作图片输入）与图片预览；结果卡片保留「打开 / 所在文件夹 / 另存为…」，另存为改为直接复制到对话框选定的完整目标文件路径；「关于」保留 GitHub 链接（NSH `openUrl` 交系统默认浏览器打开）与复制链接反馈，日志只显示相对路径 `logs/sd-enhance.log`
- **任务与进度模型重构**：任务状态固定为 `queued | running | succeeded | failed`，进度阶段改用 `Stage` 枚举再映射中文文案（取代 `upscaling_frame_204` 这类字符串解析）；最多保留 100 个任务，超限只淘汰最早完成的并清理其结果缓存；结果与临时文件继续放在 `TMP/`
- **启动自检与子进程托管**：启动即检查引擎、ffmpeg、模型并给出可操作的中文提示；子进程统一用参数数组直接启动（不经 shell、无控制台窗口），同时排空 stdout/stderr，Windows Job Object 在超时或应用退出时结束整棵进程树；引擎调用仍由全局 GPU 锁串行化
- **日志与缓存保持并加固**：`logs/sd-enhance.log`（每日午夜轮转保留 7 天）记录启动、任务生命周期、子进程命令与失败 stderr 尾段；清理缓存只清 `TMP/` 内容、不跟随链接，有任务运行时拒绝（`tasks-running`）；`RE4X_HOME` 可覆盖应用根目录，打包时默认取 exe 所在目录
- **新构建与发版工具链 `xtask/`**：独立 Rust 二进制提供 `check`（`nsh check app`）、`test`（`nsh test app`）、`package [--skip-build]`、`version [X.Y.Z] [--build N]`；`package` 调 `nsh package app --target windows` 后组装 `release/RE4x-SD-Enhance-v<version>/`（应用 exe 与 `nsh/` 在根，原样复制 `tools/` 与文档），用 zip crate（deflate）打出顶层目录统一的发行 zip；打包时核对 tools 哈希基线，打印大小与 sha256，并回读 zip 逐条校验条目名
- **测试体系更新**：TSX 无头 UI 测试（`nsh test app`）覆盖四页切换、校验提示、任务中禁重复提交、进度阶段文案、结果动作、清理缓存被拒/成功、关于、主题持久化、单图/视频槽分离与拖拽扩展名；Rust 侧有纯逻辑单元测试与真实引擎/ffmpeg 集成测试（`app/ext/re4x-native/tests/real_assets.rs`，无 mock）；`xtask` 自身带单元测试与 CLI 测试

### 🛠 修复

- **单图与视频槽位串用**：旧界面两类文件共用一个变量，切换页面可能残留另一页的文件；新界面使用相互独立的槽位
- **GIF 可拖入却无法处理**：前端选择/拖拽与后端校验统一读取 `AppInfo` 的同一份扩展名与格式列表（图片 `.jpg .jpeg .png .webp .bmp .tiff`，视频 `.mp4 .webm .avi .mov .mkv`；图片输出 png/jpg，视频输出 mp4/mov/gif）
- **移除 .NET / WebView2 启动链**：不再依赖 .NET Framework 4.8、WebView2 与 pythonnet 重试逻辑；工具缺失由启动自检返回可操作的中文问题列表，而不是窗口崩溃
- **保留 v2.x 已修复的行为并等价迁移**：模型基名折叠导致静默黑帧（真实文件干解析）、批量/目录忽略尺寸模式、视频尺寸模式奇数宽高导致 libx264 失败（最终宽高取偶数且 ≥2）、错误日志只截头部而丢失真实报错（保留 stderr 尾段）、超大源图不再受 Pillow 像素上限限制（Rust 侧仅读文件头）等

### 📜 合规

- 移除 Python 实现（`server/`、`server/tests/`、`package_release.py`）及 pywebview、WinUIonWeb CSS 等仅属于旧网页界面的依赖；发行包不再包含 Python 运行时或 WebView 资源
- 工具链固定为 NSH **0.10.1** 与 Rust **1.97.0**（MSVC）+ Windows SDK；`app/nsh.json` 声明 `nsh: ">=0.10.1, <0.11"`，`nsh.lock` 锁定扩展依赖版本
- `tools/`（`ffmpeg.exe`、`realesrgan-ncnn-vulkan.exe`、`vcomp140.dll`、`models/`）继续原样分发，不重编译；`xtask package` 逐个核对 sha256 与 `PLAN/tools-baseline.sha256`（内置副本 `xtask/tools-baseline.sha256`）一致后才写入发行包
- 新增第三方组件 Native Shell (NSH)（Apache-2.0，https://nsh.dev）作为界面框架与随包运行时；Real-ESRGAN(BSD-3)、FFmpeg(LGPL/GPL)、ncnn(BSD-3)、glslang(BSD-3)、RE+SPANV2(NTIRE2026) 等原有组件许可不变
- 应用本身不发起网络请求，不提供 HTTP 服务、不监听端口；仅「关于」中的 GitHub 链接经系统默认浏览器打开；构建工具链首次使用 NSH 时下载 TypeScript 编译器属于开发期行为，不是运行时依赖

## v2.5.0 (2026-10-14)

### ✨ 新功能

- **关于页加入 GitHub 仓库链接**: 「关于」对话框新增仓库行——链接按钮通过新增的 `GuiApi.open_external(url)` 交给系统默认浏览器打开（WebView2 直接跳转会把 GUI 窗口整个换成网页），旁边附「复制链接」按钮（`navigator.clipboard`，成功/失败用 InfoBar 提示）；`open_external` 只接受 `http/https`，其余一律拒绝
- **启动默认模型固定为 R-ESRGAN 4x+ Anime**: 默认模型由 `server/models.py` 的 `DEFAULT_MODEL`（`realesrgan-x4plus-anime`）唯一提供，GUI 启动时经新增的 `GuiApi.get_default_model()` 预选下拉框，`core.parse_params` 的兜底同源——此前下拉框只是列表排序中的一项、与后端兜底是两个各写一份的字面量。用户删掉该模型时自动回退到第一个可用模型

### 🛠 修复

- **关于页泄漏用户安装绝对路径**: 发行版不应把 `D:\CODE\RE4x\logs\sd-enhance.log` 这类本机绝对路径显示在界面上。`get_log_path()`（返回绝对路径）改为 `get_log_rel_path()`，只对外给出相对程序根的 `logs\sd-enhance.log`；原先的「贴日志排查」入口改由「打开日志文件夹」按钮承接（绝对路径只在 Python 侧解析，不进 DOM）

## v2.4.0 (2026-10-12)

### ✨ 新功能

- **应用图标（Win11 Fluent「像素重生」）**: 新增 `design/icon/` 设计资源目录——蓝青渐变底板上，低分辨率像素块沿对角线逐级放大、汇入高清照片卡片；`icon.svg` 矢量源 + `design_brief.json` + 16/32/48/64/128/256/1024 多尺寸透明 PNG + 6 帧 `.ico`（`render_transparent.py` 矢量直渲染透明底、`build_assets.py` 组装 ico 与预览图）。图标已接入 `build.spec` 与 `app.py`，**exe 文件图标与 pywebview 窗口标题栏图标均已内嵌**
- **导航底部「清理缓存」**: 导航窗格「关于」上方新增清理项——二次确认对话框后清空 `TMP/`，成功/拒绝用 InfoBar（success/warning）提示；有任务运行中时拒绝（`error=tasks-running`），`clear_cache()` 返回 `{success, freed_bytes, error}`
- **默认放大目标 2x → 4x**: 四个功能页默认倍率由 2x 提升为 4x（模型原生倍率，减少二次 lanczos 缩放损失）

### 🛠 修复

- **批量 / 目录任务忽略尺寸模式**: 选「按目标尺寸」（width/height/crop）时，单图任务正确缩放到目标尺寸，但批量与目录任务仍按比例放大——`_compute_dimension_upscale()` 的计算结果没有传到批量/目录管线。现在单图 / 多文件 / 目录三条路径共用同一套尺寸换算（contain 适应 / cover 裁剪一致），新增回归测试覆盖批量与目录的尺寸模式

## v2.3.0 (2026-09-27)

### ✨ 新功能：WinUI 11 风格界面重构

- **WinUIonWeb 样式层**: 桌面 GUI 重构为 WinUI 11 风格，样式取自开源项目 [WinUIonWeb](https://github.com/Furry-Xiyi/WinUIonWeb)（**GPL-3.0**，仅取其 CSS——主题令牌 + 控件样式），不引入 Vue / 任何前端框架；交互（下拉弹层、滑条、开关、导航指示条、对话框）由原生 JS 实现，pywebview + WebView2 架构与 js_api 契约零改动
- **NavigationView 导航布局**: 左侧导航窗格（汉堡按钮收起、内容区左上角一键展开、选中项指示条）+ 右侧内容区（WinUI 式页面标题、切换入场动画）
- **设置区改为 Windows 11 设置卡片**: 放大模型、模式、倍数、混合、输出格式等排入 SettingsCard；控件换新——ComboBox 弹层（含选中胶囊）、Slider、ToggleSwitch、InfoBar、进度条 + 忙碌圈、关于页改为 ContentDialog
- **深浅主题**: 跟随系统（prefers-color-scheme），导航底部「深色模式」开关手动切换，localStorage（`re4x-theme`）持久化
- **拖拽 & 卡内预览**: 支持文件拖放到选择卡片，卡片内即时预览（<512KB base64），导航窗格收起带动画
- **零额外依赖**: 图标使用系统自带 Segoe Fluent Icons / Segoe MDL2 Assets 字体，发行包体积基本不变

### 🛠 修复

- **模型基名折叠导致静默黑帧**: 下拉框展示折叠基名（如 `realesr-animevideov3`），引擎与 ffmpeg 滤镜都直接拼接 `<基名>.param/.bin`，磁盘实际文件是 `realesr-animevideov3-x4` → 模型加载失败（滤镜端表现为**静默黑帧**）。新增 `resolve_model_param()` 把基名映射回磁盘真实 .param 干，`parse_params` 后供引擎与滤镜共用
- **滤镜端模型加载失败即报错退出**: 不再带着未加载的模型继续跑，初始化失败直接退出并给出明确错误
- **WinUIonWeb 许可标注**: GPL-3.0（原误标 MIT），版权与来源声明修正

## v2.2.0 (2026-08-14)

### ✨ 新功能：FFmpeg 滤镜链内嵌 Real-ESRGAN（issue #3）

- **realesrgan 滤镜**: 把 Real-ESRGAN（ncnn-Vulkan）编进自构建 ffmpeg 的 libavfilter（新增 `ffmpeg-realesrgan/` 源码目录：`vf_realesrgan.c` 滤镜 + extern "C" 桥接 + RE+SPANV2 引擎实现），一条命令完成视频放大：`ffmpeg -i in.mp4 -vf "realesrgan=model=...,scale=..." -c:v libx264 out.mp4`
- **消除中间帧**: 视频管线从「抽帧 → 引擎逐帧放大 → 合成」两步改为**单进程单命令**——帧在滤镜链内以 AVFrame 指针传递，零中间文件、零二次磁盘 IO、不再反复拉起引擎子进程（长视频不再产生几十 GB 临时帧）
- **自动回退**: `server/core.py` 启动时探测 `ffmpeg -filters`，无 realesrgan 滤镜（如 gyan 备选版 ffmpeg）自动回退旧两步管线，向后兼容
- **进度可见**: 单遍管线解析 `ffmpeg -progress`（out_time_us 对照源时长），GUI 进度条照常更新
- **视频尺寸**: scale 模式改为滤镜表达式 `trunc(iw*S/8)*2`（模型 4x 输出直接按比例缩放，顺带修复旧管线 scale 模式奇数尺寸会导致 libx264 报错的隐患）
- **构建**: `tools/build_ncnn.sh`（MinGW 静态 libncnn.a + Vulkan）+ `ffmpeg-realesrgan/build_filter.sh`（注册滤镜 + configure + make）；链接要点：`--extra-libs` 含 `-lstdc++` 触发 C++ 链接器，`-static` 与 MinGW import lib 冲突改为 `-static-libgcc -static-libstdc++`（vulkan-1.dll 为 Windows 系统库）
- **测试**: 新增滤镜探测断言 + 单遍管线零中间帧目录回归测试；全部视频端到端测试（mp4/mov/dimension）改走新管线自动验证

## v2.1.6 (2026-08-14)

### 🛠 修复

- **视频输出格式 AVI → MOV**（[issue #2](https://github.com/hu568/RE4x/issues/2)）: 原 `avi` 选项形同虚设——合并逻辑 `out_ext = 'gif' if output_format == 'gif' else 'mp4'` 把非 gif 一律输出为 `.mp4`，UI 却提供 avi 选项，功能与界面不一致。现将视频输出格式改为 `mp4 / mov / gif`：合并逻辑简化为 `out_ext = output_format`，MOV 复用 MP4 合并命令（libx264 + yuv420p + 音频 copy），ffmpeg 按 `.mov` 扩展名自动选择 mov muxer；AVI 源视频的读取（demuxer 白名单）保留不变
- **ffmpeg 白名单显式补 mov muxer**: configure 增加 `--enable-muxer=mov` 并重新构建最小版（mov 与 mp4 同源 `movenc.c`，此前随 mp4 一并注册，此次显式化以自文档化；体积不变约 7.5MB）
- **测试与文档**: 新增 MOV 视频端到端回归测试（真实引擎 + 抽帧验证容器可解码）；`test_parse_params_video_formats` 断言同步为 mp4/mov/gif；README / TOOLS.md / ffmpeg-features.md / AGENTS.md 同步更新

## v2.1.5 (2026-08-08)

### 🛠 修复

- **视频尺寸模式奇数宽高导致合并失败**（[issue #1](https://github.com/hu568/RE4x/issues/1)）: 尺寸模式（contain/crop）计算最终尺寸时只做 `round()`，可能得到奇数宽高（如 `round(960×2.2222)=2133`），而 libx264 + yuv420p 要求宽高为偶数，视频帧合并报 `width not divisible by 2` 失败。现在 `_compute_dimension_upscale()` 将最终宽高向下取整为偶数（`max(2, n & ~1)`），单图 crop 分支同步使用取偶后的尺寸（奇数目标输出与用户设定最多差 1px，属有意行为，保证任意尺寸模式结果均可直接编码）
- **错误日志截断丢失真实报错**: 帧提取/合并失败时 stderr 用 `[:500]` 截断头部，ffmpeg banner 占满后真正的报错行（如 `width not divisible by 2`）被截掉。改为 `_ffmpeg_error()` 保留 stderr 尾部

## v2.1.3 (2026-08-07)

### 🛠 修复

- **coreclr 回退**: `_ensure_dotnet()` 此前 netfx 加载失败会直接弹窗退出，**堵死了 pywebview 自带的「netfx 失败 → 自动切 coreclr」回退机制**。现在改为：netfx 重试 2 次失败后自动切 `PYTHONNET_RUNTIME=coreclr` 再试 2 次，都失败才弹窗。实测 `Failed to resolve Python.Runtime.Loader.Initialize`（netfx 解析 Python.Runtime.dll 失败）场景下，coreclr 回退可正常启动

## v2.1.2 (2026-08-07)

### 🛠 修复

- **pythonnet 加载自动重试**: `_ensure_dotnet()` 中 `import clr` 失败时**自动重试一次**（间隔 2 秒）。此前「解压后立刻双击」或杀软瞬时扫描锁定 DLL 会导致偶发启动失败——这类瞬时锁 1-2 秒即释放，重试后通常直接成功，不再弹窗打扰

## v2.1.1 (2026-08-07)

### 🛠 修复

- **启动自检（.NET 环境）**: 新增 `_ensure_dotnet()`——启动时检测 .NET Framework 版本（需 4.7.2+，读取注册表 Release 值）并预加载 pythonnet（`import clr`）。此前若 .NET 组件缺失/过旧，`webview.start()` 会以晦涩的 traceback 崩溃（`Failed to resolve Python.Runtime.Loader.Initialize`）；现在会弹出明确的中文提示框（附 .NET Framework 4.8 下载指引）并记录日志，不再裸报错
- **文档**: README 补充系统要求（Win10/11 + .NET Framework 4.8 + WebView2）；RELEASE_INFO 版本号更新

## v2.1.0 (2026-08-07)

### ✨ 新功能：SPANV2 引擎与模型

- **SPANV2 引擎**: 引入子项目 RE+SPANV2（NTIRE2026）的引擎源码到 `engine-src/`——Real-ESRGAN-ncnn-vulkan 改造版（`WITH_LAYER_convolutiondepthwise` + prepadding=16），配套编译产物替换 `tools/realesrgan-ncnn-vulkan.exe`（5.9MB → 6.4MB）
- **spanv2 模型**: 新增 `tools/models/spanv2`（NTIRE2026 Efficient SR，param + bin 仅 0.5MB），GUI 模型下拉自动探测并显示 "SPANV2 (NTIRE2026)"；实测 220×220 → 440×440 放大成功
- **测试**: `test_models` 增加 spanv2 检测断言（≥3 模型）
- **文档**: README 下载指引改为「自构建 SPANV2 引擎 / 原版引擎」双方案；TOOLS.md 记录 spanv2 与引擎更新；`.gitignore` 忽略引擎 .bak 备份

### 📜 合规

- **GPL 合规记录**: `tools/ffmpeg-features.md` 记录 libx264 具体版本（MSYS2 0.165.r3222）与 zlib 外部依赖、对应源码获取途径，说明本项目代码不构成衍生作品

## v2.0.0 (2026-08-06)

### 🎨 重写 GUI：Web 版 → 桌面应用

- **pywebview 桌面壳**: 替代 Flask + 浏览器架构，原生窗口 + 系统 WebView2 渲染，双击 exe 即用（无需浏览器、无需 HTTP）
- **全新前端**: `server/ui/index.html` 重写为桌面风格（侧边导航 + 卡片布局 + 原生文件对话框），通过 `window.pywebview.api.*` 桥接 Python
- **架构重构**: 删除 `routes.py` / `main.py` / Flask 依赖，业务逻辑抽取为 `server/core.py`（`UpscaleService` + `TaskManager`），新增 `gui_api.py` 桥接层
- **本地路径直读**: 不再上传文件，直接处理本地路径，去掉 50MB 上传限制与 MIME 校验
- **模型加载竞态修复**: pywebview 的 `js_api` 异步注入，前端初始化改为监听 `pywebviewready` 事件（此前立即执行会导致模型下拉框永远为空）
- **exe 放根目录**: 打包输出到项目根目录（`sd-enhance-server.exe` + `_internal/` 与 `tools/` 平级），解压即见、双击即用；删除 `start.bat`；frozen 路径解析改为「exe 同级」（dev 模式按文件位置推导项目根，任意 cwd 启动都正确）
- **视频格式修复**: `parse_params` 曾把非 png/jpg 的 `output_format` 静默改写成 `'png'`，导致视频任务报荒谬的「Unsupported output format: png」——改为按任务类型白名单校验（图片 png/jpg，视频 mp4/avi/gif），格式不再被篡改
- **ffmpeg 9.0 兼容**: 视频提取帧改用 `-fps_mode cfr`（9.0 移除了 `-vsync`，旧参数会导致提取必然失败）
- **端到端视频测试**: 新增真实 mp4 放大测试（提取→4x→缩放→合成），此前测试无视频成功路径、两个 bug 均未被覆盖
- **视频按尺寸修复**: 视频任务此前忽略 width/height（`target_scale` 为空时静默退回 2x），现完整支持按尺寸模式——contain 等比缩放、cover 缩放后居中裁剪，均有真实视频端到端测试
- **运行日志**: 新增 `server/logutil.py`，每次启动自动写 `logs/sd-enhance.log`（每日轮转保留 7 天），记录启动信息、任务生命周期、引擎/ffmpeg 子进程命令与失败 stderr；GUI「关于」弹窗显示日志路径，dev/测试环境同样写日志
- **子进程无窗口**: 新增 `server/procutils.py`，所有 ffmpeg/引擎子进程调用统一走 `popen()`（Windows 下自动加 `CREATE_NO_WINDOW`）——修复 GUI 使用时反复弹出空命令行终端的问题（共 9 处 Popen 全覆盖）
- **ffmpeg 自构建**: 发行 ffmpeg 换为自构建白名单最小版（ffmpeg 9.0 全静态，仅本项目所需组件），`tools/ffmpeg.exe` 103M → **7.5M**；发行 zip 降至约 62MB（详见 [ffmpeg-features.md](tools/ffmpeg-features.md)）

### 📦 缩小发行包体积

- **精简 ffmpeg**: 全功能构建（295MB）→ gyan.dev essentials 精简构建（约 105MB）
- **模型精简**: 移除 `realesr-animevideov3` 系列（3.7MB），发行包仅保留 `realesrgan-x4plus` + `realesrgan-x4plus-anime`
- **移除调试运行库**: 删除 `vcomp140d.dll`
- **打包瘦身**: 移除 Flask/Werkzeug/cryptography 依赖，`build.spec` 改用 `collect_all('pywebview')` + `console=False`
- **默认模型调整**: `realesr-animevideov3` → `realesrgan-x4plus-anime`

### ✅ 测试

- `test_routes.py`（Flask API 测试）重写为 `test_core.py`（`UpscaleService` 测试：参数校验/单图管线/批量/目录/视频/zip），覆盖保持

### 📝 文档

- README / AGENTS.md 全面更新为新架构；修正 AGENTS.md 中"二进制已追踪"的过时描述

## v1.0.1 (2026-08-05)

### 🔒 安全加固

- **修复路径穿越漏洞**: `/api/results/<task_id>/...` 端点增加严格 task-id 格式校验（8 位十六进制）与 `os.path.commonpath` 目录边界检查，杜绝通过编码分隔符读取任意文件 (#380b6e6)
- **上传文件名清洗**: 保存上传文件前对文件名做 `basename` 处理，路径分隔符/穿越组件不再进入保存路径 (#380b6e6)
- **前端自 XSS 防护**: Web UI 中文件名、错误消息等用户可控内容插入 DOM 前统一转义 (#380b6e6)

### 🛠 修复

- **GPU 并发锁**: 视频帧批量放大期间全局锁覆盖整个引擎执行期，避免与单张请求并发抢占 GPU (#380b6e6)
- **参数校验**: 所有端点的 `scale`（0.1–8）与 `mix_ratio`（0–1）统一校验，拒绝非法/NaN/越界值返回 400 而非 500 (#380b6e6)
- **文档修正**: `/api/upscale/dir` 说明如实声明按设计可处理任意本地目录，避免误导 (#380b6e6)

### ✅ 测试

- 新增路径穿越、参数校验、NaN 拒绝等 10 个回归测试，完整套件 56 项全部通过 (#380b6e6)

## v1.0.0 (2026-06-27)

### ✨ 新功能

- **Flask 后端服务**: 实现完整的放大 API 路由、任务管理、统一放大管线 (#7db779c)
- **Web UI**: 基于真实 API 驱动的四标签页界面 — 单张/批量/目录/视频处理 (#7752e81)
- **统一放大管线**: 模型固定 4x → ffmpeg Lanczos 缩放到目标，支持 1x-8x 及精确尺寸 (#7db779c)
- **视频处理**: 提取帧 → 逐帧 AI 放大 → ffmpeg 合成（保留原音频）(#7db779c)
- **双级放大器混合**: 通过 ffmpeg blend 滤镜混合两个模型的放大结果 (#7752e81)
- **自动模型探测**: 扫描 `tools/models/*.param` 动态加载可用模型 (#6f862ec)
- **一键启动脚本**: `start.bat` 自动检测开发/生产模式并打开浏览器 (#46f449f)
- **PyInstaller 打包**: `build.spec` 配置，支持构建独立 exe 分发 (#664c5bc)
- **图片缩放/裁剪**: 统一管线第二步，支持 cover（裁剪）和 contain（适应）模式 (#664c5bc)

### 🛠 工程化

- **测试套件**: pytest 集成测试覆盖 engine/mixer/routes/resizer (#46f449f)
- **打包脚本**: `package_release.py` 自动构建并打包发行 zip (#664c5bc)
- **GPU 并发锁**: `threading.Lock` 确保同一时间只有一个引擎进程运行 (#7db779c)
- **路径感知**: 开发模式（python main.py）和生产模式（PyInstaller exe）自动切换路径 (#6f862ec)

### 🐛 修复

- **start.bat 编码**: 修复 GBK 编码兼容性和 CMD 语法（goto labels 替代 else if）(#4be8a1d)

### 📦 依赖

- Real-ESRGAN ncnn Vulkan — AI 图片放大引擎（需自行下载）
- FFmpeg — 视频处理、图片缩放/裁剪/混合（需自行下载）
