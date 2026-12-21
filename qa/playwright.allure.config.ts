import base from './playwright.config';
import { defineConfig } from '@playwright/test';
const output = process.env.QA_REPORT_DIR ?? 'reports';
const raw = process.env.QA_RAW_DIR ?? 'allure-results';
export default defineConfig({
  ...base,
  outputDir: output+'/artifacts',
  reporter: [
    ['list'],
    ['html', { open: 'never', outputFolder: output+'/playwright' }],
    ['json', { outputFile: output+'/results.json' }],
    ['allure-playwright', { resultsDir: raw, detail: true }],
  ],
});
