# 字体配置说明（双语默认 + 自由自定义）

MidiUnfolder 对画面中的西欧文字与中日文文字采用双字体分流渲染：

- **西欧字体默认 `Nunito`**：英文、数字、Time / Beat 时钟、和弦名称、音轨标签（`Track XX`）、事件日志等默认优先查找 `Nunito`（`Nunito-Light.ttf`、`Nunito-ExtraLight.ttf`、`Nunito-Regular.ttf` 等）。
- **中日文字体默认 `MiSans`**：中文、日文假名与汉字曲名、作者名等默认优先查找 `MiSans`（`MiSans-Light.ttf`、`MiSans-Regular.ttf` 等）。

## 自定义方式

你可以将 `.ttf` 或 `.otf` 字体放入以下任意位置，也可直接指定路径：

1. **放入目录自动发现**：放入项目根目录 `fonts/`、`assets/fonts/`，或安装至系统/用户字体目录；
2. **TUI 交互设置**：进入 `[1] 常规`，在「西欧字体」或「中日文字体」行按 `←` / `→` 切换 `fonts/` 中的字体，或按 `Enter` 输入自定义路径（输入 `auto` 恢复默认）；
3. **`config.toml` 配置**：设置 `general.latin_font_path`（西欧）与 `general.font_path`（中日文）；
4. **命令行覆盖**：传入 `--latin-font <path>` 或 `--font <path>`。
