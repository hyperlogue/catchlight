#!/usr/bin/env node
'use strict';
// Runs this package's binary from its platform package,
// `<this package>-<platform>-<arch>`.
const { spawn } = require('node:child_process');
const { name, bin } = require('../package.json');

const command = Object.keys(bin)[0];
const pkg = `${name}-${process.platform}-${process.arch}`;
const exe = process.platform === 'win32' ? `${command}.exe` : command;
let binary;
try {
  binary = require.resolve(`${pkg}/bin/${exe}`);
} catch {
  console.error(
    `${command}: no build for ${process.platform} ${process.arch} is installed (${pkg}).\n` +
      'Reinstall without --omit=optional / --no-optional, or download a release from\n' +
      'https://github.com/hyperlogue/catchlight/releases',
  );
  process.exit(1);
}

const child = spawn(binary, process.argv.slice(2), { stdio: 'inherit', windowsHide: false });
// The terminal delivers Ctrl-C to the binary too; wait for it to clean up
// (the editor removes its connection file) instead of exiting underneath it.
for (const signal of ['SIGINT', 'SIGTERM', 'SIGHUP']) {
  process.on(signal, () => {
    if (signal !== 'SIGINT') child.kill(signal);
  });
}
child.on('error', (error) => {
  console.error(`${command}: could not start ${binary}: ${error.message}`);
  process.exit(1);
});
child.on('exit', (code, signal) => {
  if (signal) process.kill(process.pid, signal);
  else process.exit(code ?? 1);
});
