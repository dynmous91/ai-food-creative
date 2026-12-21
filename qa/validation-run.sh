#!/usr/bin/env bash
# Fresh portable results; retain failure status even when report generation succeeds.
set -u
cd "$(dirname "$0")"
rm -rf reports/validation/allure-results
rm -f reports/validation/results.json
./node_modules/.bin/playwright test -c playwright.validation.config.ts "$@"
status=$?
if [ ! -f reports/validation/results.json ]; then exit 1; fi
node lib-report.mjs reports/validation/allure-results reports/validation/results.json validation || exit 1
QA_HISTORY_PATH=./reports/validation/history.jsonl ./node_modules/.bin/allure generate reports/validation/allure-results -o reports/validation/allure-report --clean
report_status=$?
if [ "$status" -ne 0 ]; then exit "$status"; fi
exit "$report_status"
