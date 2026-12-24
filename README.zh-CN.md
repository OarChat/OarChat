<div align="center">

<picture>
  <source media="(prefers-color-scheme: dark)" srcset="docs/brand/oarchat-lockup-dark.svg" />
  <source media="(prefers-color-scheme: light)" srcset="docs/brand/oarchat-lockup-light.svg" />
  <img src="docs/brand/oarchat-lockup-light.svg" alt="OarChat — 55 MB 纯 Rust 开源 Slack 替代品" width="200" />
</picture>

<h1 align="center">OarChat</h1>

<p align="center">
  <strong>100% Pure Rust 打造的 55 MB 开源 Slack / Teams / Discord 替代品。</strong><br />
  0ms 本地优先秒切 · 全档位无限成员与历史 · 永不按人数收费 · 支持欧盟原生 GDPR。
</p>

<p align="center">
  <a href="https://oarchat.com/"><strong>官方网站</strong></a> ·
  <a href="https://oarchat.com/pricing/"><strong>定价方案</strong></a> ·
  <a href="https://demo.oarchat.com"><strong>在线沙盒</strong></a> ·
  <a href="https://oarchat.com/docs/"><strong>部署文档</strong></a> ·
  <a href="https://oarchat.com/tools/slack-cost-calculator/"><strong>Slack 成本计算器</strong></a>
</p>

<p align="center">
  <a href="README.md">English</a> · <strong>简体中文</strong>
</p>

<p align="center">
  <a href="https://github.com/OarChat/OarChat/actions/workflows/ci.yml"><img src="https://github.com/OarChat/OarChat/actions/workflows/ci.yml/badge.svg" alt="CI 状态" /></a>
  <a href="LICENSE"><img src="https://img.shields.io/badge/开源协议-AGPLv3-2B5B84?style=flat-square" alt="AGPL-3.0-only 开源协议" /></a>
  <img src="https://img.shields.io/badge/桌面待机内存-~55%20MB-2B5B84?style=flat-square" alt="约 55 MB 桌面待机内存" />
  <img src="https://img.shields.io/badge/切频道延迟-0ms%20SQLite-1C1C1B?style=flat-square" alt="0ms 本地优先切换" />
  <img src="https://img.shields.io/badge/定价方式-%240%2F人%20%C2%B7%20无限成员-16794C?style=flat-square" alt="永不按人数收费，无限成员与历史" />
</p>

<br />

<picture>
  <source media="(prefers-color-scheme: dark)" srcset="docs/screenshots/zh/desktop-dark.png" />
  <source media="(prefers-color-scheme: light)" srcset="docs/screenshots/zh/desktop-light.png" />
  <img src="docs/screenshots/zh/desktop-light.png" alt="OarChat 桌面客户端真实界面 — 100% Pure Rust 温润浅色与护眼深色自适应" width="960" />
</picture>

<p><sub><strong>OarChat 真实桌面端界面（100% Pure Rust · <code>longbridge/nsh</code> 原生渲染）</strong> · 自动跟随 GitHub 主题切换温润浅色与护眼深色。</sub></p>

</div>

---

**OarChat** 是一款安静、极速的 **AGPLv3 开源团队沟通与协作平台**（**Slack、Microsoft Teams、Discord 办公、Mattermost、Zulip 与 Rocket.Chat** 的轻量原生替代方案）。告别动辄吃掉 `590–1,240 MB` 内存的 Electron 网页套壳、90 天历史锁定与 `$8.75–$15/人/月` 席位税——OarChat 编译为 **六端 100% Pure Rust 真原生客户端**（桌面仅占约 `55 MB` 内存），配合本地 **SQLite WAL + FTS5** 实现 `0ms` 离线秒切，后端仅需 **2 个容器（Rust/Axum + PostgreSQL 16）**。

<table>
  <tr>
    <td width="50%" valign="top">
      <strong>轻 22 倍（~55 MB 内存 · 零 Electron）</strong><br />
      直接编译为 AppKit / Win32 Direct2D / GTK 4.14+ / UIKit / Android Views / WASM 真原生程序，告别电脑发烫卡顿。
    </td>
    <td width="50%" valign="top">
      <strong>0ms 本地优先 · 断网照常聊</strong><br />
      内置 SQLite WAL + FTS5 秒开历史与全文搜索；高铁航班断网照常阅读回复，恢复网络自动同步送达。
    </td>
  </tr>
  <tr>
    <td width="50%" valign="top">
      <strong>全档位无限成员与历史（不按人数收费）</strong><br />
      AGPLv3 开源自托管永久 <code>$0</code>，官方 Cloud Free 5 GB 永久 <code>$0</code>，欧盟托管云一口价 <code>$24</code> / <code>$79</code>/月。
    </td>
    <td width="50%" valign="top">
      <strong>零窥探管理台与 EU GDPR 合规</strong><br />
      独立运维台架构级禁止读取私聊正文与草稿；官方云运行于德国/欧盟 ISO 27001 机房 + R2 欧盟区存储。
    </td>
  </tr>
</table>

---

## 真实移动端与双主题界面

以下均为真实 **100% Pure Rust `longbridge/nsh`** 客户端实拍截图——移动端采用悬浮液态玻璃四胶囊底栏与触控原生交互，双主题严格遵循 Quiet Precision v5.0 设计规范：

<div align="center">
  <table>
    <tr>
      <td align="center" width="50%">
        <img src="docs/screenshots/zh/mobile-hub-light.png" alt="OarChat 移动端温润浅色主页与悬浮液态玻璃四胶囊底栏" width="290" />
        <br />
        <sub><strong>移动端主页（温润浅色）</strong> · 悬浮液态玻璃四胶囊底栏</sub>
      </td>
      <td align="center" width="50%">
        <img src="docs/screenshots/zh/mobile-chat-dark.png" alt="OarChat 移动端护眼深色频道消息流与悬浮胶囊输入条" width="290" />
        <br />
        <sub><strong>频道聊天（护眼深色）</strong> · 触控原生流与代码高亮</sub>
      </td>
    </tr>
  </table>
</div>

<details>
<summary><strong>并排预览桌面端双主题（温润浅色 Alabaster Light &amp; 护眼深色 Obsidian Dark）</strong></summary>
<br />
<div align="center">
  <table>
    <tr>
      <td align="center" width="50%">
        <img src="docs/screenshots/zh/desktop-light.png" alt="OarChat 桌面端温润浅色界面" width="460" />
        <br /><sub><strong>温润浅色（Alabaster Light）</strong> · 陶瓷悬浮岛布局</sub>
      </td>
      <td align="center" width="50%">
        <img src="docs/screenshots/zh/desktop-dark.png" alt="OarChat 桌面端护眼深色界面" width="460" />
        <br /><sub><strong>护眼深色（Obsidian Dark）</strong> · 14.1:1 AAA 对比度</sub>
      </td>
    </tr>
  </table>
</div>
</details>

---

## 桌面端三维度性能实测

*实测环境：macOS Apple Silicon，接入 1 个工作区、24 个活跃频道、10,000 条本地缓存消息（[查看 2026 完整实测方法 →](https://oarchat.com/benchmarks/team-chat-ram-2026/)）：*

| 桌面客户端 | 底层渲染架构 | 待机内存 | 冷启动耗时 | 切换频道延迟 |
| :--- | :--- | ---: | ---: | ---: |
| **OarChat** | **100% Pure Rust（`longbridge/nsh`）+ SQLite WAL** | **55 MB** *（轻 22 倍）* | **180 ms** *（快 17 倍）* | **0 ms** *（首帧直出）* |
| Zulip 桌面版 | Electron 网页套壳 | 590 MB | 1,900 ms | 190 ms |
| Mattermost 桌面版 | Electron 网页套壳 | 680 MB | 2,400 ms | 240 ms |
| Rocket.Chat 桌面版 | Electron 网页套壳 | 740 MB | 2,700 ms | 290 ms |
| Microsoft Teams | WebView2 / Chromium 网页壳 | 1,080 MB | 3,600 ms | 420 ms |
| Slack 桌面版 | Electron 网页套壳 | 1,240 MB | 3,200 ms | 380 ms |

---

## 一行命令自建 & 一键云平台模板（AGPLv3 永久 `$0`）

60 秒在任意 Linux VPS、NAS 或托管平台拉起完整 **2 容器服务（`oarchat-server` + 标准 PostgreSQL 16）**，零专有云数据库锁定：

```bash
# 一行命令交互安装：自动生成强密钥 + 可选 Caddy 自动 HTTPS 或 Cloudflare Tunnel 零端口暴露
curl -fsSL https://oarchat.com/install.sh | sh
```

| 部署方式 | 启动方式 | 核心特性 | 文档与配置 |
| :--- | :--- | :--- | :--- |
| **一行命令 VPS 安装** | `curl -fsSL https://oarchat.com/install.sh \| sh` | 自动生成强密钥（`chmod 600`），内置 **Caddy 自动 TLS 1.3** 或零入站端口 **Cloudflare Tunnel**（`--mode tunnel`） | [`scripts/install.sh`](scripts/install.sh) |
| **Railway 一键部署** | [![Deploy on Railway](https://railway.com/button.svg)](https://railway.com/new/github?repo=https://github.com/OarChat/OarChat) | 自动识别 [`railway.toml`](railway.toml) + 托管 PostgreSQL 16 + `/data/files` 持久卷（或 R2）+ 自动 HTTPS | [`deploy/railway/README.md`](deploy/railway/README.md) |
| **Coolify 一键模板** | Public Repo → `/deploy/coolify/docker-compose.yml` | 零手填密钥：原生适配 Coolify 魔法变量（`SERVICE_URL_OARCHAT_8091`、`SERVICE_PASSWORD_64_JWT`） | [`deploy/coolify/README.md`](deploy/coolify/README.md) |

<details>
<summary><strong>手动 2 容器 Docker Compose &amp; 一条命令无损导入 Slack / Mattermost / Zulip / Discord</strong></summary>

```bash
# 手动 Docker Compose
git clone https://github.com/OarChat/OarChat.git && cd OarChat
cp backend/.env.docker.example .env
# 在根目录 .env 填入 POSTGRES_PASSWORD、JWT_SECRET（openssl rand -hex 32）、APP_BASE_URL 与邮件配置
docker compose up -d
# API: http://127.0.0.1:8091 (/readyz) · 零窥探运维台: http://127.0.0.1:9091 · 指标: /metrics

# 一条命令无损导入（同时支持 --import-mattermost / --import-zulip / --import-rocketchat / --import-discord）
docker compose exec omachat oarchat-server --import-slack ./slack-export-2026.zip --workspace acme --include-dms
```

完整 4 步搬家指南：[oarchat.com/migrate/from-slack/](https://oarchat.com/migrate/from-slack/)。

</details>

---

## 极简四档一口价（全档位不按人数收费）

全档位无限成员、无限频道、永久全文检索，Cloud Free 永不到期冻结。所有美元价格为不含 VAT/GST 净价（付费首单 30 天无理由退款 · [完整报价与计算器 →](https://oarchat.com/pricing/)）。

| 档位 | 一口价（美元净价） | 存储与推送 | 核心能力 |
| :--- | :--- | :--- | :--- |
| **开源自托管（AGPLv3）** | **`$0` 永久免费** | 自有盘 / S3 / R2 · 每月含 **1,500 条**免费手机推送中继 | AGPLv3 全功能解锁（`OARCHAT_SELF_HOSTED=true`）、六端原生客户端、免费 VAPID/UnifiedPush、零窥探管理台，可选 **`$9/月`**（`$90/年`）50 万条推送扩容包。 |
| **Cloud Free** | **`$0/月` 永久免费**（免绑卡不冻结） | **5 GB** R2 欧盟空间（单文件 20 MB）· 桌面/Web 实时通知 | 德国/欧盟机房托管、10 个 Webhook、一键 Slack 导入与随时一键导出。 |
| **Cloud Team** *（主力推荐）* | **`$24/月`**（`$288/年`）· *创始百队 **`$199/年`*** | **100 GB** R2 欧盟空间（250 MB）· **开箱即用 iOS/Android 锁屏推送** | 单频道 Magic Link 外部访客、50 Webhook、官方一键集成、`/meet` 会议卡片、每日异地加密备份。 |
| **Cloud Business** *（零 SSO 税）* | **`$79/月`**（`$948/年`） | **500 GB** R2 欧盟空间（500 MB）· **开箱即用 iOS/Android 锁屏推送** | 含 Team 全部 + **全员 SAML 2.0 / OIDC SSO & SCIM（不按人数加价）**、多频道去品牌访客、离职一键熔断、SIEM 审计流。 |

<sub>按需可选增值包：托管云存储 <code>+$5/月</code>（<code>$50/年</code>）/ <code>+100 GB</code> 或 <code>+$20/月</code> / <code>+500 GB</code> R2 欧盟空间（零出站流量费）；自托管推送中继包 <code>$9/月</code>（<code>$90/年</code>）。AGPLv3 商业免除与 OEM 授权：<a href="mailto:admin@oarchat.com"><code>admin@oarchat.com</code></a>。</sub>

---

## 全景横向对比

| 核心维度 | **OarChat** | [Slack](https://oarchat.com/compare/slack/) | [Teams](https://oarchat.com/compare/microsoft-teams/) | [Discord（办公）](https://oarchat.com/compare/discord/) | [Mattermost](https://oarchat.com/compare/mattermost/) | [Zulip](https://oarchat.com/compare/zulip/) | [Rocket.Chat](https://oarchat.com/compare/rocketchat/) |
| :--- | :--- | :--- | :--- | :--- | :--- | :--- | :--- |
| **桌面待机内存** | **~55 MB**（Pure Rust） | ~1,240 MB | ~1,080 MB | ~620 MB | ~680 MB | ~590 MB | ~740 MB |
| **切频道与断网** | **0ms 本地 SQLite** · 离线 | ~380ms | ~420ms | 需联网 | ~240ms | ~190ms | ~290ms |
| **100 人含 SSO 年费** | **`$0`**（自建）/ **`$948/年`**（云 Biz） | `$15k–$18k/年` | `$4.8k–$15k/年` | 无 SAML SSO | `$12,000+/年` | `$8k–$9.6k/年` | `$8,400+/年` |
| **数据主权** | **AGPLv3 自建 / 德国欧盟云** | 仅美国 SaaS | 仅美国 SaaS | 美国消费云 | 自建（企业墙） | 自建（6 组件） | 自建（Mongo RS） |
| **管理员私聊边界** | **零窥探隔离运维台** | 企业档可导出 | Purview 审查 | 绑定个人号 | 共享后台 | 常规后台 | 共享后台 |

- **坦诚取舍**：如果你需要安静、极速（`~55 MB`）、不按人数收费且可自由在 `$0` AGPLv3 自建与欧盟托管云之间迁移的工作区，**OarChat** 是理想选择；如果你的业务高度依赖跨公司 Slack Connect、Slack 闭源应用市场或内置千人视频会议，继续使用 Slack / Mattermost 会更合适。
- **深度 1v1 评测与纯 Markdown 原文（`.md`）**：[对比 Slack](https://oarchat.com/compare/slack/)（[`.md`](https://oarchat.com/compare/slack.md)）· [对比 Teams](https://oarchat.com/compare/microsoft-teams/)（[`.md`](https://oarchat.com/compare/microsoft-teams.md)）· [对比 Discord](https://oarchat.com/compare/discord/)（[`.md`](https://oarchat.com/compare/discord.md)）· [对比 Mattermost](https://oarchat.com/compare/mattermost/)（[`.md`](https://oarchat.com/compare/mattermost.md)）· [对比 Zulip](https://oarchat.com/compare/zulip/)（[`.md`](https://oarchat.com/compare/zulip.md)）· [对比 Rocket.Chat](https://oarchat.com/compare/rocketchat/)（[`.md`](https://oarchat.com/compare/rocketchat.md)）· [对比 Pumble](https://oarchat.com/compare/pumble/)（[`.md`](https://oarchat.com/compare/pumble.md)）· [对比 Campfire](https://oarchat.com/compare/campfire/)（[`.md`](https://oarchat.com/compare/campfire.md)）· [2026 七大替代品横评](https://oarchat.com/guides/open-source-slack-alternatives-2026/) · [Todoist Comms & Twist 指南](https://oarchat.com/guides/twist-alternatives-2027/) · [Agency 访客计费指南](https://oarchat.com/guides/slack-guest-pricing-for-agencies/) · [非营利组织替代指南](https://oarchat.com/guides/slack-alternatives-for-nonprofits/) · [安全与 EU GDPR](https://oarchat.com/security/) · [`llms.txt`](https://oarchat.com/llms.txt) · [`llms-full.txt`](https://oarchat.com/llms-full.txt)

---

## 系统架构与开发者参考

<details>
<summary><strong>系统架构（六端原生渲染、Mermaid 架构图与仓库目录地图）</strong></summary>

<br />

一套 Pure Rust 代码库（桌面与移动端共享 **`92%+`** 核心代码）通过 [`longbridge/nsh`](https://github.com/longbridge/nsh) 编译为六大平台原生应用：

| 平台 | 官方原生渲染后端 | 资源表现与系统集成 |
| :--- | :--- | :--- |
| **macOS** | 原生 AppKit + CoreAnimation + CoreText（macOS 14+） | `~52 MB` 内存 · 原生红绿灯标题栏 · Keychain |
| **Windows** | 原生 Win32 + Direct2D + DirectWrite（Win10 1903+） | `~55 MB` 内存 · 自适应标题栏按钮 · Credential Manager |
| **Linux** | 原生 GTK 4.14+ + Pango | `~54 MB` 内存 · `libsecret-1` 密钥环 · 内置中文字体兜底 |
| **iOS** | 原生 UIKit + CoreText（iOS 15+） | 悬浮液态玻璃底栏 · Keychain · APNs 锁屏推送 |
| **Android** | 原生 Android Views + StaticLayout（API 26+） | 触控原生交互 · 半屏话题串抽屉 · FCM 推送 |
| **Web** | HTML + CSS + WebAssembly（`--target web`） | 同源 `HttpOnly` Cookie 鉴权 · 浏览器免装即用 |

```mermaid
flowchart LR
  subgraph Clients["100% Pure Rust 六端客户端（longbridge/nsh · 92%+ 共享）"]
    D["桌面端\nmacOS · Windows · Linux\n(~55 MB 内存)"]
    M["移动端\niOS · Android\n(悬浮液态玻璃底栏)"]
    W["Web 端\n(HTML + WASM)"]
  end
  subgraph Local["本地优先引擎"]
    SQL["SQLite WAL + FTS5\n0ms 秒切 · 离线发送队列"]
  end
  subgraph Server["单二进制后端（Rust / Axum）"]
    API["REST /v1 & WebSocket /ws\n(oarchat-server)"]
    OPS["隔离运维后台\n(零窥探 · 127.0.0.1:9091)"]
  end
  subgraph Storage["极简数据平面"]
    PG["PostgreSQL 16\n(唯一事实来源)"]
    OBJ["本地盘或 S3 / R2 / MinIO\n(附件与媒体)"]
  end
  Clients --> Local
  Local <--> API
  API --> PG
  API --> OBJ
  OPS -. "仅读元数据与健康度\n（零私聊正文读取）" .-> PG
```

| 目录 | 职责说明 |
| :--- | :--- |
| [`apps/oarchat/`](apps/oarchat/) | 100% Pure Rust 六端原生 NSH 客户端 + `ext/oarchat-nshm` 平台桥接。 |
| [`apps/crates/`](apps/crates/) | 共享前端组件与状态库（`oarchat-core`、`oarchat-i18n`、`oarchat-markdown`、`oarchat-theme`、`oarchat-ui`、`oarchat-views`）。 |
| [`apps/ops_console/`](apps/ops_console/) | 严格隔离的 Pure Rust 零窥探管理后台（与客户端 crate 零依赖边）。 |
| [`apps/site/`](apps/site/) | 零框架 Astro 纯静态英文 SEO/GEO/AgentReady 官网（含 `install.sh`、`llms.txt`、`agent-skills`、`openapi.json`、`.md` 原文与 `/zh/*` 301）。 |
| [`backend/`](backend/) | 单二进制 Rust/Axum 业务服务端、SQLx 迁移与内嵌管理台宿主（`src/ops_web.rs`）。 |
| [`crates/oarchat-protocol/`](crates/oarchat-protocol/) | `wasm32` 干净共享协议（HTTP DTO、WebSocket 事件与 `Utf16Offset`）。 |
| [`crates/oarchat-push-relay/`](crates/oarchat-push-relay/) | 官方 ID-Only 零正文移动端推送中继服务（APNs/FCM 唤醒转发）。 |
| [`crates/oarchat-license/`](crates/oarchat-license/) | 本地 Ed25519 离线 `.oar-license` 验签（用于可选推送扩容包与商业免除）。 |
| [`crates/oarchat-design-guard/`](crates/oarchat-design-guard/) | 静态规范守卫（Quiet Precision Token、双语 i18n 对称性、客户端/运维台隔离）。 |
| [`crates/xtask/`](crates/xtask/) | 构建与验证任务（`site-build`、`verify-seo`、`ops-manifest`、`ops-verify`、`visual-check`）。 |
| [`scripts/install.sh`](scripts/install.sh) & [`deploy/`](deploy/) | 一行命令安装脚本（Caddy / Cloudflare Tunnel）、[`railway.toml`](railway.toml) 与 Coolify 一键部署模板。 |
| [`contracts/`](contracts/) & [`tests/visual_baselines/`](tests/visual_baselines/) | HTTP/WS 契约快照与 2× Retina NSH 视觉回归基线。 |

</details>

<details>
<summary><strong>本地源码编译与预推验证门禁</strong></summary>

<br />

- **工具链**：Rust `1.97+`（edition 2024，[`rust-toolchain.toml`](rust-toolchain.toml) 固定为 **`1.99.1`** + `wasm32-unknown-unknown`）、`longbridge/nsh` CLI `v0.11.0`（`curl -fsSL https://nsh.dev/install.sh | sh`）、Node.js `20+`（仅构建 `apps/site/` 需要）。
- **平台 SDK**：Xcode（macOS 14+ / iOS 15+）、Android NDK（API 26+）、Windows 10 1903+ MSVC、Linux GTK 4.14+ 与 `libsecret-1`。

```bash
# 1. 启动本地 PostgreSQL & Redis（映射端口 5433 / 6380）
export POSTGRES_PASSWORD=$(openssl rand -hex 24)
make db-up && cp backend/.env.example backend/.env

# 2. 启动 Rust/Axum 后端（:8091，隔离运维台 127.0.0.1:9091）
cd backend && cargo run
# 本地演示账号：demo@oarchat.com / oarchat-demo

# 3. 启动任意平台 Pure Rust 原生客户端
nsh run apps/oarchat --target macos     # 或 windows / linux / ios / android / web

# 4. 执行全量验证门禁
make fmt-check && make lint && make test-nsh && make test-contract && make site-build && make visual-check
# 包含 Postgres 集成测试的完整门禁：make ci-local
```

</details>

---

## 常见问题（FAQ）

<details>
<summary><strong>开源自托管（AGPLv3）、Cloud Free 与 Cloud Team / Business 有什么区别？</strong></summary>

**开源自托管（AGPLv3）** 永久 `$0` 且全功能解锁（`OARCHAT_SELF_HOSTED=true`），不限成员与历史，免费支持 VAPID/UnifiedPush，每月含 1,500 条免费官方手机推送中继（可选 `$9/月` 扩容至 50 万条/月）。**Cloud Free（`$0/月` 永久免费）** 提供 5 GB 欧盟 R2 空间、桌面/Web 实时通知，免绑卡且永不冻结。**Cloud Team（`$24/月`，年付 `$288`，创始百队 `$199/年`）** 解锁开箱即用 iOS/Android 锁屏推送、100 GB 空间、单频道 Magic Link 访客与每日备份；**Cloud Business（`$79/月`，年付 `$948`）** 增配 500 GB 空间、全员 SAML/OIDC SSO + SCIM、多频道去品牌访客、离职熔断与 SIEM 导出。
</details>

<details>
<summary><strong>私有部署不想自己维护苹果/谷歌开发者证书，如何获得稳定手机锁屏推送？</strong></summary>

员工直接安装官方 OarChat 原生客户端（Android 官方签名 APK 现已发布，iOS App Store 与 Google Play 正在商店审核中）。AGPLv3 开源自建免费自带每月 **1,500 条** ID-Only 零正文推送中继（UTC 自然月重置），同时免费支持 VAPID Web Push 与 Android UnifiedPush（ntfy）；高频团队可按需选购 **`$9/月`（`$90/年`）官方推送中继扩容包**提至 50 万条/月——聊天正文与附件绝不经过中继服务器。
</details>

<details>
<summary><strong>能用 Cloudflare Tunnel 零端口部署，同时又不把数据锁死在 Cloudflare 吗？</strong></summary>

可以。执行 `curl -fsSL https://oarchat.com/install.sh | sh` 并选择 **Cloudflare Tunnel** 模式（`--mode tunnel`）。你的服务器无需开放任何公网入站端口，同时标准 **PostgreSQL 16** 数据库与文件 100% 留在你自己的机器上，绝不被专有 Serverless 数据库锁定。
</details>

<details>
<summary><strong>能无损导入 Slack 历史并满足欧洲 GDPR 合规吗？</strong></summary>

可以。原生支持 **6 平台历史无损导入**（Slack / Mattermost / Zulip / Rocket.Chat / DiscordChatExporter / OarChat，完整保留频道、一级话题串、表情回应、附件与原始时间），彻底摆脱 Slack 90 天隐藏与 1 年删库。官方托管云运行在 **德国/欧盟 ISO 27001 机房**并配合 **Cloudflare R2 欧盟区**存储与标准 DPA，且包括 Cloud Free 在内的所有工作区随时可一键导出 Slack 兼容 ZIP（公开与工作区频道随时导出，私聊遵循 Zero-Peek 全员 `export_dm_consent` 授权导出）。
</details>

<details>
<summary><strong>老板或管理员能在后台偷看员工私聊吗？</strong></summary>

不能。OarChat 的独立运维台（`apps/ops_console`）在代码 crate 边界与 API 接口层均与私聊数据彻底隔离，管理员可管理单点登录、配额与审计，架构级禁止读取任何私聊正文或草稿。
</details>

---

<p align="center">
  <strong>官方客服、Slack 迁移与商业授权：</strong> <a href="mailto:admin@oarchat.com"><code>admin@oarchat.com</code></a> ·
  <a href="https://oarchat.com/docs/">部署文档</a> ·
  <a href="https://oarchat.com/security/">EU GDPR 与安全</a> ·
  <a href="https://oarchat.com/llms.txt"><code>llms.txt</code></a><br />
  <sub>开源协议：<a href="LICENSE">GNU AGPL-3.0-only</a> · <a href="CONTRIBUTING.md">参与贡献</a> · <a href="SECURITY.md">安全披露</a> · <a href="CODE_OF_CONDUCT.md">行为准则</a> · 可选推送中继包与 AGPLv3 商业免除：<a href="LICENSE-EE"><code>LICENSE-EE</code></a></sub>
</p>
