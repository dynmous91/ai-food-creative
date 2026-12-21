import { test } from '@playwright/test';
import { native, scenario } from './native';

test('I-01 | Rust and Python shared contracts', scenario('I-01','BR-03 / F18, F25','Valid shared JSON accepted; invalid requests and responses refused'), async ({}, info) => {
  await native(info, 'app', 'cargo', ['test','--locked','--test','contracts']);
  await native(info, 'ai', '.venv/bin/python', ['-m','pytest','-v','-k','test_contract_examples']);
});
test('I-02 | AI service with real HTTP and deterministic local gateway', scenario('I-02','BR-01, BR-03.1 / F17–F20, F25','Invalid answers rejected, contextual requests checked, model failure handled'), async ({}, info) => {
  await native(info, 'ai', '.venv/bin/python', ['-m','pytest','-v','tests/test_service.py'], { QA_IN_PROCESS: '0' });
});
test('I-03 | PostgreSQL, HTTP API and ETL regression', scenario('I-03','BR-01, BR-02, BR-03 / F1–F15, F21–F25','Real isolated DB enforces eligibility, date limit, idempotency, grocery provenance, rollback and role permissions'), async ({}, info) => {
  await native(info, '.', 'bash', ['qa/with-db.sh','integration']);
});

test('I-04 | Component integration with socket-free ASGI gateway transport', scenario('I-04','BR-01, BR-03.1 / F17–F20, F25','All Python AI cases run using real service/SDK logic and local deterministic HTTP protocol at the ASGI boundary; not TCP or real-model evidence'), async ({}, info) => {
  await native(info, 'ai', '.venv/bin/python', ['-m','pytest','-v','tests/test_service.py'], { QA_IN_PROCESS: '1' });
});
test('I-05 | Source extraction discards personal columns', scenario('I-05','BR-03 / F21','Synthetic source extraction discards personal columns without reading production data'), async ({}, info) => {
  await native(info, 'app', 'cargo', ['test','--locked','--test','pipeline','personal_columns_are_never_read']);
});

test('I-06 | MySQL CDC and PostgreSQL reconciliation', scenario('I-06','BR-03 / F21,F26–F27','Synthetic edits, deletions, replay and reconciliation preserve catalog correctness without modifying production'), async ({}, info) => {
  await native(info, '.', 'bash', ['qa/with-db.sh','replica']);
});

test('I-07 | business acceptance scenarios with independent expected answers', scenario('I-07','BR-01, BR-02, BR-03 / F2–F20, AC 1, 5, 7–9, 11, 12, 19, 20, 24, 25, 28, 29','Criteria combinations, grocery totals, limits, undo, concurrent edits, changed recipes, unapproved words, outage counts, privacy and retention match answers worked out separately from the service'), async ({}, info) => {
  await native(info, '.', 'bash', ['qa/with-db.sh','acceptance']);
});
