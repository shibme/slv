import { readdirSync, readFileSync } from 'node:fs';
import { join } from 'node:path';
import { html } from '../src/html.ts';
import { parseDocument, type Section } from '../src/markdown.ts';
import { docsWidgets } from '../src/widgets.ts';
import type { Screens } from '../src/screens.ts';

const nothing = { markup: html``, used: 0 };

/** Every section that the page leads to. */
function wantedSections(): string[] {
  const folder = join(import.meta.dirname, 'src');
  const files = readdirSync(folder, { recursive: true, encoding: 'utf8' }).filter((name) => name.endsWith('.ts'));
  const code = files.map((name) => readFileSync(join(folder, name), 'utf8')).join('\n');
  const lists = [...code.matchAll(/\bguide: \[([^\]]*)\]/g)].flatMap(([, list = '']) => [...list.matchAll(/'([^']+)'/g)]);
  return [...lists, ...code.matchAll(/\b(?:guide: |explain\()'([^']+)'/g)].map(([, id = '']) => id);
}

/** The documentation, cut into its sections. Whatever the page leads to has to be there. */
export function makeGuide(): { sections: object[] } {
  // Not with the names of a fork, as on the website: the result must not depend on who makes it.
  const text = readFileSync(join(import.meta.dirname, '../content/docs.md'), 'utf8');
  // The page does these things itself, or shows them for real.
  const widgets = { ...docsWidgets({} as Screens, ''), tui: () => nothing, composer: () => nothing };
  const document = parseDocument(text, widgets);
  const sections = document.parts.flatMap((part) => entries(part, ''));
  const known = new Set(sections.map(({ id }) => id));
  const missing = [...new Set(wantedSections())].filter((id) => !known.has(id));
  if (missing.length) throw new Error(`The page leads to sections that the documentation doesn’t have: ${missing.join(', ')}`);
  return { sections };
}

const entries = (section: Section, parent: string): { id: string }[] => [
  {
    id: section.id,
    level: section.level,
    title: section.title,
    parent,
    // The page allows no styles inside of markup, so it sets them itself.
    html: section.body.value.replaceAll(' style="', ' data-style="').replaceAll('class="copy"', 'class="copy" data-do="copy-code"'),
    text: section.text,
    rows: section.rows,
  } as { id: string },
  ...section.children.flatMap((child) => entries(child, section.id)),
];

