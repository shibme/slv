import { html } from '../html.ts';
import { icon } from '../icons.ts';
import type { Page } from '../layout.ts';
import { site } from '../site.ts';
import { cipher } from '../widgets.ts';

export const missingPage = (): Page => ({
  path: '404.html',
  name: 'missing',
  title: 'Page not found | SLV',
  description: 'This page does not exist.',
  body: html`<div class="missing">
<p class="missing-code" aria-hidden="true" data-reveal="404 not found">${cipher('missing', 21).slice(8)}</p>
<h1>No key opens this page</h1>
<p class="lead">It doesn't exist, or it has moved. The documentation is one page now, and the search finds everything in it.</p>
<div class="actions"><a class="button primary" href="${site.path('docs/')}">Open the documentation${icon('arrow')}</a><button type="button" class="button" data-search="${site.path()}">${icon('search')}Search</button></div>
</div>`,
});
