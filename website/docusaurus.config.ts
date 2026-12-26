import {themes as prismThemes} from 'prism-react-renderer';
import {execSync} from 'node:child_process';
import type {Config} from '@docusaurus/types';
import type * as Preset from '@docusaurus/preset-classic';


function resolveRepository(): string {
  if (process.env.GITHUB_REPOSITORY) {
    return process.env.GITHUB_REPOSITORY;
  }
  try {
    const remote = execSync('git config --get remote.origin.url', {stdio: ['ignore', 'pipe', 'ignore']})
      .toString()
      .trim();
    const match = remote.match(/github\.com[:/]([^/]+\/[^/]+?)(?:\.git)?$/);
    if (match) {
      return match[1];
    }
  } catch {
    // Local builds without a GitHub remote use the original repository.
  }
  return 'amagioss/slv';
}

function resolveSiteUrl(): string {
  const configured = process.env.SLV_SITE_URL?.trim() || 'https://slv.sh';
  return configured.replace(/\/+$/, '');
}

function resolveBaseUrl(): string {
  const configured = process.env.SLV_BASE_URL?.trim() || '/';
  const trimmed = configured.replace(/^\/+|\/+$/g, '');
  return trimmed ? `/${trimmed}/` : '/';
}

const repository = resolveRepository();
const [repositoryOwner, repositoryName] = repository.split('/');
const siteUrl = resolveSiteUrl();
const baseUrl = resolveBaseUrl();

// This runs in Node.js - Don't use client-side code here (browser APIs, JSX...)

const config: Config = {
  title: 'Secure Local Vault (SLV)',
  tagline: 'Securely store, share, and access secrets alongside the codebase.',
  favicon: 'img/slv.svg',

  // Set the production url of your site here
  url: siteUrl,
  // Set the /<baseUrl>/ pathname under which your site is served
  // For GitHub pages deployment, it is often '/<projectName>/'
  baseUrl,

  // GitHub pages deployment config.
  // If you aren't using GitHub pages, you don't need these.
  organizationName: repositoryOwner,
  projectName: repositoryName,

  onBrokenLinks: 'throw',
  onBrokenMarkdownLinks: 'warn',

  markdown: {
    mermaid: true,
    // Commands in the docs use the original site. Point them at the site being built.
    preprocessor: ({fileContent}) => fileContent.replaceAll('https://slv.sh/', `${siteUrl}${baseUrl}`),
  },
  // Even if you don't use internationalization, you can use this field to set
  // useful metadata like html lang. For example, if your site is Chinese, you
  // may want to replace "en" with "zh-Hans".
  i18n: {
    defaultLocale: 'en',
    locales: ['en'],
  },

  presets: [
    [
      'classic',
      {
        docs: {
          sidebarPath: './sidebars.ts',
          // Please change this to your repo.
          // Remove this to remove the "edit this page" links.
          // editUrl:
          //   'https://github.com/facebook/docusaurus/tree/main/packages/create-docusaurus/templates/shared/',
        },
        blog: {
          showReadingTime: true,
          feedOptions: {
            type: ['rss', 'atom'],
            xslt: true,
          },
          // Please change this to your repo.
          // Remove this to remove the "edit this page" links.
          editUrl:
            'https://github.com/facebook/docusaurus/tree/main/packages/create-docusaurus/templates/shared/',
          // Useful options to enforce blogging best practices
          onInlineTags: 'warn',
          onInlineAuthors: 'warn',
          onUntruncatedBlogPosts: 'warn',
        },
        theme: {
          customCss: './src/css/custom.css',
        },
      } satisfies Preset.Options,
    ],
  ],

  themes: ['@docusaurus/theme-mermaid'],
  
  plugins: [
    [
      require.resolve('@easyops-cn/docusaurus-search-local'),
      {
        // Options for local search
        indexBlog: true, // Index blog posts at /blog path
        indexPages: true, // Set to true if you want to index pages
        docsRouteBasePath: '/docs', // Base path for docs
        blogRouteBasePath: '/blog', // Base path for blog
        language: ['en'], // Languages to index
        hashed: true, // Use hashed file names for better caching
        highlightSearchTermsOnTargetPage: true, // Highlight search terms on the target page
        searchResultLimits: 8, // Maximum number of search results to display
        searchResultContextMaxLength: 50, // Maximum length of context around search terms
        // Disable search page - only use modal search
        explicitSearchResultPath: false,
      },
    ],
  ],
  
  customFields: {
    repository,
    repositoryOwner,
    repositoryName,
    repositoryUrl: `https://github.com/${repository}`,
  },

  themeConfig: {
    // Replace with your project's social card
    image: 'img/slv-social-card.jpg',
    colorMode: {
      defaultMode: 'dark',
      disableSwitch: false,
      respectPrefersColorScheme: false,
    },
    navbar: {
      title: 'SLV',
      logo: {
        alt: 'SLV Logo',
        src: 'img/slv.svg',
      },
      items: [
        {
          type: 'docSidebar',
          sidebarId: 'documentationSidebar',
          position: 'left',
          label: 'Docs',
        },
        {
          type: 'search',
          position: 'right',
        },
        // {to: '/blog', label: 'Blog', position: 'left'},
        // {
        //   href: 'https://github.com/facebook/docusaurus',
        //   label: 'GitHub',
        //   position: 'right',
        // },
        {
          href: `https://github.com/${repository}`,
          position: 'right',
          className: 'header-github-link',
          'aria-label': 'GitHub repository',
        }
      ],
    },
    footer: {
      style: 'dark',
      links: [],
      copyright: `Made with ❤️ from 🇮🇳 for a secure decentralized future.`,
    },
    prism: {
      theme: prismThemes.github,
      darkTheme: prismThemes.dracula,
    },
  } satisfies Preset.ThemeConfig,
};

export default config;
