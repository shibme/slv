import { Refusal } from './connection.ts';
import { ask, state } from './session.ts';

interface Copied {
  isCopied: boolean;
  value?: string;
}

/** Browsers have their own rules for this, and some users forbid it. */
async function write(attempt: () => Promise<void>): Promise<void> {
  try {
    await attempt();
  } catch (error) {
    if (error instanceof Refusal) throw error;
    throw new Refusal('error', 'The browser doesn’t let this page use the clipboard. Select the text and copy it yourself.');
  }
}

/** Copies something that everybody may see, such as a public key or a command. */
export const copyText = (text: string): Promise<void> => write(() => navigator.clipboard.writeText(text));

/**
 * Copies something secret. On this computer, SLV puts it into the clipboard itself, so it never gets into the page. If the
 * browser is on another computer, only the page can reach the right clipboard.
 */
export async function copySecret(action: string, details: object): Promise<void> {
  if (!state().isRemote) {
    const { isCopied, value } = await ask<Copied>(action, details);
    if (!isCopied && value !== undefined) await copyText(value);
    return;
  }
  // Some browsers only allow this right after a click, and not when the answer is there. So they get a promise.
  const text = ask<Copied>(action, details).then(({ value = '' }) => new Blob([value], { type: 'text/plain' }));
  await write(() => navigator.clipboard.write([new ClipboardItem({ 'text/plain': text })]));
}
