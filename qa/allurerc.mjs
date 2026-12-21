import { defineConfig } from 'allure';
const has = (r,name,value) => r.labels.some(l=>l.name===name&&l.value===value);
const gate = r=>has(r,'kind','scenario-gate');
const level = name=>r=>gate(r)&&has(r,'testLevel',name);
const view = (reportName, options={})=>({import:'@allurereport/plugin-awesome',options:{reportName,reportLanguage:'en',groupBy:['parentSuite'],...options}});
export default defineConfig({
  name:'AI Food Creative QA', output:'./allure-report', historyPath:process.env.QA_HISTORY_PATH ?? './reports/history.jsonl',
  plugins:{
    all:view('Scenario gates (release evidence)',{filter:gate}),
    requirements:view('Business requirements',{groupBy:['story'],filter:gate}),
    unit:view('Unit tests',{filter:level('unit')}),
    integration:view('Integration tests',{filter:level('integration')}),
    e2e:view('End-to-end tests',{filter:level('e2e')}),
    performance:view('Load and stress tests',{filter:level('performance')}),
    quality:view('Real AI quality',{filter:level('ai-quality')}),
    native:view('Individual native executions',{filter:r=>has(r,'kind','native-case'),groupBy:['suite']}),
    csv:{options:{fileName:'results.csv',fields:[
      {header:'Test',accessor:'name'},{header:'Kind',accessor:r=>r.labels.find(l=>l.name==='kind')?.value},
      {header:'Level',accessor:r=>r.labels.find(l=>l.name==='testLevel')?.value},
      {header:'Requirement',accessor:r=>r.labels.filter(l=>l.name==='story').map(l=>l.value).join(', ')},
      {header:'Status',accessor:'status'}
    ]}},
  },
});
