import { escape } from './html.ts';

const span = (kind: string, text: string): string => `<span class="t-${kind}">${escape(text)}</span>`;

const SHELL = new RegExp(
  [
    '(?<comment>(?<=^|\\s)#.*)',
    '(?<string>"(?:[^"\\\\]|\\\\.)*"|\'[^\']*\')',
    '(?<variable>\\$\\{?\\w+\\}?|<[A-Za-z]\\w*>)',
    '(?<operator>\\|\\||&&|<\\(|\\$\\(|[|;<>()\\\\])',
    '(?<word>[^\\s"\'|;<>()\\\\$&]+)',
    '(?<other>\\s+|.)',
  ].join('|'),
  'g',
);

/** Commands, options and values. General highlighters only know the words that belong to the shell itself. */
export function shell(code: string): string {
  let continued = false;
  const markup = code
    .split('\n')
    .map((line) => {
      let command = !continued;
      continued = line.endsWith('\\');
      return [...line.matchAll(SHELL)]
        .map(({ 0: text, groups = {} }) => {
          if (groups.comment) return span('comment', text);
          if (groups.string) return span('string', text);
          if (groups.variable) {
            command = false;
            return span('variable', text);
          }
          if (groups.operator) {
            command = /[|;(]$|&&$/.test(text);
            return span('operator', text);
          }
          if (!groups.word) return escape(text);
          if (text === '--') {
            command = true;
            return span('operator', text);
          }
          if (command && /^\w+=/.test(text)) return span('variable', text);
          if (command) {
            command = text === 'sudo';
            return span('command', text);
          }
          return text.startsWith('-') ? span('option', text) : escape(text);
        })
        .join('');
    })
    .join('\n');
  return markCiphers(markup);
}

/** Everything that SLV encrypts gets a look of its own. */
export const markCiphers = (markup: string): string => markup.replace(/SLV_(?:EPK|ESK|ESB|EDS|VPK|EWK|VSS)_[A-Z0-9]*(?:\.{3}|…[A-Z0-9]*)?/g, '<span class="cipher">$&</span>');
