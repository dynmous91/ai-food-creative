import { test } from '@playwright/test';
import { native, scenario } from './native';

test('U-01 | planning and grocery rules, parsing, and catalog safety', scenario('U-01','BR-01, BR-02, BR-03 / F1–F6, F10–F12, F21–F23','Rules accept valid amounts, reject invalid choices and preserve all grocery lines'), async ({}, info) => {
  await native(info, 'app', 'cargo', ['test', '--locked', '--lib']);
});
test('U-02 | frontend dates, criteria, retry and rendering', scenario('U-02','BR-01, BR-02 / F2, F5, F8, F13','Date arithmetic, criterion changes, idempotency keys and safe rendering match expected values'), async ({}, info) => {
  await native(info, 'web', 'npm', ['test', '--', '--reporter=verbose']);
});
test('U-03 | AI message facts and local-only configuration', scenario('U-03','BR-01, BR-03.1 / F17–F20','Recognize facts and reject external model configuration without a network dependency'), async ({}, info) => {
  await native(info, 'ai', '.venv/bin/python', ['-m','pytest','-v','-k','test_the_meal_a_message_is_about or test_days_minutes_and_servings or test_the_new_day or test_a_day_is_a_new_day or test_time_amount or test_a_mood_or_occasion or test_the_model_is_offered_only_the_fields_an_action_can_use or test_no_gateway_means_unavailable or test_an_outside_model_is_refused or test_the_ingredient_address_is_separate_and_must_be_local']);
});

import { expect } from '@playwright/test';
import { percentile, summarize } from './load-metrics';

test('U-04 | load measurement gates count errors, correctness and nearest-rank latency', scenario('U-04','Analysis speed / Design load test','No false pass from failed, malformed, empty or slow results'), async () => {
  const good = Array.from({length:20}, (_, i) => ({user:i+1, elapsedMs:(i+1)*25, status:200, correct:true}));
  expect(percentile(good.map(s => s.elapsedMs), .95)).toBe(475);
  expect(summarize(good, 1000, 500).passed).toBe(true);
  expect(summarize(good, 1000, 450).passed).toBe(false);
  expect(summarize([{...good[0],correct:false}, ...good.slice(1)], 1000, 500).passed).toBe(false);
  expect(summarize([{...good[0],status:503}, ...good.slice(1)], 1000, 500).httpErrors).toBe(1);
  expect(summarize([], 1000, 500).passed).toBe(false);
});

test('U-05 | QA evidence and model-scoring regression', scenario('U-05','BR-03.1 / evaluation and report integrity','Omitted or invented expected fields fail; native results preserve case identity and status'), async ({},info) => {
  await native(info,'ai','.venv/bin/python',['-m','pytest','-v','tests/test_evaluation.py']);
  await native(info,'qa','node',['--test','lib-report.test.mjs']);
});
