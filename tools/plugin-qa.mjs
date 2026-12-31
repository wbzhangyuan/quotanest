// 隔离浏览器验收：真实宿主与构建包，所有 IPC 使用内存夹具，不接触个人数据。
import { createServer } from '../apps/desktop/node_modules/vite/dist/node/index.js';
import { readFile } from 'node:fs/promises';
import { fileURLToPath } from 'node:url';
import { resolve } from 'node:path';
import { execFileSync } from 'node:child_process';
const root = fileURLToPath(new URL('..', import.meta.url));
execFileSync('python3', ['-c', `
from pathlib import Path
import zipfile, json, hashlib
root=Path(${JSON.stringify(root)})
for name in ['pomodoro','calendar','usage','system','notch','skill-usage']:
 with zipfile.ZipFile(root/'target/plugin-packages'/(name+'.qn')) as z:
  manifest=json.loads(z.read('plugin.json'))
  for item in ['plugin.json','ui/index.js','ui/style.css']:
   data=z.read(item)
   if item!='plugin.json': assert hashlib.sha256(data).hexdigest()==manifest['files'][item]
   path=root/'target/plugin-qa'/name/item; path.parent.mkdir(parents=True,exist_ok=True);path.write_bytes(data)
`]);
const server = await createServer({
  root: resolve(root, 'apps/desktop'), configFile: resolve(root, 'apps/desktop/vite.config.ts'),
  server: { fs: { allow: [root] } },
  plugins: [{ name: 'isolated-plugin-qa', configureServer(server) {
    server.middlewares.use(async (req, res, next) => {
      if (req.url?.startsWith('/plugin-qa?')) {
        res.setHeader('Content-Type', 'text/html; charset=utf-8');
        res.end('<html><head><title>ZYGlance 插件隔离验收</title></head><body><div id="app"></div><script type="module" src="/@fs/' + root + '/tools/plugin-qa.client.ts"></script></body></html>');
      } else if (/^\/qa-package\/(pomodoro|calendar|usage|system|notch|skill-usage)\.qn$/.test(req.url ?? '')) {
        res.setHeader('Content-Type', 'application/octet-stream');
        res.end(await readFile(resolve(root, 'target/plugin-packages', req.url.split('/').pop())));
      } else if (req.url?.startsWith('/qa-bundle/')) {
        const match = req.url.match(/^\/qa-bundle\/(pomodoro|calendar|usage|system|notch|skill-usage)\/(plugin.json|ui\/index.js|ui\/style.css)$/);
        if (!match) { res.statusCode = 404; res.end(); return; }
        try { res.setHeader('Content-Type', match[2].endsWith('.json') ? 'application/json' : match[2].endsWith('.js') ? 'text/javascript' : 'text/css'); res.end(await readFile(resolve(root, 'target/plugin-qa', match[1], match[2]))); }
        catch (e) { res.statusCode = 500; res.end(String(e)); }
      } else next();
    });
  } }],
});
await server.listen();
console.log('隔离验收：http://localhost:1420/plugin-qa?view=settings');
