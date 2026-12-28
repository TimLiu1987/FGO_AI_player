import { invoke } from "@tauri-apps/api/core";
import { listen } from "@tauri-apps/api/event";

type Server = "jp" | "tw";
interface DeviceStatus {
  package: string | null;
  server: Server | null;
  screen: string | null;
  control_error: string | null;
  preview: string;
}
interface Stats { runs: number; max_runs: number; wave: number; turn: number }
interface Finished { message: string; runs: number | null; profile: string | null }
interface Watch { wave: number; turn: number; when: "before_skills" | "before_attack"; instruction: string; said: number }
interface Lesson { steps: { text: string; turn: [number, number] | null }[]; spoken: { text: string }[] }
interface Rules {
  summary: string;
  skip_steps: { step: number; said: number }[];
  same_servant: boolean;
  same_craft_essence: boolean;
  same_party: boolean;
  watch: Watch[];
  unclear: string[];
}
interface Profile {
  server: Server;
  script: string;
  color_order: string;
  has_support: boolean;
  needs_review: boolean;
  watch: Watch[];
  lesson: Lesson;
}

const $ = <T extends HTMLElement>(id: string) => document.getElementById(id) as T;
const form = $<HTMLFormElement>("settings");
const checkBtn = $<HTMLButtonElement>("check");
const stopBtn = $<HTMLButtonElement>("stop");
const device = $("device");
const screen = $("screen");
const progress = $("progress");
const log = $<HTMLOListElement>("log");
const preview = $<HTMLImageElement>("preview");

const STORE = "aifgo.settings";
const defaults = {
  serial: "127.0.0.1:5555",
  max_runs: 1,
  support: "manual",
  script: "",
  color_order: "BAQ",
  skip_story: false,
  dry_run: false,
  profile: "",
  ai_provider: "",
  ai_url: "http://127.0.0.1:1234/v1",
  ai_model: "",
};
type Settings = typeof defaults;

function field(name: keyof Settings) {
  return form.elements.namedItem(name) as HTMLInputElement;
}

function read(): Settings {
  return {
    serial: field("serial").value.trim(),
    max_runs: field("max_runs").valueAsNumber,
    support: field("support").value,
    script: field("script").value,
    color_order: field("color_order").value.toUpperCase(),
    skip_story: field("skip_story").checked,
    dry_run: field("dry_run").checked,
    profile: field("profile").value,
    ai_provider: field("ai_provider").value,
    ai_url: field("ai_url").value.trim(),
    ai_model: field("ai_model").value.trim(),
  };
}

function load() {
  let saved: Partial<Settings> = {};
  try {
    saved = JSON.parse(localStorage.getItem(STORE) ?? "{}");
  } catch {
    // 設定損毀時使用預設值
  }
  const s = { ...defaults, ...saved };
  for (const k of ["serial", "max_runs", "support", "script", "color_order", "ai_provider", "ai_url", "ai_model"] as const) field(k).value = String(s[k]);
  field("skip_story").checked = s.skip_story;
  field("dry_run").checked = s.dry_run;
  return s;
}

function save() {
  localStorage.setItem(STORE, JSON.stringify(read()));
}

function addLog(message: string) {
  const li = document.createElement("li");
  const time = document.createElement("time");
  time.textContent = new Date().toLocaleTimeString("zh-TW", { hour12: false });
  const text = document.createElement("span");
  text.textContent = message;
  li.append(time, text);
  log.append(li);
  while (log.children.length > 500) log.firstElementChild?.remove();
  li.scrollIntoView({ block: "nearest" });
}

function showFrame(src: string) {
  preview.src = src;
  preview.hidden = false;
  $("empty").hidden = true;
}

function setDevice(message: string, bad: boolean) {
  device.textContent = message;
  device.classList.toggle("bad", bad);
}

function setRunning(running: boolean) {
  for (const el of Array.from(form.elements)) {
    if (el !== stopBtn) (el as HTMLInputElement).disabled = running;
  }
  stopBtn.disabled = !running;
}

/** 回傳可用的伺服器；無法開始時為 null。 */
async function check(): Promise<Server | null> {
  checkBtn.disabled = true;
  setDevice("檢查中…", false);
  try {
    const s = await invoke<DeviceStatus>("check_device", { serial: read().serial });
    showFrame(s.preview);
    screen.textContent = s.screen ?? "未知畫面";
    if (s.control_error) setDevice(s.control_error, true);
    else if (!s.server) setDevice(`前景不是日版或台版 FGO（${s.package ?? "未知"}）`, true);
    else {
      setDevice(`已連線：${s.server === "jp" ? "日版" : "台版"}`, false);
      return s.server;
    }
  } catch (e) {
    setDevice(String(e), true);
  } finally {
    checkBtn.disabled = false;
  }
  return null;
}

// ---- AI ----

const aiStatus = $("ai-status");
const input = (name: string) => form.elements.namedItem(name) as HTMLInputElement;

function showAiFields() {
  const p = read().ai_provider;
  $("ai-fields").hidden = !p;
  $("ai-url").hidden = p !== "local";
}

/** 沒選供應商時為 null。 */
function aiConfig() {
  const { ai_provider, ai_model, ai_url } = read();
  return ai_provider ? { provider: ai_provider, model: ai_model, base_url: ai_url } : null;
}

function setAiStatus(message: string, bad = false) {
  aiStatus.textContent = message;
  aiStatus.classList.toggle("bad", bad);
}

field("ai_provider").addEventListener("change", () => {
  field("ai_model").value = read().ai_provider === "claude" ? "claude-opus-5-6" : "";
  $("models").replaceChildren();
  input("ai_key").value = "";
  showAiFields();
  save();
});
$("save-key").addEventListener("click", async () => {
  const key = input("ai_key");
  try {
    await invoke("set_ai_key", { provider: read().ai_provider, key: key.value });
    setAiStatus(key.value ? "已存到系統鑰匙圈" : "已清除 API key");
    key.value = "";
  } catch (e) {
    setAiStatus(String(e), true);
  }
});
$("load-models").addEventListener("click", async () => {
  setAiStatus("連線中…");
  try {
    const models = await invoke<string[]>("list_models", { ai: aiConfig() });
    $("models").replaceChildren(...models.map((m) => new Option(m, m)));
    if (!read().ai_model && models[0]) field("ai_model").value = models[0];
    save();
    setAiStatus(`連線正常，共 ${models.length} 個模型，可在欄位中選擇`);
  } catch (e) {
    setAiStatus(String(e), true);
  }
});

// ---- 示範 ----

const review = $("review");
let current: Profile | null = null;

function el<K extends keyof HTMLElementTagNameMap>(tag: K, props: Record<string, unknown> = {}, ...kids: Node[]): HTMLElementTagNameMap[K] {
  const e = document.createElement(tag);
  Object.assign(e, props);
  e.append(...kids);
  return e;
}
const button = (text: string, onclick: () => void, primary = false) =>
  el("button", { type: "button", textContent: text, onclick, className: primary ? "primary" : "" });

async function loadProfiles(select: string) {
  const names = await invoke<string[]>("list_profiles");
  const box = form.elements.namedItem("profile") as HTMLSelectElement;
  box.replaceChildren(new Option("手動設定腳本", ""), ...names.map((n) => new Option(n, n)));
  box.value = names.includes(select) ? select : "";
  await showProfile();
}

async function showProfile() {
  const name = read().profile;
  $("remove").hidden = !name;
  review.hidden = !name;
  const support = form.elements.namedItem("support") as HTMLSelectElement;
  const same = support.querySelector<HTMLOptionElement>("option[value=demo]")!;
  current = null;
  if (name) {
    try {
      current = await invoke<Profile>("get_profile", { name });
    } catch (e) {
      review.replaceChildren(el("p", { className: "bad", textContent: String(e) }));
    }
  }
  same.hidden = !current?.has_support;
  if (current) {
    field("script").value = current.script;
    field("color_order").value = current.color_order;
    if (current.has_support) support.value = "demo";
    showSaved(name, current);
  }
  if (support.value === "demo" && same.hidden) support.value = "manual";
  save();
}

function scope(w: Watch) {
  const n = (v: number, unit: string) => (v ? `第 ${v} ${unit}` : `每${unit}`);
  return `${n(w.wave, "波")}${n(w.turn, "回合")}，${w.when === "before_skills" ? "放技能前" : "攻擊前"}`;
}

/** 目前生效的內容。 */
function showSaved(name: string, p: Profile) {
  const parts: Node[] = [el("h2", { textContent: name })];
  if (p.needs_review) {
    parts.push(el("p", { className: "bad", textContent: "口說內容還沒整理，確認後才能開始刷。" }));
  }
  if (p.lesson.spoken.length) {
    const said = el("ul", {}, ...p.lesson.spoken.map((s) => el("li", {}, el("span", { textContent: "•" }), el("span", { textContent: s.text }))));
    parts.push(el("details", { open: p.needs_review }, el("summary", { textContent: "你說的話" }), said));
    const row = el("div", { className: "row" }, button(p.needs_review ? "用 AI 整理" : "重新整理", () => void interpret(name), p.needs_review));
    if (p.needs_review) row.append(button("不使用口說，照操作重播", () => void applyRules(name, null)));
    parts.push(row);
  }
  if (p.watch.length) {
    parts.push(el("p", { className: "note", textContent: "刷關時 AI 會看畫面確認：" }));
    parts.push(el("ul", {}, ...p.watch.map((w) => el("li", {}, el("span", { textContent: "•" }), el("span", { textContent: `${scope(w)}：${w.instruction}` })))));
  } else if (!p.needs_review) {
    parts.push(el("p", { className: "note", textContent: "照示範的操作重播，不需要 AI。腳本可在左側修改。" }));
  }
  review.replaceChildren(...parts);
}

async function interpret(name: string) {
  const ai = aiConfig();
  if (!ai) {
    addLog("請先在左側選擇 AI 供應商");
    field("ai_provider").focus();
    return;
  }
  review.replaceChildren(el("h2", { textContent: name }), el("p", { className: "note", textContent: "AI 正在整理你說的話…" }));
  try {
    const rules = await invoke<Rules>("interpret", { name, ai });
    if (current && read().profile === name) showRules(name, current.lesson, rules);
  } catch (e) {
    addLog(`整理失敗：${e}`);
    if (current && read().profile === name) showSaved(name, current);
  }
}

/** 讓使用者逐條確認；取消勾選的規則不會套用。 */
function showRules(name: string, lesson: Lesson, rules: Rules) {
  const quote = (i: number) => el("blockquote", { textContent: `你說：「${lesson.spoken[i].text}」` });
  const list = el("ul");
  const picks: { box: HTMLInputElement; text?: HTMLTextAreaElement }[] = [];
  const row = (label: string, checked: boolean, ...more: Node[]) => {
    const box = el("input", { type: "checkbox", checked, id: `rule-${list.children.length}` });
    list.append(el("li", {}, box, el("label", { htmlFor: box.id, textContent: label }), ...more));
    return box;
  };
  for (const k of rules.skip_steps) {
    const s = lesson.steps[k.step];
    const at = s.turn ? `第 ${s.turn[0] + 1} 波第 ${s.turn[1] + 1} 回合的` : "";
    picks.push({ box: row(`略過${at}「${s.text}」`, true, quote(k.said)) });
  }
  for (const w of rules.watch) {
    const text = el("textarea", { value: w.instruction, rows: 2 });
    text.setAttribute("aria-label", "注意事項內容");
    picks.push({ box: row(`注意（${scope(w)}）`, true, text, quote(w.said)), text });
  }
  const servant = row("助戰從者要和示範相同", rules.same_servant);
  const ce = row("助戰禮裝要和示範相同", rules.same_craft_essence);
  const party = row("隊伍要和示範相同", rules.same_party);
  const parts: Node[] = [
    el("h2", { textContent: "確認 AI 的理解" }),
    el("p", { className: "note", textContent: rules.summary }),
    list,
  ];
  if (rules.unclear.length) {
    parts.push(el("p", { className: "bad", textContent: `以下沒有採用：${rules.unclear.join("；")}` }));
  }
  const skips = rules.skip_steps.length;
  const confirm = button("確認並套用", () => {
    void applyRules(name, {
      ...rules,
      skip_steps: rules.skip_steps.filter((_, i) => picks[i].box.checked),
      watch: rules.watch
        .map((w, i) => ({ ...w, instruction: picks[skips + i].text!.value.trim() }))
        .filter((w, i) => picks[skips + i].box.checked && w.instruction),
      same_servant: servant.checked,
      same_craft_essence: ce.checked,
      same_party: party.checked,
    });
  }, true);
  const cancel = button("取消", () => current && showSaved(name, current));
  review.replaceChildren(...parts, el("div", { className: "row" }, confirm, cancel));
}

async function applyRules(name: string, rules: Rules | null) {
  try {
    await invoke("apply_rules", { name, rules });
    addLog(rules ? "已套用確認過的規則" : "已改為照操作重播");
    await showProfile();
  } catch (e) {
    addLog(String(e));
  }
}

field("profile").addEventListener("change", () => void showProfile());
$("teach").addEventListener("click", () => {
  $("teach-form").hidden = !$("teach-form").hidden;
  if (!$("teach-form").hidden) input("demo_name").focus();
});
$("demo").addEventListener("click", async () => {
  const name = input("demo_name").value.trim();
  if (!name) return input("demo_name").focus();
  setRunning(true);
  const server = await check();
  if (!server) return setRunning(false);
  setRunning(true);
  try {
    await invoke("start_demo", { serial: read().serial, server, name, voice: input("voice").checked });
    progress.textContent = "錄製示範中";
  } catch (e) {
    addLog(String(e));
    setRunning(false);
  }
});
// 刪除無法復原，所以要按兩次
$("remove").addEventListener("click", async () => {
  const b = $("remove");
  if (b.textContent === "刪除") {
    b.textContent = "確定刪除？";
    setTimeout(() => (b.textContent = "刪除"), 4000);
    return;
  }
  b.textContent = "刪除";
  try {
    await invoke("delete_profile", { name: read().profile });
    await loadProfiles("");
  } catch (e) {
    addLog(String(e));
  }
});

// ---- 刷關 ----

checkBtn.addEventListener("click", check);
form.addEventListener("change", async (e) => {
  save();
  const target = (e.target as HTMLInputElement).name;
  const { profile, script, color_order } = read();
  if (profile && (target === "script" || target === "color_order")) {
    try {
      await invoke("update_profile", { name: profile, script, colorOrder: color_order });
    } catch (err) {
      addLog(`沒有儲存修改：${err}`);
    }
  }
});
form.addEventListener("submit", async (e) => {
  e.preventDefault();
  const { serial, profile, max_runs, support, script, color_order, skip_story, dry_run } = read();
  setRunning(true);
  const server = await check();
  if (!server) return setRunning(false);
  // check() 會重新啟用檢查按鈕
  setRunning(true);
  try {
    const config = { server, max_runs, support, script, color_order, skip_story, dry_run };
    await invoke("start", { serial, config, profile: profile || null, ai: aiConfig() });
    addLog(dry_run ? "開始試跑" : `開始刷關，共 ${max_runs} 場`);
  } catch (err) {
    addLog(String(err));
    setRunning(false);
  }
});
stopBtn.addEventListener("click", () => {
  stopBtn.disabled = true;
  void invoke("stop");
});

void listen<string>("log", (e) => addLog(e.payload));
void listen<string | null>("screen", (e) => (screen.textContent = e.payload ?? "等待畫面…"));
void listen<string>("frame", (e) => showFrame(e.payload));
void listen<Stats>("stats", ({ payload: s }) => {
  progress.textContent = `${s.runs} / ${s.max_runs} 場` + (s.wave ? `，第 ${s.wave} 波第 ${s.turn} 回合` : "");
});
void listen<Finished>("finished", async ({ payload: f }) => {
  setRunning(false);
  screen.textContent = "已停止";
  progress.textContent = "";
  // 刷關流程會自己記錄停止原因
  addLog(f.runs === null ? f.message : `共完成 ${f.runs} 場`);
  if (f.profile) {
    $("teach-form").hidden = true;
    input("demo_name").value = "";
    await loadProfiles(f.profile);
    if (current?.needs_review && aiConfig()) void interpret(f.profile);
  }
});

const saved = load();
showAiFields();
void loadProfiles(saved.profile);
void check();
