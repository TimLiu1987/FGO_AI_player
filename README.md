# AiFGO

自動刷 Fate/Grand Order 關卡的工具，支援日版與台版。目前支援 Mac + BlueStacks。
固定腳本已在日版實機刷完一場；「示範與口說」已通過模擬測試，尚未用真人示範實機驗證。

> 自動操作可能違反遊戲條款，帳號有被停權的風險，請自行評估。

## 使用前

1. 在 BlueStacks 的「設定 → 進階」開啟 **Android Debug Bridge (ADB)**，解析度使用 16:9（例如 1920x1080）。
   開啟後 5555 埠會接受控制指令，不使用時建議關閉。
2. 開啟 FGO，停在關卡列表。使用手動腳本時，要刷的關卡必須位於**最上方**；使用示範時，程式會自己找。

## 執行

```sh
cd apps/desktop
pnpm install
pnpm tauri dev      # 桌面 App
```

命令列版：

```sh
cargo run --bin aifgo -- check                                  # 檢查連線與畫面，不會點擊
cargo run --bin aifgo -- detect                                 # 列出樣板分數，不會點擊
cargo run --bin aifgo -- run -n 1 --script "ab2,#,c4,#,56"      # 實際刷關
```

## 示範打法

1. 在 App 按「示範新打法」，取名後按「開始示範」。
2. 到 BlueStacks 從關卡列表自己打一場。可以邊打邊說，例如「剛剛那個按錯了」、「禮裝不重要」、
   「第三波要確認寶具有沒有滿，沒滿就再開一次二號的技能」。戰鬥結束後還有 20 秒可以補充。
3. AI 把口說整理成規則，每一條都附上你的原話。確認後才會套用。
4. 先用「試跑」確認關卡、助戰與隊伍找得到（停在出發前），再正式刷。

程式會記住關卡、助戰的從者與禮裝、隊伍、每回合的技能與寶具，以及出卡的顏色偏好。
指令卡每回合隨機，所以學的是偏好，不是固定位置。

有注意事項的回合，AI 會看戰鬥畫面決定照做、調整技能與寶具，或停止。AI 沒有回應時會停在戰鬥中，不自行猜測。
這需要**看得懂圖片**的模型；整理口說只需要文字模型。小型本地模型容易誤解，確認時請仔細看。

- 語音辨識在本機進行（需要 macOS 26 以上），錄音不存檔。第一次使用會下載 Apple 的中文辨識模型。
- 傳給 AI 的內容：操作步驟與口說文字；有注意事項的回合另外傳戰鬥截圖。
- API key 存在系統鑰匙圈。Claude 預設使用 `claude-opus-5-6`，這個模型要求資料保留 30 天。

命令列版（AI key 可用環境變數 `AIFGO_AI_KEY` 提供）：

```sh
scripts/build-speech.sh
cargo run --bin aifgo -- learn 90.json --voice
cargo run --bin aifgo -- interpret 90.json --ai local --model <模型> --apply
cargo run --bin aifgo -- run --profile 90.json --dry-run
```

## 戰鬥腳本

與 FGA 的 Skill Command 相容（常用子集）。

| 寫法 | 意思 |
|---|---|
| `a`–`i` | 三名從者的技能，每人三個 |
| `j`–`l` | 御主技能 |
| `1`–`3` | 接在技能後，指定目標 |
| `4`–`6` | 寶具 |
| `n1` | 寶具前先出 1 張卡 |
| `x13` | 前排 1 換後排 3 |
| `t2` | 鎖定敵人 2 |
| `,` / `,#,` | 下一回合 / 下一波 |

## 安全限制

- 認不出畫面時不點擊，逾時就停止。
- 體力不足、敗北、持有數已滿時直接停止；程式沒有使用蘋果、令咒或聖晶石的功能。
- 前景不是所選伺服器的 FGO 時停止。
- 使用示範時，找不到相同的關卡或助戰、隊伍不同，都會在出發前停止。
- AI 只能選擇技能、寶具、換人與鎖定敵人，不能直接點擊畫面。

## 結構

- `crates/aifgo-core`：裝置控制、辨識、腳本、刷關流程（各平台共用）
- `crates/aifgo-ai`：Claude、Gemini 與 OpenAI 相容端點
- `crates/aifgo-cli`：命令列工具
- `native/macos`：macOS 語音辨識輔助程式
- `apps/desktop`：Tauri 桌面 App

`cargo test` 會用模擬畫面跑完整刷關流程。

辨識圖與座標參考 [FGA](https://github.com/Fate-Grand-Automata/FGA)（MIT，授權見
`crates/aifgo-core/assets/templates/LICENSE-FGA.txt`）。圖中的遊戲素材權利屬原權利人。
