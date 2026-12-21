// Enrich the real Allure results with scenario metadata and individually observed native cases.
// Scenario gates and native executions are explicitly separate views/counts.
import { createHash, randomUUID } from 'node:crypto';
import { readFileSync, readdirSync, writeFileSync } from 'node:fs';
import { join, dirname } from 'node:path';
export function nativeCases(log) {
  const rows = [];
  let rustSuite = 'cargo';
  for (const line of log.replace(/\x1b\[[0-9;]*m/g, '').split(/\r?\n/)) {
    const suite = line.match(/^\s*Running (?:unittests |tests\/)?([^ ]+) \(/);
    if (suite) rustSuite = suite[1];
    const rust = line.match(/^test (\S+) \.\.\. (ok|FAILED|ignored)(?:,|$)/);
    const py = line.match(/^(\S+\.py::.+?)\s+(PASSED|FAILED|ERROR|SKIPPED|XFAIL|XPASS)(?:\s|$)/);
    const web = line.match(/^\s*([✓×↓])\s+(.+?)\s+(?:\d+(?:\.\d+)?ms|\[skipped\])\s*$/);
    if (rust) rows.push({name:rust[1], framework:'cargo', context:rustSuite, status:({ok:'passed',FAILED:'failed',ignored:'skipped'})[rust[2]]});
    if (py) rows.push({name:py[1], framework:'pytest', context:'python', status:({PASSED:'passed',FAILED:'failed',ERROR:'broken',SKIPPED:'skipped',XFAIL:'skipped',XPASS:'failed'})[py[2]]});
    if (web) rows.push({name:web[2], framework:'vitest', context:'web', status:({'✓':'passed','×':'failed','↓':'skipped'})[web[1]]});
  }
  return rows;
}
const digest = s => createHash('sha256').update(s).digest('hex');
const label = (name,value) => ({name,value});
const flatten = r => [r, ...(r.steps ?? []).flatMap(flatten)];
export function enrich(dir, jsonFile, scope) {
  const run = JSON.parse(readFileSync(jsonFile,'utf8'));
  const meta = run.config.metadata;
  const summary = { ...meta, scope, stats:run.stats, scenarios:[], nativeExecutions:[] };
  for (const file of readdirSync(dir).filter(f => f.endsWith('-result.json'))) {
    const r = JSON.parse(readFileSync(join(dir,file),'utf8'));
    if (r.labels.some(l=>l.name==='kind'&&l.value==='native-case')) continue;
    const project = r.parameters.find(p=>p.name==='Project')?.value ?? 'unknown';
    const id = r.name.match(/^[UIEPQ]-\d+/)?.[0] ?? r.name;
    const level = ({U:'unit',I:'integration',E:'e2e',P:'performance',Q:'ai-quality'})[id[0]] ?? 'unknown';
    const nodes = flatten(r);
    const annotation = key => nodes.find(n=>n.name?.startsWith(key+': '))?.name.slice(key.length+2) ?? '';
    const requirements = annotation('requirement');
    const expected = annotation('expected');
    const reqs = [...new Set(requirements.match(/BR-\d+(?:\.\d+)?/g) ?? [])];
    const labels = [label('kind','scenario-gate'),label('testLevel',level),label('severity', ['E-03','E-04','E-05'].includes(id)?'normal':'critical'),label('feature',level),...reqs.map(req=>label('story',req))];
    if (!reqs.length) labels.push(label('story','Engineering quality targets'));
    r.labels = r.labels.filter(l=>!['kind','testLevel','severity','feature','story'].includes(l.name)).concat(labels);
    r.historyId = digest(project+':'+id);
    r.testCaseId = r.historyId;
    r.description = '**Scenario:** '+id+'\n\n**Requirements / risk:** '+requirements+'\n\n**Expected:** '+expected+'\n\n**Environment:** '+project+'\n\n**Run:** '+meta.runId+' / '+scope+'\n\n**Actual:** '+r.status+'. Inspect steps and attached evidence.';
    const errorText = JSON.stringify(nodes.map(n=>n.statusDetails??{}));
    const disposition = r.status==='skipped'?'not run':r.status!=='passed' && /permission denied while trying to connect to the docker API|PermissionError.*Operation not permitted|socket.bind.*Operation not permitted/i.test(errorText)?'environment blocked':r.status;
    r.description += '\n\n**QA disposition:** '+disposition;
    const entry = {id,project,level,status:r.status,disposition,requirements,expected};
    summary.scenarios.push(entry);
    for (const a of nodes.flatMap(n=>n.attachments??[]).filter(a=>a.name==='native-run.log')) {
      const log = readFileSync(join(dir,a.source),'utf8');
      for (const c of nativeCases(log)) {
        const key = project+':'+id+':'+c.framework+':'+c.context+':'+c.name;
        const uuid = randomUUID();
        const record = {
          uuid, historyId:digest(key),testCaseId:digest(key),fullName:key,name:c.name,
          status:c.status,stage:'finished',
          description:'**Native execution:** '+c.framework+' / '+c.context+'\n\n**Parent scenario:** '+id+' ('+project+')\n\n**Requirement scope:** '+requirements+'\n\n**Expected:** Native assertion passes; see test implementation and full suite log for exact assertion.\n\n**Actual:** '+c.status+'\n\nPer-case duration is not available from this runner output.',
          labels:[...labels.filter(l=>l.name!=='kind'),label('kind','native-case'),label('framework',c.framework),label('parentSuite',level),label('suite',id+' / '+project)],
          attachments:[a],parameters:[{name:'Project',value:project},{name:'Parent scenario',value:id}],
        };
        writeFileSync(join(dir,uuid+'-result.json'),JSON.stringify(record));
        summary.nativeExecutions.push({...c,parent:id,project});
      }
    }
    writeFileSync(join(dir,file),JSON.stringify(r));
  }
  writeFileSync(join(dir,'environment.properties'),Object.entries({...meta,scope}).map(([k,v])=>k+'='+String(v).replaceAll('\n',' ')).join('\n'));
  const expected = [
    ...Array.from({length:5},(_,i)=>'unit:U-0'+(i+1)),
    ...Array.from({length:7},(_,i)=>'integration:I-0'+(i+1)),
    ...Array.from({length:12},(_,i)=>'e2e:E-'+String(i+1).padStart(2,'0')),
    ...['performance','performance-real'].flatMap(project=>Array.from({length:5},(_,i)=>project+':P-0'+(i+1))),
    'performance-real:Q-01','performance-real:Q-02',
  ];
  if(scope==='full'){
    const actual = summary.scenarios.map(r=>r.project+':'+r.id);
    summary.missing = expected.filter(id=>!actual.includes(id));
    summary.unplanned = actual.filter(id=>!expected.includes(id));
    summary.duplicates = actual.filter((id,i)=>actual.indexOf(id)!==i);
    summary.complete = !summary.missing.length&&!summary.unplanned.length&&!summary.duplicates.length;
    if(!summary.complete || summary.scenarios.some(r=>r.status!=='passed')) process.exitCode=1;
  }
  writeFileSync(join(dirname(jsonFile),'summary.json'),JSON.stringify(summary,null,2));
  console.log('Scenario gates:',summary.scenarios.length,'; observed native execution instances:',summary.nativeExecutions.length);
  return summary;
}
if (process.argv[1]?.endsWith('lib-report.mjs')) enrich(process.argv[2],process.argv[3],process.argv[4]??'full');
