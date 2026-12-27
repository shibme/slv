import { all, one, press } from './dom.ts';
import { scramble } from './scramble.ts';

/** Two locks that somebody can break. The value shows up when nothing protects it any more. */
export default function quantum(figure: HTMLElement): void {
  const barriers = all('.barrier', figure);
  const kinds = all('[data-kind]', figure);
  const value = one('[data-plain]', figure);
  const caption = one('figcaption', figure);
  let classic = false;

  function show(): void {
    const [curve, lattice] = barriers.map((barrier) => barrier.classList.contains('broken'));
    const exposed = Boolean(curve && (classic || lattice));
    for (const barrier of barriers) {
      const broken = barrier.classList.contains('broken');
      barrier.setAttribute('aria-pressed', String(broken));
      one('em', barrier).textContent = broken ? 'Repair it' : 'Break it';
      one(`[data-ring=${barrier.dataset.barrier}]`, figure).classList.toggle('broken', broken);
    }
    barriers[1]!.hidden = classic;
    figure.classList.toggle('classic', classic);
    figure.classList.toggle('exposed', exposed);
    scramble(value, exposed ? value.dataset.plain! : value.dataset.cipher!);
    caption.textContent = classic
      ? exposed
        ? 'A large quantum computer breaks the only lock, and the value is open.'
        : 'Classic keys have one lock. It is strong today, but not against a large quantum computer.'
      : exposed
        ? 'Only when both are broken can somebody read the value.'
        : curve
          ? 'A quantum computer breaks X25519, but ML-KEM-1024 still protects the value.'
          : lattice
            ? 'Somebody finds a flaw in ML-KEM-1024, but X25519 still protects the value.'
            : 'Two locks protect the value. Break one and see what happens.';
  }

  figure.addEventListener('click', ({ target }) => {
    const button = (target as Element).closest<HTMLElement>('button');
    if (!button) return;
    if (button.dataset.kind) {
      classic = button.dataset.kind === 'classic';
      press(kinds, button);
      for (const barrier of barriers) barrier.classList.remove('broken');
    } else {
      button.classList.toggle('broken');
    }
    show();
  });
}
