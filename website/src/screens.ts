import { readFileSync } from 'node:fs';
import { join } from 'node:path';
import { escape, html, raw, type Html } from './html.ts';
import { localize } from './site.ts';

/** Real screens of `slv tui`, and the screen that each key leads to. Rows are shared, because most of them repeat. */
interface Recording {
  first: string;
  styles: [color: string, background: string, bold: boolean][];
  rows: Row[];
  screens: Record<string, number[]>;
  moves: Record<string, Record<string, string>>;
}

export interface Screens {
  first: string;
  /** Finds what is chosen on a screen, such as a row or a button. */
  chosen: string;
  rows: string[];
  screens: Record<string, number[]>;
  moves: Record<string, Record<string, string>>;
  styles: string;
}

/** Frames are drawn with CSS, so that they fit together in every font. */
const SHAPES: Record<string, string> = {
  '─': 'h', '│': 'v', '┌': 'h v r b', '┐': 'h v l b', '└': 'h v r t', '┘': 'h v l t',
  '═': 'h d', '║': 'v d', '╔': 'h v d r b', '╗': 'h v d l b', '╚': 'h v d r t', '╝': 'h v d l t',
  '▓': 'k3', '▒': 'k2', '░': 'k1',
};

/** Every piece says how many cells it takes. The row is a grid, so that nothing depends on the width of letters. */
function drawRun([style, text]: [number, string]): string {
  return [...text.matchAll(/([─═▓▒░])\1*|([│┌┐└┘║╔╗╚╝])|(\p{Extended_Pictographic})\uFE0F?|([^\x20-\x7e])\4*|[\x20-\x7e]+/gu)]
    .map(([part, line, corner, picture]) => {
      const shape = SHAPES[line ?? corner ?? ''];
      const wide = picture !== undefined && picture.codePointAt(0)! > 0xffff;
      const cells = wide ? 2 : picture ? 1 : part.length;
      const looks = [`s${style}`, shape ?? (wide ? 'wide' : '')].filter(Boolean).join(' ');
      return `<i class="${looks}"${cells > 1 ? ` style="--n:${cells}"` : ''}>${shape ? '' : escape(part.trimEnd())}</i>`;
    })
    .join('');
}

/** The program is drawn for dark terminals. In the light, every color gets as dark as it was bright. */
const inBoth = (color: string): string => `light-dark(oklch(from #${color} calc(1 - 0.82*l) c h),#${color})`;

/** A background with a color of its own, such as that of a chosen row, is fine in both. */
const isVivid = (color: string): boolean => {
  const [red = 0, green = 0, blue = 0] = color.match(/../g)!.map((part) => parseInt(part, 16));
  return Math.max(red, green, blue) - Math.min(red, green, blue) > 40;
};

type Row = [style: number, text: string][];

/** Puts a text in the place of another one. The row keeps its width, the way the program does it. */
const fit = (text: string, width: number): string => (text.length > width ? `${text.slice(0, width - 1)}…` : text.padEnd(width));

/** Replaces the address of the repository. */
const localizeRow = (row: Row): Row => row.map(([style, text]) => [style, fit(localize(text).trimEnd(), text.length)]);

/** The recording is older than the release. So what the demo says about the program comes from the release itself. */
function updateRow(row: Row, about: string): Row {
  return row.map(([style, text], index) => {
    const label = row[index - 1]?.[1].trim() ?? '';
    if (!/^((SLV |Rust )?Version|Built At|Release|Git Commit|Platform)$/.test(label)) return [style, text];
    const value = about.match(new RegExp(`^${label === 'Version' ? 'SLV Version' : label} *: (.+)$`, 'm'))?.[1];
    if (!value) return [style, text];
    // Without the "v" in front of the version, and the commit of Rust behind its version
    const short = value.replace(/^v(?=\d)| \(.*/g, '').trimEnd();
    return [style, fit(text.startsWith(': ') ? `: ${short}` : short, text.length)];
  });
}

/** `about` is what `slv version` prints in the latest release. Without it, the demo shows what was recorded. */
export function loadScreens(about = process.env.SLV_ABOUT ?? ''): Screens {
  const recording = JSON.parse(readFileSync(join(import.meta.dirname, '../data/tui.json'), 'utf8')) as Recording;
  return {
    first: recording.first,
    chosen: recording.styles.flatMap(([, background], index) => (background && isVivid(background) ? `.s${index}` : [])).join(),
    rows: recording.rows.map((row) => localizeRow(updateRow(row, about)).map(drawRun).join('')),
    screens: recording.screens,
    moves: recording.moves,
    styles: recording.styles.map(([color, background, bold], index) => `.s${index}{--c:${background && isVivid(background) ? `#${color}` : inBoth(color)}${background ? `;background:${isVivid(background) ? `#${background}` : inBoth(background)}` : ''}${bold ? ';font-weight:700' : ''}}`).join(''),
  };
}

export const screenTable = ({ rows, screens }: Screens, name: string): Html => html`${(screens[name] ?? []).map((row) => raw(`<div>${rows[row]}</div>`))}`;
