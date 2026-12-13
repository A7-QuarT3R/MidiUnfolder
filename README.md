# MidiUnfolder

基于 **Rust + Bevy** 构建的浮现式 MIDI 钢琴卷帘分析与视频可视化导出工具。内置交互式终端仪表盘（TUI）、实时 GPU 预览窗口与固定步长离线 MP4 导出管线。

**本项目参照音乐人 [Kashiwade](https://www.youtube.com/@Kashiwade) 的 MIDI 可视化视频风格设计与实现。** 致敬其在视频作品中标志性的视觉语言：按实际演奏触发时刻从左向右舒展的浮现音符线条、四角布局的时间/拍号/和弦分析与事件日志 HUD、左下角按拍展开的打击乐矩阵框线，以及柔和暗调氛围背景。

---

## 灵感来源与致谢

- 画面结构、音符“浮现-收拢”动画逻辑与四角落信息排布均参照 **[Kashiwade](https://www.youtube.com/@Kashiwade)** 的 MIDI 可视化视频风格制作。
- 本仓库仅包含开源程序源码与基础测试夹具，不含受版权保护的个人音频、MIDI 曲目、背景图库及第三方字体二进制。

---

## 核心特性

- **五页式终端交互仪表盘（TUI）**：无参数启动即进入交互界面，包含 `[1] 常规`、`[2] 背景`、`[V] 视觉`、`[K] 打击乐`、`[T] 轨道筛选` 五个设置页，支持目录自动扫描、MIDI 与同名伴奏自动配对以及 `config.toml` 一键保存。
- **浮现式钢琴卷帘与动效预设**：音符在精确演奏时刻向右展开，翻页时统一变细收拢消失；提供多种动效预设，支持自定义浮现速度、爆发锐度、缓动曲率、线条高度与垂直音高间距。
- **Material 3 背景取色与自由调色**：基于 OKLab / OKLCH 色彩空间从背景图片/视频提取协调色板，内置 `Tonal Spot`、`Vibrant`、`Expressive`、`Content`、`Monochrome` 五种 Material 风格预设，支持色块预览、明暗微调以及输入 6 位十六进制色号。
- **双语 HUD 字体路由与自定义字体**：西欧字符（英文、数字、Time / Beat、和弦、音轨日志）默认使用 **`Nunito`**，中日文字符（中文、日文标题与作者等，支持同句中英日混排）默认使用 **`MiSans`**；同时开放通过 TUI、`config.toml` 或 `--latin-font` / `--font` 指定任意自定义 `.ttf` / `.otf` 字体。
- **多级 GPU 高斯金字塔模糊与动态背景**：支持 `gradient`、`solid`、`image` 与 `video`（FFmpeg 解码）四种背景，支持 `0 ~ 200 px` 跨分辨率一致的高斯金字塔模糊、暗部压暗与暗角效果。
- **打击乐可视化面板**：支持从主 MIDI 指定轨道或外挂独立鼓 MIDI，自动识别第 10 通道并按 GM 音高分为 4 种高度矩形线框（`Full` / `Tall` / `Mid` / `Slim`），右侧底部对齐显示鼓轨名称与触发脉冲。
- **分组重复轨道检测与用户筛选**：严格区分「正常音轨组」与「打击乐组」独立分析叠层/重复轨（避免 Drum Kick 与 Bass 跨组误判），由用户自主选择保留或舍弃。
- **多比例预设与固定步长 MP4 导出**：内置 `16:9`、`9:16`、`3:4`、`4:5`、`1:1`、`4:3`、`16:10`、`21:9` 常见比例与 `720p` ~ `4K` 画质档位，离线逐帧通过 `ffmpeg` 管道编码导出无丢帧视频，也支持 `--dump-frame` 导出单帧 PNG。

---

## 环境要求

1. **Rust 工具链**（源码编译需 Rust Edition 2024）。
2. **FFmpeg**：执行离线视频导出（`export`）、使用动态视频背景，以及部分音频时长探测时，需要系统 `PATH` 中包含可执行的 `ffmpeg`（以及可选的 `ffprobe`）。
3. **字体文件**（详见 [assets/fonts/README.md](assets/fonts/README.md)）：
   - 将 `Nunito`（西欧）与 `MiSans`（中日文）系列 `.ttf` / `.otf` 字体放入 `fonts/`、`assets/fonts/`，或安装到系统字体目录；
   - 也可直接在 TUI 或命令行传入任意自定义字体路径。

---

## 快速上手

### 1. 编译与运行交互式 TUI

```powershell
# 编译发布版本
cargo build --release --locked

# 启动交互式 TUI（不传参数默认进入 TUI）
cargo run --release
```

首次运行会在当前目录自动准备 `midi/`、`audio/`、`background/`、`fonts/` 四个工作目录：把你的 `.mid` 放入 `midi/`、伴奏放入 `audio/`、封面图或 BGA 视频放入 `background/`、自定义字体放入 `fonts/` 后在 TUI 中按 `R` 即可刷新列表。

| TUI 常用快捷键 | 功能 |
| --- | --- |
| `1` / `2` / `V` / `K` / `T` | 切换「常规 / 背景 / 视觉 / 打击乐 / 轨道筛选」标签页 |
| `Tab` / `3` / `4` | 在左侧设置与右侧资源列表、色板或轨道列表间切换焦点 |
| `↑` / `↓` / `←` / `→` | 选择条目、调节参数数值、切换预设 |
| `Enter` | 加载选中文件、编辑文本框或触发批处理操作 |
| `P` | 启动 Bevy 实时预览窗口 |
| `E` | 离线渲染并导出 MP4 视频 |
| `D` | 按指定帧序号截取单帧 PNG |
| `I` | 查看当前 MIDI 的音轨与时钟结构分析弹窗 |
| `S` | 保存当前全部设置至 `config.toml` |
| `Q` / `Esc` | 退出输入、关闭弹窗或退出程序 |

### 2. 命令行直接调用

所有参数均可在命令行覆盖 `config.toml`，完整参数列表可通过 `MidiUnfolder --help`、`preview --help`、`export --help` 查看：

```powershell
# 实时预览（指定竖屏 9:16、自定义标题、背景图与字体）
MidiUnfolder preview --midi midi/song.mid --audio audio/song.wav --bg background/cover.png --aspect 9:16 --title "Far in the blue sky..." --artist "Saikoro"

# 导出 60fps 1080p MP4（支持 16:9 / 9:16 / 3:4 / 4:5 / 1:1 / 4:3 / 16:10 / 21:9）
MidiUnfolder export --midi midi/song.mid --audio audio/song.flac --fps 60 --aspect 16:9 --output out.mp4

# 截取第 420 帧单帧 PNG，并分别指定自定义西欧字体与中日文字体
MidiUnfolder export --midi midi/song.mid --dump-frame 420 --latin-font fonts/CustomLatin.ttf --font fonts/CustomCJK.otf --output frame_420.png

# 仅分析 MIDI 结构与某时刻和弦/事件（不打开图形窗口）
MidiUnfolder inspect --midi tests/fixtures/meter-pedal.mid --at 0.6

# 在当前目录生成完整注释的配置模板 config.toml
MidiUnfolder init-config
```

实时预览窗口按键：`Space` 播放/暂停、`←`/`→` 快退或快进 5 秒、`R` 从头重播、`Esc` 关闭窗口。

---

## 时间、轨道与计数约定

- 支持 SMF 0 与 SMF 1 格式，读取全部轨道的速度变化与拍号事件，支持 PPQ 与 SMPTE 时间基准。
- 小节与拍从 `1` 开始计数，显示 Tick 从 `0` 开始（每 MIDI 四分音符固定 `480` Tick）。
- 音域默认排除第 10 通道；实时和弦识别始终排除打击乐，统计包含延音踏板（CC64）并支持 `--chord-window-ms` 回看窗口。
- 导出采用左闭右开帧时钟 `frame / fps`，确保长曲目音画严格对齐。

---

## 构建、测试与第三方许可

`src/core/` 核心分析模块独立于 Bevy，可单独以 `--no-default-features` 编译测试。源码 `vendor/cpal` 随附了修正 Windows WASAPI 线程优先级句柄问题的 CPAL 0.15.3 源码，许可协议见 `vendor/cpal/LICENSE`。

```powershell
# 代码规范检查
cargo clippy --all-targets -- -W clippy::all -D warnings

# 仅测试核心 MIDI/和弦/色彩/时序模块
cargo test --no-default-features --lib

# 运行完整单元与集成测试
cargo test

# 编译正式发布版
cargo build --release --locked
```
