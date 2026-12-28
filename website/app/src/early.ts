/** Runs before the page is drawn, so that it never flashes in the wrong colors. */
export {};
document.documentElement.classList.add('js');
// The link knows what the user has chosen. Without a choice, the page follows the system.
const [, theme] = location.hash.match(/\.(light|dark)$/) ?? [];
if (theme) document.documentElement.dataset.theme = theme;
