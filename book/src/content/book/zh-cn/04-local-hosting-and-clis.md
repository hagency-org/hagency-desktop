---
lang: zh-cn
chapterSlug: "04-local-hosting-and-clis"
chapter: 4
part: part-1
title: "开启本机托管与接入 4 大编程 CLI"
subtitle: "让你的电脑安全承接 Agent 执行，自动发现已登录的 Codex、Claude Code、Octos 与 Antigravity，且永不拷贝 API 密钥。"
description: "详解本机资源托管（Hosting）初始化、四大本地编程 CLI 的最低版本与自动发现机制、PATH 排查及断开连接边界。"
readingMinutes: 6
tags:
  - Hosting 托管
  - CLI 自动发现
  - Codex
  - Claude Code
  - Octos
  - Antigravity
screenshots:
  - cli-autodiscovery
---

在 Hagency 里，模型推理与文件操作都在**执行电脑**本地发起。如果你想在这台电脑上创建并运行个人 Agent，或者对外共享资源池，第一步是确认两件事：

1. 本机已经为当前账号开启 **资源托管（Hosting）**；
2. 至少安装并登录了一款受支持的本地编程 CLI。

## 1. 开启本机资源托管（Hosting）

点击左侧导航栏 **Agent** 打开工作台，再点右上角的 **Hosting / 资源托管**。

- **首次设置**：如果界面提示当前账号尚未在本机托管，点击 **Set up hosting**，按指引完成浏览器授权，随后点击 **Start hosting service** 启动后台守护进程。
- **后台持久运行**：在 macOS 上，托管服务作为系统 LaunchAgent 运行。**退出 Hagency Desktop 窗口不会中断正在执行的 Agent**，守护进程会继续跑完当前任务并把回复发回房间。
- **非 macOS 平台**：在 Windows / Linux 上，托管服务以应用进程内托管方式运行，关闭客户端前请先确认没有进行中的长任务。
- **停用与多账号提醒**：在 Hosting 页可以随时 **Pause / Resume / Stop hosting**。如果你在同一台电脑用不同账号测试，请勿在非正式实例中反复执行 Hosting Setup，以免替换已安装的正式版托管服务。

## 2. 四大本地编程 CLI 的要求与自动发现

从 `v0.5.0-rc.22` 起，Hagency Desktop 跨 macOS、Linux 与 Windows 统一支持**自动发现本机已安装的编程 CLI 并直接复用登录态**——哪怕你是从访达、程序坞或开始菜单直接双击图标启动（不经过终端 shell），客户端与后台守护进程也能正确找到这些工具。

| 运行时 | 最低版本要求 | 凭据与配置复用方式 | 适用特点 |
| --- | --- | --- | --- |
| **Codex** | `≥ 0.167.0` | 自动复用本机 Codex 登录态；也支持独立登录模式 | 支持实时联网搜索（Live web search）、多 Agent 共享工作区受控写入 |
| **Claude Code** | `≥ 2.1.322` | 先在本机 CLI 完成登录，Hagency 自动发现并提供 Sonnet / Opus / Haiku 别名与推理档位 | 共享或池化运行在隔离环境（macOS Seatbelt / 容器）中执行，不加载宿主私密 hooks |
| **Octos** | 已配置本机 Profile | 自动发现本机全部 Octos Profile（同模型多 Profile 独立保存） | 适合接入本地模型、自定义端点与自有模型路由 |
| **Antigravity (`agy`)** | `≥ 1.5.16`（ACP v1） | 自动复用本机 `agy` 登录态，经 ACP v1 协议运行 | 支持多步骤代码生成与推理档位选择 |

> **零密钥拷贝原则**：你的账号令牌与 API Key 始终留在原 CLI 自己的本地保管库中，Hagency 只保存“当前账号关联了哪个本地运行时”的选择。

## 3. 安装前快速自检命令

在打开 Hagency 新建 Agent 之前，可以在终端里用一分钟确认本机 CLI 的路径和版本是否达标：

```sh
# 检查可执行路径与版本号
which codex && codex --version
which claude && claude --version
which agy && agy --version
```

### 实战避坑：PATH 上出现多个版本的 CLI

在真实测试中，最常见的一个配置问题是：**本机同时装了新旧两个版本的 CLI**（例如全局 `pnpm` 目录里留着旧版 `codex 0.152.0`，而它排在系统 `PATH` 最前面，挡住了较新的版本）。

一旦守护进程优先命中了低于最低版本要求的二进制，新建 Agent 时可能会拒绝使用该配置。解决方法很简单：

1. 运行 `which -a codex`（Windows 下用 `where codex`）查看所有候选路径。
2. 升级排在最前面的版本，或卸载过期的全局旧版包。
3. 回到 Hagency 的 **模型与资源** 或 **编码智能体** 页面点一次刷新，即可立刻识别到新版。

## 4. 连接与断开（Disconnect）的真实含义

在 Agent 详情的 **模型与资源 → 高级设置** 中，可以看到 **Connect my local account** 与 **Disconnect local account**：

- **Connect（连接）**：授权当前 Matrix 账号在 Hagency 中复用本机该 CLI 的已有登录态。
- **Disconnect（断开）**：**只解除**当前 Matrix 账号在 Hagency 中与该 CLI 的绑定关系，**绝对不会**退出你日常终端里的 Codex / Claude Code / Antigravity 登录。
- **按账号隔离**：断开状态按 Matrix 账号独立持久化，你在账号 A 断开了某个 CLI，不会影响账号 B 的配置。

确认本机托管已就绪、至少一个 CLI 版本达标并已登录后，就可以进入 [第 05 章：创建你的第一个个人 Agent](../05-create-first-agent/)，开始第一次真正对话。
