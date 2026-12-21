import { defineConfig } from '@playwright/test';
import { execFileSync } from 'node:child_process';
import { createHash, randomUUID } from 'node:crypto';
import { readFileSync } from 'node:fs';
import { resolve } from 'node:path';

const reportDir = process.env.QA_REPORT_DIR ?? 'reports';
const root = resolve(import.meta.dirname, '..');
const baseline = createHash('sha256');
for (const path of ['REQUIREMENTS.md','docs/ANALYSIS.md','docs/DESIGN.md','app/Cargo.lock','ai/uv.lock','web/package-lock.json']) {
  baseline.update(readFileSync(resolve(root,path)));
}
let revision = 'not a Git checkout';
try { revision = execFileSync('git',['rev-parse','HEAD'],{cwd:root,stdio:['ignore','pipe','ignore']}).toString().trim(); } catch {}

export default defineConfig({
  testDir: './tests',
  metadata: { runId: randomUUID(), startedAt: new Date().toISOString(), revision, baselineSha256: baseline.digest('hex'), node: process.version, environment: 'local synthetic QA / PostgreSQL 18 / deterministic and real-model projects' },
  workers: 1, // one isolated database and local stack at a time
  retries: 0,
  forbidOnly: true,
  timeout: 360_000,
  expect: { timeout: 15_000 },
  reporter: [
    ['list'],
    ['html', { open: 'never', outputFolder: reportDir+'/playwright' }],
    ['json', { outputFile: reportDir+'/results.json' }],
  ],
  outputDir: reportDir+'/artifacts',
  use: {
    baseURL: 'http://127.0.0.1:18090',
    browserName: 'chromium',
    locale: 'id-ID',
    actionTimeout: 15_000, // a missing control fails in seconds, not at the end of the test
    screenshot: 'only-on-failure',
    trace: 'retain-on-failure',
  },
  projects: [
    { name: 'unit', testMatch: 'unit.spec.ts' },
    { name: 'integration', testMatch: 'integration.spec.ts' },
    { name: 'e2e', testMatch: 'journeys.spec.ts' },
    { name: 'performance', testMatch: 'performance.spec.ts', grepInvert: /Q-0[12]/, timeout: 1_200_000 },
    { name: 'performance-real', testMatch: 'performance.spec.ts', timeout: 1_200_000 },
  ],
});
