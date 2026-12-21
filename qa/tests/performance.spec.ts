import { execFile, execFileSync, spawn, type ChildProcess } from 'node:child_process';
import { randomUUID } from 'node:crypto';
import { promisify } from 'node:util';
import { performance } from 'node:perf_hooks';
import { expect, test, type TestInfo } from '@playwright/test';
import { root, scenario } from './native';
import { summarize, type Sample } from './load-metrics';

const base = 'http://127.0.0.1:18090';
const users = Array.from({length:20}, (_,i) => i+1);
const criteria = { days:7, maxMinutes:45, notSpicy:true };
let stack: ChildProcess | undefined;
let logs = '';
let eligible = new Set<number>();
let runtimePids:number[] = [];
const runCommand = promisify(execFile);
async function resourceSnapshot() {
  const at = new Date().toISOString();
  const commands = await Promise.allSettled([
    runCommand('ps',['-o','pid=,rss=,%cpu=','-p',runtimePids.join(',')],{timeout:5000}),
    runCommand('docker',['compose','-f','qa/compose.yaml','-p','mealplan-qa-'+stack!.pid,'stats','--no-stream','--format','json','postgres'],{cwd:root,timeout:8000}),
  ]);
  const result = (i:number) => commands[i].status==='fulfilled' ? commands[i].value.stdout.trim() : String(commands[i].reason);
  return {at, processRssKiBAndCpuPercent:result(0), postgresContainerStats:result(1)};
}
function query(sql:string) {
  return execFileSync('docker',['compose','-f','qa/compose.yaml','-p','mealplan-qa-'+stack!.pid,'exec','-T','-e','PGOPTIONS=-c search_path=mealplan','postgres','psql','-U','postgres','-d','mealplan','-At','-v','ON_ERROR_STOP=1','-c',sql],{cwd:root,encoding:'utf8',timeout:15_000}).trim();
}

/** The same start as in scripts/suggest.sh: the larger model runs only for this work. */
async function ingredientModel() {
  const child = spawn('scripts/models.sh',['ingredients'],{cwd:root,env:{...process.env,INGREDIENT_PORT:'18096'},stdio:'ignore'});
  const stop = () => new Promise<void>(resolve => {
    if (child.exitCode !== null) return resolve();
    child.once('close',()=>resolve());
    child.kill('SIGTERM');
  });
  for (let i=0;i<300 && child.exitCode===null;i++) {
    const ready = await fetch('http://127.0.0.1:18096/health').then(r=>r.ok,()=>false);
    if (ready) return stop;
    await new Promise(resolve=>setTimeout(resolve,200));
  }
  await stop();
  throw new Error('The ingredient model did not start');
}

test.beforeAll(async ({}, info) => {
  const mode = info.project.name === 'performance-real' ? 'serve-real' : 'serve-load';
  stack = spawn('bash', ['qa/with-db.sh', mode], {cwd:root});
  const child = stack;
  await new Promise<void>((resolve,reject) => {
    const timer = setTimeout(() => { child.kill('SIGTERM'); reject(new Error('QA load stack timed out: '+logs.slice(-6000))); }, 900_000);
    const append = (chunk:Buffer) => {
      logs = (logs + chunk.toString()).slice(-150_000);
      if (logs.includes('QA_STACK_READY')) {clearTimeout(timer); resolve();}
    };
    child.stdout!.on('data',append); child.stderr!.on('data',append);
    child.on('error',err => {clearTimeout(timer); reject(err);});
    child.on('exit',code => {clearTimeout(timer); reject(new Error('QA load stack exited: '+code+'\n'+logs.slice(-6000)));});
  });
  runtimePids = (logs.match(/QA_PIDS:([^\r\n]+)/)?.[1] ?? '').trim().split(/\s+/).filter(Boolean).map(Number);
  // SQL oracle independent of the HTTP response: published, ready, non-spicy recipes <=45 min.
  eligible = new Set(query('SELECT recipe_id FROM live_recipe WHERE ready AND NOT spicy AND minutes <= 45 ORDER BY recipe_id').split('\n').filter(Boolean).map(Number));
  expect(eligible.size).toBeGreaterThanOrEqual(21);
});
test.afterAll(async () => {
  if (!stack || stack.exitCode !== null || stack.signalCode !== null) return;
  const child = stack;
  await new Promise<void>(resolve => {
    const timer = setTimeout(resolve,30_000);
    child.once('close',()=>{clearTimeout(timer); resolve();});
    child.kill('SIGTERM');
  });
});
test.afterEach(async ({},info) => {
  await info.attach('load-stack.log',{body:logs,contentType:'text/plain'});
});

async function post(user:number,path:string,body:unknown) {
  const started = performance.now();
  let status = 0;
  try {
    const response = await fetch(base+path, {
      method:'POST', headers:{'content-type':'application/json','x-demo-user':String(user),'idempotency-key':randomUUID()},
      body:JSON.stringify(body), signal:AbortSignal.timeout(45_000),
    });
    status = response.status;
    const data = await response.json();
    return {user,status,data,elapsedMs:performance.now()-started};
  } catch (error) {
    return {user,status,data:null,elapsedMs:performance.now()-started,error:String(error)};
  }
}
type Result = Awaited<ReturnType<typeof post>>;
type Check = (r:Result) => boolean;
async function setup(user:number,path:string,body:unknown,check:Check) {
  const r = await post(user,path,body);
  expect(r.status,JSON.stringify(r.data)).toBeGreaterThanOrEqual(200);
  expect(r.status).toBeLessThan(300);
  expect(check(r),JSON.stringify(r.data)).toBe(true);
  return r.data;
}
const matchOK: Check = r => r.data?.requested === 21 && r.data?.matches === eligible.size && r.data?.canFill === 21;
const planOK = (days:number):Check => r => {
  const p = r.data;
  if (p?.filled !== days*3 || p.requested !== days*3 || p.days?.length !== days || !p.id) return false;
  const recipes = p.days.flatMap((d:any) => d.recipes);
  return p.days.every((d:any) => d.recipes.length===3) && new Set(recipes.map((r:any)=>r.id)).size===days*3 &&
    recipes.every((r:any)=>Array.isArray(r.matched) && r.matched.includes('tanpa cabai') && r.available===true && Number.isInteger(r.minutes) && r.minutes<=45 && eligible.has(r.id)) &&
    p.matches===eligible.size && p.criteria?.maxMinutes === 45 && p.criteria?.notSpicy === true && ['local-ai','basic'].includes(p.chosenBy);
};
const ids = (plan:any) => plan.days.flatMap((d:any)=>d.recipes.map((r:any)=>r.id));
async function wave(info:TestInfo, name:string, concurrency:number[], rounds:number, path:string|((u:number)=>string), body:unknown|((u:number)=>unknown), check:Check, limit:number|null) {
  const samples:Sample[] = [];
  // Resource command overhead is outside the latency window. During longer waves
  // sample asynchronously without delaying requests; not a full-system memory gate.
  const resources = [await resourceSnapshot()];
  let pending:Promise<unknown>|undefined;
  const sampler=setInterval(()=>{
    if (!pending) pending=resourceSnapshot().then(r=>resources.push(r)).finally(()=>{pending=undefined;});
  },5000);
  const start = performance.now();
  try {
  for (let i=0;i<rounds;i++) {
    const results = await Promise.all(concurrency.map(u=>post(u,typeof path==='function'?path(u):path,typeof body==='function'?(body as (u:number)=>unknown)(u):body)));
    for (const r of results) {
      let correct = false;
      try {correct=check(r);} catch {}
      samples.push({user:r.user,status:r.status,elapsedMs:r.elapsedMs,correct,error:r.error ?? (!correct?'Unexpected response or business invariant':undefined),method:r.data?.chosenBy});
    }
  }
  } finally { clearInterval(sampler); }
  const durationMs=performance.now()-start;
  await pending;
  resources.push(await resourceSnapshot());
  const summary = summarize(samples,durationMs,limit);
  await info.attach(name+'-resources.json',{body:JSON.stringify({scope:'Host process RSS/CPU and isolated PostgreSQL container only; excludes GPU/Metal, Docker VM overhead and system-wide memory; diagnostic not whole-system 4 GB gate',samples:resources},null,2),contentType:'application/json'});
  const evidence = {name,mode:info.project.name,concurrency:concurrency.length,rounds,summary,samples};
  await info.attach(name+'.json',{body:JSON.stringify(evidence,null,2),contentType:'application/json'});
  await info.attach(name+'.csv',{body:'user,status,elapsedMs,correct,method\n'+samples.map(s=>[s.user,s.status,s.elapsedMs.toFixed(2),s.correct,s.method??''].join(',')).join('\n'),contentType:'text/csv'});
  if (name==='plans' || name.startsWith('chat-')) {
    // Aggregated counts from the isolated database (includes setup calls and prior waves).
    const data = query("SELECT coalesce(json_agg(t),'[]') FROM (SELECT task,model,result,count(*) AS calls,sum(input_tokens) AS input_tokens,sum(output_tokens) AS output_tokens FROM ai_call GROUP BY task,model,result) t");
    await info.attach(name+'-cumulative-ai-usage.json',{body:data,contentType:'application/json'});
  }
  expect.soft(summary.passed,JSON.stringify(summary)).toBe(true);
  return summary;
}

test('P-01 | match count: 20 simultaneous users, p95 ≤ 500ms',scenario('P-01','Analysis speed / Design match count speed','100 correct responses, p95 ≤ 500 ms'),async ({},info)=>{
  await setup(1,'/v1/plans/matches',criteria,matchOK);
  await wave(info,'matches-single-user',[1],5,'/v1/plans/matches',criteria,matchOK,500);
  await wave(info,'matches',users,5,'/v1/plans/matches',criteria,matchOK,500);
});
test('P-02 | grocery lists: 21 recipes, 20 simultaneous users, p95 ≤ 1s',scenario('P-02','BR-02 / Design list speed','60 lists with correct recipe IDs, servings and provenance; p95 ≤ 1000 ms'),async ({},info)=>{
  const plan = await setup(1,'/v1/plans',criteria,planOK(7));
  const recipeIds:number[] = ids(plan);
  const check:Check = r => {
    const p=r.data;
    return p?.id && p.targetServings===4 && p.recipes?.length===21 &&
      p.recipes.every((v:any)=>v.servings===4 && recipeIds.includes(v.recipeId)) &&
      new Set(p.recipes.map((v:any)=>v.recipeId)).size===21 &&
      p.items?.length>0 && p.items.every((v:any)=>v.sources?.length>0) && Array.isArray(p.excluded);
  };
  await wave(info,'grocery-lists',users,3,'/v1/grocery-lists',{name:'QA load',recipeIds,targetServings:4},check,1000);
});
test('P-03 | three-day plan: 20 simultaneous users, p95 ≤ 10s',scenario('P-03','BR-01 / Design AI plan speed','40 valid nine-meal plans; p95 ≤ 10000 ms; report AI and basic method separately'),async ({},info)=>{
  await wave(info,'plans',users,2,'/v1/plans',{...criteria,days:3},planOK(3),10000);
});
test('P-04 | contextual chat: 5 simultaneous users, p95 ≤ 8s',scenario('P-04','BR-01 / F20 / Design chat change speed','10 chat responses across two independent conversation batches, AI available, ambiguous change does not mutate meals; p95 ≤ 8000 ms'),async ({},info)=>{
  const five=users.slice(0,5);
  for (let round=1;round<=2;round++) {
  const conversations = new Map<number,{id:string;before:number[]}>();
  for (const u of five) {
    const plan=await setup(u,'/v1/plans',{...criteria,days:3},planOK(3));
    const c=await setup(u,'/v1/conversations',{planId:plan.id},r=>r.data?.id===plan.id);
    conversations.set(u,{id:c.id,before:ids(plan)});
  }
  await wave(info,'chat-'+round,five,1,(u:number)=>'/v1/conversations/'+conversations.get(u)!.id+'/messages',{text:'ganti hari ke-2 jadi ikan'},r=>
    r.data?.aiAvailable===true && r.data.changed===false && typeof r.data.reply==='string' && r.data.reply.length>0 &&
    JSON.stringify(ids(r.data.plan))===JSON.stringify(conversations.get(r.user)!.before),8000);
  }
});
test('P-05 | stress burst: 40 concurrent match requests, bounded recovery',scenario('P-05','Derived robustness scenario: twice the 20-user analysis workload','120 correct burst responses; no invented overload latency SLA; 20-user recovery p95 ≤ 500 ms'),async ({},info)=>{
  await wave(info,'stress-burst',[...users,...users],3,'/v1/plans/matches',criteria,matchOK,null);
  await wave(info,'recovery',users,2,'/v1/plans/matches',criteria,matchOK,500);
});

// Only the real-model project selects Q scenarios; the deterministic model
// cannot be used to claim accuracy.
for (const [id,kind,intent] of [
  ['Q-01','messages','At least 90% correct on final labelled messages, no incorrect action that would change an existing plan, no transport errors'],
  ['Q-02','ingredients','At least 80% correct on labelled ingredient suggestions, no wrong ingredient name, no transport errors'],
] as const) {
  test(id+' | real-model '+kind+' quality',scenario(id,(kind==='messages'?'BR-01':'BR-02')+', BR-03.1 / A-02 / Design model pass marks',intent),async ({},info)=>{
    test.setTimeout(1_200_000);
    // Model quality is evaluated via actual HTTP, not a model stand-in.
    // The script only targets the disposable local stack created by beforeAll.
    let output='';
    let status=0;
    const stopModel = kind==='ingredients' ? await ingredientModel() : undefined;
    try {
      const result=await runCommand('.venv/bin/python',['-m','evaluation.qa_quality',kind],{
        cwd:root+'/ai',env:{...process.env,QA_DISPOSABLE_STACK:'1'},timeout:900_000,maxBuffer:16*1024*1024,
      });
      output=result.stdout;
    } catch (error) {
      const failure=error as Error & {stdout?:string;stderr?:string};
      output=failure.stdout??'';
      await info.attach('evaluation-error.log',{body:failure.stderr??failure.message,contentType:'text/plain'});
      status=1;
    } finally { await stopModel?.(); }
    await info.attach(kind+'-quality.jsonl',{body:output,contentType:'text/plain'});
    expect(status,output.split('\n').filter(Boolean).at(-1)??'No complete quality evaluation').toBe(0);
  });
}
