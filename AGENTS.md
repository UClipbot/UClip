# UClip 私有文档同步

处理私有文档前先读工程根目录的 [doc.md](doc.md)。UClip 的项目 ID 为 `uclip`。按本次指定的路径和方向同步，Git 已跟踪的文档（包括本文件）走 Git 流程。旧 Windows Document-sync 上传路径已退役。完成后分别列出已拉取、已推送和仍有冲突的文件路径。

# UClip 开发分工

在本机从仓库根目录运行 `codex --dangerously-bypass-approvals-and-sandbox`。Codex 在设计和代码审查阶段分别调用 `agy --dangerously-skip-permissions --print '<设计或审查指令>'`。Agy 只读分析并给出建议，所有代码改动由 Codex 完成。

1. **Agy 负责设计。** Codex 提供用户需求、现有行为和已知问题，Agy 制定方案，明确改动范围、需要保留的行为和验收条件。
2. **Codex 负责实现和修复 Bug。** Codex 根据方案编写代码，补充测试，并按验收条件验证改动。
3. **Agy 负责代码审查。** 实现完成后，Codex 将需求、设计、实际改动和测试结果交给 Agy。Agy 按下文规则独立审查，指出问题、影响和修复建议。
4. **Codex 负责修复和最终验证。** Codex 核实审查意见，修复确认的问题，运行回归测试并验证最终结果。

# UClip 代码审查规则

1. 先理解改动目的。结合需求、改动说明和现有行为，明确要解决的问题、预期结果以及需要保留的行为。
2. 对照业务逻辑审查实现。从实际入口追踪受影响的流程，验证正常场景、边界条件和失败后的行为，确认实现符合预期。

# UClip 推送前性能验证

仅在准备执行 `git push` 时，使用同一环境和同一组 10,000 条代表性历史记录，按实际使用路径对比远端目标分支的最新版本与本地待推送版本的关键操作耗时和响应，确认达到已有性能目标且无明显回退。记录对比的提交、测试场景、结果及未验证的操作和原因。日常开发、审查和本地提交无需执行这项对比。

# UClip 发布规则

## 开始发布

- 只有用户明确要求发布时才推送发布标签。先审查并提交本次要打包的改动，再将 `main` 与 `origin/main` 同步。确认工作区干净，并确认要打包的改动包含在当前 `main` 中。
- 未指定版本时，根据已有版本和本次改动选择新的 SemVer 版本。已发布的版本和标签不得覆盖或移动。当前 GitHub 工作流发布预览版安装包。
- 本机需要仓库要求的 Node.js、npm、Rust 和 GitHub CLI。完成 `npm ci`，确认 `gh auth status` 正常，并确认 Git 能推送到 `origin`。从 `main` 运行 `npm run release -- <版本号>`，传入不含 `v` 的版本号。只更新版本并打包时，加上 `--package-only`。

## 版本一致性

- 发布脚本同步更新 `Cargo.toml` 的 `[workspace.package].version`、`package.json`、`package-lock.json` 的顶层及 `packages[""]`、`src-tauri/tauri.conf.json`。
- 用 `cargo update --workspace` 同步 `Cargo.lock` 中所有 workspace crate 的版本。目前是 `uclip-cli`、`uclip-core`、`uclip-desktop` 和 `uclip-runtime`。各 crate 通过 `version.workspace = true` 继承应用版本，CLI 和桌面界面也读取 Cargo 包版本。
- 检查 npm 两处锁定版本、Tauri 版本、Cargo workspace 和所有 crate 的锁定版本完全一致。开发配置继承生产版本。数据库 schema、IPC 契约、同步协议、最低系统版本及第三方依赖版本各自独立，不因应用发布号变动而递增。

## 打包与发布完成条件

1. 发布脚本运行 `npm run check`，以 `Package UClip <版本号>` 为提交标题提交版本改动，并推送到 `main`。明确发起发布时，同时推送指向同一提交的 `publish/v<版本号>` 分支作为发布请求。提升已打包版本时，只推送该发布请求。
2. `UClip CI` 对该提交运行一次检查和打包。打包矩阵覆盖 Linux、Windows 和 macOS Apple Silicon，并检查安装包内 `uclip --version`。使用 `--package-only` 时，打包验证通过即完成。
3. `package.yml` 的发布任务按提交 SHA 等待打包通过并取回产物，再创建指向同一提交的注释标签 `v<版本号>`，发布包含六个发布包和 `SHA256SUMS.txt` 的 GitHub 预览版。发布请求推送后，本地进程退出也不影响 GitHub Actions 继续执行。
4. 发布任务和本地发布脚本均确认 Release 已公开，下载六个发布包及清单并重新计算 SHA-256。向用户报告 Release 链接、版本和提交，以及仍未通过或未执行的验证。

日常 `main` 推送和 PR 运行三平台检查及 Debug 编译。版本提交和手动触发的打包在同一个矩阵中运行检查、构建及验证安装包。

单独检测打包结果时，运行 `npm run release:watch -- <版本号>`。脚本按远端 `main` 中的版本提交及 SHA 跟踪，也支持已有的 `package/v<版本号>` 打包记录。状态有变化才输出，打包失败时返回非零。加 `--once` 可只查询一次。

若提交或推送后的步骤失败，保留同一发布提交。重新运行相同命令可继续跟踪原发布请求。若打包或发布任务失败，查看对应的 Actions 日志，按需先重跑打包任务，再重跑发布任务。保留已推送的发布请求和标签，修复需要改动源码时使用新版本号。

# 文档参考

- 查阅项目文档时，先打开本目录的 [doc.md](doc.md) 获取项目文档入口和 AI 鉴权说明。
