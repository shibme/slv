import { all, press } from './dom.ts';
import { scramble } from './scramble.ts';

/** A configuration file as it is in Git, and as it is on the server. */
export default function swap(box: HTMLElement): void {
  const sides = all('[data-side]', box);
  box.addEventListener('click', ({ target }) => {
    const button = (target as Element).closest<HTMLElement>('[data-side]');
    if (!button) return;
    const side = button.dataset.side as 'git' | 'server';
    press(sides, button);
    box.classList.toggle('server', side === 'server');
    all('.swap-value', box).forEach((value, index) => setTimeout(() => scramble(value, value.dataset[side]!), index * 110));
  });
}
