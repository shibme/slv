import { html, type Html } from './html.ts';
import { site } from './site.ts';

/** The pages of the website up to version 0.25, and where their content is now. Others still link to them. */
const MOVED: Record<string, string> = {
  blog: '',
  charts: 'docs/#install-the-operator',
  'markdown-page': '',
  search: 'docs/',
  'docs/category/command-reference': 'docs/#commands',
  'docs/category/components': 'docs/#how-it-works-in-one-minute',
  'docs/category/environment': 'docs/#slv-env',
  'docs/category/extensions': 'docs/#pipelines-and-containers',
  'docs/category/guide': 'docs/#set-up-a-profile-for-your-team',
  'docs/category/kubernetes': 'docs/#kubernetes',
  'docs/category/profile': 'docs/#slv-profile',
  'docs/category/system': 'docs/#other-commands',
  'docs/category/vault': 'docs/#slv-vault',
  'docs/command-reference/environment/add': 'docs/#slv-env-add',
  'docs/command-reference/environment/del': 'docs/#slv-env-rm',
  'docs/command-reference/environment/list': 'docs/#slv-env-ls',
  'docs/command-reference/environment/new': 'docs/#slv-env-new-self',
  'docs/command-reference/environment/set-self': 'docs/#slv-env-set-self',
  'docs/command-reference/environment/show': 'docs/#slv-env-show',
  'docs/command-reference/profile/del': 'docs/#other-profile-commands',
  'docs/command-reference/profile/list': 'docs/#other-profile-commands',
  'docs/command-reference/profile/new': 'docs/#slv-profile-new-git',
  'docs/command-reference/profile/set-active': 'docs/#other-profile-commands',
  'docs/command-reference/profile/sync': 'docs/#other-profile-commands',
  'docs/command-reference/system': 'docs/#other-commands',
  'docs/command-reference/vault/access': 'docs/#slv-vault-access',
  'docs/command-reference/vault/deref': 'docs/#slv-vault-deref',
  'docs/command-reference/vault/get': 'docs/#slv-vault-get',
  'docs/command-reference/vault/list': 'docs/#slv-vault-list',
  'docs/command-reference/vault/new': 'docs/#slv-vault-new',
  'docs/command-reference/vault/put': 'docs/#slv-vault-put',
  'docs/command-reference/vault/ref': 'docs/#slv-vault-ref',
  'docs/command-reference/vault/rm': 'docs/#slv-vault-rm',
  'docs/command-reference/vault/run': 'docs/#slv-vault-run',
  'docs/command-reference/vault/update': 'docs/#slv-vault-update',
  'docs/components/environment': 'docs/#environments',
  'docs/components/profile': 'docs/#profiles',
  'docs/components/vault': 'docs/#vaults',
  'docs/contributing': 'docs/#contribute',
  'docs/extensions/slv-in-github-actions': 'docs/#github-actions',
  'docs/extensions/slv-in-kubernetes/job': 'docs/#without-an-operator',
  'docs/extensions/slv-in-kubernetes/operator': 'docs/#install-the-operator',
  'docs/extensions/slv-in-kubernetes/setting-env-secret': 'docs/#install-the-operator',
  'docs/extensions/slv-in-kubernetes/the-slv-crd': 'docs/#deploy-a-vault',
  'docs/installation': 'docs/#install',
  'docs/integration-guide/git-profile': 'docs/#set-up-a-profile-for-your-team',
  'docs/interactive-mode': 'docs/#terminal-interface',
  'docs/overview': 'docs/#the-idea',
  'docs/quick-start': 'docs/#your-first-vault',
};

/** A page that leads on at once, to browsers and to search engines. */
const forward = (target: string, more?: Html): string => html`<!doctype html>
<html lang="en">
<head>
<meta charset="utf-8">
<meta name="viewport" content="width=device-width, initial-scale=1">
<meta name="color-scheme" content="light dark">
<title>This page has moved | ${site.name}</title>
<meta http-equiv="refresh" content="0; url=${site.path(target)}">
<link rel="canonical" href="${site.url(target.replace(/#.*/, ''))}">${more}
</head>
<body><p>This page is <a href="${site.path(target)}">here</a> now.</p></body>
</html>
`.value;

export function movedPages(): [path: string, markup: string][] {
  const pages = Object.entries(MOVED).map(([path, target]): [string, string] => [`${path}/`, forward(target)]);
  // Up to version 0.25, SLV was a Go module, too. Its name is bound to this address, so others have no use for it.
  if (site.isOriginal) pages.push(['slv/', forward('', html`<meta name="go-import" content="slv.sh/slv git ${site.github}">`)]);
  return pages;
}
