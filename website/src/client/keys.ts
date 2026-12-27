import { all, calm, one, press, replay } from './dom.ts';
import { randomLetter, scramble } from './scramble.ts';

const TEXTS = {
  read: 'Each reader has a wrapped copy of the same key. Unwrapped with their own secret key, it opens every value.',
  grant: 'The key of the vault is wrapped once more, for the colleague. The file gets one more line, and the values stay as they are.',
  revoke: 'The vault gets a new key, and every value is encrypted again. The colleague can’t open this version of the file, or any later one.',
};
const NOTES = { read: 'nothing changes', grant: '1 line is new', revoke: 'every value is new' };
type Act = keyof typeof TEXTS;

/** Shows what happens to the keys when somebody reads, joins or leaves. */
export default function keys(figure: HTMLElement): void {
  const acts = all('[data-act]', figure);
  const readers = all('[data-key]', figure);
  const wires = all('[data-wire]', figure);
  const values = all('[data-plain]', figure);
  const note = one('.keys-note dd', figure);
  const caption = one('figcaption', figure);
  const vault = one('.keys-vault', figure);
  let timers: number[] = [];

  function open(): void {
    values.forEach((value, index) => {
      value.textContent = value.dataset.cipher!;
      timers.push(window.setTimeout(() => scramble(value, value.dataset.plain!), calm.matches ? 0 : 620 + index * 110));
    });
  }

  function choose(position: number): void {
    readers.forEach((reader, index) => {
      reader.classList.toggle('now', index === position);
      one('button', reader).setAttribute('aria-pressed', String(index === position));
    });
    wires.forEach((wire, index) => wire.classList.toggle('now', index === position));
  }

  function act(name: Act): void {
    timers.forEach(clearTimeout);
    timers = [];
    press(acts, acts.find(({ dataset }) => dataset.act === name)!);
    const colleague = readers.at(-1)!;
    const line = wires.at(-1)!;
    figure.dataset.now = name;
    for (const element of [colleague, line]) {
      element.classList.toggle('ghost', name === 'read');
      element.classList.toggle('gone', name === 'revoke');
    }
    one<HTMLButtonElement>('button', colleague).disabled = name !== 'grant';
    choose(name === 'grant' ? readers.length - 1 : 0);
    caption.textContent = TEXTS[name];
    note.textContent = NOTES[name];
    replay(note, 'fresh');
    if (name === 'read') open();
    if (name === 'grant') for (const value of values) scramble(value, value.dataset.cipher!, 300);
    if (name === 'revoke') {
      replay(vault, 'renewed');
      for (const code of all('code', figure)) if (!colleague.contains(code)) scramble(code, `SLV_EWK_${Array.from({ length: 16 }, randomLetter).join('')}`, 700);
      for (const value of values) {
        value.dataset.cipher = `SLV_VSS_AFLGWL75${Array.from({ length: 10 }, randomLetter).join('')}`;
        scramble(value, value.dataset.cipher, 900);
      }
    }
  }

  figure.addEventListener('click', ({ target }) => {
    const button = (target as Element).closest<HTMLElement>('button');
    if (!button) return;
    if (button.dataset.act) {
      act(button.dataset.act as Act);
      return;
    }
    const position = readers.findIndex((reader) => reader.contains(button));
    if (figure.dataset.now === 'revoke') act('read');
    choose(position);
    open();
  });
}
