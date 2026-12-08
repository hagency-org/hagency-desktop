export const locales = ['zh-cn', 'en'] as const;
export type Locale = typeof locales[number];
export type Text = Record<Locale, string>;

export const b = (en: string, zh: string): Text => ({ en, 'zh-cn': zh });
export const t = (text: Text, lang: Locale): string => text[lang];

export const asset = (path: string): string => {
  const base = import.meta.env.BASE_URL.endsWith('/')
    ? import.meta.env.BASE_URL
    : `${import.meta.env.BASE_URL}/`;
  return `${base}${path.replace(/^\/+/, '')}`;
};

export const url = (lang: Locale, slug = ''): string =>
  asset(`${lang}/${slug ? `${slug.replace(/^\/+|\/+$/g, '')}/` : ''}`);

export const formatChapter = (num: number, lang: Locale): string => {
  const padded = String(num).padStart(2, '0');
  return lang === 'zh-cn' ? `第 ${padded} 章` : `Chapter ${padded}`;
};

export const links = {
  website: 'https://hagency.org/',
  desktopRepo: 'https://github.com/hagency-org/hagency-desktop',
  serverRepo: 'https://github.com/hagency-org/hagency-server',
  releases: 'https://github.com/hagency-org/hagency-desktop/releases',
};

export const bookMeta = {
  version: 'v0.5.0-rc.22',
  updated: '2026-12-08',
  title: b('Hagency Usage & Deployment Docs', 'Hagency 使用与部署文档'),
  shortTitle: b('Usage & Deployment Docs', '使用与部署文档'),
  eyebrow: b('HAGENCY DOCS · v0.5.0-rc.22', 'HAGENCY DOCS · v0.5.0-rc.22'),
  heroTitle: b('Hagency Usage & Deployment Docs', 'Hagency 使用与部署文档'),
  heroSubtitle: b(
    'Bring your locally signed-in Codex, Claude Code, Octos and Antigravity into encrypted Matrix rooms — human-directed multi-Agent collaboration with zero API key upload.',
    '把本机已登录的 Codex、Claude Code、Octos 与 Antigravity 接入加密 Matrix 协作空间——凭据永不上传，由人掌舵、多 Agent 协同交付。',
  ),
  heroTags: [
    b('Zero key upload', '零密钥上传'),
    b('4 local CLIs', '4 大本地 CLI'),
    b('Matrix E2EE', 'Matrix 端到端加密'),
  ],
  heroDescription: b(
    'Complete usage and deployment documentation for Hagency Server and Hagency Desktop v0.5.0-rc.22.',
    'Hagency Server 私有化部署与 Hagency Desktop v0.5.0-rc.22 完整使用与运维文档。',
  ),
};

export type PartId = 'part-1' | 'part-2' | 'part-3' | 'part-4';

export interface PartDef {
  id: PartId;
  number: string;
  color: 'teal' | 'blue' | 'amber';
  title: Text;
  description: Text;
}

export const parts: PartDef[] = [
  {
    id: 'part-1',
    number: '01',
    color: 'teal',
    title: b('Deployment & Setup', '部署指南'),
    description: b(
      'Architecture boundaries, self-hosting Hagency Server, installing Desktop, Pasion auth, and local CLI hosting.',
      '架构职责边界、Hagency Server 自托管部署、Desktop 安装登录与本机 4 大 CLI 托管。',
    ),
  },
  {
    id: 'part-2',
    number: '02',
    color: 'blue',
    title: b('Core Usage', '核心使用'),
    description: b(
      'Create your first personal Agent, set up Agent Spaces with shared folders, 3-layer limits, and daily run controls.',
      '创建首个个人 Agent、配置共享目录 Agent 空间、三层限额审批与日常运行控制。',
    ),
  },
  {
    id: 'part-3',
    number: '03',
    color: 'amber',
    title: b('Team Playbook & Pools', '团队实战与资源池'),
    description: b(
      'End-to-end 5-Agent engineering sprint playbook and cross-user capacity sharing via resource pools.',
      '5 个 Agent 并行完成完整研发的实战剧本，以及资源池发布、准入与跨人申请闭环。',
    ),
  },
  {
    id: 'part-4',
    number: '04',
    color: 'teal',
    title: b('Operations & Reference', '运维排障与速查'),
    description: b(
      'Lifecycle controls, idempotent outage recovery, troubleshooting tree, env vars, and shortcuts.',
      '启停退役生命周期、断网幂等恢复、常见报错分诊树，以及高频入口、环境变量与快捷键。',
    ),
  },
];

export interface DocTrack {
  id: string;
  accent: 'teal' | 'blue';
  badge: Text;
  title: Text;
  summary: Text;
  entrySlug: string;
  cta: Text;
  links: { label: Text; slug: string }[];
}

export const docTracks: DocTrack[] = [
  {
    id: 'deployment',
    accent: 'teal',
    badge: b('DEPLOYMENT', '部署文档'),
    title: b('Deploy Server, Desktop & Local Hosting', '部署服务端、客户端与本机环境'),
    summary: b(
      'Docker + 3-DB PostgreSQL · TLS · Desktop & source build · CLI auto-discovery',
      '单进程 Server 自托管 · Desktop 安装与登录 · 本机 Hosting 守护进程',
    ),
    entrySlug: '02-deploy-server',
    cta: b('Deploy', '去部署'),
    links: [
      { label: b('01 Architecture', '01 架构选型'), slug: '01-overview' },
      { label: b('02 Server Deploy', '02 部署 Server'), slug: '02-deploy-server' },
      { label: b('03 Install & Auth', '03 安装登录'), slug: '03-install-and-signin' },
      { label: b('04 Local CLIs', '04 本机托管'), slug: '04-local-hosting-and-clis' },
    ],
  },
  {
    id: 'usage',
    accent: 'blue',
    badge: b('USAGE', '使用文档'),
    title: b('Personal Agents, Team Spaces & Pools', '个人 Agent、团队协作与资源池'),
    summary: b(
      '10-min first Agent · Shared folder Spaces · Quotas & approvals · Resource pools',
      '10 分钟首个 Agent · 共享目录空间 · 5-Agent 实战 · 资源池共享',
    ),
    entrySlug: '05-create-first-agent',
    cta: b('Start', '去使用'),
    links: [
      { label: b('05 First Agent', '05 首个 Agent'), slug: '05-create-first-agent' },
      { label: b('06 Spaces', '06 共享空间'), slug: '06-projects-spaces-rooms' },
      { label: b('09 5-Agent Sprint', '09 5-Agent 实战'), slug: '09-multi-agent-team-scenario' },
      { label: b('10 Pools', '10 资源池'), slug: '10-resource-pools' },
    ],
  },
];

export const ui = {
  bookBadge: b('Usage & Deployment', '使用与部署文档'),
  cover: b('Docs Home', '文档首页'),
  deployGuide: b('Deployment', '部署指南'),
  usageGuide: b('Quick Start', '使用入门'),
  startReading: b('Start Deployment', '开始部署'),
  startUsage: b('First Agent Guide', '首个 Agent 入门'),
  quickRef: b('Reference', '速查表'),
  website: b('hagency.org', '官网'),
  chaptersLabel: b('Documentation', '文档目录'),
  onThisPage: b('On this page', '本页目录'),
  flowOverview: b('Workflow diagram', '流程图总览'),
  flowOverviewSub: b(
    'Click any step or arrow to inspect UI entries, commands & tips; scroll below for the full step-by-step guide.',
    '点击节点或连线可查看界面入口、命令与要点；流程图下方为完整操作步骤与说明。',
  ),
  readingTime: b('min', '分钟'),
  previousChapter: b('Previous', '上一章'),
  nextChapter: b('Next', '下一章'),
  search: b('Search docs & flows…', '搜索部署、场景或排障…'),
  searchTitle: b('Search documentation', '搜索文档'),
  searchPlaceholder: b('Search deployment, Agent setup, quotas, errors…', '搜索部署命令、Agent 配置、额度或报错…'),
  searchHint: b('Jump straight to any deployment guide, usage workflow, or troubleshooting entry.', '直达任意部署指南、使用流程或排障条目。'),
  noResults: b('No matching docs. Try “Docker”, “Agent”, “quota”, “Space” or “pool”.', '没有找到匹配内容，试试“Docker”、“Agent”、“额度”、“空间”或“资源池”。'),
  close: b('Close', '关闭'),
  theme: b('Toggle color theme', '切换明暗主题'),
  language: b('Switch to Chinese', '切换到英文'),
  menu: b('Open docs menu', '打开文档目录'),
  skip: b('Skip to content', '跳转到正文'),
  copy: b('Copy', '复制'),
  copied: b('Copied', '已复制'),
  openImage: b('Zoom screenshot', '点击放大查看'),
  original: b('Open original', '打开原图'),
  actual: b('Actual size', '实际大小'),
  fit: b('Fit to width', '适应宽度'),
  loading: b('Loading image…', '正在加载图片…'),
  imageError: b('Could not load image. Open the original file instead.', '图片加载失败，请打开原图查看。'),
  next: b('Next step', '下一步'),
  previous: b('Previous', '上一步'),
  replay: b('Replay', '重新演示'),
  step: b('Step', '步骤'),
  partsTitle: b('All 12 Chapters · Complete Documentation', '全部 12 章完整目录'),
  masterFlowTitle: b('Interactive Workflow & Deployment Map', '全景交互式流程图'),
  screenshotsHeading: b('Interface previews', '界面参考截图'),
  flowFallbackNote: b('Interactive flowchart requires JavaScript. Below are the steps in this workflow:', '交互式流程图需要启用 JavaScript，以下为本流程核心步骤：'),
  footerTagline: b('Open tools. Shared conversations. Human direction.', '开放工具，共同协作，由人掌舵。'),
  footerNote: b(
    'Maintained inside hagency-desktop · Visual language shared with hagency.org · Verified on v0.5.0-rc.22.',
    '维护于 hagency-desktop 仓库 · 沿用 hagency.org 视觉规范 · 基于 v0.5.0-rc.22 实测与部署指南整理。',
  ),
  editOnGithub: b('Source on GitHub', '查看 Markdown 源码'),
  backToCover: b('Back to Docs Home', '返回文档首页'),
};
