import { Marked, type Token, type Tokens } from 'marked';
import { highlight } from './highlight.ts';
import { escape, html, plain, raw, type Html } from './html.ts';
import { icon, isIcon, type IconName } from './icons.ts';
import { slug } from './slug.ts';

/** A heading with everything below it, down to the next heading of the same kind. */
export interface Section {
  id: string;
  title: string;
  level: number;
  heading: Html;
  body: Html;
  text: string;
  codes: Tokens.Code[];
  /** What the rows of its tables are about, and what they say. */
  rows: [name: string, text: string][];
  children: Section[];
}

export interface Document {
  title: string;
  /** What this is about, in one paragraph. */
  lead: Html;
  about: Html;
  /** The table at the start: what somebody wants, and where to go. */
  tasks: { want: string; target: string; name: string }[];
  parts: Section[];
}

/** Draws an interactive piece and says how many of the tokens after it belong to it. */
export type Widget = (following: Token[]) => { markup: Html; used: number };

const ALERTS: Record<string, { title: string; icon: IconName }> = {
  note: { title: 'Good to know', icon: 'idea' },
  tip: { title: 'Tip', icon: 'check' },
  warning: { title: 'Watch out', icon: 'shield' },
};

export const codeBlock = (code: string, language = ''): Html => html`<figure class="code" data-language="${language}"><pre tabindex="0"><code>${highlight(code, language)}</code></pre><button class="copy" type="button" aria-label="Copy">${icon('copy')}${icon('check')}</button></figure>`;

export interface Tab {
  title: string;
  body: Html;
  icon?: IconName;
  /** A few more words, for tabs that have room for them. */
  hint?: string;
}

/** Without JavaScript and on paper, all panels are shown with their titles. */
export const tabs = (name: string, items: Tab[], label: string, vertical = false): Html => html`<div class="tabs" data-tabs>
<div class="tab-list${!vertical && ' slide'}" role="tablist" aria-label="${label}"${vertical ? raw(' aria-orientation="vertical"') : raw(' data-slide')}>${items.map(({ title, icon: symbol, hint }, index) => html`<button type="button" role="tab" id="${name}-tab-${index}" aria-controls="${name}-panel-${index}" aria-selected="${index === 0 ? 'true' : 'false'}"${index ? raw(' tabindex="-1"') : ''}>${symbol && icon(symbol)}${hint ? html`<span><strong>${title}</strong><small>${hint}</small></span>` : title}</button>`)}</div>
${items.map(({ title, body }, index) => html`<div class="tab-panel" role="tabpanel" id="${name}-panel-${index}" aria-labelledby="${name}-tab-${index}"><p class="tab-title"><strong>${title}</strong></p>${body}</div>`)}
</div>`;

/** Places with moving dots between them: `file: shop.slv.yaml | cube: SLV resource`. */
export const flow = (definition: string): Html => html`<ol class="flow">${definition.split('|').map((step) => {
  const [name = '', label = ''] = step.split(/:(.*)/).map((part) => part.trim());
  if (!isIcon(name)) throw new Error(`There is no icon "${name}" for a flow`);
  return html`<li><span class="flow-icon">${icon(name)}</span><span>${label}</span></li>`;
})}</ol>`;

const marked = new Marked({
  renderer: {
    code: ({ text, lang }) => codeBlock(text, lang).value,
    // Short pieces, such as options, stay in one line. Long names break between their words.
    codespan: ({ text }) => (text.length < 31 ? html`<code class="keep">${text}</code>`.value : `<code>${escape(text).replace(/([./_-])(?=\w)|(?<=[a-z])(?=[A-Z])/g, '$1<wbr>')}</code>`),
    link({ href, tokens }) {
      const external = /^https?:/.test(href);
      return html`<a href="${href}"${external && raw(' rel="noopener"')}>${raw(this.parser.parseInline(tokens))}</a>`.value;
    },
    table({ header, rows }) {
      const answers: Record<string, IconName> = { Yes: 'check', No: 'close' };
      const cell = ({ text, tokens }: Tokens.TableCell): string => {
        const answer = answers[text];
        return answer ? html`<span class="${text.toLowerCase()}">${icon(answer)}${text}</span>`.value : this.parser.parseInline(tokens);
      };
      const head = header.map((token) => (token.text ? `<th scope="col">${cell(token)}</th>` : '<td></td>')).join('');
      // On phones, a row becomes a card. Its first two cells explain themselves, the others need their title.
      const label = (index: number): string => {
        const title = header[index]?.text.replaceAll('`', '') ?? '';
        return index > 1 || (index === 1 && !header[0]?.text) ? ` data-label="${title}${title.endsWith('?') ? '' : ':'}"` : '';
      };
      const body = rows.map((row) => `<tr>${row.map((token, index) => `<td${label(index)}>${cell(token)}</td>`).join('')}</tr>`).join('');
      return `<div class="table" data-columns="${header.length}"><table><thead><tr>${head}</tr></thead><tbody>${body}</tbody></table></div>`;
    },
    blockquote({ tokens }) {
      const markup = this.parser.parse(tokens);
      const [, kind = ''] = markup.match(/^<p>\[!(\w+)\]\s*/) ?? [];
      const alert = ALERTS[kind.toLowerCase()];
      if (!alert) return `<blockquote>${markup}</blockquote>`;
      return html`<div class="alert ${kind.toLowerCase()}" role="note"><p class="alert-title">${icon(alert.icon)}${alert.title}</p>${raw(markup.replace(/^<p>\[!\w+\]\s*/, '<p>'))}</div>`.value;
    },
  },
});

const DIRECTIVE = /^<!--\s*(\/?\w+)(?::\s*([\s\S]*?))?\s*-->/;

export const renderToken = (token: Token): Html => raw(marked.parser([token]));

const strongStart = (token: Token | undefined): string => {
  const first = token?.type === 'paragraph' ? (token as Tokens.Paragraph).tokens[0] : undefined;
  return first?.type === 'strong' ? (first as Tokens.Strong).text : '';
};

const isTabTitle = (token: Token): boolean => strongStart(token) !== '' && (token as Tokens.Paragraph).tokens.length === 1;

export function parseDocument(markdown: string, widgets: Record<string, Widget>): Document {
  const ids = new Set<string>();
  let tabGroups = 0;

  function renderTabs(tokens: Token[]): Html {
    const items: { title: string; tokens: Token[] }[] = [];
    for (const token of tokens) {
      if (isTabTitle(token)) items.push({ title: strongStart(token), tokens: [] });
      else items.at(-1)?.tokens.push(token);
    }
    return tabs(`tabs-${++tabGroups}`, items.map((item) => ({ title: item.title, body: renderAll(item.tokens) })), 'Choose one');
  }

  /** `**1. Do this.**` starts a step. It ends at the next step, or at a note, a heading or a widget. */
  function renderSteps(tokens: Token[]): { markup: Html; used: number } {
    const steps: Token[][] = [];
    let used = 0;
    for (const token of tokens) {
      if (/^\d+\. /.test(strongStart(token))) steps.push([token]);
      else if (['blockquote', 'heading', 'html'].includes(token.type)) break;
      else steps.at(-1)?.push(token);
      used++;
    }
    const markup = html`<ol class="steps">${steps.map((step) => html`<li>${raw(renderAll(step, true).value.replace(/<strong>\d+\. /, '<strong>'))}</li>`)}</ol>`;
    return { markup, used };
  }

  function renderAll(tokens: Token[], insideStep = false): Html {
    const parts: Html[] = [];
    for (let index = 0; index < tokens.length; index++) {
      const token = tokens[index]!;
      const [, directive, argument = ''] = (token.type === 'html' && token.raw.match(DIRECTIVE)) || [];
      if (directive === 'tabs') {
        const end = tokens.findIndex((other, position) => position > index && other.type === 'html' && other.raw.includes('/tabs'));
        if (end < 0) throw new Error('A group of tabs has no end');
        parts.push(renderTabs(tokens.slice(index + 1, end)));
        index = end;
      } else if (directive === 'flow') {
        parts.push(flow(argument));
      } else if (directive === 'widget') {
        const widget = widgets[argument];
        if (!widget) throw new Error(`There is no widget "${argument}"`);
        const { markup, used } = widget(tokens.slice(index + 1).filter(({ type }) => type !== 'space'));
        parts.push(markup);
        for (let left = used; left > 0; ) if (tokens[++index]?.type !== 'space') left--;
      } else if (directive) {
        throw new Error(`Nobody knows what <!-- ${directive} --> means`);
      } else if (!insideStep && /^1\. /.test(strongStart(token))) {
        const { markup, used } = renderSteps(tokens.slice(index));
        parts.push(markup);
        index += used - 1;
      } else {
        parts.push(renderToken(token));
      }
    }
    return html`${parts}`;
  }

  function buildSections(tokens: Token[], level: number): Section[] {
    const starts = tokens.flatMap((token, index) => (token.type === 'heading' && (token as Tokens.Heading).depth === level ? [index] : []));
    return starts.map((start, position) => {
      const { tokens: inline } = tokens[start] as Tokens.Heading;
      const inside = tokens.slice(start + 1, starts[position + 1]);
      const firstChild = inside.findIndex(({ type }) => type === 'heading');
      const own = firstChild < 0 ? inside : inside.slice(0, firstChild);
      const heading = raw(marked.Parser.parseInline(inline));
      const title = plain(heading.value);
      const id = slug(title);
      if (ids.has(id)) throw new Error(`Two headings are called "${title}"`);
      ids.add(id);
      const next = inside.find(({ type }) => type === 'heading') as Tokens.Heading | undefined;
      if (next && next.depth !== level + 1) throw new Error(`"${next.text}" skips a level below "${title}"`);
      const body = renderAll(own);
      return {
        id,
        title,
        level,
        heading,
        body,
        text: plain(own.map((token) => (token.type === 'html' || token.type === 'table' ? '' : marked.parser([token]).replace(/<\/(p|li|td|th|figure)>/g, ' '))).join(' ')),
        codes: own.filter((token): token is Tokens.Code => token.type === 'code'),
        rows: own.flatMap((token) => (token.type === 'table' ? (token as Tokens.Table).rows.map((cells): [string, string] => cells.map(({ tokens: inside }) => plain(marked.Parser.parseInline(inside))).reduce<[string, string]>(([name, more], cell, index) => (index ? [name, `${more} ${cell}`.trim()] : [cell, '']), ['', ''])) : [])),
        children: buildSections(inside, level + 1),
      };
    });
  }

  const tokens = marked.lexer(markdown);
  const [first, ...rest] = tokens;
  if (first?.type !== 'heading' || (first as Tokens.Heading).depth !== 1) throw new Error('The document has to start with its title');
  const intro = rest.slice(0, rest.findIndex(({ type }) => type === 'heading')).filter(({ type }) => type !== 'space');
  const [lead, about, table] = intro as [Tokens.Paragraph, Tokens.Paragraph, Tokens.Table];
  if (intro.length !== 3 || lead.type !== 'paragraph' || about.type !== 'paragraph' || table.type !== 'table') {
    throw new Error('The document has to start with two paragraphs and a table of tasks');
  }
  return {
    title: (first as Tokens.Heading).text,
    lead: raw(marked.Parser.parseInline(lead.tokens)),
    about: raw(marked.Parser.parseInline(about.tokens)),
    tasks: table.rows.map(([want, target]) => {
      const link = target?.tokens[0] as Tokens.Link | undefined;
      if (link?.type !== 'link') throw new Error(`"${want?.text}" leads nowhere`);
      return { want: want?.text ?? '', target: link.href, name: link.text };
    }),
    parts: buildSections(rest, 2),
  };
}

/** All sections in the order of the document. */
export const flatten = (sections: Section[]): Section[] => sections.flatMap((section) => [section, ...flatten(section.children)]);

/** The document for agents and other readers of plain Markdown: without the marks for this site. */
export const cleanMarkdown = (markdown: string): string => markdown.replace(/^<!--.*-->\n\n?/gm, '');
