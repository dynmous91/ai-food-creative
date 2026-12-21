import { test } from 'node:test';
import assert from 'node:assert/strict';
import { nativeCases } from './lib-report.mjs';
test('native records preserve framework and outcome; numeric summaries are not tests',()=>{
  const cases=nativeCases([
    '     Running unittests src/lib.rs (target/debug/lib)',
    'test a::one ... ok','test a::two ... FAILED','test a::three ... ignored',
    'tests/test_api.py::test_choice[one] PASSED [ 50%]',
    'tests/test_api.py::test_choice[two] ERROR [100%]',
    ' ✓ src/web.test.ts > shows safe output 2ms',
    ' × src/web.test.ts > rejects bad input 5ms',
    'Tests 2 passed (2)',
  ].join('\n'));
  assert.deepEqual(cases.map(c=>[c.framework,c.status]),[
    ['cargo','passed'],['cargo','failed'],['cargo','skipped'],['pytest','passed'],
    ['pytest','broken'],['vitest','passed'],['vitest','failed'],
  ]);
});
