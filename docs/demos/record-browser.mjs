// From the Nova root: node docs/demos/record-browser.mjs
// Uses nova chrome-devtools, Playwright with Chromium, and ffmpeg.
// All page navigation and actions go through Nova. Playwright only hosts and captures.
import { createRequire } from 'node:module';
import { execFileSync, spawn } from 'node:child_process';
import { createServer } from 'node:http';
import { createInterface } from 'node:readline';
import { readFile, writeFile, link, mkdtemp, rm } from 'node:fs/promises';
import { tmpdir } from 'node:os';
import path from 'node:path';
const require = createRequire(import.meta.url);
const { chromium } = require(process.env.PLAYWRIGHT_MODULE || 'playwright');
const nova = process.env.NOVA_BIN || 'nova';
const out = path.resolve('docs/demos');
const server = createServer(async (_req,res) => {
  res.setHeader('Content-Type','text/html; charset=utf-8');
  res.end(await readFile(path.join(out,'fixture.html')));
});
await new Promise(resolve => server.listen(0,'127.0.0.1',resolve));
const temp = await mkdtemp(path.join(tmpdir(),'nova-demo-'));
let browser, child;
const evidence = {source:execFileSync(nova,['--version'],{encoding:'utf8'}).trim(),
  launcher:'nova chrome-devtools --browser-url (dedicated Chromium, local fixture)',calls:[]};
try {
  const reservation = createServer();
  await new Promise(resolve => reservation.listen(0, '127.0.0.1', resolve));
  const port = reservation.address().port;
  await new Promise(resolve => reservation.close(resolve));
  browser = await chromium.launch({headless:true,args:['--remote-debugging-port='+port]});
  const page = await browser.newPage({viewport:{width:960,height:536}});
  child = spawn(nova,['chrome-devtools','--browser-url','http://127.0.0.1:'+port],
    {stdio:['pipe','pipe','inherit'],detached:process.platform !== 'win32'});
  const lines = createInterface({input:child.stdout})[Symbol.asyncIterator]();
  let id = 0;
  async function rpc(method, params) {
    const timer = setTimeout(() => child.stdout.destroy(new Error('MCP timeout: '+method)),30000);
    try {
      child.stdin.write(JSON.stringify({jsonrpc:'2.0',id:++id,method,params})+'\n');
      for (;;) {
        const line = await lines.next();
        if (line.done) throw new Error('Server disconnected');
        const message = JSON.parse(line.value);
        if (message.id !== id) continue;
        if (message.error) throw new Error(JSON.stringify(message.error));
        return message.result;
      }
    } finally { clearTimeout(timer); }
  }
  async function call(name,args) {
    const result = await rpc('tools/call',{name,arguments:args});
    if (result.isError) throw new Error(JSON.stringify(result));
    const text = result.content.filter(c => c.type === 'text').map(c => c.text).join('\n');
    evidence.calls.push({name,arguments:args,text});
    return text;
  }
  const info = await rpc('initialize',{protocolVersion:'2025-03-26',capabilities:{},
    clientInfo:{name:'nova-readme-demo',version:'1.0.0'}});
  evidence.server = info.serverInfo;
  child.stdin.write(JSON.stringify({jsonrpc:'2.0',method:'notifications/initialized'})+'\n');
  const pages = await call('list_pages',{});
  const pageId = Number(pages.match(/(?:^|\n)(\d+):/)?.[1]);
  if (!Number.isFinite(pageId)) throw new Error('Missing recording page: '+pages);
  for (const lang of ['en','zh']) {
    let frames = 0;
    const output = path.join(out,'browser-checklist-'+lang);
    async function hold(ticks) {
      const frame = path.join(temp,lang+frames+'.png');
      await page.screenshot({path:frame});
      for (let i=1; i<ticks; i++) await link(frame,path.join(temp,lang+(frames+i)+'.png'));
      frames += ticks;
    }
    const url = 'http://127.0.0.1:'+server.address().port+'/?lang='+lang;
    await call('navigate_page',{pageId,type:'url',url});
    let snapshot = await call('take_snapshot',{pageId});
    await hold(17);
    const labels = lang === 'en'
      ? ['Tests passed','Guide updated','Rollback documented','Create summary']
      : ['测试通过','指南已更新','回滚步骤已记录','生成摘要'];
    for (const label of labels) {
      const row = snapshot.split('\n').find(line => /checkbox|button/.test(line) && line.includes('"'+label+'"'));
      const uid = row?.match(/uid=([^\s]+)/)?.[1];
      if (!uid) throw new Error('Missing '+label+': '+snapshot);
      await call('hover',{pageId,uid});
      await hold(5);
      await call('click',{pageId,uid});
      for (let i=0; i<4; i++) {await hold(1); await page.waitForTimeout(80);}
      snapshot = await call('take_snapshot',{pageId});
      await hold(8);
    }
    const status = lang === 'en' ? 'Ready for review · 3 checks complete' : '可以提交审核 · 已完成 3 项检查';
    if (!snapshot.includes(status)) throw new Error('Final MCP snapshot: '+snapshot);
    await page.getByRole('status').filter({hasText:status}).waitFor();
    await page.screenshot({path:output+'.png'});
    await hold(21);
    execFileSync('ffmpeg',['-v','error','-y','-framerate','10','-i',path.join(temp,lang+'%d.png'),
      '-filter_complex','[0:v]split[a][b];[a]palettegen[p];[b][p]paletteuse=dither=none',
      '-loop','0',output+'.gif']);
    console.log(lang,status);
  }
  await writeFile(path.join(out,'browser-evidence.json'),JSON.stringify(evidence,null,2)+'\n');
} finally {
  if (child?.pid && child.exitCode === null && !child.signalCode) {
    if (process.platform === 'win32') child.kill();
    else process.kill(-child.pid,'SIGTERM');
  }
  await browser?.close();
  server.close();
  await rm(temp,{recursive:true,force:true});
}
