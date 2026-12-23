import type { Locale } from './site';

export const UI_COPY: Record<
  Locale,
  {
    nav: {
      ariaLabel: string;
      download: string;
      pricing: string;
      compare: string;
      useCases: string;
      calculator: string;
      docs: string;
      github: string;
      cta: string;
      themeToggle: string;
    };
    footer: {
      tagline: string;
      colProduct: string;
      colCompare: string;
      colResources: string;
      colLegal: string;
      contactLabel: string;
      links: {
        home: string;
        download: string;
        pricing: string;
        quietTeams: string;
        selfHosted: string;
        calculator: string;
        vsSlack: string;
        vsMattermost: string;
        vsZulip: string;
        vsRocketChat: string;
        vsDiscord: string;
        vsTeams: string;
        allCompare: string;
        benchmarks: string;
        migrateSlack: string;
        security: string;
        privacy: string;
        terms: string;
        dpa: string;
        securityTxt: string;
        cookieSettings: string;
        buyersGuide: string;
        docs: string;
        changelog: string;
        contact: string;
        llmsTxt: string;
        llmsFull: string;
        sitemap: string;
      };
      copyright: string;
    };
    common: {
      verdict: string;
      readMore: string;
      copyCommand: string;
      copied: string;
      updated: string;
      markdownView: string;
      home: string;
    };
  }
> = {
  en: {
    nav: {
      ariaLabel: 'Primary navigation',
      download: 'Download',
      pricing: 'Pricing',
      compare: 'Compare',
      useCases: 'Use Cases',
      calculator: 'TCO Calculator',
      docs: 'Docs',
      github: 'GitHub',
      cta: 'Start Cloud Free',
      themeToggle: 'Toggle color theme',
    },
    footer: {
      tagline:
        'Quiet, local-first, AGPLv3 open-source team communication. Built in 100% Pure Rust (longbridge/nsh) with ~55 MB native clients, unlimited members on every tier, and a single-binary Rust/Axum + PostgreSQL backend.',
      colProduct: 'Product',
      colCompare: 'Comparisons',
      colResources: 'Resources & Docs',
      colLegal: 'Trust & Legal',
      contactLabel: 'Support & Sales',
      links: {
        home: 'Overview',
        download: 'Download Apps',
        pricing: 'Pricing (Zero Per-Seat)',
        quietTeams: 'Quiet Engineering Teams',
        selfHosted: 'Self-Hosted Team Chat',
        calculator: 'Slack Cost Calculator',
        vsSlack: 'OarChat vs Slack',
        vsMattermost: 'OarChat vs Mattermost',
        vsZulip: 'OarChat vs Zulip',
        vsRocketChat: 'OarChat vs Rocket.Chat',
        vsDiscord: 'OarChat vs Discord',
        vsTeams: 'OarChat vs Microsoft Teams',
        allCompare: 'All Comparisons',
        benchmarks: '2026 RAM Benchmarks',
        migrateSlack: 'Migrate From Slack',
        security: 'EU GDPR & Security',
        privacy: 'Privacy Policy',
        terms: 'Terms of Service',
        dpa: 'GDPR DPA & Subprocessors',
        securityTxt: 'Security Policy (security.txt)',
        cookieSettings: 'Cookie Settings',
        buyersGuide: '2026 Slack Alternatives',
        docs: 'Self-Hosting & Docs',
        changelog: 'Changelog',
        contact: 'Contact Support',
        llmsTxt: 'llms.txt',
        llmsFull: 'llms-full.txt',
        sitemap: 'Sitemap',
      },
      copyright: '© 2026 OarChat · AGPLv3 Open Source',
    },
    common: {
      verdict: 'Direct Answer · TL;DR',
      readMore: 'Explore',
      copyCommand: 'Copy',
      copied: 'Copied',
      updated: 'Updated',
      markdownView: 'View Markdown (.md)',
      home: 'Home',
    },
  },
  zh: {
    nav: {
      ariaLabel: '主导航',
      download: '下载',
      pricing: '定价方案',
      compare: '竞品对比',
      useCases: '应用场景',
      calculator: '成本计算器',
      docs: '部署文档',
      github: 'GitHub',
      cta: '免费创建云端工作区',
      themeToggle: '切换深浅色主题',
    },
    footer: {
      tagline:
        '安静、本地优先的 AGPLv3 开源团队沟通平台。100% Pure Rust（longbridge/nsh）六端原生客户端（~55 MB 内存），全档位无限成员不按人数收费，单二进制 Rust/Axum + PostgreSQL 驱动。',
      colProduct: '产品与方案',
      colCompare: '竞品对比',
      colResources: '资源与文档',
      colLegal: '安全与合规',
      contactLabel: '客服与商务联系',
      links: {
        home: '产品总览',
        download: '客户端下载',
        pricing: '定价方案（不按人数收费）',
        quietTeams: '安静专注的研发协作',
        selfHosted: '私有化团队沟通',
        calculator: 'Slack 与 SSO 成本计算器',
        vsSlack: 'OarChat 对比 Slack',
        vsMattermost: 'OarChat 对比 Mattermost',
        vsZulip: 'OarChat 对比 Zulip',
        vsRocketChat: 'OarChat 对比 Rocket.Chat',
        vsDiscord: 'OarChat 对比 Discord',
        vsTeams: 'OarChat 对比 Teams',
        allCompare: '全部对比矩阵',
        benchmarks: '2026 内存与速度实测',
        migrateSlack: '从 Slack 无损搬家指南',
        security: '安全架构与 EU GDPR',
        privacy: '隐私政策',
        terms: '服务条款',
        dpa: 'GDPR DPA 与子处理商',
        securityTxt: '漏洞披露（security.txt）',
        cookieSettings: 'Cookie 偏好设置',
        buyersGuide: '2026 Slack 替代选型指南',
        docs: '私有部署与文档',
        changelog: '更新日志',
        contact: '联系客服',
        llmsTxt: 'llms.txt',
        llmsFull: 'llms-full.txt',
        sitemap: 'Sitemap',
      },
      copyright: '© 2026 OarChat · AGPLv3 开源协议',
    },
    common: {
      verdict: '核心结论 · TL;DR',
      readMore: '查看详情',
      copyCommand: '复制',
      copied: '已复制',
      updated: '更新于',
      markdownView: '纯 Markdown 视图 (.md)',
      home: '首页',
    },
  },
};
