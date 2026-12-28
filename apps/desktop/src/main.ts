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
interface Stats { runs: number; max_runs: number; wave: number; turn: number; apples: number }
interface Finished { message: string; runs: number | null; profile: string | null }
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
interface TurnCards { wave: number; turn: number; combo: string }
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
  use_apples: false,
  gold_apples: 3,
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
    use_apples: field("use_apples").checked,
    gold_apples: field("gold_apples").valueAsNumber,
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
  for (const k of ["serial", "max_runs", "gold_apples", "support", "script", "color_order", "ai_provider", "ai_url", "ai_model"] as const) field(k).value = String(s[k]);
  field("skip_story").checked = s.skip_story;
  field("dry_run").checked = s.dry_run;
  field("use_apples").checked = s.use_apples;
  showApples();
  return s;
}

/** 沒勾選時隱藏數量；看不到的欄位不可留下無效的值，否則會擋住「開始」。 */
function showApples() {
  const count = field("gold_apples");
  $("apples").hidden = !field("use_apples").checked;
  if ($("apples").hidden && !count.validity.valid) count.value = String(defaults.gold_apples);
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
      ? "口說還沒確認。改好錯字後，按下面其中一個按鈕才能開始刷。"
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
      cards: cards.filter((c) => c.combo).map((c) => ({ ...c })),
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

  // ---- 操作與口說 ----

  const groups: { title: string; steps: number[] }[] = [{ title: "進場前", steps: [] }];
  steps.forEach((s, i) => {
    const title = s.turn ? `第 ${s.turn[0] + 1} 波第 ${s.turn[1] + 1} 回合` : "進場前";
    if (groups[groups.length - 1].title !== title) groups.push({ title, steps: [] });
    groups[groups.length - 1].steps.push(i);
  });
  /** 使用者常常先開口才點，所以用句子結束的時間來分組。 */
  const groupOf = (s: Spoken) => {
    const step = steps.reduce((last, x, i) => (x.at <= s.end ? i : last), -1);
    return Math.max(0, groups.findIndex((g) => g.steps.includes(step)));
  };

  const spokenRow = (s: Spoken, title: string, add: HTMLElement) => {
    const row = el("div", { className: "said" });
    row.append(
      textBox(`${title}的口說`, s.text, "補一句說明", (v) => (s.text = v)),
      removeButton(`刪除${title}的這句口說`, () => {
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
    // 下一組的口說可能比這組最後的項目早開始，這時只能以操作為界
    const starts = times(g + 1).map((t) => t[0]).filter((t) => t > last);
    return last + Math.min(0.1, Math.max(0, Math.min(...starts) - last) / 2);
  };
  const cardsRow = ([wave, turn]: [number, number], title: string) => {
    let mine = cards.find((c) => c.wave === wave && c.turn === turn);
    if (!mine) cards.push((mine = { wave, turn, combo: "" }));
    const c = mine;
    // 不在清單裡的組合照原樣列出，避免存檔時弄丟
    const options = COMBOS.some((o) => o[0] === c.combo) ? COMBOS : [...COMBOS, [c.combo, c.combo] as [string, string]];
    return el(
      "div",
      { className: "cards" },
      el("span", { textContent: "指令卡" }),
      choice(`${title}的指令卡`, options, c.combo, (v) => (c.combo = v)),
      el("span", { className: "note", textContent: "寶具也算一張" }),
    );
  };
  const sections = groups.map(({ title, steps: own }, g) => {
    const rows = own.map((i): [number, Node] => {
      const { item, text, at } = steps[i];
      if (typeof item !== "object" || !item) return [at, el("p", { className: "step", textContent: text })];
      const set = (v: boolean) => (v ? skipped.delete(i) : skipped.add(i));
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
    add.setAttribute("aria-label", `在${title}加一句口說`);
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
        // 改過就是使用者自己的指示，不再對應原本那句口說
        w.said = null;
      }),
    );
    return row;
  };

  review.replaceChildren(
    el("h2", { textContent: `${name}：教學大綱` }),
    el("p", { className: "note", textContent: "打勾的操作重播時會執行。口說可以直接改錯字，改動會自動儲存。" }),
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
  const waiting = el("p", { className: "note", textContent: "AI 正在整理你說的話…" });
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
  const quote = (i: number) => el("blockquote", { textContent: `你說：「${lesson.spoken[i].text}」` });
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
  showApples();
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
form.addEventListener("submit", async (e) => {
  e.preventDefault();
  setRunning(true);
  await flush();
  if (!outlineSaved) {
    addLog("大綱還沒儲存成功，請先修正再開始");
    return setRunning(false);
  }
  const { serial, profile, max_runs, support, script, color_order, skip_story, dry_run, use_apples, gold_apples } = read();
  const server = await check();
  if (!server) return setRunning(false);
  // check() 會重新啟用檢查按鈕
  setRunning(true);
  try {
    const config = { server, max_runs, support, script, color_order, skip_story, dry_run, gold_apples: use_apples ? gold_apples : 0 };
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
  progress.textContent = `${s.runs} / ${s.max_runs} 場` + (s.wave ? `，第 ${s.wave} 波第 ${s.turn} 回合` : "") + (s.apples ? `，已用 ${s.apples} 顆金蘋果` : "");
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
    if (current?.needs_review) addLog("請先在教學大綱改正聽錯的字，再按「用 AI 整理」或「照這份大綱刷」");
  }
});

const saved = load();
showAiFields();
void loadProfiles(saved.profile);
void check();
