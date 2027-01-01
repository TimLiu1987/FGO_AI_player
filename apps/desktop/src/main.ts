import { invoke as call } from "@tauri-apps/api/core";
import { listen } from "@tauri-apps/api/event";

/** 把介面遇到的錯誤寫進錯誤紀錄。 */
function report(message: string) {
  void call("report", { message }).catch(() => {});
}
/** 失敗時留下紀錄。不記參數，裡面可能有 API key。 */
async function invoke<T>(command: string, args?: Record<string, unknown>): Promise<T> {
  try {
    return await call<T>(command, args);
  } catch (e) {
    report(`${command} 失敗：${e}`);
    throw e;
  }
}
window.addEventListener("error", (e) => report(`${e.message}（${e.filename}:${e.lineno}:${e.colno}）`));
window.addEventListener("unhandledrejection", (e) => report(`未處理的錯誤：${e.reason?.stack ?? e.reason}`));

type Server = "jp" | "tw";
interface DeviceStatus {
  package: string | null;
  server: Server | null;
  screen: string | null;
  control_error: string | null;
  preview: string;
}
interface Stats { runs: number; max_runs: number; wave: number; turn: number; apples: string }
/** `no_vision` 是出發前檢查確定模型不能看圖的原因。 */
interface Finished { message: string; runs: number | null; profile: string | null; no_vision: string | null; failed: boolean }
interface Watch { wave: number; turn: number; when: "before_skills" | "before_attack"; instruction: string; said: number | null }
interface Spoken { start: number; end: number; text: string; edited: boolean }
interface Step {
  at: number;
  turn: [number, number] | null;
  /** 只有技能與寶具是物件，可以略過。 */
  item: object | "cards" | null;
  text: string;
}
/** 波與回合從 0 起算。 */
interface TurnCards { wave: number; turn: number; combo: string; np_servant: boolean }
/** 波與回合從 1 起算，0 代表全部。 */
interface CardRule { wave: number; turn: number; combo: string; said: number }
interface Lesson { steps: Step[]; spoken: Spoken[]; skipped: number[]; cards: TurnCards[] }
interface Rules {
  summary: string;
  skip_steps: { step: number; said: number }[];
  same_servant: boolean;
  same_craft_essence: boolean;
  same_party: boolean;
  watch: Watch[];
  cards: CardRule[];
  unclear: string[];
}
interface Profile {
  server: Server;
  script: string;
  color_order: string;
  has_support: boolean;
  needs_review: boolean;
  same_servant: boolean;
  same_craft_essence: boolean;
  same_party: boolean;
  watch: Watch[];
  lesson: Lesson;
  repeated: number[];
  script_edited: boolean;
}

const $ = <T extends HTMLElement>(id: string) => document.getElementById(id) as T;
const form = $<HTMLFormElement>("settings");
const checkBtn = $<HTMLButtonElement>("check");
const startBtn = $<HTMLButtonElement>("start");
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
  use_copper: false,
  copper_apples: 3,
  unlimited_copper: false,
  use_blue: false,
  blue_apples: 3,
  unlimited_blue: false,
  use_silver: false,
  silver_apples: 3,
  unlimited_silver: false,
  use_gold: false,
  gold_apples: 3,
  unlimited_gold: false,
  profile: "",
  ai_provider: "",
  ai_url: "http://127.0.0.1:1234/v1",
  ai_model: "",
};
type Settings = typeof defaults;
const FRUITS = ["copper", "blue", "silver", "gold"] as const;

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
    use_copper: field("use_copper").checked,
    copper_apples: field("copper_apples").valueAsNumber,
    unlimited_copper: field("unlimited_copper").checked,
    use_blue: field("use_blue").checked,
    blue_apples: field("blue_apples").valueAsNumber,
    unlimited_blue: field("unlimited_blue").checked,
    use_silver: field("use_silver").checked,
    silver_apples: field("silver_apples").valueAsNumber,
    unlimited_silver: field("unlimited_silver").checked,
    use_gold: field("use_gold").checked,
    gold_apples: field("gold_apples").valueAsNumber,
    unlimited_gold: field("unlimited_gold").checked,
    profile: field("profile").value,
    ai_provider: field("ai_provider").value,
    ai_url: field("ai_url").value.trim(),
    ai_model: chosenModel(),
  };
}

function load() {
  // use_apples 是只有金蘋果時的舊設定
  let saved: Partial<Settings> & { use_apples?: boolean } = {};
  try {
    saved = JSON.parse(localStorage.getItem(STORE) ?? "{}");
  } catch {
    // 設定損毀時使用預設值
  }
  const s = { ...defaults, use_gold: saved.use_apples ?? false, ...saved };
  for (const k of ["serial", "max_runs", "support", "script", "color_order", "ai_provider", "ai_url"] as const) field(k).value = String(s[k]);
  showModels(s.ai_model);
  field("skip_story").checked = s.skip_story;
  field("dry_run").checked = s.dry_run;
  for (const f of FRUITS) {
    field(`use_${f}`).checked = s[`use_${f}`];
    field(`${f}_apples`).value = String(s[`${f}_apples`]);
    // 舊設定沒有這一項；只有明確存過 true 才是不限
    field(`unlimited_${f}`).checked = s[`unlimited_${f}`] === true;
  }
  showFruits();
  return s;
}

/** 沒勾選時隱藏數量，不限時停用數量；不能改的欄位不可留下無效的值，否則會擋住「開始」。 */
function showFruits() {
  for (const f of FRUITS) {
    const count = field(`${f}_apples`);
    const hidden = !field(`use_${f}`).checked;
    const unlimited = field(`unlimited_${f}`).checked;
    $(`${f}-count`).hidden = hidden;
    count.disabled = unlimited;
    // 停用的欄位 validity 一律有效，所以另外檢查有沒有數字
    if (unlimited && !count.value) count.value = String(defaults[`${f}_apples`]);
    if (hidden && !count.validity.valid) count.value = String(defaults[`${f}_apples`]);
  }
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
  // 重新啟用欄位後，不限的數量欄要維持停用
  if (!running) showFruits();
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
function aiConfig(model = chosenModel()) {
  const { ai_provider, ai_url } = read();
  return ai_provider ? { provider: ai_provider, model, base_url: ai_url } : null;
}

function setAiStatus(message: string, bad = false) {
  aiStatus.textContent = message;
  aiStatus.classList.toggle("bad", bad);
}

/** 顯示一項工作的進度。回傳的函式用來更新結果；之後有別的工作時就不再顯示。 */
let task = 0;
function aiTask(message: string) {
  const mine = ++task;
  setAiStatus(message);
  return (result: string, bad = false) => {
    if (mine === task) setAiStatus(result, bad);
  };
}

/** `vision` 是供應商標示或推測的結果；null 是不知道。 */
interface Model { id: string; vision: boolean | null }
interface Vision { result: "yes" | "no" | "failed"; reason?: string }

const CUSTOM = "__custom__";
const VISION_STORE = "aifgo.vision";
const modelBox = form.elements.namedItem("ai_model") as HTMLSelectElement;
const customBox = input("ai_custom");
/** 目前供應商的清單；還沒讀取時是空的。 */
let models: Model[] = [];
/** 換供應商或網址後加一，較晚回來的舊清單就不採用。 */
let listing = 0;
/** 原本選的模型不能看圖而被取消時的提示，選好新模型前都要看得到。 */
let dropped = "";

/** 實測結果的 key；不帶模型時是同一個供應商（與網址）的共同開頭。 */
const visionKey = (...model: string[]) => {
  const provider = field("ai_provider").value;
  const url = provider === "local" ? field("ai_url").value.trim().replace(/\/+$/, "") : "";
  return JSON.stringify([provider, url, ...model]);
};
/** 實測過能不能看圖的模型。 */
function tested(): Record<string, boolean> {
  try {
    return JSON.parse(localStorage.getItem(VISION_STORE) ?? "{}") ?? {};
  } catch {
    return {};
  }
}
/** 能不能看圖：以實測為準，其次看清單；都沒有時是 null。 */
const sees = (id: string) => tested()[visionKey(id)] ?? models.find((m) => m.id === id)?.vision ?? null;

/** 選單或輸入框裡的名稱，不管能不能用。 */
const enteredModel = () => (modelBox.value === CUSTOM ? customBox : modelBox).value.trim();
/** 可以使用的模型；確定不能看圖的不算已選擇。 */
function chosenModel() {
  const id = enteredModel();
  return id && sees(id) !== false ? id : "";
}

/** 重畫選單，只列可以看圖的模型。選用中的模型還不確定時也會列出；確定不能看圖就取消選取。 */
function showModels(selected = enteredModel(), custom = modelBox.value === CUSTOM) {
  if (!custom && selected && sees(selected) === false) {
    dropped = `之前選的「${selected}」不能看圖，請重新選擇模型。`;
    selected = "";
  }
  const ids = models.map((m) => m.id);
  // 清單裡沒有，但實測可以看圖的
  const start = `${visionKey().slice(0, -1)},`;
  const extra = Object.entries(tested()).filter(([k, ok]) => ok && k.startsWith(start)).map(([k]) => JSON.parse(k)[2] as string);
  ids.unshift(...extra.filter((id) => !ids.includes(id)));
  if (!custom && selected && !ids.includes(selected)) ids.unshift(selected);
  modelBox.replaceChildren(
    new Option("請選擇模型", ""),
    ...ids.filter((id) => sees(id) || (!custom && id === selected)).map((id) => new Option(id, id)),
    new Option("自行輸入…", CUSTOM),
  );
  modelBox.value = custom ? CUSTOM : selected;
  customBox.hidden = !custom;
  if (chosenModel()) dropped = "";
}

/** 讀取清單的結果。 */
function listSummary() {
  const shown = models.filter((m) => sees(m.id)).length;
  const hidden = models.length - shown;
  if (!shown) {
    const none = models.length ? `清單裡的 ${hidden} 個模型都不能看圖，或查不到能不能看圖，所以沒有列出` : "清單是空的";
    return `連線正常，但${none}。請選「自行輸入…」填入模型名稱，會自動測試能不能看圖`;
  }
  const rest = hidden ? `（另有 ${hidden} 個不能看圖或無法確認，沒有列出）` : "";
  return `連線正常，共 ${shown} 個可以看圖的模型${rest}${chosenModel() ? "" : "，請選擇模型"}`;
}

async function loadModels(prefix = "") {
  const ai = aiConfig();
  if (!ai) return;
  const mine = ++listing;
  const say = aiTask(`${prefix}讀取清單中…`);
  try {
    const found = await invoke<Model[]>("list_models", { ai });
    if (mine !== listing) return;
    models = found;
    showModels();
    save();
    say(`${dropped}${listSummary()}`, !!dropped || !models.some((m) => sees(m.id)));
  } catch (e) {
    if (mine === listing) say(`${prefix}${e}`, true);
  }
}

function rememberVision(key: string, ok: boolean) {
  localStorage.setItem(VISION_STORE, JSON.stringify({ ...tested(), [key]: ok }));
}

/** 重新輸入或改用選單後加一，較晚回來的舊結果就不能改變選取。 */
let testing = 0;
/** 傳一張色塊圖測試自行輸入的模型，並記住結果。選單裡的模型已經篩選過，不必測試。 */
async function testCustom() {
  const mine = ++testing;
  const model = customBox.value.trim();
  const ai = aiConfig(model);
  if (!ai || !model) return;
  const key = visionKey(model);
  const say = aiTask(`正在測試「${model}」能不能看圖…`);
  const v = await invoke<Vision>("test_vision", { ai }).catch((e): Vision => ({ result: "failed", reason: String(e) }));
  const current = visionKey(enteredModel()) === key;
  // 等待時改從選單選了同一個模型：以使用者的選擇為準，出發前會再確認
  if (mine !== testing && current) return;
  if (v.result === "failed") {
    const next = chosenModel() ? "出發前會再測一次" : "先前的資料顯示它不能看圖，所以還沒選用";
    return say(`無法測試「${model}」能不能看圖，${next}：${v.reason}`, true);
  }
  rememberVision(key, v.result === "yes");
  // 確認可以看圖後放進選單；不能看圖時保留文字，方便修改
  if (v.result === "yes" && current) showModels(model, false);
  else showModels();
  save();
  if (v.result === "yes") say(`「${model}」可以看圖`);
  else say(`「${model}」不能看圖，請修改名稱或選擇其他模型（${v.reason}）`, true);
}

field("ai_provider").addEventListener("change", () => {
  const { ai_provider } = read();
  listing++;
  models = [];
  dropped = "";
  customBox.value = "";
  input("ai_key").value = "";
  showModels(ai_provider === "claude" ? "claude-opus-5-6" : "", false);
  showAiFields();
  save();
  aiTask("");
  void loadModels();
});
field("ai_url").addEventListener("change", () => {
  listing++;
  models = [];
  showModels();
  aiTask(`${dropped}網址已更改，請按「讀取清單」`);
});
modelBox.addEventListener("change", () => {
  const custom = modelBox.value === CUSTOM;
  customBox.hidden = !custom;
  testing++;
  aiTask("");
  if (custom) customBox.focus();
});
customBox.addEventListener("change", () => {
  aiTask("");
  void testCustom();
});
$("save-key").addEventListener("click", async () => {
  const key = input("ai_key");
  const provider = read().ai_provider;
  const value = key.value;
  try {
    await invoke("set_ai_key", { provider, key: value });
    // 等待時換過供應商，就不動新供應商的欄位
    if (read().ai_provider !== provider) return;
    key.value = "";
    if (value) await loadModels("已存到系統的金鑰儲存區。");
    else aiTask("已清除 API key");
  } catch (e) {
    aiTask("")(String(e), true);
  }
});
$("load-models").addEventListener("click", () => void loadModels());

// ---- 示範 ----

const review = $("review");
let current: Profile | null = null;
/** 更新大綱面板的說明文字，不動輸入框。 */
let refresh = () => {};
/** 大綱最後一次存檔是否成功。 */
let outlineSaved = true;

/** 打法的存檔依序進行，避免舊內容蓋掉新的。 */
let queue: Promise<unknown> = Promise.resolve();
function enqueue<T>(work: () => Promise<T>): Promise<T> {
  const done = queue.then(work);
  queue = done.catch(() => {});
  return done;
}
/** 離開輸入中的欄位，讓它觸發 change 存檔。 */
function leaveField() {
  const active = document.activeElement;
  if (active instanceof HTMLTextAreaElement && review.contains(active)) active.blur();
}
/** 送出還在輸入的內容，並等所有存檔完成。 */
async function flush() {
  leaveField();
  await queue;
}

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
  await flush();
  if (read().profile !== name) return;
  outlineSaved = true;
  $("remove").hidden = !name;
  review.hidden = !name;
  const support = form.elements.namedItem("support") as HTMLSelectElement;
  const same = support.querySelector<HTMLOptionElement>("option[value=demo]")!;
  current = null;
  if (name) {
    try {
      const loaded = await invoke<Profile>("get_profile", { name });
      if (read().profile !== name) return;
      current = loaded;
    } catch (e) {
      review.replaceChildren(el("p", { className: "bad", textContent: String(e) }));
    }
  }
  same.hidden = !current?.has_support;
  if (current) {
    field("script").value = current.script;
    field("color_order").value = current.color_order;
    if (current.has_support) support.value = "demo";
    showOutline(name, current);
  }
  if (support.value === "demo" && same.hidden) support.value = "manual";
  save();
}

function turnScope(w: { wave: number; turn: number }) {
  const n = (v: number, unit: string) => (v ? `第 ${v} ${unit}` : `每${unit}`);
  return `${n(w.wave, "波")}${n(w.turn, "回合")}`;
}
function scope(w: Watch) {
  return `${turnScope(w)}，${w.when === "before_skills" ? "放技能前" : "攻擊前"}`;
}

const SKIP_HINT = "左側腳本和大綱產生的不同。更改操作勾選或指令卡選項時，會用大綱重新產生腳本，蓋掉左側的內容。";
const COMBOS: [string, string][] = [
  ["", "不指定（照色卡順序）"],
  ["BBB", "盡量三紅"],
  ["AAA", "盡量三藍"],
  ["QQQ", "盡量三綠"],
  ["BBB>BAQ", "先三紅，不行就三色"],
  ["AAA>ABQ", "先三藍，不行就三色"],
  ["QQQ>QAB", "先三綠，不行就三色"],
];
const comboName = (combo: string) => COMBOS.find((c) => c[0] === combo)?.[1] ?? combo;

/** 沒有操作紀錄的打法，只能看不能編輯。 */
function showSummary(name: string, p: Profile) {
  const text = p.watch.length ? "刷關時 AI 會看畫面確認：" : "照腳本重播，不需要 AI。腳本可在左側修改。";
  review.replaceChildren(
    el("h2", { textContent: name }),
    el("p", { className: "note", textContent: text }),
    ...p.watch.map((w) => el("p", { textContent: `${scope(w)}：${w.instruction}` })),
  );
}

type Entry = Spoken | Watch;
const written = (e: Entry) => ("text" in e ? e.text : e.instruction).trim() !== "";

/** 可編輯的教學大綱。改動會自動儲存；存檔後只更新說明文字，不重畫，避免打字中失去焦點。 */
function showOutline(name: string, p: Profile) {
  if (!p.lesson.steps.length) return showSummary(name, p);
  const { steps } = p.lesson;
  const skipped = new Set(p.lesson.skipped);
  const cards = p.lesson.cards.map((c) => ({ ...c }));
  const same = { same_servant: p.same_servant, same_craft_essence: p.same_craft_essence, same_party: p.same_party };
  let spoken = p.lesson.spoken.map((s) => ({ ...s }));
  let watch = p.watch.map((w) => ({ ...w }));

  const status = el("p");
  const hint = el("p", { className: "note", textContent: SKIP_HINT });
  const failure = el("p", { className: "bad" });
  failure.setAttribute("role", "alert");
  status.setAttribute("role", "status");
  const tidy = button("用 AI 整理", async () => {
    leaveField();
    if (await store()) await interpret(name);
  });
  const plain = button("照這份大綱刷，不用 AI 整理", async () => {
    leaveField();
    if (await store(true)) addLog("已確認，會照這份大綱重播");
  });

  refresh = () => {
    if (!current) return;
    const todo = current.needs_review;
    status.className = todo ? "bad" : "note";
    status.textContent = todo
      ? "說明還沒確認，要先按下面其中一個按鈕才能開始刷。按「用 AI 整理」並確認後，「加一句」的內容才會影響刷關；按「照這份大綱刷，不用 AI 整理」則只當筆記。"
      : current.watch.length
        ? "照這份大綱重播。有注意事項，刷關時需要能看圖的 AI。"
        : "照這份大綱重播，不需要 AI。";
    hint.hidden = !current.script_edited;
    tidy.hidden = !current.lesson.spoken.length;
    tidy.classList.toggle("primary", todo);
    plain.hidden = !todo;
  };

  /** 儲存整份大綱，回傳是否成功。還沒填內容的項目不送出。 */
  function store(confirmed = false) {
    const outline = {
      ...same,
      confirmed,
      skipped: [...skipped],
      cards: cards.filter((c) => c.combo || c.np_servant).map((c) => ({ ...c })),
      spoken: spoken.filter(written).map((s) => ({ ...s })),
      watch: watch.filter(written).map((w) => ({ ...w })),
    };
    return enqueue(async () => {
      try {
        const saved = await invoke<Profile>("save_outline", { name, outline });
        outlineSaved = true;
        failure.textContent = "";
        if (current && read().profile === name) {
          if (saved.script !== current.script) field("script").value = saved.script;
          current = saved;
          save();
          refresh();
        }
      } catch (e) {
        outlineSaved = false;
        failure.textContent = `沒有儲存：${e}`;
        addLog(`沒有儲存大綱：${e}`);
      }
      return outlineSaved;
    });
  }

  const textBox = (label: string, value: string, placeholder: string, set: (v: string) => void) => {
    const box = el("textarea", { value, placeholder, rows: value.length > 30 ? 2 : 1 });
    box.setAttribute("aria-label", label);
    box.addEventListener("change", () => {
      // 每句只佔逐字稿的一行
      set(box.value.replace(/\s*\n\s*/g, " "));
      void store();
    });
    return box;
  };
  const removeButton = (label: string, remove: () => void) => {
    const b = button("刪除", () => {
      remove();
      void store();
    });
    b.setAttribute("aria-label", label);
    return b;
  };
  const checkRow = (label: string, checked: boolean, set: (v: boolean) => void, note = "") => {
    const box = el("input", { type: "checkbox", checked });
    box.addEventListener("change", () => {
      set(box.checked);
      void store();
    });
    const row = el("label", { className: "check" }, box, el("span", { textContent: label }));
    if (note) row.append(el("span", { className: "note", textContent: note }));
    return row;
  };

  const choice = (label: string, options: [string, string][], value: string, set: (v: string) => void) => {
    const box = el("select", {}, ...options.map(([v, text]) => new Option(text, v)));
    box.value = value;
    box.setAttribute("aria-label", label);
    box.addEventListener("change", () => {
      set(box.value);
      void store();
    });
    return box;
  };

  // ---- 操作與說明 ----

  const groups: { title: string; steps: number[] }[] = [{ title: "進場前", steps: [] }];
  steps.forEach((s, i) => {
    const title = s.turn ? `第 ${s.turn[0] + 1} 波第 ${s.turn[1] + 1} 回合` : "進場前";
    if (groups[groups.length - 1].title !== title) groups.push({ title, steps: [] });
    groups[groups.length - 1].steps.push(i);
  });
  /** 舊版打法檔的句子常早於所指的操作開始，所以用結束的時間來分組。 */
  const groupOf = (s: Spoken) => {
    const step = steps.reduce((last, x, i) => (x.at <= s.end ? i : last), -1);
    return Math.max(0, groups.findIndex((g) => g.steps.includes(step)));
  };

  const spokenRow = (s: Spoken, title: string, add: HTMLElement) => {
    const row = el("div", { className: "said" });
    row.append(
      textBox(`${title}的說明`, s.text, "補一句說明", (v) => (s.text = v)),
      removeButton(`刪除${title}的這句說明`, () => {
        spoken = spoken.filter((x) => x !== s);
        row.remove();
        add.focus();
      }),
    );
    return row;
  };
  /** 新句子的時間：這組最後一個項目之後、下一組之前。 */
  const timeAfter = (g: number) => {
    const times = (i: number) => [
      ...groups[i].steps.map((k) => [steps[k].at, steps[k].at]),
      ...spoken.filter((s) => groupOf(s) === i).map((s) => [s.start, s.end]),
    ];
    const last = Math.max(0, ...times(g).map((t) => t[1]));
    if (g + 1 === groups.length) return last + 0.1;
    // 下一組的說明可能比這組最後的項目早開始，這時只能以操作為界
    const starts = times(g + 1).map((t) => t[0]).filter((t) => t > last);
    return last + Math.min(0.1, Math.max(0, Math.min(...starts) - last) / 2);
  };
  /** 略過或恢復寶具時，更新勾選框能不能用。 */
  const npChecks: (() => void)[] = [];
  const cardsRow = ([wave, turn]: [number, number], title: string) => {
    let mine = cards.find((c) => c.wave === wave && c.turn === turn);
    if (!mine) cards.push((mine = { wave, turn, combo: "", np_servant: false }));
    const c = mine;
    // 不在清單裡的組合照原樣列出，避免存檔時弄丟
    const options = COMBOS.some((o) => o[0] === c.combo) ? COMBOS : [...COMBOS, [c.combo, c.combo] as [string, string]];
    const same = checkRow("優先選和寶具同一位從者的卡", c.np_servant, (v) => (c.np_servant = v), "這回合沒有寶具");
    const [box, , none] = Array.from(same.children) as [HTMLInputElement, HTMLElement, HTMLElement];
    const update = () => {
      const has = steps.some((s, i) => s.turn?.[0] === wave && s.turn[1] === turn && !skipped.has(i) && s.item !== null && typeof s.item === "object" && "np" in s.item);
      box.disabled = !has;
      none.hidden = has;
    };
    update();
    npChecks.push(update);
    return el(
      "div",
      { className: "cards" },
      el("span", { textContent: "指令卡" }),
      choice(`${title}的指令卡`, options, c.combo, (v) => (c.combo = v)),
      el("span", { className: "note", textContent: "寶具也算一張" }),
      same,
    );
  };
  const sections = groups.map(({ title, steps: own }, g) => {
    const rows = own.map((i): [number, Node] => {
      const { item, text, at } = steps[i];
      if (typeof item !== "object" || !item) return [at, el("p", { className: "step", textContent: text })];
      const set = (v: boolean) => {
        if (v) skipped.delete(i);
        else skipped.add(i);
        npChecks.forEach((update) => update());
      };
      const row = checkRow(text, !skipped.has(i), set, p.repeated.includes(i) ? "可能是重複點擊" : "");
      row.classList.add("op");
      return [at, row];
    });
    const at = own.length ? steps[own[0]].turn : null;
    // 同一回合只放一個選單
    const pick = at && groups.findIndex((x) => x.title === title) === g ? cardsRow(at, title) : null;
    const add = button("加一句", () => {
      const at = timeAfter(g);
      const s = { start: at, end: at, text: "", edited: true };
      spoken.push(s);
      const row = spokenRow(s, title, add);
      (pick ?? add).before(row);
      row.querySelector("textarea")!.focus();
    });
    add.setAttribute("aria-label", `在${title}加一句說明`);
    for (const s of spoken) if (groupOf(s) === g) rows.push([s.start, spokenRow(s, title, add)]);
    rows.sort((x, y) => x[0] - y[0]);
    return el("section", { className: "turn" }, el("h3", { textContent: title }), ...rows.map((r) => r[1]), ...(pick ? [pick] : []), add);
  });

  // ---- 注意事項 ----

  const range = (n: number, unit: string): [string, string][] => [
    ["0", `每${unit}`],
    ...Array.from({ length: n }, (_, i): [string, string] => [String(i + 1), `第 ${i + 1} ${unit}`]),
  ];
  const most = (of: 0 | 1, least: number) => Math.max(least, ...steps.map((s) => (s.turn ? s.turn[of] + 1 : 0)));
  const waves = Math.max(most(0, 3), ...watch.map((w) => w.wave));
  const turns = Math.max(most(1, 5), ...watch.map((w) => w.turn));
  const addWatch = button("加一項注意事項", () => {
    const w: Watch = { wave: 0, turn: 0, when: "before_skills", instruction: "", said: null };
    watch.push(w);
    const row = watchRow(w);
    addWatch.before(row);
    row.querySelector("textarea")!.focus();
  });
  const watchRow = (w: Watch) => {
    const row = el("div", { className: "watch" });
    const when: [string, string][] = [["before_skills", "放技能前"], ["before_attack", "攻擊前"]];
    row.append(
      el(
        "div",
        { className: "row" },
        choice("注意事項：哪一波", range(waves, "波"), String(w.wave), (v) => (w.wave = Number(v))),
        choice("注意事項：哪一回合", range(turns, "回合"), String(w.turn), (v) => (w.turn = Number(v))),
        choice("注意事項：時機", when, w.when, (v) => (w.when = v as Watch["when"])),
        removeButton("刪除這項注意事項", () => {
          watch = watch.filter((x) => x !== w);
          row.remove();
          addWatch.focus();
        }),
      ),
      textBox("注意事項內容", w.instruction, "例如：3 號從者寶具沒滿，就先開他的第 2 個技能", (v) => {
        w.instruction = v;
        // 改過就是使用者自己的指示，不再對應原本那句說明
        w.said = null;
      }),
    );
    return row;
  };

  review.replaceChildren(
    el("h2", { textContent: `${name}：教學大綱` }),
    el("p", { className: "note", textContent: "打勾的操作重播時會執行。說明可以直接修改，改動會自動儲存。" }),
    ...sections,
    el(
      "section",
      { className: "turn" },
      el("h3", { textContent: "刷關時 AI 要注意的事" }),
      el("p", { className: "note", textContent: "有注意事項時，刷關需要能看圖的 AI。" }),
      ...watch.map(watchRow),
      addWatch,
    ),
    el(
      "section",
      { className: "turn" },
      el("h3", { textContent: "要和示範相同" }),
      el("p", { className: "note", textContent: "助戰都不勾，就選列表第一位。隊伍只檢查自己的從者，助戰那一格不算。" }),
      checkRow("助戰從者", same.same_servant, (v) => (same.same_servant = v)),
      checkRow("助戰禮裝", same.same_craft_essence, (v) => (same.same_craft_essence = v)),
      checkRow("隊伍", same.same_party, (v) => (same.same_party = v)),
    ),
    el("div", { className: "foot" }, failure, hint, status, el("div", { className: "row" }, tidy, plain)),
  );
  review.scrollTop = 0;
  refresh();
}

async function interpret(name: string) {
  const ai = aiConfig();
  if (!ai) {
    addLog("請先在左側選擇 AI 供應商");
    field("ai_provider").focus();
    return;
  }
  if (!ai.model) {
    addLog("請先在左側選擇可以看圖的模型");
    modelBox.focus();
    return;
  }
  const waiting = el("p", { className: "note", textContent: "AI 正在整理你的說明…" });
  waiting.setAttribute("role", "status");
  review.replaceChildren(el("h2", { textContent: name }), waiting);
  try {
    const rules = await invoke<Rules>("interpret", { name, ai });
    // 等待時切換過打法，大綱可能已經改變，不能再套用這份結果
    if (current && waiting.isConnected) showRules(name, current, rules);
    else addLog(`「${name}」的整理結果沒有使用，需要時請再按一次「用 AI 整理」`);
  } catch (e) {
    addLog(`整理失敗：${e}`);
    if (current && waiting.isConnected) showOutline(name, current);
  }
}

/** 讓使用者逐條確認；取消勾選的規則不會套用。 */
function showRules(name: string, p: Profile, rules: Rules) {
  const { lesson } = p;
  // 大綱裡原有的注意事項也一起列出，不會因為重新整理而默默消失
  const key = (w: Watch) => JSON.stringify([w.wave, w.turn, w.when, w.instruction]);
  const fresh = new Set(rules.watch.map(key));
  const watch = [...rules.watch, ...p.watch.filter((w) => !fresh.has(key(w)))];
  const quote = (i: number) => el("blockquote", { textContent: `你寫的：「${lesson.spoken[i].text}」` });
  const list = el("ul", { className: "rules" });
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
  for (const [i, w] of watch.entries()) {
    const added = i < rules.watch.length;
    const text = el("textarea", { value: w.instruction, rows: 2 });
    text.setAttribute("aria-label", "注意事項內容");
    const source = added && w.said !== null ? quote(w.said) : el("blockquote", { textContent: "大綱裡原有的" });
    // 有依據的舊項目是上次 AI 整理的，預設由這次的結果取代
    picks.push({ box: row(`注意（${scope(w)}）`, added || w.said === null, text, source), text });
  }
  const combos = rules.cards.map((c) => row(`${turnScope(c)}的指令卡：${comboName(c.combo)}`, true, quote(c.said)));
  const servant = row("助戰從者要和示範相同", rules.same_servant || p.same_servant);
  const ce = row("助戰禮裝要和示範相同", rules.same_craft_essence || p.same_craft_essence);
  const party = row("隊伍要和示範相同", rules.same_party && p.same_party);
  const parts: Node[] = [
    el("h2", { textContent: "確認 AI 的理解" }),
    el("p", { className: "note", textContent: rules.summary }),
    list,
  ];
  if (rules.unclear.length) {
    parts.push(el("p", { className: "bad", textContent: `以下沒有採用：${rules.unclear.join("；")}` }));
  }
  const skips = rules.skip_steps.length;
  if ((skips || combos.length) && p.script_edited) parts.push(el("p", { className: "note", textContent: SKIP_HINT }));
  const confirm = button("確認並套用", () => {
    void applyRules(name, {
      ...rules,
      skip_steps: rules.skip_steps.filter((_, i) => picks[i].box.checked),
      watch: watch
        .map((w, i) => ({ ...w, instruction: picks[skips + i].text!.value.trim() }))
        .filter((w, i) => picks[skips + i].box.checked && w.instruction),
      cards: rules.cards.filter((_, i) => combos[i].checked),
      same_servant: servant.checked,
      same_craft_essence: ce.checked,
      same_party: party.checked,
    });
  }, true);
  const cancel = button("取消", () => current && showOutline(name, current));
  review.replaceChildren(...parts, el("div", { className: "foot" }, el("div", { className: "row" }, confirm, cancel)));
  review.scrollTop = 0;
}

async function applyRules(name: string, rules: Rules) {
  try {
    await enqueue(() => invoke("apply_rules", { name, rules }));
    addLog("已套用確認過的規則");
    await showProfile();
  } catch (e) {
    addLog(String(e));
  }
}

/** 切換打法後載入內容的進度。 */
let shown: Promise<void> = Promise.resolve();
field("profile").addEventListener("change", () => (shown = showProfile()));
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
    await invoke("start_demo", { serial: read().serial, server, name });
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
    await flush();
    await invoke("delete_profile", { name: read().profile });
    await loadProfiles("");
  } catch (e) {
    addLog(String(e));
  }
});

// ---- 刷關 ----

checkBtn.addEventListener("click", check);
form.addEventListener("change", async (e) => {
  showFruits();
  save();
  const target = (e.target as HTMLInputElement).name;
  const name = read().profile;
  if (name && (target === "script" || target === "color_order")) {
    try {
      await enqueue(async () => {
        // 前面的存檔可能更新了腳本，所以輪到時才讀欄位
        const { script, color_order } = read();
        const saved = await invoke<Profile>("update_profile", { name, script, colorOrder: color_order });
        if (current && read().profile === name) {
          current = saved;
          refresh();
        }
      });
    } catch (err) {
      addLog(`沒有儲存修改：${err}`);
    }
  }
});
/** 最近一次開始時用的模型；介面在執行中重新載入過就不知道了，key 是空的。 */
let started = { model: "", key: "" };
form.addEventListener("submit", async (e) => {
  e.preventDefault();
  setRunning(true);
  await flush();
  // 剛切換打法時，等左側換成新打法的腳本
  await shown;
  if (!outlineSaved) {
    addLog("大綱還沒儲存成功，請先修正再開始");
    return setRunning(false);
  }
  const { serial, profile, max_runs, support, script, color_order, skip_story, dry_run, ...rest } = read();
  const server = await check();
  if (!server) return setRunning(false);
  // check() 會重新啟用檢查按鈕
  setRunning(true);
  try {
    const limit = (f: (typeof FRUITS)[number]) => (rest[`unlimited_${f}`] ? "unlimited" : rest[`${f}_apples`]);
    const apples = Object.fromEntries(FRUITS.map((f) => [`${f}_apples`, rest[`use_${f}`] ? limit(f) : 0]));
    const config = { server, max_runs, support, script, color_order, skip_story, dry_run, ...apples };
    const ai = aiConfig();
    started = { model: ai?.model ?? "", key: visionKey(ai?.model ?? "") };
    await invoke("start", { serial, config, profile: profile || null, ai });
    addLog(dry_run ? "開始試跑" : `開始刷關，共 ${max_runs} 場`);
  } catch (err) {
    addLog(String(err));
    setRunning(false);
  }
});
// 「開始」不是 submit 按鈕，所以在欄位按 Enter 不會送出表單
startBtn.addEventListener("click", () => form.requestSubmit());
// Windows 的 WebView 會把 F5 和 Ctrl+R 當成重新整理，執行紀錄會不見
document.addEventListener("keydown", (e) => {
  if (e.key === "F5" || (e.ctrlKey && !e.altKey && e.key.toLowerCase() === "r")) e.preventDefault();
});
document.addEventListener("keydown", (e) => {
  // WebKit 結束組字的那次 Enter，isComposing 可能是 false，但 keyCode 是 229
  if (e.key !== "Enter" || e.isComposing || e.keyCode === 229) return;
  const active = document.activeElement;
  if (e.ctrlKey && !e.shiftKey && !e.altKey && !e.metaKey) {
    e.preventDefault();
    if (e.repeat || startBtn.disabled) return;
    // 先離開欄位觸發 change 存檔；開始後欄位會停用，就來不及了
    if (active instanceof HTMLElement) active.blur();
    form.requestSubmit();
  } else if (active instanceof HTMLInputElement && active.type !== "checkbox" && form.contains(active)) {
    // 單行欄位按 Enter 代表輸入完成
    e.preventDefault();
    active.blur();
  }
});
$("export-logs").addEventListener("click", async () => {
  const b = $<HTMLButtonElement>("export-logs");
  b.disabled = true;
  try {
    const path = await invoke<string>("export_logs");
    addLog(`已匯出到 ${path}。裡面有遊戲截圖（看得到玩家名稱）、執行紀錄與打法，不含 API key。請把這個檔案傳給開發者`);
  } catch (e) {
    addLog(`匯出失敗：${e}`);
  } finally {
    b.disabled = false;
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
  progress.textContent = `${s.runs} / ${s.max_runs} 場` + (s.wave ? `，第 ${s.wave} 波第 ${s.turn} 回合` : "") + (s.apples ? `，已用 ${s.apples}` : "");
});
let finished = false;
const listening = listen<Finished>("finished", async ({ payload: f }) => {
  finished = true;
  setRunning(false);
  screen.textContent = "已停止";
  progress.textContent = "";
  // 刷關流程會自己記錄停止原因
  addLog(f.runs === null ? f.message : `共完成 ${f.runs} 場`);
  if (f.failed) addLog("如果不確定原因，可以按右上角「匯出錯誤紀錄」，把檔案傳給開發者");
  if (f.no_vision !== null && started.key) {
    const current = visionKey(enteredModel()) === started.key;
    rememberVision(started.key, false);
    showModels();
    save();
    if (current) aiTask("")(`「${started.model}」不能看圖，請重新選擇模型（${f.no_vision}）`, true);
  }
  if (f.profile) {
    $("teach-form").hidden = true;
    input("demo_name").value = "";
    await loadProfiles(f.profile);
    if (current) addLog("可以在教學大綱調整設定，或打字補充說明");
  }
});

const saved = load();
showAiFields();
if (dropped) {
  save();
  setAiStatus(dropped, true);
}
void loadProfiles(saved.profile);
void resume();

/** 刷關中重新載入介面時，恢復「執行中」，才按得到「停止」。 */
async function resume() {
  // 先等監聽完成，才不會漏掉剛好在這時結束的工作
  await listening;
  if (!(await invoke<boolean>("is_running"))) return void check();
  if (finished) return;
  setRunning(true);
  screen.textContent = "等待畫面…";
  addLog("介面重新載入了，先前的工作還在執行");
}
