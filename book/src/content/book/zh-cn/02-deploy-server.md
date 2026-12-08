---
lang: zh-cn
chapter: 2
part: part-1
chapterSlug: "02-deploy-server"
title: "部署 Hagency Server（自托管）"
subtitle: "用集成 Rust 服务端 + PostgreSQL 三库与 TLS 反代完成团队私有化部署。"
description: "说明 Hagency Server 集成架构（内嵌 Palpo、Pasion 与管理界面）、Docker 初始化命令、首位管理员创建、资源池配置开关与版本对齐规范。"
readingMinutes: 5
tags: ["部署", "Hagency Server", "Docker", "PostgreSQL", "TLS"]
screenshots: []
---

如果你已经有团队管理员提供好的 Hagency Server 地址，可以直接跳到 [第 03 章：安装 Desktop 与 Pasion 登录](../03-install-and-signin/)。若你需要为团队自托管一套完整的协作与 Agent 协调服务端，请按本章完成部署。

## 1. 部署架构：一个进程，三个数据库

Hagency Server 是集成式 Rust 服务端，已将 **Palpo（Matrix 核心）、Pasion（OAuth / PKCE 认证）与原生管理 Web UI** 打包在单一部署体系中：

| 组件 | 职责 | 关键说明 |
| --- | --- | --- |
| **Hagency Server** | 集成 Matrix 通信、Pasion 授权、项目/Agent/资源池管理 API | 内置集成 Agent Appservice，无需按 Fleet 逐个注册 |
| **PostgreSQL（3 库）** | 同一 PostgreSQL 实例内维护独立数据库 | 分别承载 `Hagency`、`Palpo` 与 `Pasion` 数据 |
| **TLS 反向代理** | 终止 HTTPS 流量并转发至 Server 监听端口 | 生产环境必须使用标准域名与有效 TLS 证书 |

> **切勿用独立 Palpo 替代**：单独部署的通用 Palpo 或普通 Matrix 服务器不包含 Hagency 原生管理 API 与 Pasion 发现端点，Desktop 登录时会明确拒绝；也不要使用已废弃的旧 Node 安装器或 Fleet 回调脚本。

## 2. 使用 Docker 快速初始化配置

拉取 `hagency-server` 仓库后，使用官方 `just init-docker` 命令按你的公开访问域名和服务器名生成部署配置（将示例域名替换为你的真实域名）：

```bash
git clone https://github.com/hagency-org/hagency-server.git
cd hagency-server

# 先阅读 README.md 与 docs/guide.md 确认工具链与版本要求
just init-docker \
  --origin https://matrix.example.org \
  --server-name matrix.example.org
```

执行初始化前，请核对以下前提条件：

1. **域名与 DNS**：`--origin` 必须指向可被所有成员客户端访问的 HTTPS 地址，且与 `--server-name` 对应。
2. **PostgreSQL 与前端资源**：按 `docs/guide.md` 准备好数据库、Pasion 资源与编译后的前端静态文件。
3. **首位管理员账号**：通过**受保护的密码文件**建立首个引导管理员（Bootstrap Admin），不要在命令行历史或明文仓库中直接留存初始密码。

## 3. 配置功能开关与资源池准入

管理能力与资源池共享拥有独立的配置门控，建议**按需开启**：

- **`HAGENCY_ENABLE_RESOURCE_POOLS`**：开启后启用资源池与准入机制的默认行为，使团队成员可在 Desktop 中发布算力池与发起申请。
- **TOML 显式配置优先**：如果配置文件中的 TOML 显式指定了资源池或准入策略，显式 TOML 设置优先级高于环境变量默认值。
- **用户注册开关**：若希望成员在 Desktop 登录页直接通过「创建账号」完成 Pasion 注册，需在服务端 Pasion 配置中声明允许注册；关闭注册后客户端会自动隐藏该入口。

## 4. 部署验收与版本对齐检查

启动服务并配置好 TLS 反向代理后，建议用以下 4 步完成上线前验收：

1. **发现端点可达**：确认 `https://matrix.example.org` 证书有效且返回 Hagency 协议声明。
2. **Desktop 登录验证**：在 [第 03 章](../03-install-and-signin/) 安装 Desktop 客户端，输入服务端地址并验证 Pasion 浏览器授权与回调顺畅。
3. **管理员审批台可用**：用首位管理员账号确认可正常查看资源池准入审批（若已开启资源池）。
4. **三端版本对齐**：原生 CLI 体系要求 **Hagency Desktop、本地 owner daemon 与 Hagency Server 处于匹配版本**；升级前务必阅读 Server 的只前进（forward-only）数据库迁移说明并提前做好数据库备份。

完成服务端部署后，继续进入 [第 03 章：安装 Desktop 客户端与 Pasion 登录](../03-install-and-signin/)。
