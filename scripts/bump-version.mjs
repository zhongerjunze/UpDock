#!/usr/bin/env node
// 升版本号：改三处（tauri.conf.json / package.json / Cargo.toml）
// 用法: node scripts/bump-version.mjs 0.1.2
import fs from 'node:fs';
import path from 'node:path';
import { fileURLToPath } from 'node:url';

const root = path.resolve(path.dirname(fileURLToPath(import.meta.url)), '..');
const ver = process.argv[2];

if (!ver || !/^\d+\.\d+\.\d+$/.test(ver)) {
  console.error('用法: node scripts/bump-version.mjs <x.y.z>');
  process.exit(1);
}

const targets = [
  ['src-tauri/tauri.conf.json', /"version"\s*:\s*"[^"]+"/, `"version": "${ver}"`],
  ['package.json', /"version"\s*:\s*"[^"]+"/, `"version": "${ver}"`],
  ['src-tauri/Cargo.toml', /^version\s*=\s*"[^"]+"/m, `version = "${ver}"`],
];

for (const [rel, re, replacement] of targets) {
  const p = path.join(root, rel);
  const s = fs.readFileSync(p, 'utf8');
  if (!re.test(s)) {
    console.error(`找不到版本字段: ${rel}`);
    process.exit(1);
  }
  fs.writeFileSync(p, s.replace(re, replacement));
  console.log(`${rel} -> ${ver}`);
}

console.log('完成。Cargo.lock 会在下次 cargo build 时自动更新。');
