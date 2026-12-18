"use strict";
const $ = id => document.getElementById(id);
const all = s => Array.from(document.querySelectorAll(s));
const token = location.hash.slice(1) || sessionStorage.getItem("session");
if (location.hash) history.replaceState(null, "", "/");
if (token) sessionStorage.setItem("session", token);
let zh = navigator.language.startsWith("zh");
const t = (cn, en) => zh ? cn : en;
let info, current, inventory, filter = "all", timer, poll, version = 0;
function el(tag, cls, text) {
  const node = document.createElement(tag);
  if (cls) node.className = cls;
  if (text !== undefined) node.textContent = text;
  return node;
}
const icons = {
  switch:"M3 7h17l-4-4m5 14H4l4 4",
  pulse:"M2 12h5l3-8 4 16 3-8h5",
  globe:"M12 2a10 10 0 1 0 .01 0M2 12h20M12 2c-6 6-6 14 0 20 6-6 6-14 0-20",
  refresh:"M20 4v6h-6M4 20v-6h6M20 10a8.2 8.2 0 0 0-15-3M4 14a8.2 8.2 0 0 0 15 3",
  close:"M6 6l12 12M18 6 6 18", list:"M8 6h13M8 12h13M8 18h13M3 6h.5M3 12h.5M3 18h.5",
  folder:"M3 19V5a1 1 0 0 1 1-1h5l2 3h9a1 1 0 0 1 1 1v11a1 1 0 0 1-1 1H4a1 1 0 0 1-1-1ZM3 10h18",
  chat:"M21 13a5 5 0 0 1-5 5H9l-5 3v-5a5 5 0 0 1-1-3V8a5 5 0 0 1 5-5h8a5 5 0 0 1 5 5ZM8 9h8M8 13h5",
  eye:"M2 12C7 2 17 2 22 12 17 22 7 22 2 12ZM15 12a3 3 0 1 1-6 0 3 3 0 1 1 6 0",
  download:"M12 3v12m-5-5 5 5 5-5M4 15v5h16v-5",
  check:"M12 2 4 5v6q0 7 8 11 8-4 8-11V5ZM8.5 11.5l2.5 2.6 5-5",
  stop:"M6 6h12v12H6z",
  whisper:"M2 10v4M6 6v12m4-15v18m4-15v12m4-10v8m4-6v4",
  dexter:"M3 8V4h5m8 0h5v4m0 8v4h-5m-8 0H3v-4M9 8l10 4-5 1.8L12 18Z",
  vlx:"M12 2 2 8l10 6 10-6ZM2 12l10 6 10-6M2 16l10 6 10-6",
  qwen:"M12 2 3 7v10l9 5 9-5V7ZM3 7l9 5 9-5M12 12v10M7.5 4.5l9 5v5L12 17l-4.5-2.5v-5l9-5",
};
function svg(tag, attrs) {
  const e = document.createElementNS("http://www.w3.org/2000/svg", tag);
  for (const [k,v] of Object.entries(attrs)) e.setAttribute(k,v);
  return e;
}
function icon(key) {
  const e = svg("svg", {viewBox:"0 0 24 24",fill:"none",stroke:"currentColor","stroke-width":key==="whisper"?2.2:1.7,"stroke-linecap":"round","stroke-linejoin":"round","aria-hidden":"true"});
  e.append(svg("path",{d:icons[key]}));
  return e;
}
function label(node, text, key = node.dataset.icon) {
  node.replaceChildren(...(key ? [icon(key)] : []),text);
}
// Contours of the Nova star, drawn at the panel's native resolution.
function draw() {
  const art = $("waves");
  for (let i = 0; i < 48; i++) {
    const f = i / 47;
    const d = "M-5 "+(196+70*f)+" C210 "+(262-126*f)+" 274 "+(6+160*f)+" 414 "+(94+70*f)+" S562 "+(285-306*f)+" 650 "+(150-192*f);
    art.append(svg("path",{d,fill:"none",stroke:"#89eac9","stroke-width":.85,opacity:.15+.31*f}));
  }
  for (const [x,y,r] of [[417,83,18],[500,54,5],[306,196,6],[534,217,3],[232,83,3],[568,101,4]]) {
    art.append(svg("path",{d:"M0 -1Q.06 -.06 1 0Q.06 .06 0 1Q-.06 .06 -1 0Q-.06 -.06 0 -1",transform:"translate("+x+" "+y+")scale("+r+")",fill:"#bcffe1"}));
  }
}
function localize() {
  document.documentElement.lang = zh ? "zh-CN" : "en";
  document.title = t("Nova · 模型中心","Nova · Model center");
  all("[data-en]").forEach(node => {
    node.dataset.cn ??= node.textContent;
    label(node,t(node.dataset.cn,node.dataset.en));
  });
  label($("lang"),t("EN","中文"));
  all("[data-close]").forEach(node => {
    node.ariaLabel = t("关闭","Close");
    label(node,"");
    node.onclick = () => node.closest("dialog").close();
  });
  label(document.querySelector(".storage span"),"");
}
const errors = () => ({
  invalid:t("请检查接口地址和模型 ID。远端地址必须使用 HTTPS。","Check the model ID and base URL. Remote endpoints require HTTPS."),
  connection:t("连接失败，请检查接口地址、响应方式、模型 ID 和密钥。","Connection failed. Check the URL, response format, model ID and key."),
  local_unavailable:t("模型不可用，请检查外置磁盘和本地推理环境。","Model unavailable. Check the storage drive and local inference runtime."),
  credential:t("密钥不可用，请重新填写并检查系统凭据权限。","Enter a valid key and check credential store access."),
  config:t("无法读取 Nova 配置，请检查 config.toml。","Cannot read Nova settings. Check config.toml."),
  save:t("保存失败，请检查配置文件权限。","Could not save. Check file permissions."),
  storage_unavailable:t("模型目录不可用，请检查外置磁盘是否已连接。","Storage unavailable. Check the external drive."),
  job:t("无法启动任务，请刷新后重试。","Could not start this job. Refresh and retry."),
  insufficient_space:t("可用空间不足","Not enough space"),
  concurrent_pull:t("其他进程正在下载","Another download is active"),
  checksum_mismatch:t("文件校验失败","Checksum mismatch"),
  download_failed:t("下载失败，可重试续传","Download failed. Retry to resume."),
  verify_failed:t("校验失败，请检查文件","Verification failed. Check the files."),
  session:t("请从 Nova 的「模型与连接」重新打开此页。","Reopen this page from Models & Connections in Nova."),
  offline:t("无法连接 Nova，请从状态栏重新打开。","Nova is unavailable. Reopen settings from Nova."),
});
function errorText(e) { return errors()[e.message] || t("操作未完成，请重试。","Could not complete the operation. Try again."); }
async function api(path, body = {}) {
  if (!token) throw Error("session");
  const res = await fetch("/api/"+path, {
    method:"POST", headers:{"Content-Type":"application/json","X-Nova-Session":token},
    body:JSON.stringify(body),credentials:"omit",redirect:"error",signal:AbortSignal.timeout(30000)
  }).catch(()=>{throw Error("offline")});
  if (res.status === 403) throw Error("session");
  const result = await res.json();
  if (!res.ok) throw Error(result.error);
  return result;
}
function toast(text,bad=false) {
  $("toast").textContent=text;
  $("toast").classList.toggle("bad",bad);
  $("toast").hidden=false;
  clearTimeout(timer);
  timer=setTimeout(()=>$("toast").hidden=true,4200);
}
function modelName(id) {
  // Keep the exact account prefix in the option value and tooltip.
  return id.replace(/^[a-f0-9]{8}-(?:[a-f0-9]{4}-){3}[a-f0-9]{12}\//i,"");
}
function addModels(select,ids) {
  const labels=ids.map(modelName);
  ids.forEach((id,i)=>{
    const name=labels[i], duplicate=labels.indexOf(name)!==labels.lastIndexOf(name);
    const option=new Option(duplicate ? name+" · "+id.split("/")[0].slice(0,8) : name,id);
    option.title=id;
    select.append(option);
  });
}
let generation=0;
async function bambooOptions(){
  const request=++generation;
  const select=$("bamboo-model");
  select.replaceChildren(new Option(t("跟随 Bamboo 默认模型","Follow Bamboo default"),""));
  const pin=current.pinned;
  if(pin) {addModels(select,[pin]);select.value=pin}
  try{
    const {models}=await api("connection",{action:"list",kind:"bamboo"});
    if(request!==generation || $("kind").value!=="bamboo")return;
    const active=select.value;
    select.length=1;
    addModels(select,pin&&!models.includes(pin)?[pin,...models]:models);
    select.value=active;
  }catch(e){
    if(request===generation && $("kind").value==="bamboo")feedback(errorText(e),true);
  }
}
function showState() {
  const c=current;
  const names={bamboo:"Bamboo",local:t("仅本机指令","Local commands"),acp:"ACP","openai-compatible":t("自定义接口","Custom API")};
  const offline=c.kind==="on-device";
  const custom=c.kind==="openai-compatible";
  $("active").textContent=offline?meta(c.model)[0]:custom?"HTTP · "+({auto:t("自动","Auto"),sse:t("SSE 流式","SSE stream"),json:"JSON"}[c.transport]):names[c.kind];
  $("state").className="badge "+c.status;
  $("state").textContent=c.status==="ready"?(c.kind==="local"?t("本机","Local"):t("已连接","Connected")):c.status==="unavailable"?t("未连接","Offline"):t("已配置","Configured");
  if(offline)$("state").textContent=c.status==="ready"?t("本地已启用","Local · Enabled"):t("不可用","Unavailable");
  $("probe").hidden=offline || ["acp","local"].includes(c.kind);
  $("routes").replaceChildren();
  function route(symbol,title,text) {
    const row=el("div","route"),name=el("span");
    name.append(icon(symbol),title);
    const value=el("b","",modelName(text));
    value.title=text;
    row.append(name,value);
    $("routes").append(row);
  }
  if(offline){
    route(c.model==="qwen"?"chat":"eye",t("用途","Mode"),meta(c.model)[1]);
    route("pulse",t("使用提示","Tip"),c.status==="ready"?deviceHint(c.model):errors().local_unavailable);
  }
  else if(c.kind==="local") route("pulse",t("无需模型","No model"),t("支持明确的浏览器指令和控件点击","Direct browser commands and named controls"));
  else if(c.kind==="acp") route("pulse",t("代理","Agent"),t("使用本机已配置的 ACP 代理","Uses the locally configured ACP agent"));
  else if(!custom && c.status==="unavailable") route("pulse","Bamboo",t("请启动服务，然后刷新连接。","Start the service and refresh."));
  else {
    route("chat",t("对话模型","Chat model"),c.model);
    route("eye",t("视觉模型","Vision model"),c.vision_model || t("未启用","Disabled"));
  }
}
function endpoint(){return $("address").value==="endpoint"}
function cleanUrl(url){return endpoint()?url.trim():url.trim().replace(/\/+$/,"")}
function updateAddress(){
  $("load").hidden=$("presets").hidden=endpoint();
  $("url").placeholder=endpoint()?"https://api.example.com/v1/chat/completions":"https://api.example.com/v1";
  $("path-note").textContent=endpoint()?t("直接 POST 到此地址，使用 OpenAI 对话格式。","POST OpenAI chat requests directly to this URL."):t("自动追加 /chat/completions，读取列表用 /models。","Adds /chat/completions for requests and /models for discovery.");
}
function reuse() {
  return current.kind==="openai-compatible" && current.endpoint===endpoint() && cleanUrl($("url").value)===cleanUrl(current.base_url) ? current.auth : "none";
}
function edits() {
  $("feedback").hidden=true;
  $("models").hidden=true;
  $("model").value="";
  $("key").value="";
  $("vision").checked=false;
  authHint();
}
function authHint() {
  const stored=reuse()!=="none";
  $("key").placeholder=stored?t("留空沿用现有密钥","Leave blank to reuse key"):t("可选","Optional");
  $("auth").textContent=t("新密钥仅保存到系统凭据库。切换地址会清空输入的密钥。","New keys are saved in the OS credential store. Changing the URL clears the input.");
}
function deviceHint(id) {
  if(id==="qwen")return t("直接提问，或输入「定位搜索框」在本机查看当前窗口。","Ask a question or type “Locate the search field” to inspect the window locally.");
  if(id==="vlx")return t("输入任务目标，检查当前窗口是否已完成。仅预览。","Describe a goal to check in the current window. Preview only.");
  return t("输入控件名称，在当前窗口定位。仅预览，不会点击。","Name a control to locate it in the current window. Preview only.");
}
function deviceNote(){
  const id=$("device-model").value;
  $("preset").replaceChildren(el("p","intro",id?deviceHint(id):info.preview?
    t("请先下载本地模型并安装 Nova 推理环境。","Install a local model and the Nova inference runtime first."):
    t("本地推理需要 Apple 芯片 Mac。也可以连接本机 HTTP 服务。","Local inference requires Apple silicon. You can also connect a local HTTP server.")));
}
function selectKind() {
  const kind=$("kind").value;
  const custom=kind==="openai-compatible";
  $("local-choice").hidden=kind!=="on-device";
  const device=$("device-model");
  if(kind==="on-device"){
    device.replaceChildren();
    for(const m of inventory?.models||[]) if(m.selectable)device.add(new Option(meta(m.id).join(" · "),m.id));
    device.disabled=!device.length;
    if(device.disabled)device.add(new Option(t("没有可用模型","No available models"),""));
    else if([...device.options].some(o=>o.value===current.model) && current.kind===kind)device.value=current.model;
    else if([...device.options].some(o=>o.value==="qwen"))device.value="qwen";
  }
  $("save").disabled=kind==="on-device" && !device.value;
  $("bamboo-choice").hidden=kind!=="bamboo";
  if(kind==="bamboo")bambooOptions();
  $("custom").hidden=!custom;
  $("preset").hidden=custom;
  $("test").hidden=!custom && kind!=="bamboo";
  $("url").required=$("model").required=custom;
  $("address").value=custom && current.kind===kind && current.endpoint?"endpoint":"base";
  $("transport").value=custom && current.kind===kind?current.transport:"auto";
  updateAddress();
  $("url").value=custom && current.kind===kind?current.base_url:"";
  edits();
  if(custom && current.kind===kind) {
    $("model").value=current.model;
    $("vision").checked=current.vision;
  }
  const copy={
    bamboo:t("可跟随 Bamboo 的默认对话模型，也可以单独为 Nova 指定一个。视觉模型仍由 Bamboo 管理。","Follow the Bamboo default or pin a chat model for Nova. Bamboo continues to manage vision."),
    local:t("只执行本机支持的指令。切换后将无法使用模型问答。","Use local commands only. Model chat will be unavailable."),
    acp:t("恢复配置文件中已有的 ACP 代理。","Restore the ACP agent saved in your configuration."),
  };
  if(kind==="on-device") deviceNote();
  else $("preset").replaceChildren(el("p","intro",copy[kind]||""));
}
function input(action) {
  const kind=$("kind").value;
  if(kind==="on-device")return {action,kind,model:$("device-model").value};
  if(kind==="bamboo")return {action,kind,model:$("bamboo-model").value};
  if(kind!=="openai-compatible") return {action,kind};
  return {action,kind,endpoint:endpoint(),transport:$("transport").value,base_url:cleanUrl($("url").value),key:$("key").value,auth:reuse(),vision:$("vision").checked,model:$("model").value.trim()};
}
function feedback(text,bad=false) {
  $("feedback").hidden=false;
  $("feedback").textContent=text;
  $("feedback").classList.toggle("bad",bad);
}
async function edit(action) {
  const body=input(action), id=++version;
  const fields=all("#form input,#form button:not([data-close]),#form select");
  fields.forEach(n=>n.disabled=true);
  feedback(action==="save"?t("正在保存…","Saving…"):t("正在连接…","Connecting…"));
  try {
    const data=await api("connection",body);
    if(action==="save"){
      current=data;
      showState();
      renderLibrary();
      $("settings").close();
      toast(t("连接已保存，下次提交指令时生效。","Saved. The next request will use this connection."));
    } else if(id===version && action==="list") {
      $("models").replaceChildren(new Option(t("选择模型","Select a model"),""));
      addModels($("models"),data.models);
      $("models").hidden=!data.models.length;
      feedback(data.models.length?t("已获取 "+data.models.length+" 个模型","Found "+data.models.length+" models"):t("列表为空，请手动填写模型 ID。","No models found. Enter a model ID."));
    } else if(id===version) feedback(t("连接成功 · ","Connected · ")+modelName(data.model));
  } catch(e) {
    if(id===version) feedback(errorText(e),true);
  } finally {
    fields.forEach(n=>n.disabled=false);
  }
}

function sizes(bytes) {
  return bytes>=1e9 ? (bytes/1e9).toFixed(2)+" GB" : (bytes/1e6).toFixed(1)+" MB";
}
function meta(id) {
  return {
    whisper:["Whisper Base",t("语音识别 · 多语言离线转写","Speech · Offline multilingual transcription")],
    dexter:["Dexter 1 · 0.8B",t("视觉定位 · 识别桌面操作目标","Vision · Locate desktop controls")],
    vlx:["VLX-Decide · 2B",t("视觉验证 · 判断操作是否完成","Vision · Check if a task is complete")],
    qwen:["Qwen3.5 · 4B",t("本地问答 · 窗口元素定位","Local chat · Locate controls")],
  }[id];
}
function details(model) {
  const [name,desc]=meta(model.id), spec=$("spec");
  $("model-name").textContent=name;
  spec.replaceChildren(el("p","",desc+" · "+sizes(model.bytes)));
  const item=(title,value)=>spec.append(el("p","hint",title),el("code","",value));
  item(t("来源","Repository"),model.repo);
  item(t("固定版本","Pinned revision"),model.revision);
  item(t("本机路径","Local path"),model.path);
  if(model.id==="whisper"){
    spec.append(el("p","intro",info.local_speech?
      t("安装后，Nova 会在下次语音输入时自动加载。按 ⌘D 或右键点击小球开始。","Nova loads this model on the next voice input. Press ⌘D or right-click the orb."):
      t("此版本使用系统语音识别。此文件仅供支持本地 Whisper 的版本使用。","This build uses system speech recognition. This file requires a Whisper-enabled build.")));
  } else {
    spec.append(el("p","intro",deviceHint(model.id)));
    spec.append(el("p","hint",t("需要 Apple 芯片 Mac 和 Nova 推理环境。首次加载可能较慢。","Requires Apple silicon and the Nova runtime. First load may take a while.")));
    if(info.preview) item(t("预览示例（替换图片和指令）","Preview example (replace the image and instruction)"),"nova models infer "+model.id+" --image screenshot.png \""+
      (model.id==="vlx"?t("搜索完成了吗","Is the search complete?"):t("定位搜索框","Find the search field"))+"\"");
  }
  $("details").showModal();
}
let choosing=false;
async function useDevice(model) {
  if(choosing)return;
  choosing=true;
  $("change").disabled=$("refresh").disabled=true;
  renderLibrary();
  try{
    current=await api("connection",{action:"save",kind:"on-device",model});
    showState();
    toast(t("已切换至 ","Switched to ")+meta(model)[0]+t("，下次输入时在本机加载。"," · Loads locally on next input."));
  }catch(e){toast(errorText(e),true)}
  finally{
    $("change").disabled=$("refresh").disabled=choosing=false;
    renderLibrary();
  }
}
function renderLibrary() {
  if(!inventory)return;
  const {models,job}=inventory, busy=job?.state==="running";
  const installed=models.filter(m=>m.status==="installed").length;
  $("root").textContent=inventory.root;
  $("copy").disabled=false;
  $("count").textContent=t("已安装 "+installed+" / "+models.length,installed+" of "+models.length+" installed");
  const nodes=[];
  for (const m of models) {
    const speech=m.id==="whisper";
    if(filter!=="all" && (filter==="speech")!==speech) continue;
    const row=el("article","row"), identity=el("div","identity");
    const symbol=el("div","symbol "+m.id), text=el("div"), title=el("button","name");
    symbol.append(icon(m.id));
    const [name,desc]=meta(m.id);
    title.textContent=name;
    title.title=t("查看详情","View details");
    title.onclick=()=>details(m);
    const active=job?.id===m.id && busy, last=job?.id===m.id;
    const failed=last && job.state==="failed";
    const done=last && job.state==="done";
    const percent=active ? Math.min(99,Math.floor(job.bytes*100/job.total)):0;
    const sub=el("p","sub",failed ? errorText(Error(job.error)) : active ? sizes(job.bytes)+" / "+sizes(job.total) : desc);
    text.append(title,sub);
    if(active){
      const bar=el("progress");bar.max=job.total;bar.value=job.bytes;bar.ariaLabel=name;
      text.append(bar);
    }
    identity.append(symbol,text);
    const status=el("div","statuswrap");
    const states={installed:t("已安装","Installed"),partial:t("已暂停","Paused"),absent:t("未安装","Not installed"),incomplete:t("文件不完整","Incomplete")};
    const badge=el("span","status "+(last?job.state:m.status),states[m.status]);
    if(active)badge.textContent=(job.action==="verify"?t("校验 ","Checking "):t("下载 ","Saving "))+percent+"%";
    if(failed)badge.textContent=t("失败","Failed");
    if(done)badge.textContent=job.action==="verify"?t("校验通过","Verified"):states.installed;
    status.append(badge);
    const btn=el("button","op");
    const verify=m.status==="installed" || m.status==="incomplete";
    if(active)label(btn,t("取消","Cancel"),"stop");
    else if(verify)label(btn,t("校验","Verify"),"check");
    else {
      label(btn,m.status==="partial"?t("续传","Resume"):t("下载","Download"),"download");
      btn.classList.add("primary");
    }
    btn.disabled=busy && !active;
    btn.ariaLabel=btn.textContent+" "+name;
    btn.onclick=async()=>{
      btn.disabled=true;
      try {
        await api("job",{id:m.id,action:active?"cancel":verify?"verify":"download"});
        await readCatalog();
      }catch(e){toast(errorText(e),true);btn.disabled=false}
    };
    const ops=el("div","ops");
    ops.append(btn);
    if(m.status==="installed" && !active){
      const selected=current?.kind==="on-device" && current.model===m.id && m.selectable;
      const auto=speech && info.local_speech;
      if(!speech || auto){
        btn.title=btn.ariaLabel;
        label(btn,"","check");
        btn.classList.add("compact");
        if(auto || selected){
          const enabled=el("span","enabled",auto?t("自动使用","Auto"):t("使用中","In use"));
          ops.append(enabled);
          row.classList.toggle("selected",selected);
        }else{
          const use=el("button","op use",m.selectable?t("使用","Use"):t("查看要求","Setup"));
          use.ariaLabel=use.textContent+" "+name;
          use.dataset.use=m.id;
          use.disabled=choosing || !current || $("refresh").disabled;
          use.onclick=()=>m.selectable?useDevice(m.id):details(m);
          ops.append(use);
        }
      }
    }
    row.append(identity,el("div","size",sizes(m.bytes)),status,ops);
    nodes.push(row);
  }
  $("list").replaceChildren(...nodes);
}
let sequence=0;
async function readCatalog(){
  const id=++sequence;
  clearTimeout(poll);
  try{
    const data=await api("catalog");
    if(id!==sequence)return;
    inventory=data;
    renderLibrary();
    if(data.job?.state==="running")poll=setTimeout(readCatalog,950);
  }catch(e){
    if(id!==sequence)return;
    inventory=null;
    $("root").textContent="—";
    $("count").textContent="";
    $("copy").disabled=true;
    $("list").replaceChildren(el("p","empty",errorText(e)));
  }
}
async function refresh(){
  $("refresh").disabled=true;
  renderLibrary();
  $("alert").hidden=true;
  try{
    readCatalog();
    current=await api("current");
    showState();
    renderLibrary();
    $("change").disabled=$("probe").disabled=false;
  }catch(e){
    $("change").disabled=$("probe").disabled=true;
    $("alert").textContent=errorText(e);
    $("alert").hidden=false;
  }finally{
    $("refresh").disabled=false;
    renderLibrary();
  }
}
$("change").onclick=()=>{
  $("kind").querySelector("[value=acp]").hidden=!current.acp_available;
  $("kind").value=current.kind;
  selectKind();
  $("settings").showModal();
};
$("kind").onchange=selectKind;
$("device-model").onchange=deviceNote;
$("address").onchange=()=>{updateAddress();edits()};
$("transport").onchange=()=>{$("feedback").hidden=true};
$("bamboo-model").onchange=()=>{$("feedback").hidden=true};
$("url").oninput=edits;
$("key").oninput=()=>{$("models").hidden=$("feedback").hidden=true};
$("model").oninput=()=>{$("feedback").hidden=true};
$("models").onchange=()=>{
  if($("models").value)$("model").value=$("models").value;
  $("model").scrollLeft=$("model").scrollWidth;
  $("feedback").hidden=true;
};
all("[data-url]").forEach(btn=>btn.onclick=()=>{
  $("url").value=btn.dataset.url;
  edits();
  if(btn.textContent==="Bamboo")edit("list");
});
$("probe").onclick=async()=>{
  const c=current;
  $("probe").disabled=true;
  label($("probe"),t("测试中…","Testing…"));
  try {
    const started=performance.now();
    const body={action:"test",kind:c.kind};
    if(c.pinned)body.model=c.pinned;
    if(c.kind==="openai-compatible")Object.assign(body,{base_url:c.base_url,endpoint:c.endpoint,transport:c.transport,model:c.model,vision:c.vision,auth:c.auth});
    const data=await api("connection",body);
    if(c===current){Object.assign(c,data,{status:"ready"});showState()}
    toast(t("连接成功","Connected")+" · "+Math.round(performance.now()-started)+" ms");
  }catch(e){
    if(c===current){c.status="unavailable";showState()}
    toast(errorText(e),true);
  }finally{
    label($("probe"),t("测试连接","Test connection"));
    $("probe").disabled=false;
  }
};
$("form").onsubmit=e=>{e.preventDefault();edit("save")};
$("test").onclick=()=>{if($("form").reportValidity())edit("test")};
$("load").onclick=()=>{if($("url").reportValidity())edit("list")};
$("settings").onclose=()=>{version++;$("key").value="";$("models").replaceChildren()};
$("refresh").onclick=refresh;
$("copy").onclick=async()=>{
  try{await navigator.clipboard.writeText(inventory.root);toast(t("已复制路径","Path copied"))}
  catch{toast(t("可选中路径手动复制","Select the path to copy it manually"))}
};
all("[data-filter]").forEach(btn=>btn.onclick=()=>{
  filter=btn.dataset.filter;
  all("[data-filter]").forEach(b=>b.setAttribute("aria-pressed",String(btn===b)));
  renderLibrary();
});
$("lang").onclick=()=>{
  $("toast").hidden=true;
  zh=!zh;
  sessionStorage.setItem("language",zh?"zh":"en");
  localize();
  if(current)showState();
  renderLibrary();
};
async function boot(){
  draw();
  $("change").disabled=$("probe").disabled=$("copy").disabled=true;
  try{
    info=await api("info");
    zh=sessionStorage.getItem("language")?sessionStorage.getItem("language")==="zh":info.zh;
    localize();
    $("probe").disabled=false;
    await refresh();
  }catch(e){
    localize();
    $("alert").textContent=errorText(e);
    $("alert").hidden=false;
    $("list").replaceChildren();
  }
}
boot();
