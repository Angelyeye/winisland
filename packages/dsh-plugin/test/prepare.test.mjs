// prepare.mjs 测试：生成接入包、endpoint/config 替换、Windows 路径、覆盖保护、默认连接文件与生成包可运行性。
import { test } from 'node:test';
import assert from 'node:assert/strict';
import { spawnSync } from 'node:child_process';
import { readFile, readdir, mkdir, writeFile } from 'node:fs/promises';
import { fileURLToPath, pathToFileURL } from 'node:url';
import { join } from 'node:path';
import { randomBytes } from 'node:crypto';
import {
  GENERATED_FILES,
  PACKAGE_NAME,
  defaultConnectionFile,
  formatInstructions,
  parseArgs,
  prepare,
} from '../prepare.mjs';
import {
  createFakeContext,
  fileExists,
  makeSession,
  makeTempDir,
  quietLogger,
  removeDir,
  sessionEvent,
  startMockWinisland,
  waitFor,
  writeConnectionFile,
} from '../testlib/helpers.mjs';

const PREPARE = fileURLToPath(new URL('../prepare.mjs', import.meta.url));
const ROOT = fileURLToPath(new URL('..', import.meta.url));
const PLACEHOLDER = '__WINISLAND_NAVIGATION_ENDPOINT__';

function runCli(args, options = {}) {
  return spawnSync(process.execPath, [PREPARE, ...args], {
    encoding: 'utf8',
    timeout: 20_000,
    ...options,
  });
}

function assertCliOk(result) {
  assert.equal(result.status, 0, `prepare 应成功：stdout=${result.stdout}\nstderr=${result.stderr}`);
}

test('parseArgs 支持空格/等号形式与 --force，并拒绝未知或缺值参数', () => {
  assert.deepEqual(parseArgs(['--dest', 'C:\\out dir', '--connection-file', 'C:\\x\\connection.json', '--force']), {
    dest: 'C:\\out dir', connectionFile: 'C:\\x\\connection.json', force: true, help: false,
  });
  assert.deepEqual(parseArgs(['--dest=C:\\out', '--connection-file=C:\\x\\c.json']), {
    dest: 'C:\\out', connectionFile: 'C:\\x\\c.json', force: false, help: false,
  });
  assert.equal(parseArgs(['--help']).help, true);
  assert.throws(() => parseArgs(['--dest']), /缺少 --dest/);
  assert.throws(() => parseArgs(['--dest', '--force']), /缺少 --dest/);
  assert.throws(() => parseArgs(['--bogus']), /未知参数/);
  assert.throws(() => parseArgs(['--dest', 'a', '--dest', 'b']), /只能指定一次/);
});

test('defaultConnectionFile 与 formatInstructions 的 Windows 路径输出', () => {
  const old = process.env.LOCALAPPDATA;
  try {
    assert.equal(
      defaultConnectionFile({ LOCALAPPDATA: 'C:\\Users\\me\\AppData\\Local' }),
      'C:\\Users\\me\\AppData\\Local\\WinIslandData\\connection.json',
    );
    const text = formatInstructions({ dest: 'C:\\Users\\me\\My Plugins\\岛仔 DSH 接入' });
    assert.match(text, /dsh plugin --profile web add "link:C:\\Users\\me\\My Plugins\\岛仔 DSH 接入"/);
    assert.match(text, /dsh plugin --profile desktop add "link:/);
    assert.match(text, /dsh plugin --profile web remove @winisland\/dsh-plugin/);
  } finally {
    if (old === undefined) delete process.env.LOCALAPPDATA;
    else process.env.LOCALAPPDATA = old;
  }
});

test('prepare CLI：生成可加载的接入包、替换 client endpoint、config.json 不含 token 并打印安装指令', async (t) => {
  const mock = await startMockWinisland();
  const dir = await makeTempDir();
  t.after(async () => { await mock.close(); await removeDir(dir); });
  const connectionFile = join(dir, 'connection.json');
  await writeConnectionFile(connectionFile, mock);
  // 路径含空格与中文，验证 Windows 路径经 fileURLToPath / 参数数组不会出错。
  const dest = join(dir, '岛仔 DSH 接入 plugin');
  const result = runCli(['--dest', dest, '--connection-file', connectionFile]);
  assertCliOk(result);
  assert.equal(result.stderr, '');
  assert.ok(result.stdout.includes(`dsh plugin --profile web add "link:${dest}"`), result.stdout);
  assert.ok(result.stdout.includes('@winisland/dsh-plugin'), result.stdout);
  assert.ok(result.stdout.includes('重启'), result.stdout);

  const entries = (await readdir(dest)).sort();
  assert.deepEqual(entries, [...GENERATED_FILES, 'config.json'].sort());

  const config = JSON.parse(await readFile(join(dest, 'config.json'), 'utf8'));
  assert.equal(config.connectionFile, connectionFile);
  assert.deepEqual(Object.keys(config).sort(), ['connectionFile', 'relay']);
  assert.ok(Number.isInteger(config.relay.port) && config.relay.port >= 1 && config.relay.port <= 65535);
  assert.match(config.relay.route, /^[0-9a-f]{48}$/);
  const configText = await readFile(join(dest, 'config.json'), 'utf8');
  assert.ok(!configText.includes(mock.token), 'config.json 不得包含 WinIsland token');
  assert.ok(!JSON.stringify(config).includes(mock.token));

  const endpoint = `http://127.0.0.1:${config.relay.port}/${config.relay.route}`;
  const client = await readFile(join(dest, 'client.js'), 'utf8');
  assert.ok(client.includes(endpoint), 'client.js 应把占位符替换为实际 relay endpoint');
  assert.ok(!client.includes(PLACEHOLDER), '生成后的 client.js 不应残留占位符');

  // 运行文件按字节拷贝（client.js 仅替换占位符）。
  for (const name of ['index.mjs', 'transport.mjs', 'relay.mjs', 'package.json', 'cordis.patch.yml']) {
    assert.equal(await readFile(join(dest, name), 'utf8'), await readFile(join(ROOT, name), 'utf8'), `${name} 应原样拷贝`);
  }
  const pkg = JSON.parse(await readFile(join(dest, 'package.json'), 'utf8'));
  assert.equal(pkg.name, PACKAGE_NAME);
  assert.equal(pkg.name, '@winisland/dsh-plugin');
  assert.equal(pkg.main, 'index.mjs');
  assert.equal(pkg.exports['./client'], './client.js');
  assert.equal(pkg.dsh.bundle.patch, './cordis.patch.yml');
  assert.equal(pkg.dsh.client.platform, 'web');
  assert.equal(pkg.dsh.client.immediately, true);
  assert.equal(pkg.scripts.test, 'node --test');
  assert.equal(pkg.dependencies, undefined, '不引入第三方 npm 依赖');
  const patch = await readFile(join(dest, 'cordis.patch.yml'), 'utf8');
  assert.match(patch, /id:\s*winisland-dsh-plugin/);
  assert.match(patch, /name:\s*'@winisland\/dsh-plugin'/);
  assert.match(client, /id:\s*'@winisland\/dsh-plugin'/);
  assert.match(client, /inject:\s*\['uiWorkspace',\s*'sessions'\]/);

  // 生成目录可以直接被 Node 作为 ESM 加载，并且 attach 能工作（relay.mjs 等运行文件齐全）。
  const generated = await import(pathToFileURL(join(dest, 'index.mjs')).href);
  assert.equal(typeof generated.attach, 'function');
  assert.equal(typeof generated.apply, 'function');
  const ctx = createFakeContext();
  const api = generated.attach(ctx, config, {
    logger: quietLogger, pollWaitMs: 40, pollMarginMs: 800, navPollWaitMs: 40, navPollMarginMs: 800,
    requestTimeoutMs: 900, deferredIntervalMs: 60_000, deferredWatchMs: 60_000,
  });
  const relayReady = await api.relay.ready;
  assert.deepEqual(relayReady, { ok: true, port: config.relay.port });
  const session = makeSession('s-generated');
  ctx.emitSession(session, sessionEvent('turn/start', { turn: 1 }));
  ctx.emitSession(session, sessionEvent('user/message', {
    id: 'm1', role: 'user', source: { kind: 'user' }, content: [{ type: 'text', text: '来自生成包的会话' }],
  }));
  await waitFor(() => mock.events.some((event) => event.kind === 'prompt' && event.text === '来自生成包的会话'), { message: '生成包的 attach 向 mock 发送 prompt' });
  assert.equal(mock.authFailures.length, 0);
  await ctx.dispose();
});

test('prepare：目标目录非空时默认拒绝，加 --force 才覆盖；支持 --dest=/--connection-file= 等号形式', async (t) => {
  const mock = await startMockWinisland();
  const dir = await makeTempDir();
  t.after(async () => { await mock.close(); await removeDir(dir); });
  const connectionFile = join(dir, 'connection.json');
  await writeConnectionFile(connectionFile, mock);
  const dest = join(dir, 'existing');

  const eq = runCli([`--dest=${dest}`, `--connection-file=${connectionFile}`]);
  assertCliOk(eq);
  const firstConfig = await readFile(join(dest, 'config.json'), 'utf8');

  // 再跑一次（不带 --force）：应失败，且不改动已生成内容。
  const second = runCli(['--dest', dest, '--connection-file', connectionFile]);
  assert.notEqual(second.status, 0);
  assert.match(second.stderr, /已存在且非空/);
  assert.match(second.stderr, /--force/);
  assert.equal(await readFile(join(dest, 'config.json'), 'utf8'), firstConfig);

  // --force：覆盖成功，重新生成 port/route。
  const forced = runCli(['--dest', dest, '--connection-file', connectionFile, '--force']);
  assertCliOk(forced);
  const forcedConfig = JSON.parse(await readFile(join(dest, 'config.json'), 'utf8'));
  assert.ok(!forcedConfig.connectionFile.includes(mock.token));
  assert.match(forcedConfig.relay.route, /^[0-9a-f]{48}$/);
  assert.notEqual(forcedConfig.relay.route, JSON.parse(firstConfig).relay.route);

  // 已有目录中的无关文件不被删除。
  await writeFile(join(dest, 'keep.txt'), 'keep', 'utf8');
  const again = runCli(['--dest', dest, '--connection-file', connectionFile]);
  assert.notEqual(again.status, 0, '非空目录仍需要 --force');
  assert.equal(await readFile(join(dest, 'keep.txt'), 'utf8'), 'keep');

  // 目标路径是文件：拒绝。
  const asFile = join(dir, 'not-a-directory');
  await writeFile(asFile, 'x', 'utf8');
  const fileResult = runCli(['--dest', asFile, '--connection-file', connectionFile, '--force']);
  assert.notEqual(fileResult.status, 0);
  assert.match(fileResult.stderr, /不是目录/);

  // 空目录可直接写入，无需 --force。
  const emptyDest = join(dir, 'empty');
  await mkdir(emptyDest);
  const emptyResult = runCli(['--dest', emptyDest, '--connection-file', connectionFile]);
  assertCliOk(emptyResult);
  assert.ok(await fileExists(join(emptyDest, 'config.json')));
});

test('prepare：缺少/非法连接文件、未知参数、缺少 --dest、--help 的错误处理与不产生半成品目录', async (t) => {
  const dir = await makeTempDir();
  t.after(() => removeDir(dir));

  // 缺少 --dest。
  let result = runCli([]);
  assert.notEqual(result.status, 0);
  assert.match(result.stderr, /缺少 --dest/);

  // 未知参数。
  result = runCli(['--dest', join(dir, 'unknown'), '--nope']);
  assert.notEqual(result.status, 0);
  assert.match(result.stderr, /未知参数/);

  // --help：成功且打印用法。
  result = runCli(['--help']);
  assert.equal(result.status, 0);
  assert.match(result.stdout, /--dest <新目录>/);
  assert.match(result.stdout, /--connection-file/);

  // 连接文件不存在。
  const destMissing = join(dir, 'dest-missing');
  result = runCli(['--dest', destMissing, '--connection-file', join(dir, 'nope.json')]);
  assert.notEqual(result.status, 0);
  assert.match(result.stderr, /无法读取 WinIsland 连接文件/);
  assert.equal(await fileExists(destMissing), false, '连接文件无效时不应创建目标目录');

  // 非法连接描述（token 非 64 位小写 hex / v 错误 / port 越界）。
  const badDescriptors = [
    { v: 1, pid: 1, port: 42000, token: 'A'.repeat(64), pipe: 'p', started_at: 1, version: 't' },
    { v: 1, pid: 1, port: 42000, token: 'abc', pipe: 'p', started_at: 1, version: 't' },
    { v: 2, pid: 1, port: 42000, token: randomBytes(32).toString('hex'), pipe: 'p', started_at: 1, version: 't' },
    { v: 1, pid: 1, port: 0, token: randomBytes(32).toString('hex'), pipe: 'p', started_at: 1, version: 't' },
    { v: 1, pid: 1, port: 70000, token: randomBytes(32).toString('hex'), pipe: 'p', started_at: 1, version: 't' },
    { v: 1, pid: 1, port: 42000, token: randomBytes(32).toString('hex'), pipe: 'p', started_at: 1, version: 't' },
  ];
  // 最后一个其实是合法的对照组；先确保它确实会被接受需要按 prepare 的校验逻辑。
  const { validateConnection } = await import('../transport.mjs');
  assert.notEqual(validateConnection(badDescriptors.at(-1)), null);
  for (const [index, descriptor] of badDescriptors.slice(0, -1).entries()) {
    const badFile = join(dir, `bad-${index}.json`);
    await writeFile(badFile, JSON.stringify(descriptor), 'utf8');
    const badDest = join(dir, `bad-dest-${index}`);
    result = runCli(['--dest', badDest, '--connection-file', badFile]);
    assert.notEqual(result.status, 0, `非法描述符 #${index} 应被拒绝`);
    assert.match(result.stderr, /不是有效的 WinIsland v1 连接描述/);
    assert.equal(await fileExists(badDest), false);
    assert.ok(!result.stderr.includes(descriptor.token), '错误输出不应打印 token');
  }

  // 非 JSON 文件。
  const badJson = join(dir, 'bad.json');
  await writeFile(badJson, '{not-json', 'utf8');
  const badJsonDest = join(dir, 'bad-json-dest');
  result = runCli(['--dest', badJsonDest, '--connection-file', badJson]);
  assert.notEqual(result.status, 0);
  assert.match(result.stderr, /不是有效的 WinIsland v1 连接描述/);
  assert.equal(await fileExists(badJsonDest), false);
});

test('prepare：不传 --connection-file 时使用 %LOCALAPPDATA%\\WinIslandData\\connection.json；相对 --dest 相对 cwd 解析', async (t) => {
  const mock = await startMockWinisland();
  const dir = await makeTempDir();
  t.after(async () => { await mock.close(); await removeDir(dir); });
  const localAppData = join(dir, 'Local AppData');
  await mkdir(join(localAppData, 'WinIslandData'), { recursive: true });
  const defaultFile = join(localAppData, 'WinIslandData', 'connection.json');
  await writeConnectionFile(defaultFile, mock);

  const cwd = join(dir, 'work dir');
  await mkdir(cwd);
  const result = runCli(['--dest', 'relative-out'], {
    cwd,
    env: { ...process.env, LOCALAPPDATA: localAppData },
  });
  assertCliOk(result);
  const expectedDest = join(cwd, 'relative-out');
  const config = JSON.parse(await readFile(join(expectedDest, 'config.json'), 'utf8'));
  assert.equal(config.connectionFile, defaultFile);
  assert.match(config.relay.route, /^[0-9a-f]{48}$/);
  assert.ok(result.stdout.includes(`link:${expectedDest}`));

  // 直接调用导出的 prepare()：默认值相同，且返回 endpoint 与 config 一致。
  const directDest = join(dir, 'direct');
  const secondMock = await startMockWinisland();
  t.after(() => secondMock.close());
  await writeConnectionFile(defaultFile, secondMock);
  const generated = await prepare({ dest: directDest, env: { ...process.env, LOCALAPPDATA: localAppData } });
  assert.equal(generated.connectionFile, defaultFile);
  assert.equal(generated.endpoint, `http://127.0.0.1:${generated.port}/${generated.route}`);
  const directConfig = JSON.parse(await readFile(join(directDest, 'config.json'), 'utf8'));
  assert.equal(directConfig.connectionFile, defaultFile);
  assert.equal(directConfig.relay.port, generated.port);
  assert.equal(directConfig.relay.route, generated.route);
  assert.ok(!JSON.stringify(directConfig).includes(secondMock.token));
});
