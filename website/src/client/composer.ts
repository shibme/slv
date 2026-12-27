import { compose, isVisible, TASKS, type Values } from '../composer.ts';
import { shell } from '../shell.ts';
import { copy } from './copy.ts';
import { all, one } from './dom.ts';
import { walk } from './tabs.ts';

/** Keeps the command up to date while somebody fills in the form. */
export default function composer(box: HTMLElement): void {
  const tabs = all('[role=tab]', box);
  const panels = all('[role=tabpanel]', box);

  function select(tab: HTMLElement): void {
    tabs.forEach((other) => {
      other.setAttribute('aria-selected', String(other === tab));
      other.tabIndex = other === tab ? 0 : -1;
    });
    for (const panel of panels) panel.hidden = panel.id !== tab.getAttribute('aria-controls');
  }
  box.addEventListener('click', ({ target }) => {
    const tab = (target as Element).closest<HTMLElement>('[role=tab]');
    if (tab) select(tab);
  });
  one('[role=tablist]', box).addEventListener('keydown', (event) => {
    const next = walk(event, tabs);
    if (next) {
      select(next);
      next.focus();
    }
  });

  for (const form of all<HTMLFormElement>('form', box)) {
    const task = TASKS.find(({ id }) => id === form.dataset.task)!;
    form.addEventListener('submit', (event) => {
      event.preventDefault();
      void copy(one('[type=submit]', form), one('code', form).textContent!);
    });
    form.addEventListener('input', () => {
      const values = Object.fromEntries(new FormData(form)) as Values;
      for (const field of task.fields) {
        const control = form.elements.namedItem(field.id) as HTMLInputElement;
        control.closest<HTMLElement>('.field')!.hidden = !isVisible(field, values);
      }
      one('code', form).innerHTML = shell(compose(task, values));
      one('.composer-note', form).textContent = task.note(values);
    });
  }
}
