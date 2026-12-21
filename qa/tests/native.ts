import { spawn } from 'node:child_process';
import { resolve } from 'node:path';
import { expect, test, type TestInfo } from '@playwright/test';

export const root = resolve(import.meta.dirname, '../..');

/** Preserve native output, exit status and duration as evidence of the real command. */
export async function native(info: TestInfo, folder: string, command: string, args: string[], env: NodeJS.ProcessEnv = {}) {
  await test.step([command, ...args].join(' '), async () => {
    const result = await new Promise<{ code: number | null; output: string }>((resolveRun, reject) => {
      const child = spawn(command, args, { cwd: resolve(root, folder), env: { ...process.env, ...env, NO_COLOR: '1', CARGO_TERM_COLOR: 'never' } });
      const chunks: Buffer[] = [];
      const timer = setTimeout(() => child.kill('SIGTERM'), 300_000);
      child.stdout.on('data', b => chunks.push(b));
      child.stderr.on('data', b => chunks.push(b));
      child.on('error', err => { clearTimeout(timer); reject(err); });
      child.on('close', code => { clearTimeout(timer); resolveRun({ code, output: Buffer.concat(chunks).toString() }); });
    });
    await info.attach('native-run.log', { body: result.output, contentType: 'text/plain' });
    expect(result.code, result.output.slice(-6000)).toBe(0);
  });
}

export function scenario(id: string, req: string, intent: string) {
  return { annotation: [
    { type: 'scenario', description: id },
    { type: 'requirement', description: req },
    { type: 'expected', description: intent },
  ] };
}
