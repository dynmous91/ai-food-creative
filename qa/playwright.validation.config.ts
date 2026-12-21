import base from './playwright.config';
import { defineConfig } from '@playwright/test';

// Explicit socket-free verification scope. Do not confuse it with full-stack QA.
export default defineConfig({
  ...base,
  grep: /U-0|I-01|I-04|I-05/,
  metadata: { ...base.metadata, environment: 'local unit, contract and ASGI component verification; no DB/TCP/browser' },
  reporter: [
    ['list'],
    ['html', { open: 'never', outputFolder: 'reports/validation/playwright' }],
    ['json', { outputFile: 'reports/validation/results.json' }],
    ['allure-playwright', { resultsDir: 'reports/validation/allure-results', detail: true }],
  ],
  outputDir: 'reports/validation/artifacts',
});
