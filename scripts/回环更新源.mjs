import { createServer } from 'node:http';
import { once } from 'node:events';

// 端口在构建前确定，重启后也无需从环境变量读取覆盖地址。
export async function loopback() {
  const files = new Map();
  const hits = new Set();
  const server = createServer((req, res) => {
    const bytes = files.get(req.url);
    if (!bytes) { res.writeHead(404).end(); return; }
    const offset = Number(/^bytes=(\d+)-$/.exec(req.headers.range || '')?.[1] || 0);
    if (offset >= bytes.length) { res.writeHead(416).end(); return; }
    hits.add(req.url);
    if (req.url.endsWith('.json')) res.setHeader('content-type', 'application/json');
    res.setHeader('accept-ranges', 'bytes');
    res.setHeader('content-length', bytes.length - offset);
    if (offset > 0) {
      res.statusCode = 206;
      res.setHeader('content-range', 'bytes ' + offset + '-' + (bytes.length - 1) + '/' + bytes.length);
    }
    res.end(bytes.subarray(offset));
  });
  server.listen(0, '127.0.0.1');
  await once(server, 'listening');
  const origin = 'http://127.0.0.1:' + server.address().port;
  return {
    url: origin + '/updater.json', hits,
    serve(manifest, platform, bytes, policy, signature) {
      const path = platform.startsWith('windows-') ? '/installer.exe' : '/update.app.tar.gz';
      const entry = { signature: manifest.platforms[platform].signature, url: origin + path };
      files.set(path, bytes);
      files.set('/updater.json', Buffer.from(JSON.stringify({ ...manifest, platforms: { [platform]: entry } })));
      if (policy && signature) {
        files.set('/update-policy.json', policy);
        files.set('/update-policy.json.sig', signature);
      }
    },
    close() { server.close(); server.closeAllConnections(); },
  };
}
