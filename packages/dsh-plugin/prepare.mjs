#!/usr/bin/env node
// WinIsland DSH 插件接入包生成器。
// 设计参考：Daozai（MIT）integrations/deepseek-harness；本文件为 WinIsland 独立实现。
//
// 用法：
//   node prepare.mjs --dest <新目录> [--connection-file <绝对路径>] [--force]
//
// 读取 WinIsland 的 connection.json（只校验，不把 token 写进生成目录），分配一个
// 127.0.0.1 临时端口与 24 字节随机 route，把运行文件复制到 --dest，并在 client.js
// 中替换导航 endpoint，最后写出 config.json 与安装指令。
import { randomBytes } from 'node:crypto';
import { mkdir, readFile, readdir, stat, writeFile } from 'node:fs/promises';
import { createServer } from 'node:net';
import { homedir } from 'node:os';
import { dirname, join, resolve } from 'node:path';
import { fileURLToPath } from 'node:url';
import { validateConnection } from './transport.mjs';

export const PACKAGE_NAME = '@winisland/dsh-plugin';
export const ENDPOINT_PLACEHOLDER = '__WINISLAND_NAVIGATION_ENDPOINT__';
export const PATCH_ID = 'winisland-dsh-plugin';
/** 复制到生成目录的运行文件（另加生成的 config.json）。 */
export const GENERATED_FILES = Object.freeze([
  'index.mjs',
  'transport.mjs',
  'relay.mjs',
  'client.js',
  'package.json',
  'cordis.patch.yml',
]);

export const USAGE = [
  '用法：',
  '  node prepare.mjs --dest <新目录> [--connection-file <绝对路径>] [--force]',
  '',
  '选项：',
  '  --dest <目录>              生成接入包的目录（新目录或空目录；已存在且非空时需 --force）',
  '  --connection-file <路径>   WinIsland connection.json；默认 %LOCALAPPDATA%\\WinIslandData\\connection.json',
  '  --force                    目标目录已存在时覆盖本工具生成的接入包文件',
  '  --help                     显示本说明',
].join('\n');

/** 默认连接文件：%LOCALAPPDATA%\WinIslandData\connection.json（Windows）。 */
export function defaultConnectionFile(env = process.env) {
  const base = typeof env?.LOCALAPPDATA === 'string' && env.LOCALAPPDATA.trim().length > 0
    ? env.LOCALAPPDATA
    : join(homedir(), 'AppData', 'Local');
  return join(base, 'WinIslandData', 'connection.json');
}

/**
 * 解析命令行参数。支持 `--dest <dir>` 与 `--dest=<dir>`。
 * @param {string[]} argv
 */
export function parseArgs(argv) {
  const result = { dest: undefined, connectionFile: undefined, force: false, help: false };
  const takeValue = (arg, name, next) => {
    if (arg.startsWith(`${name}=`)) {
      const value = arg.slice(name.length + 1);
      if (value.length === 0) throw new Error(`缺少 ${name} 的取值`);
      return { value, consumed: 0 };
    }
    if (next === undefined || next.length === 0 || next.startsWith('--')) throw new Error(`缺少 ${name} 的取值`);
    return { value: next, consumed: 1 };
  };
  for (let i = 0; i < argv.length; i += 1) {
    const arg = String(argv[i]);
    if (arg === '--help' || arg === '-h') { result.help = true; continue; }
    if (arg === '--force') { result.force = true; continue; }
    if (arg === '--dest' || arg.startsWith('--dest=')) {
      if (result.dest !== undefined) throw new Error('--dest 只能指定一次');
      const taken = takeValue(arg, '--dest', argv[i + 1]);
      result.dest = taken.value;
      i += taken.consumed;
      continue;
    }
    if (arg === '--connection-file' || arg.startsWith('--connection-file=')) {
      if (result.connectionFile !== undefined) throw new Error('--connection-file 只能指定一次');
      const taken = takeValue(arg, '--connection-file', argv[i + 1]);
      result.connectionFile = taken.value;
      i += taken.consumed;
      continue;
    }
    throw new Error(`未知参数：${arg}`);
  }
  return result;
}

/** 让系统分配一个仅用于 127.0.0.1 的临时端口，随即释放。 */
export async function reserveLoopbackPort() {
  const socket = createServer();
  await new Promise((resolveListen, reject) => {
    socket.once('error', reject);
    socket.listen(0, '127.0.0.1', resolveListen);
  });
  const address = socket.address();
  const port = address !== null && typeof address === 'object' ? address.port : null;
  await new Promise((resolveClose) => socket.close(resolveClose));
  if (!Number.isInteger(port) || port < 1 || port > 65535) throw new Error('无法分配本机临时端口');
  return port;
}

function readSource(name, sourceDir) {
  // 用 fileURLToPath 解析自身位置，兼容 Windows 路径（盘符、空格、反斜杠）。
  return readFile(join(sourceDir, name), 'utf8');
}

/**
 * 生成接入包。
 * @param {object} options
 * @param {string} options.dest 生成目录
 * @param {string} [options.connectionFile] connection.json 路径；缺省用 %LOCALAPPDATA%
 * @param {boolean} [options.force]
 * @param {string} [options.cwd]
 * @param {NodeJS.ProcessEnv} [options.env]
 * @param {string} [options.sourceDir] 仅测试用：覆盖运行文件来源目录
 * @returns {Promise<{dest:string, connectionFile:string, port:number, route:string, endpoint:string}>}
 */
export async function prepare({ dest, connectionFile, force = false, cwd = process.cwd(), env = process.env, sourceDir } = {}) {
  if (typeof dest !== 'string' || dest.trim().length === 0) throw new Error('缺少 --dest <新目录>');
  const destPath = resolve(cwd, dest);
  const connectionPath = connectionFile !== undefined && connectionFile !== null && String(connectionFile).trim().length > 0
    ? resolve(cwd, String(connectionFile))
    : defaultConnectionFile(env);

  // 只读取并校验凭据；不打印、不复制 token。
  let text;
  try {
    text = await readFile(connectionPath, 'utf8');
  } catch {
    throw new Error(`无法读取 WinIsland 连接文件：${connectionPath}。请先启动 WinIsland，或用 --connection-file 指定正确路径。`);
  }
  let descriptor;
  try {
    descriptor = JSON.parse(text);
  } catch {
    throw new Error(`不是有效的 WinIsland v1 连接描述：${connectionPath}（文件不是合法 JSON）。`);
  }
  if (validateConnection(descriptor) === null) {
    throw new Error(`不是有效的 WinIsland v1 连接描述：${connectionPath}（需要 v:1、1..65535 的 port、64 位小写 hex token）。`);
  }

  // 目标目录检查：新目录或空目录可直接写；非空目录必须显式 --force。
  let exists = false;
  try {
    const info = await stat(destPath);
    exists = true;
    if (!info.isDirectory()) throw new Error(`目标路径已存在且不是目录：${destPath}`);
  } catch (error) {
    if (error?.code !== 'ENOENT') throw error;
  }
  if (exists && !force) {
    const entries = await readdir(destPath);
    if (entries.length > 0) {
      throw new Error(`目标目录已存在且非空：${destPath}。请换一个新目录，或加 --force 覆盖本工具生成的接入包文件。`);
    }
  }

  // 分配本机临时端口与随机 route；route 只交给 relay 与页面端使用。
  const port = await reserveLoopbackPort();
  const route = randomBytes(24).toString('hex');
  const endpoint = `http://127.0.0.1:${port}/${route}`;

  const fromDir = sourceDir ?? dirname(fileURLToPath(import.meta.url));
  const files = [];
  for (const name of GENERATED_FILES) {
    let text;
    try {
      text = await readSource(name, fromDir);
    } catch {
      throw new Error(`接入包缺少运行文件：${join(fromDir, name)}`);
    }
    if (name === 'client.js') {
      if (!text.includes(ENDPOINT_PLACEHOLDER)) throw new Error('client.js 缺少导航 endpoint 占位符');
      text = text.replaceAll(ENDPOINT_PLACEHOLDER, endpoint);
    }
    files.push([name, text]);
  }

  await mkdir(destPath, { recursive: true });
  // 先写运行文件，最后写 config.json（config.json 出现即代表接入包已完整生成）。
  for (const [name, text] of files) {
    await writeFile(join(destPath, name), text, 'utf8');
  }
  const config = { connectionFile: connectionPath, relay: { port, route } };
  await writeFile(join(destPath, 'config.json'), `${JSON.stringify(config, null, 2)}\n`, 'utf8');

  return { dest: destPath, connectionFile: connectionPath, port, route, endpoint };
}

/** 生成给用户照抄的后续安装说明（引号包住含空格/中文的 Windows 路径）。 */
export function formatInstructions(result) {
  const dest = result.dest;
  return [
    'WinIsland × DeepSeek Harness 接入包已生成：',
    `  ${dest}`,
    '',
    '下一步（在终端中执行；Web 版 profile 名为 web，桌面客户端通常为 desktop）：',
    `  dsh plugin --profile web add "link:${dest}"`,
    `  dsh plugin --profile desktop add "link:${dest}"`,
    '',
    '然后重启对应的 DSH profile（桌面客户端需完全退出后重开）。',
    '保持 DSH 页面打开：WinIsland 上的「回到会话」会通过本机 relay 切换到原会话。',
    '',
    '卸载（并重启 profile）：',
    `  dsh plugin --profile web remove ${PACKAGE_NAME}`,
    `  dsh plugin --profile desktop remove ${PACKAGE_NAME}`,
    '',
  ].join('\n');
}

/**
 * CLI 入口；返回进程退出码（0 成功，1 失败）。
 * @param {string[]} [argv]
 */
export async function main(argv = process.argv.slice(2), io = {}) {
  const stdout = io.stdout ?? process.stdout;
  const stderr = io.stderr ?? process.stderr;
  try {
    const args = parseArgs(argv);
    if (args.help) {
      stdout.write(`${USAGE}\n`);
      return 0;
    }
    if (args.dest === undefined) throw new Error('缺少 --dest <新目录>');
    const result = await prepare({
      dest: args.dest,
      connectionFile: args.connectionFile,
      force: args.force,
      cwd: io.cwd,
      env: io.env,
    });
    stdout.write(formatInstructions(result));
    return 0;
  } catch (error) {
    stderr.write(`prepare 失败：${error?.message ?? String(error)}\n\n${USAGE}\n`);
    return 1;
  }
}

// 仅作为 CLI 直接执行时运行 main；被测试 import 时不自动执行。
const invoked = process.argv[1];
if (typeof invoked === 'string' && invoked.length > 0) {
  let isMain = false;
  try {
    const self = fileURLToPath(import.meta.url);
    isMain = resolve(invoked).toLowerCase() === resolve(self).toLowerCase();
  } catch {
    isMain = false;
  }
  if (isMain) {
    main().then((code) => {
      if (code !== 0) process.exitCode = code;
    }, (error) => {
      process.stderr.write(`prepare 失败：${error?.message ?? String(error)}\n`);
      process.exitCode = 1;
    });
  }
}
