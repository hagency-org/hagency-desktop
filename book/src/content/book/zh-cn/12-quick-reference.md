---
lang: zh-cn
chapterSlug: "12-quick-reference"
chapter: 12
part: part-4
title: "常见场景速查与快捷键参考"
subtitle: "忘记某个入口在哪、某个斜杠命令怎么拼、或者中英文术语怎么对应？一页直接查到。"
description: "汇总常见任务直达路径对照表、桌面端快捷键、聊天室斜杠命令与中英文核心术语表。"
readingMinutes: 5
tags:
  - 速查表
  - 快捷键
  - 斜杠命令
  - 术语对照
---

把这一页加进书签，日常使用 Hagency Desktop 时随查随用。

## 1. 常见任务直达路径

| 我想做什么 | 桌面端入口路径 |
| --- | --- |
| 检查本机是否已托管当前账号 / 启动后台服务 | 侧边栏 **Agent** → 右上角 **Hosting / 资源托管** |
| 创建一个新的个人本地 Agent | **Agent → Agent 管理者 → 我的 Agent → 添加本地 Agent → 新建本地 Agent** |
| 打开某个 Agent 的主人私聊 | **Agent → 我的 Agent → 点开 Agent → Agent 标签 → 打开私聊（Open private chat）** |
| 修改模型、推理强度、联网搜索或工作目录 | **Agent 详情 → 模型与资源（Model & resources）**（保存后重启服务生效） |
| 给某个房间或某个成员单独设 Token 上限 | **Agent 详情 → 限制（Usage & limits）** → 选择「某个 Room」或「Room 中的某个成员」 |
| 开启或关闭「逐个工具询问 / 完全信任」 | **Agent 详情 → 限制（Usage & limits）** → 高风险工具策略 |
| 审批挂起的请求或工具调用 | 聊天内审批卡，或 **Agent 详情 → 服务运行（Service）→ 待审批请求** |
| 新建一个带共享项目文件夹的团队项目 | 聊天列表 **`+` → 创建空间或聊天室… → Agent 空间**（创建时勾选共享项目文件夹） |
| 把已有 Agent 加进讨论房间 | 房间右上角 **聊天信息 → 成员 → 添加 Agent**，或 **Agent 详情 → 添加房间绑定** |
| 开启多人房间「同一话题内自动回复」 | **Agent 详情 → Agent → 高级房间设置 → Room 回复方式** |
| 把本机 CLI 额度发布成共享资源池 | **Agent → 角色下拉 → 资源 Owner → 编码智能体** → 创建并在 **资源池详情** 发布 |
| 申请使用队友共享的资源池 | **Agent → Agent 管理者 → 资源池 → 申请 Agent** |
| 审批外部资源池接入服务器（管理员） | **Agent → 角色下拉 → 服务器 Admin → 审批** |
| 把 Agent 面板弹成独立窗口 / 放回主窗口 | Agent 面板顶栏右侧 **弹出图标** / 独立窗口顶栏 **放回主窗口（Dock back）** |
| 切换账号或添加第二个账号 | **设置（Settings）→ 账号（Account）→ 已保存账号（Saved Accounts）** |
| 备份或恢复端到端加密密钥 | **设置 → 账号 → 加密与恢复（Encryption and recovery）** |
| 导出 Agent 回答为 Markdown 或 PDF | 点击 Agent 回答下方的 **Copy / Forward / MD / PDF** 操作栏 |

## 2. 桌面端快捷键

| 快捷键 | 作用 |
| --- | --- |
| `Cmd/Ctrl + =` | 放大界面缩放比例 |
| `Cmd/Ctrl + -` | 缩小界面缩放比例 |
| `Cmd/Ctrl + 0` | 将界面缩放重置为 `100%` |
| `Enter` / `Cmd+Enter` | 发送消息（跟随 **偏好设置** 中的发送快捷键选项） |
| `↑`（输入栏为空时） | 快速编辑自己发送的上一条消息 |
| `@` | 在输入栏唤起真实成员与 Agent 提及补全列表 |
| `#` | 在输入栏唤起房间补全列表 |
| `Esc` | 关闭浮动下拉菜单、提示气泡、弹窗或多数原生确认页 |
| `Tab` | 在原生确认页按钮和滑块之间切换焦点（滑块聚焦后支持方向键及 `Home` / `End`） |
| `Shift + 点击` | 收到邀请确认弹窗时按住可跳过二次确认 |
| `Cmd/Ctrl + K`（本手册内） | 打开全书快速搜索弹窗 |

## 3. 聊天室斜杠命令

在房间输入栏以 `/` 开头即可使用内置命令；如果要发送字面上的斜杠，请用 `//` 开头：

| 命令 | 说明 |
| --- | --- |
| `/dm @user:server` | 发起或打开与指定用户的私聊 |
| `/invite @user:server` | 邀请用户加入当前房间 |
| `/whois @user:server` | 查看用户会话信息 |
| `/nick <新昵称>` | 修改自己在当前房间的显示昵称 |
| `/me <动作>` | 发送第三人称动作消息 |
| `/notice <内容>` | 发送通知样式消息 |
| `/spoiler <内容>` | 发送点击后才显示的剧透折叠文本 |
| `/plain <内容>` / `/html <内容>` | 按纯文本或 HTML 形式发送消息 |
| `/block @user:server` / `/unblock @user:server` | 屏蔽或解除屏蔽指定用户 |
| `/leave` | 离开当前房间 |

## 4. 核心术语中英文对照表

由于客户端界面同时提供中英文并处于持续完善中，对照下表可以快速对应文档和界面控件：

| 中文称呼 | 英文原文 / 界面文案 | 含义说明 |
| --- | --- | --- |
| Agent 空间 / 项目 | Agent space / Project | 绑定到 Hagency 项目的 Matrix Space，可关联共享项目文件夹 |
| 讨论房间 | Discussion Room | 空间下的实际聊天会话，拥有独立的成员与端到端加密设置 |
| 本地 Agent | Local Agent | 由你自己在当前电脑托管运行的个人 Agent |
| 资源池 | Resource Pool | 资源所有者对外共享的本机模型容量与周期额度 |
| 资源托管 | Hosting | 在本机运行 `owner-daemon` 后台守护进程以承接 Agent 执行 |
| Agent 管理者 / 申请者 | Agent manager / Applicant | 使用本地 Agent 与申请资源池 Agent 的工作台视角 |
| 资源所有者 / 资源方 | Resource Owner | 发布资源池、设置白名单与审批外部申请的工作台视角 |
| 服务器管理员 | Server Admin | 审核资源池准入与查看服务器连接的工作台视角 |
| 主人私聊 | Owner private chat | 创建本地 Agent 时自动建立的一对一私密房间（无需 `@`） |
| 运行控制卡 | Run card | 任务进行中用于查看状态、追加指令或平滑停止的交互卡片 |
| 权限审批卡 | Permission / Approval card | 主人对高风险工具或请求作出「允许一次 / 会话允许 / 拒绝」的结构化卡片 |
| 先用后计费账本 | Postpaid ledger | 启动前检额、任务后按实测用量（含缓存读取）结算的本地账本 |
| 永久停用 / 退役 | Retire permanently | 永久停止 Agent 服务并退出房间，保留 Matrix 身份作历史审计 |
| 未完成请求恢复 | Resume original request | 写操作结果不明时沿用原 `commandId` 幂等核对或重试 |
