import { html, type Html } from '../../../src/html.ts';
import { icon } from '../../../src/icons.ts';
import { when } from '../dom.ts';
import { at } from '../format.ts';
import { commandLine } from '../parts.ts';
import { addView } from '../router.ts';
import { ask, loadState, state } from '../session.ts';
import { inTerminal } from '../terminal.ts';

const row = (label: string, value: Html | string): Html | false => Boolean(value) && html`<div><dt>${label}</dt><dd>${value}</dd></div>`;

const draw = (): Html => {
  const { version, commit, builtAt, release, rust, platform, data, me, profile } = state();
  return html`<div class="page"><header class="page-head"><div class="page-title"><h1>About this installation</h1><p class="page-sub">SLV on this computer</p></div></header>
<section class="panel-card"><dl class="facts-list">${row('Version', version)}${row('Built', builtAt && at(Date.parse(builtAt)))}${row('Commit', commit && html`<code>${commit.slice(0, 12)}</code>`)}${row('Release', release && html`<a href="${release}" target="_blank" rel="noopener noreferrer">${release}</a>`)}${row('Platform', platform)}${row('Rust', rust)}${row('Folder of SLV', data && html`<code>${data}</code>`)}${row('Your environment', me.isRegistered ? (me.environment?.name ?? 'registered') : 'none')}${row('Profile', profile?.name ?? 'none')}</dl></section>
<section class="panel-card danger-card"><div><h2>Delete everything that SLV keeps here</h2><p>All profiles and your own environment go away from this computer. Vaults stay as they are. Without a copy of your secret binding, nobody can use your environment any more.</p></div><button type="button" class="button danger" data-do="reset">${icon('trash')}Delete everything</button></section>
<div class="cli-place">${commandLine('slv version')}</div></div>`;
};

addView('system', { tab: '', guide: ['files-on-your-computer', 'environment-variables', 'report-a-weakness'], title: () => 'About', load: async () => void (await loadState()), draw });

when({ reset: () => inTerminal('SLV asks once more whether it should really delete everything.', ask('reset')) });
