import hljs from 'highlight.js/lib/core';
import c from 'highlight.js/lib/languages/c';
import dockerfile from 'highlight.js/lib/languages/dockerfile';
import python from 'highlight.js/lib/languages/python';
import yaml from 'highlight.js/lib/languages/yaml';
import { escape, raw, type Html } from './html.ts';
import { markCiphers, shell } from './shell.ts';

hljs.configure({ classPrefix: 't-' });
for (const [name, language] of Object.entries({ c, dockerfile, python, yaml })) hljs.registerLanguage(name, language);

/** Turns code into markup. */
export function highlight(code: string, language: string): Html {
  if (language === 'bash' || language === 'powershell') return raw(shell(code));
  return raw(markCiphers(hljs.getLanguage(language) ? hljs.highlight(code, { language }).value : escape(code)));
}
