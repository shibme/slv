/** Shows the site on this computer. Builds it again and reloads the page when something changes. */
import { spawnSync } from 'node:child_process';
import { readFileSync, watch } from 'node:fs';
import { createServer, type ServerResponse } from 'node:http';
import { extname, join, normalize } from 'node:path';

const root = import.meta.dirname;
/** Not the folder of `npm run build`, so that the two never get in each other's way. */
const folder = join(root, 'build-preview');
const port = Number(process.env.PORT ?? 4173);
const base = `/${(process.env.SLV_BASE_URL ?? '').replace(/^\/+|\/+$/g, '')}/`.replace('//', '/');
const TYPES: Record<string, string> = {
  '.css': 'text/css',
  '.html': 'text/html; charset=utf-8',
  '.ico': 'image/x-icon',
  '.jpg': 'image/jpeg',
  '.js': 'text/javascript',
  '.json': 'application/json',
  '.md': 'text/markdown; charset=utf-8',
  '.svg': 'image/svg+xml',
  '.txt': 'text/plain; charset=utf-8',
  '.woff2': 'font/woff2',
  '.xml': 'application/xml',
};
const RELOAD = "new EventSource('/~changes').onmessage = () => location.reload();";

const build = (): boolean => spawnSync(process.execPath, [join(root, 'build.ts'), folder], { stdio: 'inherit' }).status === 0;

function find(path: string): string | undefined {
  for (const name of [path, join(path, 'index.html')]) {
    const file = join(folder, normalize(name));
    if (!file.startsWith(folder)) continue;
    try {
      readFileSync(file);
      return file;
    } catch {
      // A folder, or nothing.
    }
  }
  return undefined;
}

const open = new Set<ServerResponse>();
createServer((request, response) => {
  const path = decodeURIComponent(new URL(request.url ?? '/', 'http://localhost').pathname);
  if (path === '/~changes') {
    response.writeHead(200, { 'content-type': 'text/event-stream', 'cache-control': 'no-store' }).write('\n');
    open.add(response);
    request.on('close', () => open.delete(response));
    return;
  }
  if (path === '/~reload.js') {
    response.writeHead(200, { 'content-type': 'text/javascript' }).end(RELOAD);
    return;
  }
  const file = path.startsWith(base) ? find(path.slice(base.length)) : undefined;
  const served = file ?? join(folder, '404.html');
  const type = TYPES[extname(served)] ?? 'application/octet-stream';
  let body: string | Buffer = readFileSync(served);
  if (type.startsWith('text/html')) body = body.toString().replace('</head>', '<script type="module" src="/~reload.js"></script>\n</head>');
  response.writeHead(file ? 200 : 404, { 'content-type': type, 'cache-control': 'no-store' }).end(body);
}).listen(port, '127.0.0.1', () => console.log(`http://127.0.0.1:${port}${base}`));

build();
let timer: NodeJS.Timeout | undefined;
for (const source of ['content', 'data', 'src', 'static']) {
  watch(join(root, source), { recursive: true }, () => {
    clearTimeout(timer);
    timer = setTimeout(() => build() && open.forEach((response) => response.write('data: changed\n\n')), 120);
  });
}
