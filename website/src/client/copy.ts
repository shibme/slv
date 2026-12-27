/** Copies a text, and lets the button say so for a moment. */
export async function copy(button: HTMLElement, text: string | Promise<string>): Promise<void> {
  await navigator.clipboard.writeText(await text);
  button.classList.add('done');
  const label = button.querySelector('span');
  const before = label?.textContent;
  if (label) label.textContent = 'Copied';
  setTimeout(() => {
    button.classList.remove('done');
    if (label && before) label.textContent = before;
  }, 1600);
}
