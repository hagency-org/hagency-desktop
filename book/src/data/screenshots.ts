import { b, type Text } from './book';

export interface ScreenshotMeta {
  id: string;
  src: string;
  lightSrc?: string;
  isLightCapture?: boolean;
  width: number;
  height: number;
  application: Text;
  title: Text;
  caption: Text;
  alt: Text;
  tag: Text;
}

export const screenshots: Record<string, ScreenshotMeta> = {
  'desktop-agent-manager': {
    id: 'desktop-agent-manager',
    src: 'images/screenshots/desktop-agent-manager.png',
    isLightCapture: true,
    width: 1280,
    height: 900,
    application: b('Hagency Desktop', 'Hagency Desktop'),
    title: b('Conversations and Agent manager, side by side', '对话列表与 Agent 工作台并排协作'),
    caption: b(
      'Left sidebar switches between Rooms, Contacts, Agent, Moments, Mini apps and File Transfer; the docked Agent panel includes Hosting and pop-out window controls.',
      '左侧导航栏可切换聊天室、联系人、Agent、动态、小应用与文件传输；右侧停靠的 Agent 工作台顶栏提供「资源托管（Hosting）」与弹出独立窗口按钮。',
    ),
    alt: b(
      'Hagency Desktop showing the left navigation sidebar, Welcome screen in the center, and the docked Agent manager workspace on the right.',
      'Hagency Desktop 主界面：左侧为导航栏与聊天列表，中间为欢迎页，右侧为停靠的 Agent 管理者工作台。',
    ),
    tag: b('DESKTOP WORKSPACE', '桌面主界面'),
  },
  'workspace-chooser-zh': {
    id: 'workspace-chooser-zh',
    src: 'images/screenshots/workspace-chooser-zh.png',
    isLightCapture: true,
    width: 1000,
    height: 874,
    application: b('Hagency Agent Mini-App', 'Hagency Agent 小程序'),
    title: b('Three explicit workspaces for three responsibilities', '三个工作台，对应三类清晰职责'),
    caption: b(
      'One account switches between Agent Manager, Resource Owner, and Server Admin as permissions allow.',
      '同一个账号可按需切换「Agent 管理者」「资源 Owner」「服务器 Admin」三个工作台，操作边界由真实权限决定。',
    ),
    alt: b(
      'Workspace chooser screen showing Agent Manager, Resource Owner, and Server Admin cards.',
      '工作台选择页，展示 Agent 管理者、资源 Owner 与服务器 Admin 三张卡片。',
    ),
    tag: b('ROLE WORKSPACES · ZH UI', '角色工作台'),
  },
  'cli-autodiscovery': {
    id: 'cli-autodiscovery',
    src: 'images/screenshots/cli-autodiscovery.png',
    isLightCapture: true,
    width: 430,
    height: 850,
    application: b('Coding Agents · Narrow Layout', '编码智能体 · 窄屏适配'),
    title: b('Auto-discovered local CLIs with zero key copying', '自动发现本机已登录 CLI，无需拷贝密钥'),
    caption: b(
      'Desktop locates installed Codex, Claude Code, Octos profiles and Antigravity automatically, displaying local sign-in status inline.',
      '客户端自动探测本机已登录的 Codex、Claude Code、Octos 配置与 Antigravity，并在下拉菜单直接展示本机登录态与已有资源池数量。',
    ),
    alt: b(
      'Coding Agents dropdown listing auto-discovered Codex, Claude Code, and Octos local profiles.',
      '编码智能体下拉列表，显示已自动发现的 Codex、Claude Code 与 Octos 本地配置。',
    ),
    tag: b('CLI AUTO-DISCOVERY · ZH UI', 'CLI 自动发现'),
  },
  'coding-agents-dark': {
    id: 'coding-agents-dark',
    src: 'images/screenshots/coding-agents-dark.png',
    lightSrc: 'images/screenshots/coding-agents-light.png',
    isLightCapture: false,
    width: 1000,
    height: 874,
    application: b('Resource Owner · Coding Agents', '资源方工作台 · 编码智能体'),
    title: b('Create a resource pool with clear monthly ceilings', '创建资源池并设定清晰月上限'),
    caption: b(
      'Pick a coding runtime and shareable model, adjust the monthly token ceiling with slider presets (0.5M / 1M / 2M / 5M) or exact input, and review built-in glossary terms.',
      '选择编程运行时与可共享模型，通过滑块、预设档位（0.5M / 1M / 2M / 5M）或精确输入设定月上限；页面下方内置术语表便于随时核对含义。',
    ),
    alt: b(
      'Coding Agents form for creating a new resource pool with monthly cap slider and glossary.',
      '「编码智能体」新建资源池页面，包含月上限滑块、预设按钮与底部术语说明。',
    ),
    tag: b('RESOURCE POOL SETUP · ZH UI', '创建资源池'),
  },
  'pool-detail': {
    id: 'pool-detail',
    src: 'images/screenshots/pool-detail.png',
    isLightCapture: true,
    width: 1000,
    height: 874,
    application: b('Resource Owner · Pool Detail', '资源方工作台 · 资源池详情'),
    title: b('Manage quotas, applications, health and tool permissions', '集中管理额度、申请、健康恢复与工具权限'),
    caption: b(
      'Pool detail brings Applications, Health & recovery, and Tools & permissions together with live controls for monthly ceiling, per-request cap and pause sharing.',
      '资源池详情顶部汇总「申请」「健康与恢复」「工具与权限」三个入口，下方可调整每月上限、每次申请上限、暂停共享或设置下期发布周期。',
    ),
    alt: b(
      'Resource pool detail page showing Applications, Health & recovery, Tools & permissions tiles, and monthly/per-request quota sliders.',
      '资源池详情页，展示申请、健康与恢复、工具与权限磁贴以及月上限与单次申请上限滑块。',
    ),
    tag: b('POOL GOVERNANCE · ZH UI', '资源池管理'),
  },
};
