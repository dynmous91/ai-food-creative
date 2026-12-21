#!/usr/bin/env bash
# Failed suites still publish evidence; filtered runs never replace full results or history.
set -u
cd "$(dirname "$0")"
scope=full
export QA_REPORT_DIR=reports QA_RAW_DIR=allure-results
report=allure-report
if [ "$#" -gt 0 ]; then
  scope=filtered
  export QA_REPORT_DIR=reports/filtered QA_RAW_DIR=reports/filtered/allure-results QA_HISTORY_PATH=./reports/filtered/history.jsonl
  report=reports/filtered/allure-report
fi
rm -rf "$QA_RAW_DIR"
rm -f "$QA_REPORT_DIR/results.json"
./node_modules/.bin/playwright test -c playwright.allure.config.ts "$@"
status=$?
if [ ! -f "$QA_REPORT_DIR/results.json" ]; then echo "No fresh Playwright results; report not replaced"; exit 1; fi
node lib-report.mjs "$QA_RAW_DIR" "$QA_REPORT_DIR/results.json" "$scope"
metadata_status=$?
./node_modules/.bin/allure generate "$QA_RAW_DIR" -o "$report" --clean
report_status=$?
if [ "$status" -ne 0 ]; then exit "$status"; fi
if [ "$metadata_status" -ne 0 ]; then exit "$metadata_status"; fi
exit "$report_status"
